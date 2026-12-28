# ENC Routing

ENC Routing is an experimental route planner for S-57 electronic
navigational charts. Given a start, destination, and vessel draft, it avoids
charted land, shallow water, wrecks, and obstructions.

The route search is deliberately simple: A* finds the lowest-cost route over a
safe-water grid, with charted channel centerlines carried in the same graph.
A step that stays inside a fairway or dredged area over its whole length costs
less, so routes prefer channels without treating them as safe by default, and
a channel narrower than one grid cell is still navigable because its
centerline is.

> This is a technical experiment, not a replacement for official charts,
> local knowledge, a qualified navigator, or voyage planning.

## How it works

1. The chart loader resolves overlapping ENC cells, then loads land and
   depth-related hazards for the requested draft.
2. A* first finds a broad route on a 300 m grid, then searches
   the requested grid (100 m by default) only in a ribbon around that route.
   It widens the ribbon, then falls back to the full fine grid, when needed.
   Land, unsafe depth, wrecks, obstructions, restricted areas where entry
   is prohibited, and, when an air draft is given, bridges and overhead
   cables lower than it are forbidden. Steps that stay inside a small-craft or other
   charted channel have a lower cost. Ship channels cost the same as open
   water (`src/channel_class.rs`).
3. Prebuilt channel centerlines are searched alongside the grid, so a channel
   too narrow to hold a grid cell can still carry the route. Centerlines are
   checked against the vessel's draft like any other water.
4. Grid staircases inside a channel are first simplified and rounded under a
   check that keeps them inside the channel. Everything not on a centerline,
   channel sections included, is then shortcut and rounded once more with
   safe cubic Bézier corners, checked against obstacles only. Charted
   centerlines are eased but never shortcut, so the surveyed shape survives.

There is no portal selection, RRT, or database query inside the search loop:
centerlines are extra nodes in the one A* graph, not an itinerary chosen before
it runs.

## Requirements

- Rust, edition 2024
- PostgreSQL with PostGIS for the database workflow, with the `postgis_sfcgal`
  and `pgrouting` extensions available on the server
- GDAL (`ogr2ogr`) and `psql` for the data scripts
- `tippecanoe` only for the optional viewer tiles
- `node` only for the viewer check under Development checks

`docs/architecture.md` explains how a route is planned.

Build the project:

```bash
cargo build --release
```

## Prepare chart data

Create the database and its extensions first; no script does it. Creating
these extensions needs a superuser, so run this as one (for example with
`sudo -u postgres`):

```bash
createdb enc
psql -d enc -c 'CREATE EXTENSION postgis'
psql -d enc -c 'CREATE EXTENSION postgis_sfcgal'
psql -d enc -c 'CREATE EXTENSION pgrouting'
```

`postgis_sfcgal` and `pgrouting` are only used to build the channel
centerline; a database restored from a dump does not need `pgrouting`.

Every data and viewer script reads its connection from `DB_NAME`, `DB_USER`,
`DB_PASS`, `DB_HOST`, and `DB_PORT`, defaulting to `enc`, `postgres`,
`password`, `localhost`, and `5432` (`scripts/lib/db_defaults.sh`). Those
defaults are the `DATABASE_URL` used below.

Download US cells by name, or put `.000` ENC files in `data/enc/`:

```bash
./scripts/data/download_enc.sh US4MD1AE US4VA1BF
./scripts/data/load_enc.sh
./scripts/data/merge_bands.sh
```

For a large download, such as all NOAA cells, load in parallel and merge in
the same run. Each job holds one database connection:

```bash
./scripts/data/load_enc.sh --jobs 8 --merge
```

`merge_bands.sh` is required. ENC cells overlap; it retains the highest-detail
chart data so a broad older cell cannot incorrectly close navigable water.

`merge_bands.sh` also classifies every fairway and dredged area by what it is
for (`scripts/data/sql/channel_class.sql`): ship channel, small-craft channel,
not a route (turning and anchorage basins), or general. It also builds
`overhead_merged` from bridges, overhead cables and overhead pipes. A
database loaded before these layers were added needs them first:

```bash
ENC_LAYERS="RESARE BRIDGE CBLOHD PIPOHD" ./scripts/data/load_enc.sh --jobs 8
./scripts/data/merge_bands.sh fairwy drgare resare overhead
```

Bridge and cable rules, used only when an air draft is given:
- A bridge or cable is blocked if its charted clearance is lower than the
  air draft. An opening bridge counts as closed.
- A bridge or pipe with no charted clearance is blocked.
- A cable with no charted clearance is not blocked.

