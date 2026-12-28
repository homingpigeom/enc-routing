#!/usr/bin/env bash
set -euo pipefail

# Export resare_merged (restricted areas where entry is prohibited) to pmtiles
# for the viewer's "Restricted areas" layer. Run merge_bands.sh resare first.
#
# Usage:
#   ./scripts/web/build_resare_pmtiles.sh
#   BBOX=-76.7,38.2,-76.3,39.3 ./scripts/web/build_resare_pmtiles.sh
#
# Settings:
#   BBOX             limit to WEST,SOUTH,EAST,NORTH   (default: all)
#   MINZOOM/MAXZOOM  passed to tippecanoe             (default 6/16)

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/../lib/db_defaults.sh"

REPO_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
OUT_DIR="${OUT_DIR:-$REPO_DIR/data}"
MINZOOM="${MINZOOM:-6}"
MAXZOOM="${MAXZOOM:-16}"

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

echo "[$(ts)] Writing resare_merged to tippecanoe"
ogr2ogr -f GeoJSON /vsistdout/ "$PG_CONN" \
    -sql "SELECT id, geom FROM resare_merged WHERE $WHERE" \
  | tippecanoe -o "$OUT_DIR/resare.pmtiles" -l resare --force \
        --minimum-zoom="$MINZOOM" --maximum-zoom="$MAXZOOM" \
        --no-feature-limit --no-tile-size-limit --no-tiny-polygon-reduction

echo "[$(ts)] Wrote $OUT_DIR/resare.pmtiles"
