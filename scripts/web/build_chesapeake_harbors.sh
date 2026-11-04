#!/usr/bin/env bash
set -euo pipefail

# Build the static harbor picker data used by the viewer.
#
# It deliberately does not apply a vessel-draft filter: a marina can be a
# useful option for a shallow-draft boat even when a deeper-draft boat cannot
# reach it.  The route request remains responsible for applying the draft.
#
# Requirements: duckdb (with the spatial and httpfs extensions), curl, jq,
# and psql connected to the PostGIS database containing the merged ENC tables.
#
# Examples:
#   ./scripts/web/build_chesapeake_harbors.sh
#   DB_NAME=gis DB_PORT=5434 DB_PASS=postgres ./scripts/web/build_chesapeake_harbors.sh
#   OVERTURE_RELEASE=2026-09-23.1 ./scripts/web/build_chesapeake_harbors.sh
#
# Overrides:
#   CHESAPEAKE_BBOX=WEST,SOUTH,EAST,NORTH  (default covers the bay and major
#                                            tributaries, including the Potomac)
#   OUT=web/harbors.json

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
source "$REPO_DIR/scripts/lib/db_defaults.sh"

OUT="${OUT:-$REPO_DIR/web/harbors.json}"
CHESAPEAKE_BBOX="${CHESAPEAKE_BBOX:--77.90,36.70,-75.45,40.15}"

IFS=',' read -r WEST SOUTH EAST NORTH <<< "$CHESAPEAKE_BBOX"
for value in "$WEST" "$SOUTH" "$EAST" "$NORTH"; do
    [[ "$value" =~ ^-?[0-9]+([.][0-9]+)?$ ]] || {
        echo "CHESAPEAKE_BBOX must be WEST,SOUTH,EAST,NORTH; got $CHESAPEAKE_BBOX" >&2
        exit 2
    }
done

for command in curl duckdb jq psql; do
    command -v "$command" >/dev/null || {
        echo "Missing required command: $command" >&2
        exit 127
    }
done

if [[ -z "${OVERTURE_RELEASE:-}" ]]; then
    OVERTURE_RELEASE="$(curl --fail --silent --show-error https://stac.overturemaps.org/catalog.json | jq -er '.latest')"
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/chesapeake-harbors.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT
CANDIDATES="$TMP_DIR/overture-harbors.tsv"
JSON_TMP="$TMP_DIR/harbors.json"

# Overture publishes versioned GeoParquet releases. taxonomy.primary is the
# documented current category field; the hierarchy/alternates checks retain
# either selected category when it is not the primary classification.
OVERTURE_PATH="s3://overturemaps-us-west-2/release/$OVERTURE_RELEASE/theme=places/type=place/*"
duckdb <<SQL
INSTALL spatial;
INSTALL httpfs;
LOAD spatial;
LOAD httpfs;
SET s3_region = 'us-west-2';

COPY (
    SELECT
        id,
        names.primary AS name,
        CASE
            WHEN taxonomy.primary = 'marina'
              OR list_contains(taxonomy.hierarchy, 'marina')
              OR list_contains(taxonomy.alternates, 'marina') THEN 'marina'
            ELSE 'port'
        END AS category,
        COALESCE(addresses[1].locality, '') AS locality,
        ST_X(geometry) AS lon,
        ST_Y(geometry) AS lat
    FROM read_parquet('$OVERTURE_PATH', filename = true, hive_partitioning = true)
    WHERE bbox.xmin BETWEEN $WEST AND $EAST
      AND bbox.ymin BETWEEN $SOUTH AND $NORTH
      AND names.primary IS NOT NULL
      AND (
          taxonomy.primary IN ('marina', 'port')
          OR list_contains(taxonomy.hierarchy, 'marina')
          OR list_contains(taxonomy.hierarchy, 'port')
          OR list_contains(taxonomy.alternates, 'marina')
          OR list_contains(taxonomy.alternates, 'port')
      )
) TO '$CANDIDATES' (FORMAT CSV, HEADER false, DELIMITER '\t');
SQL

echo "Snapping $(wc -l < "$CANDIDATES" | tr -d ' ') Overture places to charted water..."

export PGPASSWORD="$DB_PASS"
PSQL=(psql -h "$DB_HOST" -p "$DB_PORT" -U "$DB_USER" -d "$DB_NAME" -v ON_ERROR_STOP=1 -q)

