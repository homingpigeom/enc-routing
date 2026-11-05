#!/usr/bin/env bash
set -euo pipefail

# Export BOYLAT (lateral buoys) to pmtiles for the MapLibre navaid layer in
# web/index.html.
#
# Two things this handles that a plain export wouldn't:
#
# 1. Colour. BOYLAT's own COLOUR attribute is the real charted colour and
#    takes priority; CATLAM (port/starboard-hand) is only a fallback when
#    COLOUR is missing. The fallback assumes IALA System B (red-right-
#    returning) since this is NOAA/US data — flip red/green in
#    boylat_mark_colour() below for IALA A waters.
#
# 2. Duplicates. The same physical buoy is often charted in more than one
#    overlapping band (a harbour cell and the approach cell around it), so
#    naively exporting every row draws it twice. Nearby points within
#    DEDUP_TOL_M of each other are clustered and only the highest-band one
#    is kept — same "finer chart wins" priority as merge_bands.sh, just
#    expressed as a pick instead of a polygon clip since points don't have
#    a coverage-gap problem to fill in.
#
# 3. No thinning. tippecanoe's default point handling drops features as
#    density rises to keep tiles small — fine for a basemap layer, not for
#    aids to navigation, which need to stay visible at every zoom from
#    MINZOOM to MAXZOOM rather than fading out because a harbour looked
#    "too busy". -r1/--no-feature-limit/--no-tile-size-limit keep every
#    buoy in every tile; that's only safe because a buoy count is small
#    (hundreds, not millions) — revisit if this ever covers a whole coast.
#
# Usage:
#   ./scripts/build_boylat_pmtiles.sh
#   BBOX=-76.7,38.2,-76.3,39.3 ./scripts/build_boylat_pmtiles.sh
#
# Tunables:
#   BANDS          usage bands to include, comma-separated   (default 1,2,3,4,5,6)
#   DEDUP_TOL_M    treat buoys within this many metres as
#                  the same physical mark                    (default 30)
#   MINZOOM/MAXZOOM  passed to tippecanoe                     (default 8/16)

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/../lib/db_defaults.sh"

REPO_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
OUT_DIR="${OUT_DIR:-$REPO_DIR/data}"

DEDUP_TOL_M="${DEDUP_TOL_M:-30}"
MINZOOM="${MINZOOM:-8}"
MAXZOOM="${MAXZOOM:-16}"

ts() { date '+%H:%M:%S'; }

export PGPASSWORD="$DB_PASS"
PSQL=(psql -h "$DB_HOST" -p "$DB_PORT" -U "$DB_USER" -d "$DB_NAME" -v ON_ERROR_STOP=1)
PG_CONN="PG:dbname=$DB_NAME user=$DB_USER password=$DB_PASS host=$DB_HOST port=$DB_PORT"

command -v tippecanoe >/dev/null 2>&1 || {
    echo "ERROR: tippecanoe not found — brew install tippecanoe (or your package manager's equivalent)." >&2
    exit 1
}

if [[ -n "${BBOX:-}" ]]; then
    IFS=',' read -r BB_W BB_S BB_E BB_N <<< "$BBOX"
    BBOX_FILTER="AND geom && ST_MakeEnvelope($BB_W, $BB_S, $BB_E, $BB_N, 4326)"
    echo "Area:   bbox $BBOX"
else
    BBOX_FILTER=""
    echo "Area:   entire database"
fi

BANDS="${BANDS:-1,2,3,4,5,6}"
BAND_FILTER="AND band IN ($BANDS)"
echo "Bands:  $BANDS (highest wins on duplicate marks)"
echo "[$(ts)] Starting"
echo ""

mkdir -p "$OUT_DIR"

"${PSQL[@]}" <<SQL
\set ON_ERROR_STOP on
\timing on

CREATE OR REPLACE FUNCTION boylat_mark_colour(colour text[], catlam numeric)
RETURNS text AS
\$fn\$
DECLARE
    is_red   boolean := colour IS NOT NULL AND '3' = ANY(colour);
    is_green boolean := colour IS NOT NULL AND '4' = ANY(colour);
BEGIN
    IF is_red AND is_green THEN RETURN 'preferred-channel'; END IF;
    IF is_red THEN RETURN 'red'; END IF;
    IF is_green THEN RETURN 'green'; END IF;

    -- COLOUR wasn't charted (or wasn't red/green) — fall back to CATLAM,
    -- assuming IALA B.
    CASE catlam
        WHEN 1 THEN RETURN 'green';           -- port-hand
        WHEN 2 THEN RETURN 'red';              -- starboard-hand
        WHEN 3, 4 THEN RETURN 'preferred-channel';
        ELSE RETURN 'other';
    END CASE;
END;
\$fn\$ LANGUAGE plpgsql IMMUTABLE;

DROP TABLE IF EXISTS boylat_merged;
CREATE TABLE boylat_merged AS
SELECT row_number() OVER () AS id,
       objnam, catlam, colour,
       boylat_mark_colour(colour, catlam) AS mark_colour,
       band, cell_name, geom
FROM (
    SELECT DISTINCT ON (cluster) *
    FROM (
        SELECT *,
               ST_ClusterDBSCAN(geom, eps := $DEDUP_TOL_M / 111320.0, minpoints := 1)
                   OVER () AS cluster
        FROM boylat
        WHERE geom IS NOT NULL $BBOX_FILTER $BAND_FILTER
    ) clustered
    ORDER BY cluster, band DESC
) deduped;

CREATE INDEX ON boylat_merged USING GIST (geom);

SELECT mark_colour, count(*) FROM boylat_merged GROUP BY mark_colour ORDER BY mark_colour;
SQL

echo "[$(ts)] Streaming boylat_merged straight into tippecanoe (no intermediate file)..."
ogr2ogr -f GeoJSON /vsistdout/ "$PG_CONN" \
    -sql "SELECT id, mark_colour, catlam, objnam, geom FROM boylat_merged" \
  | tippecanoe -o "$OUT_DIR/boylat.pmtiles" -l boylat --force \
        --minimum-zoom="$MINZOOM" --maximum-zoom="$MAXZOOM" \
        -r1 --no-feature-limit --no-tile-size-limit

echo "[$(ts)] Wrote $OUT_DIR/boylat.pmtiles"
