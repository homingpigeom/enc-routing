#!/usr/bin/env bash
# Shared PostGIS connection defaults. Sourced by every data/web script that
# talks to the database, so they all point at the same place unless
# overridden:
#   DB_NAME=gis DB_PORT=5434 DB_PASS=postgres ./scripts/data/merge_bands.sh

DB_NAME="${DB_NAME:-enc}"
DB_USER="${DB_USER:-postgres}"
DB_PASS="${DB_PASS:-password}"
DB_HOST="${DB_HOST:-localhost}"
DB_PORT="${DB_PORT:-5432}"
