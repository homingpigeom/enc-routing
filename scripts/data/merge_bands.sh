#!/usr/bin/env bash
set -euo pipefail

# Merge overlapping S-57 polygons into one table per layer (<layer>_merged).
# Where cells overlap, the finest band wins; coarser bands fill the gaps.
# Also builds enc_cells: the coverage footprint of each chart cell.
#
# Usage:
#   ./scripts/data/merge_bands.sh                      # all layers
#   ./scripts/data/merge_bands.sh depare fairwy        # just these
#   BBOX=-76.7,38.2,-76.3,39.3 ./scripts/data/merge_bands.sh
#   BANDS=4,5,6 ./scripts/data/merge_bands.sh
#
# Settings:
#   BBOX           limit to WEST,SOUTH,EAST,NORTH                (default: all)
#   BANDS          usage bands to include                        (default 1,2,3,4,5,6)
#   MIN_SLIVER_M2  drop clip artefacts smaller than this, m²     (default 10)
#   GRID_DEG       dissolve partition size, degrees              (default 1)
#   DEPTH_ROUND    decimals depth ranges are compared at         (default 2)
#
# Takes hours over a national import; use BBOX.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/../lib/db_defaults.sh"

MIN_SLIVER_M2="${MIN_SLIVER_M2:-10}"
GRID_DEG="${GRID_DEG:-1}"
DEPTH_ROUND="${DEPTH_ROUND:-2}"
BANDS="${BANDS:-1,2,3,4,5,6}"

ALL_LAYERS=(lndare depare obstrn wrecks fairwy drgare)
LAYERS=("$@")
[[ ${#LAYERS[@]} -eq 0 ]] && LAYERS=("${ALL_LAYERS[@]}")

ts() { date '+%H:%M:%S'; }

export PGPASSWORD="$DB_PASS"
PSQL=(psql -h "$DB_HOST" -p "$DB_PORT" -U "$DB_USER" -d "$DB_NAME" -v ON_ERROR_STOP=1)

BAND_FILTER="AND band IN ($BANDS)"
if [[ -n "${BBOX:-}" ]]; then
    IFS=',' read -r BB_W BB_S BB_E BB_N <<< "$BBOX"
    ENVELOPE="ST_MakeEnvelope($BB_W, $BB_S, $BB_E, $BB_N, 4326)"
    BBOX_FILTER="AND geom && $ENVELOPE"
    BBOX_FILTER_D="AND d.geom && $ENVELOPE"
    echo "Area:   bbox $BBOX"
else
    BBOX_FILTER=""
    BBOX_FILTER_D=""
    echo "Area:   entire database"
fi
echo "Bands:  $BANDS (highest wins where bands overlap)"
echo "Layers: ${LAYERS[*]}"
echo ""

# Attributes kept through the merge. Only polygons with equal attributes are
# dissolved together, so depth contours and soundings survive as edges.
# drgare carries depth because inside a dredged area the chart gives the depth
# there, not in depare.
layer_attrs() {
    case "$1" in
        depare|drgare) echo "drval1 drval2" ;;
        obstrn|wrecks) echo "valsou" ;;
        *)             echo "" ;;
    esac
}

# ST_MakeValid / ST_Difference with fallbacks for the odd geometry GEOS rejects:
# retry snapped, then simplified, then give up on that one feature.
create_helpers() {
    "${PSQL[@]}" -q <<'SQL'
CREATE OR REPLACE FUNCTION merge_safe_valid(g geometry) RETURNS geometry AS $fn$
BEGIN
    RETURN ST_MakeValid(g);
EXCEPTION WHEN OTHERS THEN
    BEGIN
        RETURN ST_MakeValid(ST_SnapToGrid(g, 0.0000001));
    EXCEPTION WHEN OTHERS THEN
        BEGIN
            RETURN ST_MakeValid(ST_SimplifyPreserveTopology(g, 0.000005));
        EXCEPTION WHEN OTHERS THEN
            RAISE WARNING 'merge_safe_valid: dropping an unfixable geometry (%)', SQLERRM;
            RETURN NULL;
        END;
    END;
END
$fn$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION merge_safe_diff(g1 geometry, g2 geometry) RETURNS geometry AS $fn$
BEGIN
    RETURN ST_Difference(g1, g2);
EXCEPTION WHEN OTHERS THEN
    BEGIN
        RETURN ST_Difference(ST_SnapToGrid(g1, 0.0000001), ST_SnapToGrid(g2, 0.0000001));
    EXCEPTION WHEN OTHERS THEN
        BEGIN
            RETURN ST_Difference(ST_SimplifyPreserveTopology(g1, 0.000005),
                                 ST_SimplifyPreserveTopology(g2, 0.000005));
        EXCEPTION WHEN OTHERS THEN
            RAISE WARNING 'merge_safe_diff: leaving one feature unclipped (%)', SQLERRM;
            RETURN g1;
        END;
    END;
END
$fn$ LANGUAGE plpgsql;
SQL
}

