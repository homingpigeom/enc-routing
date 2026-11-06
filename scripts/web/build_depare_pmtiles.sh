#!/usr/bin/env bash
set -euo pipefail

# Export the merged ENC depth surfaces to PMTiles for the MapLibre depth layer
# in web/index.html. This includes both DEPARE and DRGARE: a detailed chart
# commonly records a dredged area's depth only as DRGARE.DRVAL1, rather than
# repeating it as a DEPARE polygon.
#
# Usage:
#   ./scripts/build_depare_pmtiles.sh
#   OUT_DIR=web/tiles ./scripts/web/build_depare_pmtiles.sh
#
# Tunables:
#   MINZOOM/MAXZOOM  passed to tippecanoe   (default 0/14)

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/../lib/db_defaults.sh"

REPO_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
OUT_DIR="${OUT_DIR:-$REPO_DIR/data}"

MINZOOM="${MINZOOM:-0}"
MAXZOOM="${MAXZOOM:-14}"

ts() { date '+%H:%M:%S'; }

export PGPASSWORD="$DB_PASS"
PG_CONN="PG:dbname=$DB_NAME user=$DB_USER password=$DB_PASS host=$DB_HOST port=$DB_PORT"

command -v tippecanoe >/dev/null 2>&1 || {
    echo "ERROR: tippecanoe not found; brew install tippecanoe (or your package manager's equivalent)." >&2
    exit 1
}

mkdir -p "$OUT_DIR"

echo "[$(ts)] Streaming DEPARE and DRGARE depth surfaces into tippecanoe..."
# ogr2ogr writes to GDAL's virtual stdout, tippecanoe reads GeoJSON from
# stdin ('-'), which cuts out the write-then-reread of a depare.geojson entirely.
# --detect-shared-borders keeps neighboring depth-range polygons simplified in
# step as zoom drops, instead of each edge drifting independently and opening
# gaps/overlaps between bands. The source-layer retains its established
# `depare` name, which must match the name used in web/index.html.
ogr2ogr -f GeoJSON /vsistdout/ "$PG_CONN" \
    -sql "SELECT row_number() OVER () AS id, drval1, drval2, depth_source, geom
          FROM (
              SELECT drval1, drval2, 'depare'::text AS depth_source, geom
              FROM depare_merged
              UNION ALL
              SELECT drval1, drval2, 'drgare'::text AS depth_source, geom
              FROM drgare_merged
          ) depth_surfaces" \
  | tippecanoe -o "$OUT_DIR/depare.pmtiles" -l depare --force \
        --minimum-zoom="$MINZOOM" --maximum-zoom="$MAXZOOM" \
        --detect-shared-borders --coalesce-densest-as-needed \
        --extend-zooms-if-still-dropping

echo "[$(ts)] Wrote $OUT_DIR/depare.pmtiles"
