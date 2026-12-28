#!/usr/bin/env bash
set -euo pipefail

# Build channel_centerline_edges: noded medial-axis segments of fairwy_merged
# and drgare_merged, labelled by connected component. Run after merge_bands.sh.
#
# Usage:
#   ./scripts/data/build_channel_centerline.sh
#   BBOX=-76.7,38.9,-76.2,39.3 ./scripts/data/build_channel_centerline.sh   # rebuild these tiles only
#
# Settings:
#   BBOX       limit to WEST,SOUTH,EAST,NORTH   (default: extent of the channel tables)
#   TILE_M     tile size, metres                (default 10000)
#   PADDING_M  source context around each tile  (default 3000)
#
# Each tile is processed in its own UTM zone (the medial axis needs planar
# distances) and padded so the axis is correct up to the tile edge; only the
# unpadded core is kept. Components are always relabelled over the whole table.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/../lib/db_defaults.sh"

TILE_M="${TILE_M:-10000}"
PADDING_M="${PADDING_M:-3000}"

if [[ -n "${BBOX:-}" ]]; then
    IFS=',' read -r BB_W BB_S BB_E BB_N <<< "$BBOX"
    BBOX_SQL="ST_MakeEnvelope($BB_W, $BB_S, $BB_E, $BB_N, 4326)"
    echo "Area: bbox $BBOX"
else
    BBOX_SQL="(SELECT ST_SetSRID(ST_Extent(geom)::geometry, 4326) FROM (
        SELECT geom FROM fairwy_merged
        UNION ALL
        SELECT geom FROM drgare_merged
    ) AS source_geoms)"
    echo "Area: full extent of fairwy_merged + drgare_merged"
fi
echo "Tiles: ${TILE_M}m core with ${PADDING_M}m padding"

export PGPASSWORD="$DB_PASS"
PSQL=(psql -h "$DB_HOST" -p "$DB_PORT" -U "$DB_USER" -d "$DB_NAME" -v ON_ERROR_STOP=1)

"${PSQL[@]}" <<SQL
\timing on

CREATE EXTENSION IF NOT EXISTS postgis_sfcgal;
CREATE EXTENSION IF NOT EXISTS pgrouting;

CREATE TABLE IF NOT EXISTS channel_centerline_edges (
    id        bigserial PRIMARY KEY,
    tile_x    integer NOT NULL,
    tile_y    integer NOT NULL,
    component bigint,
    -- What the channel is for (scripts/data/sql/channel_class.sql).
    chan_class text,
    geom      geometry(LineString, 4326) NOT NULL
);
ALTER TABLE channel_centerline_edges ADD COLUMN IF NOT EXISTS chan_class text;
CREATE INDEX IF NOT EXISTS channel_centerline_edges_geom_idx
    ON channel_centerline_edges USING GIST (geom);
CREATE INDEX IF NOT EXISTS channel_centerline_edges_tile_idx
    ON channel_centerline_edges (tile_x, tile_y);
CREATE INDEX IF NOT EXISTS channel_centerline_edges_component_idx
    ON channel_centerline_edges (component);

-- SFCGAL rejects some valid polygons whose rings touch at a point: retry with a
-- zero-width buffer, then skip the polygon.
CREATE OR REPLACE FUNCTION channel_centerline_axis_safe(g geometry) RETURNS geometry AS
\$fn\$
BEGIN
    RETURN ST_ApproximateMedialAxis(g);
EXCEPTION WHEN OTHERS THEN
    BEGIN
        RETURN ST_ApproximateMedialAxis(ST_Buffer(ST_MakeValid(g), 0));
    EXCEPTION WHEN OTHERS THEN
        RAISE WARNING 'channel centerline: dropping one unsupported polygon (%)', SQLERRM;
        RETURN NULL;
    END;
END
\$fn\$ LANGUAGE plpgsql;

-- 1. Tile grid. Metres to degrees is a flat /111320; tiles only need to be small.

CREATE TEMP TABLE centerline_tiles AS
WITH parameters AS (
    SELECT $TILE_M / 111320.0 AS tile_deg,
           $PADDING_M / 111320.0 AS padding_deg,
           $BBOX_SQL AS requested
),
bounds AS (
    SELECT floor(ST_XMin(requested) / tile_deg)::integer AS min_x,
           floor(ST_YMin(requested) / tile_deg)::integer AS min_y,
           floor(ST_XMax(requested) / tile_deg)::integer AS max_x,
           floor(ST_YMax(requested) / tile_deg)::integer AS max_y,
           tile_deg, padding_deg
    FROM parameters
),
grid AS (
    SELECT x, y, padding_deg, tile_deg,
           ST_MakeEnvelope(x * tile_deg, y * tile_deg, (x + 1) * tile_deg, (y + 1) * tile_deg, 4326) AS core
    FROM bounds,
         generate_series(min_x, max_x) AS x,
         generate_series(min_y, max_y) AS y
)
SELECT x AS tile_x,
       y AS tile_y,
       core,
       ST_Expand(core, padding_deg) AS padded,
       -- UTM zone of the tile centre.
       (CASE WHEN (y + 0.5) * tile_deg >= 0 THEN 32600 ELSE 32700 END)
           + least(60, greatest(1, floor(((x + 0.5) * tile_deg + 180) / 6)::integer + 1)) AS utm_srid
FROM grid;