# enc_cells: each cell's surveyed footprint, from M_COVR (CATCOV=1).
# Cells without M_COVR fall back to the envelope of their features. The envelope
# alone is not enough: a finer cell would then delete coarser land from ground it
# never surveyed (139 km² of land lost in one Chesapeake box).
build_cells() {
    echo "[$(ts)] cell coverage"
    local covered
    if [[ "$("${PSQL[@]}" -tAc "SELECT to_regclass('public.m_covr') IS NOT NULL")" == "t" ]]; then
        echo "        using M_COVR coverage"
        covered="
    SELECT cell_name, band,
           ST_Multi(ST_CollectionExtract(ST_MakeValid(ST_Union(geom)), 3)) AS geom
    FROM m_covr
    WHERE geom IS NOT NULL AND catcov = 1 $BBOX_FILTER $BAND_FILTER
    GROUP BY cell_name, band"
    else
        echo "        WARNING: no m_covr table, using cell envelopes."
        echo "        Re-run load_enc.sh to import it."
        covered="
    SELECT NULL::text AS cell_name, NULL::int AS band, NULL::geometry AS geom
    WHERE false"
    fi

    local features=""
    for layer in "${ALL_LAYERS[@]}"; do
        [[ -n "$features" ]] && features+=$'\n    UNION ALL\n'
        features+="    SELECT cell_name, band, geom FROM $layer WHERE geom IS NOT NULL $BBOX_FILTER $BAND_FILTER"
    done

    "${PSQL[@]}" <<SQL
\timing on

DROP TABLE IF EXISTS enc_cells;
CREATE TABLE enc_cells AS
WITH envelopes AS (
    SELECT cell_name, band, ST_Envelope(ST_Collect(geom)) AS geom
    FROM (
$features
    ) all_features
    GROUP BY cell_name, band
),
covered AS ($covered
)
SELECT e.cell_name, e.band, COALESCE(c.geom, e.geom) AS geom
FROM envelopes e
LEFT JOIN covered c ON c.cell_name = e.cell_name AND c.band = e.band;

CREATE INDEX ON enc_cells USING GIST (geom);

SELECT band, count(*) AS cells,
       round(sum(ST_Area(geom::geography))::numeric / 1e6, 0) AS km2
FROM enc_cells GROUP BY band ORDER BY band;
SQL
}