Build the channel centerline after merging. The router searches these centerlines
alongside the grid, which is what lets it find a route through a channel
narrower than one grid cell. It builds with the `postgis_sfcgal` and `pgrouting`
extensions created above; without them, routing
still works in open water but narrow channels will often return no route.

```bash
./scripts/data/build_channel_centerline.sh
```

Set `BBOX=W,S,E,N` to rebuild only a changed area.

## Use the CLI

```bash
DATABASE_URL=postgres://postgres:password@localhost:5432/enc \
  ./target/release/enc-routing \
    --start -76.4755,39.1905 \
    --destination -76.3693,39.1283 \
    --draft 1.5
```

The route is written to `out/path.geojson`.

- `--source` is the PostGIS URL or GeoPackage path. It defaults to
  `DATABASE_URL`, as above.
- `--waypoint -76.45,39.15` adds a stop the route must pass through. Repeat
  it for several, in order.
- `--out other/route.geojson` moves the output.
- `--gpx out/route.gpx` also writes the waypoints as a GPX route for a chart
  plotter. It opens in OpenCPN (Route Manager, Import GPX) and other chart
  plotter software. `--name`, `--start-name` (default START) and `--end-name`
  (default END) name the route and its ends.
- Waypoints are the route with as few points as possible. A straight leg
  replaces a stretch when it is clear of obstacles and costs at most
  `--simplify` (default 0.05) more. A waypoint with a leg shorter than
  `--min-leg-m` (default 460) is dropped when the new leg is clear and costs
  at most 25% more.
- `--air-draft 4.5` sets the height above the waterline in metres. It is used
  exactly as given, with no margin added. Without
  it, bridges and overhead cables are ignored, so the route may pass under
  one that is too low.
- `--channels false` makes channel cells cost the same as other water. The
  centerlines stay in the search, at their measured length.
- `--channel-classes false` prices every channel at 0.20, ship channels
  included: the pricing before channel classes, for comparing routes and
  timing. Restricted areas stay blocked either way.
- `--smooth false` leaves the corners of the route sharp.
- `--tighten false` skips the second shortcutting pass: re-sampling the route
  and checking for a shorter chain between the samples. On by default.
- `--corner-radius 500` sets the cosmetic corner-smoothing radius in metres.
- `--segments` writes channel-zone and open-water sections separately.
- `--debug` writes each search stage to `out/debug/`: the coarse grid and
  route, then each fine-grid ribbon or fallback. With the HTTP API, set
  `"debug": true` to include the same geometry in the GeoJSON response.
- `--grid-cell 100` sets requested cell spacing in metres.
- `--corridor 1.0` expands the request search area when a detour must travel
  beyond the default 75% margin.
- `--timing false` drops the stage-timing summary from the output.

The CLI and the server share the same defaults and reject values outside these
ranges: draft 0.1 to 30 m, air draft 0 to 100 m, corridor 0.05 to 1, grid cell
40 to 500 m, corner radius 0 to 2000 m, simplify 0 to 1, shortest leg 0 to
10000 m.

Logging is one line per stage at INFO. `RUST_LOG=debug` adds per-pass search
timing and centerline matching detail; it leaves
SQL statements out unless `RUST_LOG` names `sqlx` as well.

## Server and map

```bash
DATABASE_URL=postgres://postgres:password@localhost:5432/enc \
  ./target/release/enc-routing-server
```

Open <http://localhost:3000/>. Set start and destination by typing a marina
name or `longitude,latitude` into the Route panel, by clicking a marina on the
map, or by right-clicking the map. **+ Add waypoint**, or right-clicking, adds
an intermediate stop the route has to pass through. Drag any marker to re-plan.

The service provides:

```text
POST /route     {"start":[lon,lat], "destination":[lon,lat], "draft":1.5}
                (optional "waypoints":[[lon,lat], ...] for stops in between)
GET  /centerline?bbox=WEST,SOUTH,EAST,NORTH
GET  /health
```

`waypoints` is an optional array of `[lon,lat]` stops, in order, that the route
must pass through, the equivalent of the `--waypoint` flag. Each leg is planned
separately and the legs are joined at the shared stop.

`/route` also accepts the CLI's switches as optional fields: `air_draft`,
`name`, `start_name`, `end_name`, `simplify`,
`min_leg_m`, `corridor`,
`channels`, `channel_classes`, `grid_cell_m`, `smooth`, `tighten`,
`corner_radius_m`, `segments`, and `debug`. One field has no CLI flag:
`centerline_nodes` (default true) keeps the charted centerlines in the A*
graph. The two are independent, so `"channels": false` still searches the
centerlines; they cost what they measure instead of less.

The response has two more top-level fields:
- `gpx`: the waypoints as a GPX route, as text.
- `waypoints`: the same waypoints as `[lon,lat]` pairs.

