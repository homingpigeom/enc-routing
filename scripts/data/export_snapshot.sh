#!/usr/bin/env bash
set -euo pipefail

# Export the merged tables for one region into a GeoPackage for offline routing
# (read by src/source/snapshot.rs). Run merge_bands.sh first.
#
# Usage:
#   BBOX=-76.7,38.2,-76.3,39.3 ./scripts/data/export_snapshot.sh
#   BBOX=... OUT=charts/chesapeake.gpkg ./scripts/data/export_snapshot.sh

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/../lib/db_defaults.sh"
OUT="${OUT:-charts.gpkg}"

if [[ -z "${BBOX:-}" ]]; then
    echo "BBOX is required, as WEST,SOUTH,EAST,NORTH" >&2
    echo "  e.g. BBOX=-76.7,38.2,-76.3,39.3 $0" >&2
    exit 1
fi
IFS=',' read -r W S E N <<< "$BBOX"

PG_CONN="PG:dbname=$DB_NAME user=$DB_USER password=$DB_PASS host=$DB_HOST port=$DB_PORT"
ENVELOPE="ST_MakeEnvelope($W, $S, $E, $N, 4326)"

rm -f "$OUT"
echo "Region: $BBOX -> $OUT"

# export_layer TABLE COLUMNS [WHERE]: column names must match
# src/source/snapshot.rs. WHERE defaults to the region envelope.
export_layer() {
    local table="$1" columns="$2" where="${3:-geom && $ENVELOPE}"
    local update=()
    [[ -f "$OUT" ]] && update=(-update)   # -update fails on a file that doesn't exist yet
    echo "  $table"
    ogr2ogr -f GPKG "$OUT" "$PG_CONN" ${update[@]+"${update[@]}"} \
        -nln "$table" \
        -lco GEOMETRY_NAME=geom \
        -lco SPATIAL_INDEX=YES \
        -sql "SELECT $columns FROM $table WHERE $where" \
        || echo "    skipped"
}

export_layer lndare_merged "geom"
export_layer fairwy_merged "chan_class, geom"
export_layer drgare_merged "chan_class, geom"
export_layer depare_merged "drval1, drval2, geom"
export_layer obstrn_merged "valsou, geom"
export_layer wrecks_merged "valsou, geom"
export_layer resare_merged "geom"
export_layer overhead_merged "kind, clearance, geom"

# Optional: built by build_channel_centerline.sh. Whole components touching the
# region, so the centerline layer is never cut at the region edge; ordered by
# id so the snapshot's fid order matches the PostGIS row order.
export_layer channel_centerline_edges "component, chan_class, geom" \
    "geom && $ENVELOPE
     OR component IN (SELECT component FROM channel_centerline_edges
                      WHERE geom && $ENVELOPE)
     ORDER BY id"
if ogrinfo -q "$OUT" channel_centerline_edges >/dev/null 2>&1; then
    ogrinfo -q "$OUT" -sql "CREATE INDEX channel_centerline_edges_component_idx
                            ON channel_centerline_edges (component)" >/dev/null
fi

echo ""
echo "Wrote $OUT ($(du -h "$OUT" | cut -f1))"
echo "Use it with: enc-routing --source $OUT --start LON,LAT --destination LON,LAT"
