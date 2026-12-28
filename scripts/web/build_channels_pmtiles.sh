#!/usr/bin/env bash
set -euo pipefail

# Export fairways and dredged areas with their channel class to pmtiles for
# the viewer's "Channels by class" layer. Run merge_bands.sh fairwy drgare first.
#
# Usage:
#   ./scripts/web/build_channels_pmtiles.sh
#   BBOX=-76.7,38.2,-76.3,39.3 ./scripts/web/build_channels_pmtiles.sh
#
# Settings:
#   BBOX             limit to WEST,SOUTH,EAST,NORTH   (default: all)
#   MINZOOM/MAXZOOM  passed to tippecanoe             (default 6/14)

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/../lib/db_defaults.sh"

REPO_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
OUT_DIR="${OUT_DIR:-$REPO_DIR/data}"
MINZOOM="${MINZOOM:-6}"
MAXZOOM="${MAXZOOM:-14}"

ts() { date '+%H:%M:%S'; }

PG_CONN="PG:dbname=$DB_NAME user=$DB_USER password=$DB_PASS host=$DB_HOST port=$DB_PORT"

command -v tippecanoe >/dev/null 2>&1 || {
    echo "ERROR: tippecanoe not found; brew install tippecanoe (or your package manager's equivalent)." >&2
    exit 1
}

WHERE="TRUE"
if [[ -n "${BBOX:-}" ]]; then
    IFS=',' read -r BB_W BB_S BB_E BB_N <<< "$BBOX"
    WHERE="geom && ST_MakeEnvelope($BB_W, $BB_S, $BB_E, $BB_N, 4326)"
    echo "Area:   bbox $BBOX"
else
    echo "Area:   entire database"
fi

mkdir -p "$OUT_DIR"

# kind: fairwy or drgare. chan_class: small_craft, general, none or ship.
echo "[$(ts)] Writing fairwy_merged and drgare_merged to tippecanoe"
ogr2ogr -f GeoJSON /vsistdout/ "$PG_CONN" \
    -sql "SELECT row_number() OVER () AS id, kind, chan_class, geom
          FROM (
              SELECT 'fairwy'::text AS kind, COALESCE(chan_class, 'general') AS chan_class, geom
              FROM fairwy_merged WHERE $WHERE
              UNION ALL
              SELECT 'drgare'::text AS kind, COALESCE(chan_class, 'general') AS chan_class, geom
              FROM drgare_merged WHERE $WHERE
          ) channels" \
  | tippecanoe -o "$OUT_DIR/channels.pmtiles" -l channels --force \
        --minimum-zoom="$MINZOOM" --maximum-zoom="$MAXZOOM" \
        --coalesce-densest-as-needed --extend-zooms-if-still-dropping

echo "[$(ts)] Wrote $OUT_DIR/channels.pmtiles"
