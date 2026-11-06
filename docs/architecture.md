# Routing architecture

Each request uses deterministic, hierarchical A* search over a rectangular
grid, with the charted channel centerlines carried in the same graph. There is
no RRT search, and no channel itinerary chosen ahead of the search: A* still
decides everything on cost.

```text
ENC chart polygons
        |
        +-- hazards ------------------------------> blocked grid cells/edges
        |
        +-- fairways / dredged areas -------------> lower in-channel step cost
        |                                           |
        +-- prebuilt centerline ------------------> extra A* nodes

start + destination -> coarse A* -> fine A*   (grid cells + centerline vertices)
                    -> centerline smoothing, channel cleanup
                    -> open-water simplification -> safe Bézier finishing
```

## Grid search

The first pass covers the request bounding box with 300 m cells. Its safe route
defines a 900 m ribbon for the requested grid spacing (100 m by default). If
needed, the ribbon widens to 1.8 km, then the planner tries the complete fine
grid. `--corridor` determines the request bounding box and therefore limits all
of these attempts.

Very large grids are coarsened to at most 1,000,000 cells, and say so when they
are. A guided pass lays its grid over the ribbon rather than the whole request
area, and tests a cell against the ribbon only when the search first reaches
it. The ribbon test looks up nearby coarse-route segments in an R-tree rather
than measuring against all of them. On a 330 km route, testing every cell up
front against every segment cost 1.1 s; now it costs about 10 ms. A cell is blocked when its centre is in a chart obstacle. Every move
between cells is checked against an R-tree of obstacle boundary segments. See
[Collision tests](#collision-tests) for how both checks are indexed.

Moves cost their geographic length. A move that stays inside a fairway or
dredged area over its whole length costs 20% of that length. The test is on
the edge, not on the cell it lands on: a cell counts as channel water when a
channel merely touches it, so a cell-based discount would extend half a cell
diagonal beyond the charted edge. The same obstacle checks apply to every cell
and edge regardless of discount.

Two separate controls govern channels.

**Use charted channels** (`--channels false`, or `"channels"` in a request): the
cost discount above, the split of the result into channel and open-water
sections, and map-matching a grid-produced channel run onto the centerline.
Decides which safe route **wins**.

**Route along centerlines** (`"centerline_nodes"`): puts the centerlines into
the search itself. Decides which routes **exist**: a channel narrower than
the cell spacing has no lattice node to expand. With the discount off, such
channels stay navigable; the route takes the shortest line through them
instead of hugging the fairway.

A run the search already took off a centerline is not map-matched. Skipping it
halves the matching work on a canal transit.

Start and destination are connected to nearby clear cells by exact,
collision-checked links. A* uses a geographic lower-bound estimate scaled by
the lowest per-metre cost the graph can offer: 1.0 with channels off, the
channel rate with channels on, and the centerline rate when centerlines are
also in the search. Any higher scale overestimates and can return a route
that is not the cheapest.

### Centerlines in the search

A lattice cannot connect through a channel narrower than its own spacing: no
cell centre lands in the water. Smaller cells don't fix this: the cell budget
caps how fine the grid gets, and the cap tightens as the corridor grows. On
the Elizabeth River a request for 40 m cells is served at 46 m, against a
channel that necks down to 19 m.

The centerlines join the search as nodes of their own. The medial axis runs
down the middle of a channel at any width.

```text
   ·  ·  ·  ·  ·        grid cells (open water)
    \ |                 connector, collision-checked like any edge
     ●──●──●──●──●      centerline vertices and edges
                \
   ·  ·  ·  ·  ·  ·
```

The node space is laid out as lattice cells, then centerline vertices, then the
two endpoints. Connectors are built lazily, only where the search actually
reaches. An endpoint with no safe cell centre in range reaches for a
centerline vertex instead.

Centerline edges are priced with the channel multiplier when channels are on
and at their measured length when they are off. The centerline is
drawn from fairway geometry, which carries no draft information, so every
centerline vertex and step between two of them is checked exactly like a
lattice cell and edge. A 4 m draft can be refused a centerline that a 1.5 m
draft is given.

Without a further discount a lattice cell inside the same channel costs
exactly what a centerline step costs, so a step from one centerline vertex to
the next is priced 10% below the channel rate (`CENTERLINE_PREFERENCE` in
`src/grid/search.rs`). It applies only to vertex-to-vertex steps along the
centerline, not to a lattice cell attaching to or leaving one.

Centerline endpoints are joined into one junction when they fall within 5 m of
each other. `ST_ApproximateMedialAxis` emits branch tips that are near- but not
exactly coincident. Across one Elizabeth River corridor the gaps ran from 2 mm
to 4.8 m, splitting 86 of 220 junctions.

### Why hierarchical A*

The planner previously experimented with RRT*, T-RRT, channel attraction, and
post-processing map matching.

| Approach | Status |
|---|---|
| Hierarchical grid A* | Chosen. Coarse route limits most fine searches to a small ribbon; full fine-grid retry available. |
| RRT* | Dropped. Routes varied between runs, many irrelevant collision checks, heavy shortening needed. |
| T-RRT | Dropped. Trees could still leave a fairway or choose a crossing arm; temperature/sampling settings unreliable across harbours. |
| Channel graph first | Dropped. Component/portal selection before obstacle-aware routing was brittle. Centerlines now used as extra A* nodes instead. |
| Visibility graph / navigation mesh | Not attempted. Needs polygon decomposition and clearance handling. |

A*'s route is lowest-cost through the selected cells and search bounds, not
necessarily globally best in continuous space. Knobs: smaller `grid_cell_m`
for detail, wider `corridor` for a larger detour; both increase work
predictably. Same charts and settings give the same result and debug geometry.

When search debugging is enabled, the HTTP response contains:

- request bounds plus separate geometry for every A* attempt;
- the coarse global grid and its initial route;
- each fine-grid ribbon or full-grid fallback, restricted to its actual
  allowed cells, with its preferred cells and expansions; and
- the raw route produced by every successful pass before the next stage uses
  it or finishing begins.

## Collision tests

Two tests run per grid cell, and together they once accounted for 99% of A*
search time. Both now query an R-tree of polygon **edges** rather than whole
polygons.

Merged ENC polygons are large: `merge_bands.sh` dissolves overlapping chart
bands, so a single coastline or depth contour across a 50 km corridor can carry
tens of thousands of vertices. `Polygon::contains` walks every vertex of every
polygon whose bounding box covers the point:

```text
   coastline polygon, ~50,000 vertices
   ╭──╮╭─╮  ╭──╮╭──╮╭─╮╭───╮╭──╮╭─╮╭──╮
  ╭╯  ╰╯ ╰──╯  ╰╯  ╰╯ ╰╯   ╰╯  ╰╯ ╰╯  ╰╮
  │            × cell centre            │
  ╰─╮╭──╮╭───╮╭──╮╭─╮╭──╮╭───╮╭──╮╭────╯
    ╰╯  ╰╯   ╰╯  ╰╯ ╰╯  ╰╯   ╰╯  ╰╯
   └────────── reads all 50,000 ──────────┘
```

A ray is cast east from the point instead, and only the edges near that ray
are fetched from the index. An odd number of crossings means the point is
inside:

```text
   ╭──╮╭─╮  ╭──╮╭──╮╭─╮╭───╮╭──╮╭─╮╭──╮
  ╭╯  ╰╯ ╰──╯  ╰╯  ╰╯ ╰╯   ╰╯  ╰╯ ╰╯  ╰╮
  │       × ─────────────────────────→  │   ray east
  ╰─╮╭──╮╭───╮╭──╮╭─╮╭──╮╭───╮╭──╮╭────╯
    ╰╯  ╰╯   ╰╯  ╰╯ ╰╯  ╰╯   ╰╯  ╰╯
            ↑  ↑   ↑ ↑  ↑  ↑   ↑          7 crossings -> inside
   └── reads only the ~20 segments near the ray ──┘
```

The ray stops at the candidate polygon's own eastern extent. Cost is set by
local edge density, not total vertex count:

| Polygon vertices | `Polygon::contains` | Indexed ray cast | |
|---|---|---|---|
| 5,000 | 2.3 µs | 197 ns | 11.7x |
| 50,000 | 22.0 µs | 396 ns | 55.6x |
| 200,000 | 86.1 µs | 644 ns | 133.7x |

Two details make the count correct. Crossings are tallied **per polygon**:
pooling them would let two overlapping obstacles cancel out and report open
water. And the y-comparison is **half-open** (an edge counts only when
`(start.y > y) != (end.y > y)`), so a ray passing exactly through a vertex
counts it once rather than twice, and horizontal edges are never counted.

Channel classification decomposes the same way. A cell meets a zone when the
zone's boundary passes through the cell box, or, when the box sits wholly
inside the zone and no boundary is nearby, when its centre is inside:

```text
  boundary through the box        box inside the zone
  ┌────────┐                     ╭───────────────────╮
  │   ╱    │  -> meets           │   ┌────────┐      │  -> meets
  │  ╱     │                     │   │   ×    │      │     (centre inside)
  └─╱──────┘                     │   └────────┘      │
   ╱  zone edge                  ╰───────────────────╯
```

Keeps the original "touches" semantics exactly: cell-centre-only testing
would let a fairway narrower than the cell fall between centres and vanish
from the cost field.

Edge clearance between two cells was already indexed this way: 281 ns versus
40.6 µs for containment, same charts. Splitting a step at the channel
boundaries it crosses (`edge_sections`) uses the same segment index: on a
3,000-vertex fairway a crossing step costs 1.2 µs instead of 28.4 µs.

One deliberate difference from `Polygon::contains`: a point lying exactly on a
boundary is "outside" for `contains`, while parity counting is undefined there.
The case has zero measure (a cell centre landing precisely on a chart vertex),
and a differential test pins the rest, asserting the two agree across convex,
concave, holed and spiked polygons over a dense lattice of points.

## Channel and finishing stages

The raw route is split at channel-zone boundaries, and wherever it moves
between the lattice and a centerline. Each point carries which of the two it
came from.

Map-matching below has nothing to do where the search already placed the
route on a centerline. It still runs for channel sections the lattice
produced on its own, whether no centerline covers that water, or one does
but the search took the lattice anyway.

### Centerline graph

`channel_centerline_edges` is turned into a small, undirected graph for the
current request. Each centerline endpoint is a node and each line between two
endpoints is an edge weighted by its geographic length. An R-tree finds the
nearest centerline edge to samples along a channel section.

```text
grid route sample -- clear connector --> nearest centerline edge
                                          |
                                          +-- shortest graph path --+
                                                                     |
grid route sample <-- clear connector -- nearest centerline edge <-----+
```

The planner tries the earliest and latest compatible samples on the same
connected centerline component. It keeps the original grid section unless the
connectors and centerline path are clear and the replacement is no more than
30% longer.

Channel sections are cleaned by default, but how depends on where the geometry
came from.

A **grid staircase** is shortcut, then rounded. A shortcut is taken only
where the replacement edge stays entirely inside the channel zone and clear
of obstacles. After shortcutting, the result is re-sampled every 2 km and
checked again for a shorter chain between the samples; `--tighten false` and
the client's **Tighten shortcuts** setting turn that second pass off, on both
channel and open-water sections. On by default.

A **charted centerline** is rounded but never shortcut. On one Elizabeth
River section, shortcutting collapsed a 42-point centerline to 4 points. A
corner that cannot be eased safely is left sharp.

`--channel-cleanup false` and the client's **Clean matched channels** setting
disable this finishing step entirely.

Every run not on a centerline is then shortened again as one maximal run,
channel sections included: simplified with safe visibility shortcuts,
tightened by the same second pass, and rounded with short cubic Bézier curves
at sharp corners. Shortening across display segments removes the kink a route
would otherwise keep at every channel-boundary crossing. This pass checks
every generated point and edge against obstacles only, so a channel section
cleaned above can be shortcut out of the channel zone here.

Rounding moves a centerline by up to the corner trim, capped at 45% of the
shorter leg.

## Logging

INFO carries one line per stage: the request, chart loading on a cache miss,
the centerline edge count, and the planned route. Per-pass search timing,
centerline matching, and channel cleanup are DEBUG.

Library modules do not log at INFO about a route; `enc-routing` and
`enc-routing-server` each print `RouteResult::summary()` once. Stage timing is
reported at INFO when `--timing` (server) is given or unless `--timing false`
(CLI) is, and at DEBUG otherwise.

Cell classification, grid-edge clearance, and channel-edge pricing are
measured inside the A* loop and reported as a breakdown of it. Classification
splits into obstacle tests (`is_collision`, a point ray-cast against merged
land and depth polygons) and channel tests (`cell_touches_channel`, a
cell-rectangle against fairway polygons); channel-edge tests
(`edge_stays_in_channel`) decide whether a step into channel water gets the
discount. Each is reported with a per-check mean. Finishing reports
open-water shortcutting and tightening separately; channel cleanup is one
figure that includes its own shortcutting, tightening, and rounding.

Every log line emitted while planning a request carries its `[route-N]` tag,
including lines from the per-leg planning threads.

## Chart data

`scripts/data/merge_bands.sh` resolves overlapping ENC cells into merged
tables. Land, unsafe depth, obstructions, and wrecks become hard obstacles.
Fairways and dredged areas provide the lower grid cost and, when PostGIS has a
prebuilt centerline table, the optional centerline replacements.

The centerline is loaded once before planning. There is no PostGIS work inside
the A* loop.

## Code map

| Path | Responsibility |
|---|---|
| `src/grid.rs` | Public grid types and configuration. |
| `src/grid/layout.rs` | Grid layout, lazy cell classification, and debug geometry. |
| `src/grid/search.rs` | Hierarchical A* search and timing. |
| `src/centerline.rs` | Channel-centerline matching. |
| `src/centerline/export.rs` | GeoJSON export of the centerline network. |
| `src/centerline/graph.rs` | Centerline graph construction and shortest paths. |
| `src/smooth.rs` | Visibility shortcuts, tightening, channel cleanup, centerline smoothing, Bézier rounding. |
| `src/planner.rs` | Single- and multi-leg planning, segment splitting, timing. |
| `src/planner/finish.rs` | Channel map-matching/cleanup and open-water shortening. |
| `src/channel.rs` | Channel settings and edge/channel-zone intersection. |
| `src/geometry.rs` | Shared distance and interpolation primitives. |
| `src/geojson.rs` | GeoJSON serialisation of planner output. |
| `src/debug.rs` | Optional per-stage diagnostic geometry. |
| `src/log_context.rs` | Per-request log scoping and the shared logger. |
| `src/alloc.rs` | Per-thread peak heap tracking for request reporting. |
| `src/test_support.rs` | Obstacle/channel index builders used by unit tests. |
| `src/enc/model.rs` | Chart geometry and the polygon/edge spatial indexes. |
| `src/enc/collision.rs` | Indexed containment, edge clearance, channel tests. |
| `src/source/` | PostGIS and GeoPackage chart loading. |
| `src/source/postgres/load.rs` | PostGIS queries against the merged tables. |
| `src/bin/cli.rs` | One-shot route planning to a GeoJSON file. |
| `src/bin/server/` | HTTP request types, validation, and chart cache. |