merge_layer() {
    local layer="$1"
    local attrs; attrs=$(layer_attrs "$layer")

    # Attribute column lists: table definition, select, output, group.
    local cols_decl="" cols_sel="" cols_out="" cols_grp="" group_by="gx, gy"
    for a in $attrs; do
        cols_decl+="    $a double precision,"$'\n'
        cols_sel+="d.$a, "
        cols_out+="$a, "
        group_by+=", $a"
        # Bands store the same depth range with different float precision.
        if [[ "$layer" == "depare" || "$layer" == "drgare" ]]; then
            cols_grp+="round($a::numeric, $DEPTH_ROUND) AS $a, "
        else
            cols_grp+="$a, "
        fi
    done

    echo "[$(ts)] $layer"

    "${PSQL[@]}" <<SQL
\timing on

-- 1. Cells that chart this layer. Only these may override coarser bands, so a
--    berthing cell with depth areas but no land can't erase coarser land.

DROP TABLE IF EXISTS ${layer}_cover;
CREATE TABLE ${layer}_cover AS
SELECT c.cell_name, c.band, c.geom
FROM enc_cells c
WHERE EXISTS (
    SELECT 1 FROM ${layer} f
    WHERE f.cell_name = c.cell_name AND f.band = c.band AND f.geom IS NOT NULL
);

CREATE INDEX ON ${layer}_cover USING GIST (geom);

-- 2. Priority clip, finest band first: each feature minus the footprint of every
--    finer cell charting this layer.

DROP TABLE IF EXISTS ${layer}_priority;
CREATE TABLE ${layer}_priority (
    id        serial PRIMARY KEY,
    band      int,
    cell_name text,
${cols_decl}    geom      geometry(MultiPolygon, 4326)
);

DO \$\$
DECLARE
    b  int;
    t0 timestamptz;
    n  int;
BEGIN
    FOR b IN SELECT DISTINCT band FROM ${layer} WHERE geom IS NOT NULL ORDER BY band DESC
    LOOP
        t0 := clock_timestamp();
        RAISE NOTICE '[%] ${layer} band %: clipping', to_char(t0, 'HH24:MI:SS'), b;

        INSERT INTO ${layer}_priority (band, cell_name, ${cols_out}geom)
        SELECT b, d.cell_name, ${cols_sel}clipped.geom
        FROM ${layer} d
        CROSS JOIN LATERAL (
            SELECT ST_Multi(ST_CollectionExtract(
                       CASE WHEN finer.geom IS NULL THEN merge_safe_valid(d.geom)
                            ELSE merge_safe_diff(merge_safe_valid(d.geom), finer.geom)
                       END, 3)) AS geom
            FROM (
                SELECT ST_Union(c.geom) AS geom
                FROM ${layer}_cover c
                WHERE c.band > b AND c.geom && d.geom
            ) finer
        ) clipped
        WHERE d.band = b AND d.geom IS NOT NULL $BBOX_FILTER_D
          AND clipped.geom IS NOT NULL AND NOT ST_IsEmpty(clipped.geom)
          AND ST_Area(clipped.geom::geography) >= $MIN_SLIVER_M2;

        GET DIAGNOSTICS n = ROW_COUNT;
        RAISE NOTICE '[%] ${layer} band %: % rows kept, took %',
            to_char(clock_timestamp(), 'HH24:MI:SS'), b, n, clock_timestamp() - t0;
    END LOOP;
END
\$\$ LANGUAGE plpgsql;

-- 3. Dissolve seams between touching polygons with equal attributes, per
--    GRID_DEG grid square to keep each union small.

DROP TABLE IF EXISTS ${layer}_merged;
CREATE TABLE ${layer}_merged AS
SELECT row_number() OVER () AS id, ${cols_out}geom
FROM (
    SELECT ${cols_out}(ST_Dump(ST_UnaryUnion(ST_Collect(geom)))).geom AS geom
    FROM (
        SELECT ${cols_grp}geom,
               floor(ST_X(ST_Centroid(geom)) / $GRID_DEG) AS gx,
               floor(ST_Y(ST_Centroid(geom)) / $GRID_DEG) AS gy
        FROM ${layer}_priority
    ) gridded
    GROUP BY ${group_by}
) dissolved
WHERE NOT ST_IsEmpty(geom);

CREATE INDEX ON ${layer}_merged USING GIST (geom);

SELECT '${layer}' AS layer,
       (SELECT count(*) FROM ${layer}) AS before,
       count(*) AS after,
       round(sum(ST_Area(geom::geography))::numeric / 1e6, 1) AS km2
FROM ${layer}_merged;
SQL
}

create_helpers
build_cells
for layer in "${LAYERS[@]}"; do
    merge_layer "$layer"
done

# The centerline is derived from merged fairwy/drgare; drop it if either changed.
if [[ " ${LAYERS[*]} " == *" fairwy "* || " ${LAYERS[*]} " == *" drgare "* ]]; then
    "${PSQL[@]}" -c "DROP TABLE IF EXISTS channel_centerline_edges"
    echo "[$(ts)] Channel centerline dropped; run build_channel_centerline.sh."
fi

echo ""
echo "[$(ts)] Done"