DELETE FROM channel_centerline_edges AS edges
USING centerline_tiles AS tiles
WHERE edges.tile_x = tiles.tile_x AND edges.tile_y = tiles.tile_y;

-- 2. Per tile: clip channels to the padded tile (WGS84), project to UTM,
--    dissolve, take the medial axis, project back, clip to the core, node.

INSERT INTO channel_centerline_edges (tile_x, tile_y, geom)
WITH parts AS (
    SELECT t.tile_x, t.tile_y, t.core,
           ST_Transform(ST_Intersection(c.geom, t.padded), t.utm_srid) AS geom
    FROM centerline_tiles t
    JOIN (SELECT geom FROM fairwy_merged
          UNION ALL
          SELECT geom FROM drgare_merged) c
      ON c.geom && t.padded
),
dissolved AS (
    SELECT tile_x, tile_y, core,
           ST_CollectionExtract(ST_MakeValid(ST_UnaryUnion(ST_Collect(geom))), 3) AS geom
    FROM parts
    WHERE NOT ST_IsEmpty(geom)
    GROUP BY tile_x, tile_y, core
),
polygons AS (
    SELECT tile_x, tile_y, core, (ST_Dump(geom)).geom AS geom
    FROM dissolved
    WHERE NOT ST_IsEmpty(geom)
),
axes AS (
    SELECT tile_x, tile_y, core,
           ST_CollectionExtract(channel_centerline_axis_safe(geom), 2) AS geom
    FROM polygons
),
clipped AS (
    SELECT tile_x, tile_y,
           ST_CollectionExtract(ST_Intersection(ST_Transform(geom, 4326), core), 2) AS geom
    FROM axes
    WHERE NOT ST_IsEmpty(geom)
),
noded AS (
    SELECT tile_x, tile_y, ST_Node(ST_UnaryUnion(ST_Collect(geom))) AS geom
    FROM clipped
    WHERE NOT ST_IsEmpty(geom)
    GROUP BY tile_x, tile_y
)
SELECT tile_x, tile_y, segment.geom::geometry(LineString, 4326)
FROM noded
CROSS JOIN LATERAL ST_DumpSegments(geom) AS segment
WHERE NOT ST_IsEmpty(segment.geom)
  AND ST_Length(segment.geom) > 0;

-- 2b. Each new edge takes the class of the channel polygons at its midpoint.
--     Where several overlap (a fairway over a dredged cut), the most
--     restrictive wins, so a deep dredged cut makes its fairway a ship channel.
--     A midpoint on no polygon (rounding at an outline) counts as general.

UPDATE channel_centerline_edges AS edges
SET chan_class = COALESCE((
    SELECT c.chan_class
    FROM (SELECT chan_class, geom FROM fairwy_merged
          UNION ALL
          SELECT chan_class, geom FROM drgare_merged) c
    WHERE ST_Intersects(c.geom, ST_LineInterpolatePoint(edges.geom, 0.5))
    ORDER BY CASE c.chan_class WHEN 'ship' THEN 4 WHEN 'none' THEN 3
                               WHEN 'general' THEN 2 ELSE 1 END DESC
    LIMIT 1
), 'general')
FROM centerline_tiles AS tiles
WHERE edges.tile_x = tiles.tile_x AND edges.tile_y = tiles.tile_y;

ANALYZE channel_centerline_edges;

-- 3. Connected components over the whole table. Segment endpoints are exact
--    copies, so nodes are matched on rounded coordinates.

CREATE TEMP TABLE channel_centerline_nodes AS
SELECT row_number() OVER () AS id, x, y
FROM (
    SELECT DISTINCT round(ST_X(p)::numeric, 9) AS x, round(ST_Y(p)::numeric, 9) AS y
    FROM (
        SELECT ST_StartPoint(geom) AS p FROM channel_centerline_edges
        UNION ALL
        SELECT ST_EndPoint(geom) AS p FROM channel_centerline_edges
    ) endpoints
) distinct_points;

CREATE INDEX ON channel_centerline_nodes (x, y);

CREATE TEMP TABLE channel_centerline_graph_edges AS
SELECT e.id,
       s.id AS source,
       t.id AS target,
       ST_Length(e.geom::geography) AS length_m
FROM channel_centerline_edges e
JOIN channel_centerline_nodes s ON s.x = round(ST_X(ST_StartPoint(e.geom))::numeric, 9)
                               AND s.y = round(ST_Y(ST_StartPoint(e.geom))::numeric, 9)
JOIN channel_centerline_nodes t ON t.x = round(ST_X(ST_EndPoint(e.geom))::numeric, 9)
                               AND t.y = round(ST_Y(ST_EndPoint(e.geom))::numeric, 9);

UPDATE channel_centerline_edges AS edges
SET component = components.component
FROM channel_centerline_graph_edges AS graph_edges
JOIN pgr_connectedComponents(
    'SELECT id, source, target, length_m AS cost, length_m AS reverse_cost
     FROM channel_centerline_graph_edges'
) AS components ON components.node = graph_edges.source
WHERE edges.id = graph_edges.id;

ANALYZE channel_centerline_edges;

SELECT count(*) AS edges,
       count(DISTINCT (tile_x, tile_y)) AS tiles,
       count(DISTINCT component) AS components,
       round(sum(ST_Length(geom::geography))::numeric / 1000, 1) AS centerline_km
FROM channel_centerline_edges;
SQL
