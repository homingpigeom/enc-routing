#!/usr/bin/env bash
set -euo pipefail

# Load ENC S-57 cells (*.000 under DATA_DIR) into PostGIS with ogr2ogr.
# US charts: https://charts.noaa.gov/ENCs/
#
# Usage:
#   ./scripts/data/load_enc.sh                          # everything in data/enc
#   ./scripts/data/load_enc.sh data/enc/US4CB5M1.000    # specific files
#   ./scripts/data/load_enc.sh --jobs 8                 # 8 cells in parallel
#   ./scripts/data/load_enc.sh --merge                  # run merge_bands.sh after
#   ENC_LAYERS="RESARE" ./scripts/data/load_enc.sh      # (re)load only these layers
#
# Each --jobs worker holds one DB connection.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/../lib/db_defaults.sh"

REPO_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
DATA_DIR="${DATA_DIR:-$REPO_DIR/data/enc}"
TARGET_SRS="${TARGET_SRS:-EPSG:4326}"
PG_CONN="PG:dbname=$DB_NAME user=$DB_USER password=$DB_PASS host=$DB_HOST port=$DB_PORT"

# M_COVR is each cell's coverage footprint; merge_bands.sh needs it.
# RESARE: restricted areas; merge_bands.sh keeps those where entry is prohibited.
# BRIDGE, CBLOHD, PIPOHD: bridges and overhead cables and pipes.
LAYERS=(LNDARE DEPARE OBSTRN WRECKS FAIRWY DRGARE RESARE BRIDGE CBLOHD PIPOHD BOYLAT BCNLAT M_COVR)
# ENC_LAYERS replaces the list, to add a layer to an existing database without
# reloading the others. Only the named tables are overwritten.
if [[ -n "${ENC_LAYERS:-}" ]]; then
    read -r -a LAYERS <<< "$ENC_LAYERS"
fi

# load_file FILE [create|append]
#
# Band = 3rd character of the cell name (1 Overview .. 6 Berthing). Non-standard
# names get ENC_BAND, default 5: guessing too low would filter the cell's land out.
load_file() {
    local s57_file="$1"
    local mode="${2:-append}"
    local cell_name band
    cell_name=$(basename "$s57_file" .000)
    band="${cell_name:2:1}"
    if [[ ! "$band" =~ ^[1-6]$ ]]; then
        band="${ENC_BAND:-5}"
        echo "Note: '$cell_name' is not an S-57 cell name; assuming band $band"
    fi

    for layer in "${LAYERS[@]}"; do
        local ogr_args=(
            -f PostgreSQL "$PG_CONN" "$s57_file"
            -t_srs "$TARGET_SRS"
            -nlt PROMOTE_TO_MULTI
            -lco GEOMETRY_NAME=geom
            -sql "SELECT *, '${cell_name}' AS cell_name, ${band} AS band FROM ${layer}"
            -nln "$layer"
        )
        # Overwrite only layers no earlier cell in this run has created;
        # overwriting the rest would drop the rows already loaded.
        if [[ "$mode" == "create" && "$missing" == *" $layer "* ]]; then
            ogr_args+=(-lco OVERWRITE=YES)
        else
            ogr_args+=(-append)
        fi
        # Layers missing from a cell are normal.
        ogr2ogr "${ogr_args[@]}" 2>/dev/null || true
    done

    if [[ -n "${PROGRESS_FILE:-}" ]]; then
        echo "$cell_name" >> "$PROGRESS_FILE"
        printf '\r  %d/%d cells' "$(wc -l < "$PROGRESS_FILE" | tr -d ' ')" "$TOTAL_FILES"
    fi
}

table_exists() {
    [[ "$(PGPASSWORD="$DB_PASS" psql -h "$DB_HOST" -p "$DB_PORT" -U "$DB_USER" -d "$DB_NAME" \
          -tAc "SELECT to_regclass('public.$1') IS NOT NULL")" == "t" ]]
}

# load_file hides ogr2ogr errors, so a missing binary would look like empty cells.
if ! command -v ogr2ogr >/dev/null; then
    echo "ogr2ogr not found; install GDAL (e.g. apt install gdal-bin)" >&2
    exit 1
fi

MERGE=false
JOBS=1
APPEND_ONLY=false   # set when re-invoked as a parallel worker
args=()
while [[ $# -gt 0 ]]; do
    case "$1" in
        --merge)       MERGE=true; shift ;;
        --jobs)        JOBS="$2"; shift 2 ;;
        --jobs=*)      JOBS="${1#*=}"; shift ;;
        --append-only) APPEND_ONLY=true; shift ;;
        *)             args+=("$1"); shift ;;
    esac
done
if [[ ! "$JOBS" =~ ^[0-9]+$ ]] || (( JOBS < 1 )); then
    echo "--jobs needs a positive integer, got '$JOBS'" >&2
    exit 1
fi

files=()
if [[ ${#args[@]} -gt 0 ]]; then
    files=("${args[@]}")
else
    while IFS= read -r -d '' f; do files+=("$f"); done < <(find "$DATA_DIR" -name "*.000" -print0)
fi
if [[ ${#files[@]} -eq 0 ]]; then
    echo "No .000 files found in $DATA_DIR"
    exit 1
fi

# Worker: tables exist, just append.
if [[ "$APPEND_ONLY" == true ]]; then
    for f in "${files[@]}"; do load_file "$f" append; done
    exit 0
fi

# Shared with workers; only the parent creates and removes it.
export TOTAL_FILES="${#files[@]}"
PROGRESS_FILE="$(mktemp "${TMPDIR:-/tmp}/enc_load.XXXXXX")"
export PROGRESS_FILE
trap 'rm -f "$PROGRESS_FILE"' EXIT

echo "Found ${#files[@]} ENC file(s) to load"
echo "Target DB: $DB_NAME @ $DB_HOST:$DB_PORT"
echo "Target SRS: $TARGET_SRS"
echo ""

# Phase 1, serial: create (overwrite) every table before workers start appending,
# so they don't race to create the same one.
missing=" ${LAYERS[*]} "
remaining=()
for f in "${files[@]}"; do
    if [[ -z "${missing// /}" ]]; then
        remaining+=("$f")
        continue
    fi
    # \r\033[K clears the progress line so the message gets its own line.
    printf '\r\033[KCreating tables from: %s (missing:%s)\n' "$(basename "$f")" "${missing% }"
    load_file "$f" create
    for layer in "${LAYERS[@]}"; do
        [[ "$missing" == *" $layer "* ]] || continue
        if table_exists "$(echo "$layer" | tr 'A-Z' 'a-z')"; then
            missing="${missing/ $layer / }"
        fi
    done
done
if [[ -n "${missing// /}" ]]; then
    echo "Note: no cell contained${missing% }; those tables were not created"
fi

# Phase 2: the rest, in parallel.
if [[ ${#remaining[@]} -gt 0 ]]; then
    echo ""
    echo "Importing the remaining ${#remaining[@]} of $TOTAL_FILES file(s) with $JOBS job(s)"
    if (( JOBS > 1 )); then
        printf '%s\0' "${remaining[@]}" | xargs -0 -P "$JOBS" -n 1 "$0" --append-only
    else
        for f in "${remaining[@]}"; do load_file "$f" append; done
    fi
fi

echo ""
echo ""
echo "Done. Loaded ${#files[@]} file(s) into $DB_NAME"
echo ""
if [[ "$MERGE" == true ]]; then
    echo "Running merge_bands.sh"
    "$SCRIPT_DIR/merge_bands.sh"
else
    echo "Routing needs the merged tables. Next:"
    echo "  ./scripts/data/merge_bands.sh"
fi
