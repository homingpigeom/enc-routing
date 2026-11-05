#!/usr/bin/env bash
set -euo pipefail

# Convenience fetcher for NOAA ENC cells — US waters only.
#
# This is one source among many. Charts come from national hydrographic offices
# and every one publishes differently, so for anywhere outside the US, download
# by hand and drop the .000 files into data/enc. load_enc.sh imports whatever it
# finds there regardless of where it came from.
#
# Usage:
#   ./scripts/data/download_enc.sh US4MD1AE US4VA1BF   # specific cells
#   ./scripts/data/download_enc.sh --all               # every US cell (~2GB)
#
# Cell names and regional bundles are listed at https://charts.noaa.gov/ENCs/
#
# Set DATA_DIR to change the destination (default: data/enc).

BASE_URL="https://charts.noaa.gov/ENCs"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
DATA_DIR="${DATA_DIR:-$REPO_DIR/data/enc}"

mkdir -p "$DATA_DIR"

download_and_extract() {
    local url="$1"
    local filename
    filename=$(basename "$url")

    echo "Downloading $filename ..."
    if ! curl -fSL --progress-bar -o "$DATA_DIR/$filename" "$url"; then
        echo "ERROR: failed to download $url" >&2
        echo "       Check the cell name against https://charts.noaa.gov/ENCs/" >&2
        return 1
    fi

    echo "Extracting $filename ..."
    unzip -o -q "$DATA_DIR/$filename" -d "$DATA_DIR"
    rm "$DATA_DIR/$filename"
}

case "${1:-}" in
    --all)
        # Everything, which is a lot. Named cells are usually the better call.
        download_and_extract "$BASE_URL/All_ENCs.zip"
        ;;
    --help|-h|"")
        echo "Usage:"
        echo "  $0 CELL1 [CELL2 ...]   Download specific ENC cells"
        echo "  $0 --all               Download every US ENC (~2GB)"
        echo ""
        echo "Cell names: https://charts.noaa.gov/ENCs/"
        echo "Outside the US, fetch charts yourself and put the .000 files in $DATA_DIR"
        exit 1
        ;;
    *)
        failed=()
        for cell in "$@"; do
            cell=$(echo "$cell" | tr '[:lower:]' '[:upper:]')
            download_and_extract "$BASE_URL/${cell}.zip" || failed+=("$cell")
        done
        if [[ ${#failed[@]} -gt 0 ]]; then
            echo ""
            echo "Failed: ${failed[*]}" >&2
        fi
        ;;
esac

echo "Done. ENC data is in $DATA_DIR — run ./scripts/data/load_enc.sh to import it."
