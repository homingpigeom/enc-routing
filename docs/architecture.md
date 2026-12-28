# How a route is planned

1. Load the chart data around the start and destination.
2. Mark everything the vessel cannot pass as an obstacle.
3. Search for the cheapest path that does not touch an obstacle.
4. Shorten the path and round its corners, checking for obstacles again.

With waypoints, each leg is planned on its own and the legs are joined.

## Chart data

ENC charts overlap. `scripts/data/merge_bands.sh` merges them into one table
per layer before any routing. Where charts overlap, the most detailed one is
used.

For each request, the planner loads the merged data in a box around the stops.
The box is larger than the route by 75% of its diagonal on every side, and at
least 0.1 degrees. `--corridor` changes the 75%.

### What blocks a route

| Chart layer | Blocked when |
|---|---|
| Land (`LNDARE`) | Always |
| Depth areas (`DEPARE`) | The deepest charted depth (`DRVAL2`) is less than the draft |
| Obstructions, wrecks (`OBSTRN`, `WRECKS`) | The charted depth (`VALSOU`) is less than the draft, or missing |
| Restricted areas (`RESARE`) | Entry is prohibited (`RESTRN` 7) |
| Bridges, overhead pipes (`BRIDGE`, `PIPOHD`) | The clearance is less than the air draft, or missing |
| Overhead cables (`CBLOHD`) | The clearance is less than the air draft |

An opening bridge counts as closed. Without `--air-draft`,
bridges, cables and pipes are ignored.

### What is not checked

- **Shallow parts of a depth area.** An area charted 2 to 5 m is open to a
  vessel with a 3 m draft, although parts of it may be only 2 m deep.
- **Space under the keel.** No margin is added to the draft. Add it to
  `--draft` yourself.
- **Space under a bridge.** No margin is added to the air draft. Add it to
  `--air-draft` yourself.
- **Tides.** Charted depths and clearances are used as they are.
- **Hazards charted as a point or line.** Only areas are used for land,
  obstructions and wrecks. Bridges, cables and pipes charted as lines or
  points are included, 3 m to each side.
- **The depth of dredged areas.** It is used to classify the channel, not to
  block it.
- **Missing chart data.** Water with no chart data counts as open. A search
  area with no chart data at all is an error.
- **Traffic rules.** Traffic separation schemes, speed limits and other
  restrictions are not loaded.

A route is therefore a suggestion to check against the official charts.

## Search

The planner lays a grid over the box. A grid cell is blocked when its centre is
inside an obstacle. A step between two cells is blocked when it crosses the
edge of an obstacle. A* then finds the cheapest path over the open cells.

This is done twice to save time:

1. Search the whole box with 300 m cells.
2. Search again with 100 m cells (`--grid-cell`), but only within 900 m of the
   first path.

If the second search finds nothing, it is repeated within 1.8 km, and then over
the whole box. If the first search finds nothing, the whole box is searched
with the small cells.

A grid has at most 1,000,000 cells. If more are needed, the cells are made
bigger and the log says so. Narrow passages may then be missed.

### Channels

A step costs its length. Inside a charted channel (`FAIRWY`, `DRGARE`) it can
cost less, so the route prefers channels. A channel never makes an obstacle
passable.

| Class | Channels | Cost per metre |
|---|---|---|
| Small craft | Intracoastal Waterway, small craft and small boat channels, marinas | 0.5 |
| General | Any other channel | 0.8 |
| Not a route | Turning basins, anchorage basins, rough outlines on overview charts | 1.0 |
| Ship | Safety fairways, ship and deep-draft channels, channels dredged to 8 m or more | 1.0 |

Open water costs 1.0. A route may use a ship channel but is not drawn to it.
Where channels overlap, the class lowest in the table applies.

The class comes from the chart text, the name and the dredged depth
(`scripts/data/sql/channel_class.sql`). The costs are in `src/channel_class.rs`.
`--channels false` makes every channel cost 1.0.

### Channel centerlines

A channel narrower than a grid cell may have no cell centre in it, so the grid
alone cannot get through. `scripts/data/build_channel_centerline.sh` draws a
line down the middle of every channel. The search can step from a nearby cell
onto that line, follow it, and step off again:

```text
   ·  ·  ·  ·  ·        grid cells
    \                   step onto the centerline
     ●──●──●──●──●      centerline
                  \     step off again
   ·  ·  ·  ·  ·  ·
```

These steps are checked for obstacles like any other. Following a centerline
costs 10% less than the rest of the channel, in small craft and general
channels only.

Without centerline data, routing still works but may miss narrow channels.

## Finishing

The path from the search follows grid cells, so it has a staircase shape.

Parts between centerlines go through three steps:

1. **Shorten.** From each point, go straight to the farthest later point that
   can be reached without crossing an obstacle.
2. **Tighten.** Place a point every 2 km and find the shortest obstacle-free
   path between those points. `--tighten false` turns this off.
3. **Round.** Replace corners with curves. If a curve would cross an obstacle,
   it is made smaller. If no size fits, the corner stays sharp.
   `--smooth false` turns this off.

The first two steps check for obstacles only. They can move the path out of a
channel, but not into an obstacle.

Parts on a centerline are only rounded. When channels are on, the curves must
also stay inside the channel.

### Waypoints for a chart plotter

The finished route has many points. For the GPX file, points are left out where
a straight leg is clear of obstacles and costs at most 5% more
(`--simplify`). Legs shorter than 460 m (`--min-leg-m`) are merged when the new
leg is clear and costs at most 25% more.

## Where to find it in the code

| Step | Code |
|---|---|
| Merging charts | `scripts/data/merge_bands.sh` |
| Loading charts, what blocks a route | `src/source/`, `src/vessel.rs` |
| Obstacle checks | `src/enc/collision.rs` |
| Search | `src/grid/` |
| Channel classes and costs | `src/channel_class.rs` |
| Centerlines | `src/centerline/` |
| Finishing | `src/planner/finish.rs`, `src/smooth.rs` |
| Waypoints | `src/planner/waypoints.rs` |