# The candidate must remain in the output even when it is shallow.  Water is
# consequently every DEPARE and DRGARE depth plus every fairway.  A one-metre
# inward buffer avoids leaving a land-based POI precisely on a water boundary;
# an unusually narrow polygon falls back to its unbuffered charted-water point.
# No distance cutoff is used, so every selected place receives a coordinate as
# long as the local ENC data contains one of those water layers.
"${PSQL[@]}" \
    -v release="$OVERTURE_RELEASE" \
    -v west="$WEST" -v south="$SOUTH" -v east="$EAST" -v north="$NORTH" <<SQL
\pset format unaligned
\pset tuples_only on
CREATE TEMP TABLE harbor_candidates (
    id text PRIMARY KEY,
    name text NOT NULL,
    category text NOT NULL CHECK (category IN ('marina', 'port')),
    locality text NOT NULL,
    lon double precision NOT NULL,
    lat double precision NOT NULL
);
\copy harbor_candidates FROM '$CANDIDATES' WITH (FORMAT csv, DELIMITER E'\t')

\o '$JSON_TMP'
WITH candidates AS (
    SELECT *, ST_SetSRID(ST_MakePoint(lon, lat), 4326) AS source_geom
    FROM harbor_candidates
), snapped AS (
    SELECT c.*, nearest.chart_layer,
           ST_Transform(
               CASE WHEN ST_IsEmpty(interior.geom)
                    THEN ST_ClosestPoint(ST_Transform(nearest.geom, 32618), source_utm.geom)
                    ELSE ST_ClosestPoint(interior.geom, source_utm.geom)
               END,
               4326
           ) AS snapped_geom
    FROM candidates c
    CROSS JOIN LATERAL (
        -- Do the KNN lookup inside each GIST-indexed chart layer.  Combining
        -- the layers first turns this into a full 360k-row sort per harbor.
        SELECT choice.chart_layer, choice.geom
        FROM (
            SELECT 'depare'::text AS chart_layer, nearest_depare.geom
            FROM LATERAL (
                SELECT geom FROM depare_merged
                ORDER BY geom <-> c.source_geom
                LIMIT 1
            ) nearest_depare
            UNION ALL
            SELECT 'drgare'::text AS chart_layer, nearest_drgare.geom
            FROM LATERAL (
                SELECT geom FROM drgare_merged
                ORDER BY geom <-> c.source_geom
                LIMIT 1
            ) nearest_drgare
            UNION ALL
            SELECT 'fairwy'::text AS chart_layer, nearest_fairwy.geom
            FROM LATERAL (
                SELECT geom FROM fairwy_merged
                ORDER BY geom <-> c.source_geom
                LIMIT 1
            ) nearest_fairwy
        ) choice
        ORDER BY choice.geom <-> c.source_geom
        LIMIT 1
    ) nearest
    CROSS JOIN LATERAL (
        SELECT ST_Transform(c.source_geom, 32618) AS geom
    ) source_utm
    CROSS JOIN LATERAL (
        SELECT ST_Buffer(ST_Transform(nearest.geom, 32618), -1) AS geom
    ) interior
), features AS (
    SELECT jsonb_build_object(
        'type', 'Feature',
        'id', id,
        'properties', jsonb_build_object(
            'id', id,
            'name', name,
            'category', category,
            'locality', NULLIF(locality, ''),
            'source_coordinates', jsonb_build_array(lon, lat),
            'snap_distance_m', round(ST_Distance(source_geom::geography, snapped_geom::geography)::numeric, 1),
            'charted_water_layer', chart_layer
        ),
        'geometry', ST_AsGeoJSON(snapped_geom)::jsonb
    ) AS feature
    FROM snapped
)
SELECT jsonb_build_object(
    'type', 'FeatureCollection',
    'generated_at', to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"'),
    'source', jsonb_build_object(
        'name', 'Overture Places',
        'release', :'release',
        'categories', jsonb_build_array('marina', 'port'),
        'bbox', jsonb_build_array(:'west'::numeric, :'south'::numeric, :'east'::numeric, :'north'::numeric),
        'snap', 'nearest charted DEPARE, DRGARE, or FAIRWY water; no draft filter'
    ),
    'features', COALESCE(jsonb_agg(feature ORDER BY feature->'properties'->>'name', feature->>'id'), '[]'::jsonb)
)
FROM features;
\o
SQL

mkdir -p "$(dirname "$OUT")"
mv "$JSON_TMP" "$OUT"

count="$(jq '.features | length' "$OUT")"
marinas="$(jq '[.features[] | select(.properties.category == "marina")] | length' "$OUT")"
ports="$(jq '[.features[] | select(.properties.category == "port")] | length' "$OUT")"
echo "Wrote $count harbors ($marinas marinas, $ports ports) to $OUT (Overture $OVERTURE_RELEASE)."