`/centerline` returns the charted centerlines as GeoJSON, each edge labelled with
its `component`. It answers with whole components rather than the slice inside
the box, so an edge is never cut mid-channel and a client can skip refetching
while the view stays inside the previous response.

Use `--region W,S,E,N` to load a fixed region at startup. Requests with a
different draft or air draft load their own charts. Without `--region` the server
loads request corridors as needed and keeps a small cache. The rest of the
flags are `--source` (PostGIS URL or GeoPackage path, from `DATABASE_URL`),
`--draft`, `--air-draft` and `--corridor` for the
request defaults, `--max-distance-km`
(`300`) as a hard ceiling on any single leg's distance (start to first
waypoint, waypoint to waypoint, ..., last waypoint to destination; legs are
planned independently and in parallel, so this bounds each one rather than
the route's total). Unlike `--draft` and `--corridor`, it cannot be overridden
per request. The remaining flags are `--listen` (`0.0.0.0:3000`),
`--static-dir` (`web`), and `--tiles-dir` (`data`).

Each request logs one INFO line per stage: the request, chart loading on a
cache miss, the centerline edge count, and the planned route with the
request's total time. Pass `--timing`
to add the stage breakdown, or use `RUST_LOG=debug` for that plus
matching and cleanup detail.

## Viewer tiles

The viewer's depth shading and buoys come from PMTiles served under `/data`,
which are not in the repository. Routing does not need them; without them the
map simply has no chart background.

```bash
./scripts/web/build_depare_pmtiles.sh
./scripts/web/build_boylat_pmtiles.sh
./scripts/web/build_overhead_pmtiles.sh
./scripts/web/build_resare_pmtiles.sh
./scripts/web/build_channels_pmtiles.sh
```

The bridges and cables layer is red where the vessel cannot pass: lower than
the air draft, or no charted clearance. Without an air draft it is all
grey. The restricted areas layer
shows areas where entry is prohibited, with red stripes. The channels layer
colours fairways and dredged areas by class: green small craft, blue general,
grey not a route, purple ship channel.

All five need `tippecanoe` and write into `data/`. Set `OUT_DIR` to move them, and
point the server's `--tiles-dir` at the same place. `BBOX=W,S,E,N` limits the
buoy, bridge, restricted area and channel exports; the depth export always covers the merged tables.

`web/harbors.json` backs the harbor picker and is committed. Rebuilding it with
`./scripts/web/build_chesapeake_harbors.sh` additionally needs `duckdb`,
`curl`, and `jq`.

## Interpreting results

Positions use WGS 84 `[longitude, latitude]` order. Successful routes are
GeoJSON in that same order and include `length_m`; request `"segments": true`
to receive channel and open-water sections separately.

Failures come back as `{"error": "..."}`. A `404` means no safe route was found
inside the request search area at the selected grid resolution. It does not
prove that no real-world passage exists, so try a wider `corridor` or a smaller
`grid_cell_m`, and verify the chart coverage and vessel draft. A search area
without any chart data is also a `404`; swapped longitude and latitude is a
common cause. A `400` means the
request itself cannot be planned: broken JSON, an out-of-range field, a leg
longer than the server's `--max-distance-km` ceiling, two stops in a row at the
same point, or a start, waypoint,
or destination that sits inside charted land, shallow water, or another
obstacle, or that has no safe cell or channel beside it to attach to. The
message names the endpoint and the reason. A `422` means a field is unknown,
missing or of the wrong type.

Channels only change route cost. They never permit travel through land, shallow
water, wrecks, or obstructions. Every centerline vertex and every step along one
is checked against the vessel's draft exactly like open water, so a deep-draft
request is refused a channel a shallow-draft request is given.

## Offline GeoPackage

```bash
BBOX=-76.7,38.2,-76.3,39.3 OUT=chesapeake.gpkg \
  ./scripts/data/export_snapshot.sh

./target/release/enc-routing \
  --source chesapeake.gpkg \
  --start -76.4755,39.1905 --destination -76.3693,39.1283
```

The GeoPackage carries the merged chart tables and, when
`build_channel_centerline.sh` has run, the channel centerlines: every
component that touches the region, exported whole. A snapshot without them
still routes, with a warning, but narrow channels then have no centerline to
carry the route.

## Development checks

```bash
cargo test --all-features
cargo clippy --all-targets --all-features -- -D warnings
cargo clippy --all-targets --no-default-features --features snapshot -- -D warnings
cargo build --release --no-default-features --features snapshot
node scripts/web/check_viewer.mjs
```

## Contributing

See [CONTRIBUTION.md](CONTRIBUTION.md).
