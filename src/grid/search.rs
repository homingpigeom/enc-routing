//! A* search over lattice cells and centerline vertices.

use std::{
    cell::Cell,
    cmp::Ordering,
    collections::{BinaryHeap, HashMap, HashSet},
    time::{Duration, Instant},
};

use super::{
    GridConfig, GridPass, GridRoute, GridTiming,
    layout::{Grid, Guide, MIN_CELL_SIZE_M},
};
use crate::{
    CenterlineNetwork, LonLat,
    channel::edge_channel_class,
    channel_class::ChannelClass,
    debug,
    enc::{
        BBox, ChannelIndex, ObstacleIndex,
        collision::{collision_obstacle, edge_between_clear_points, is_collision},
    },
    geometry::haversine_m,
    planner::{
        Endpoint::{Destination, Start},
        PlanError,
    },
};

const COARSE_CELL_SIZE_M: f64 = 300.0;
const INITIAL_GUIDE_MARGIN_M: f64 = 900.0;

/// Extra discount for a step along a centerline, on top of the channel rate.
/// Applies only in channels that cost less than open water.
const CENTERLINE_PREFERENCE: f64 = 0.9;

/// How far a lattice cell reaches for a centerline vertex: this many metres or
/// `CENTERLINE_REACH_CELLS` cells, whichever is more.
const CENTERLINE_REACH_M: f64 = 400.0;
const CENTERLINE_REACH_CELLS: f64 = 1.5;

/// How far start and destination reach for a centerline vertex: this many
/// metres or `ENDPOINT_REACH_CELLS` cells, whichever is more.
const ENDPOINT_REACH_M: f64 = 1_000.0;
const ENDPOINT_REACH_CELLS: f64 = 4.0;

/// Most centerline vertices one point links to, nearest first.
const CENTERLINE_LINKS: usize = 4;

/// Numbering of the A* nodes: lattice cells, then centerline vertices, then
/// start and destination.
#[derive(Clone, Copy)]
struct Nodes {
    cells: usize,
    centerline: usize,
}

impl Nodes {
    fn total(self) -> usize {
        self.cells + self.centerline + 2
    }

    fn start(self) -> usize {
        self.cells + self.centerline
    }

    fn destination(self) -> usize {
        self.cells + self.centerline + 1
    }

    fn is_cell(self, index: usize) -> bool {
        index < self.cells
    }

    fn as_centerline(self, index: usize) -> Option<usize> {
        (index >= self.cells && index < self.cells + self.centerline).then(|| index - self.cells)
    }

    fn of_centerline(self, node: usize) -> usize {
        self.cells + node
    }
}

struct SearchContext<'a> {
    start: LonLat,
    destination: LonLat,
    bbox: &'a BBox,
    obstacles: &'a ObstacleIndex,
    channels: Option<&'a ChannelIndex>,
    centerline: Option<&'a CenterlineNetwork>,
    config: &'a GridConfig,
    capture_debug: bool,
    /// Time and count of the channel tests in `rate`. Reset for each pass.
    channel_edge: Cell<Duration>,
    channel_edge_checks: Cell<usize>,
}

impl SearchContext<'_> {
    /// Cost per metre of one step: the rate of its channel class when the whole
    /// step is inside a channel, else 1.0.
    fn rate(&self, from: LonLat, to: LonLat, to_in_channel: bool) -> f64 {
        if !to_in_channel {
            return 1.0;
        }
        let Some(channels) = self.channels else {
            return 1.0;
        };
        let started = Instant::now();
        let class = edge_channel_class(channels, from, to);
        self.channel_edge
            .set(self.channel_edge.get() + started.elapsed());
        self.channel_edge_checks
            .set(self.channel_edge_checks.get() + 1);
        class.map_or(1.0, |class| self.config.channel_rates.rate(class))
    }

    /// `rate` applied to the distance between the two points.
    fn step_cost(&self, from: LonLat, to: LonLat, to_in_channel: bool) -> f64 {
        haversine_m(&from, &to) * self.rate(from, to, to_in_channel)
    }

    /// Cost per metre of a step along a centerline in a channel of `class`.
    /// 1.0 when channels are off.
    fn centerline_rate(&self, class: ChannelClass) -> f64 {
        if self.channels.is_none() {
            return 1.0;
        }
        let rate = self.config.channel_rates.rate(class);
        if rate < 1.0 {
            rate * CENTERLINE_PREFERENCE
        } else {
            rate
        }
    }

    /// The lowest cost per metre of any step. Used by `heuristic`.
    fn min_rate(&self) -> f64 {
        let channel = if self.channels.is_none() {
            1.0
        } else if self.centerline.is_some() {
            let lowest = self.config.channel_rates.min();
            if lowest < 1.0 {
                lowest * CENTERLINE_PREFERENCE
            } else {
                lowest
            }
        } else {
            self.config.channel_rates.min()
        };
        channel.min(1.0)
    }
}

struct SearchResult {
    path: Vec<LonLat>,
    /// Whether each path point is a centerline vertex.
    centerline: Vec<bool>,
    expanded_cells: usize,
    rows: usize,
    columns: usize,
    cell_size_m: f64,
    timing: GridTiming,
}

impl SearchResult {
    fn pass(&self, name: &'static str) -> GridPass {
        GridPass {
            name,
            expanded_cells: self.expanded_cells,
            rows: self.rows,
            columns: self.columns,
            cell_size_m: self.cell_size_m,
            timing: self.timing,
        }
    }
}

pub fn plan(
    start: LonLat,
    destination: LonLat,
    bbox: &BBox,
    obstacles: &ObstacleIndex,
    channels: Option<&ChannelIndex>,
    centerline: Option<&CenterlineNetwork>,
    config: &GridConfig,
) -> Result<GridRoute, PlanError> {
    let context = SearchContext {
        start,
        destination,
        bbox,
        obstacles,
        channels,
        centerline: config.centerline_nodes.then_some(centerline).flatten(),
        config,
        capture_debug: debug::active(),
        channel_edge: Cell::default(),
        channel_edge_checks: Cell::default(),
    };
    let fine_cell_size_m = config.cell_size_m.max(MIN_CELL_SIZE_M);
    if fine_cell_size_m >= COARSE_CELL_SIZE_M {
        let result = search(&context, fine_cell_size_m, None, "single")?;
        let pass = result.pass("single grid");
        return Ok(route_from_search(result, vec![pass]));
    }

    let coarse = match search(&context, COARSE_CELL_SIZE_M, None, "coarse") {
        Ok(coarse) => coarse,
        Err(PlanError::Exhausted { .. }) => {
            log::debug!("Coarse grid found no route; using the full fine grid");
            let result = search(&context, fine_cell_size_m, None, "fine-full")?;
            let pass = result.pass("fine full");
            return Ok(route_from_search(result, vec![pass]));
        }
        Err(other) => return Err(other),
    };

    let coarse_pass = coarse.pass("coarse global");
    for (stage, name, margin_m) in [
        ("fine-initial", "fine 900m guided", INITIAL_GUIDE_MARGIN_M),
        (
            "fine-widened",
            "fine 1.8km guided",
            INITIAL_GUIDE_MARGIN_M * 2.0,
        ),
    ] {
        let guide = Guide::new(&coarse.path, bbox, margin_m);
        match search(&context, fine_cell_size_m, Some(&guide), stage) {
            Ok(fine) => {
                let fine_pass = fine.pass(name);
                return Ok(route_from_search(fine, vec![coarse_pass, fine_pass]));
            }
            Err(PlanError::Exhausted { .. }) => {
                log::debug!("Fine grid could not follow the {margin_m:.0}m coarse-grid ribbon");
            }
            Err(other) => return Err(other),
        }
    }

    log::warn!("Fine grid escaped the coarse guide; retrying the full search area");
    let fine = search(&context, fine_cell_size_m, None, "fine-full")?;
    let fine_pass = fine.pass("fine full fallback");
    Ok(route_from_search(fine, vec![coarse_pass, fine_pass]))
}

fn route_from_search(result: SearchResult, passes: Vec<GridPass>) -> GridRoute {
    let timing = passes
        .iter()
        .fold(GridTiming::default(), |mut total, pass| {
            total.layout += pass.timing.layout;
            total.endpoint_attachment += pass.timing.endpoint_attachment;
            total.obstacle_classification += pass.timing.obstacle_classification;
            total.obstacle_checks += pass.timing.obstacle_checks;
            total.channel_classification += pass.timing.channel_classification;
            total.channel_checks += pass.timing.channel_checks;
            total.edge_clearance += pass.timing.edge_clearance;
            total.edge_checks += pass.timing.edge_checks;
            total.channel_edge += pass.timing.channel_edge;
            total.channel_edge_checks += pass.timing.channel_edge_checks;
            total.search += pass.timing.search;
            total
        });
    GridRoute {
        path: result.path,
        centerline: result.centerline,
        timing,
        passes,
    }
}

fn search(
    context: &SearchContext<'_>,
    requested_cell_size_m: f64,
    guide: Option<&Guide>,
    stage: &str,
) -> Result<SearchResult, PlanError> {
    if let Some(blocked) = collision_obstacle(context.start, context.obstacles) {
        return Err(PlanError::Blocked {
            endpoint: Start,
            point: context.start,
            source: blocked.source,
            depth: blocked.depth,
        });
    } else if let Some(blocked) = collision_obstacle(context.destination, context.obstacles) {
        return Err(PlanError::Blocked {
            endpoint: Destination,
            point: context.destination,
            source: blocked.source,
            depth: blocked.depth,
        });
    }

    context.channel_edge.take();
    context.channel_edge_checks.take();

    let started = Instant::now();
    // A guided pass lays its grid over the ribbon only.
    let area = guide.and_then(Guide::bounds).map_or_else(
        || context.bbox.clone(),
        |bounds| bounds.clamped_to(context.bbox),
    );
    let mut grid = Grid::new(&area, requested_cell_size_m, guide);
    let layout = started.elapsed();

    let started = Instant::now();
    let start_links = grid.attachment_cells(context.start, context.obstacles, context.channels);
    let destination_links =
        grid.attachment_cells(context.destination, context.obstacles, context.channels);
    // Endpoints can also attach to centerline vertices.
    let endpoint_reach_m = (grid.cell_size_m * ENDPOINT_REACH_CELLS).max(ENDPOINT_REACH_M);
    let start_centerline = centerline_links(context, context.start, endpoint_reach_m);
    let destination_centerline = centerline_links(context, context.destination, endpoint_reach_m);
    let endpoint_attachment = started.elapsed();

    let start_stranded = start_links.is_empty() && start_centerline.is_empty();
    let destination_stranded = destination_links.is_empty() && destination_centerline.is_empty();

    if start_stranded {
        log::warn!(
            "Grid cannot attach {} endpoint(s) to safe cells",
            usize::from(start_stranded) + usize::from(destination_stranded)
        );
        if context.capture_debug {
            grid.debug(stage, &[], &[]);
        }
        return Err(PlanError::Unreachable {
            endpoint: Start,
            point: context.start,
        });
    } else if destination_stranded {
        log::warn!(
            "Grid cannot attach {} endpoint(s) to safe cells",
            usize::from(start_stranded) + usize::from(destination_stranded)
        );
        if context.capture_debug {
            grid.debug(stage, &[], &[]);
        }
        return Err(PlanError::Unreachable {
            endpoint: Destination,
            point: context.destination,
        });
    }

    let started = Instant::now();
    let cell_count = grid.cells.len();
    let nodes = Nodes {
        cells: cell_count,
        centerline: context.centerline.map_or(0, CenterlineNetwork::node_count),
    };
    let mut destination_links_by_cell = vec![false; cell_count];
    for index in destination_links {
        destination_links_by_cell[index] = true;
    }
    let destination_by_centerline: HashSet<usize> = destination_centerline
        .iter()
        .map(|(node, _)| *node)
        .collect();
    let topology = Topology {
        nodes,
        destination_node: nodes.destination(),
        destination_by_centerline: &destination_by_centerline,
        destination_links_by_cell: &destination_links_by_cell,
    };

    let mut expanded = Vec::new();
    let mut expanded_centerline = Vec::new();
    let mut expanded_cells = 0usize;
    let mut centerline_expansions = 0usize;
    let mut clearance = Clearance::default();
    // Whether each centerline vertex is clear of obstacles, once checked.
    let mut navigable: Vec<Option<bool>> = vec![None; nodes.centerline];
    let mut caches = Caches {
        clearance: &mut clearance,
        navigable: &mut navigable,
    };

    let mut frontier = Frontier::new(nodes.total());
    frontier.seed(
        nodes.start(),
        heuristic(context.start, context.destination, context.min_rate()),
    );

    while let Some(current) = frontier.pop() {
        if frontier.is_stale(current) {
            continue;
        }
        if current.index == topology.destination_node {
            let (path, centerline) =
                reconstruct(&frontier.parent, nodes, &grid, context).ok_or(PlanError::NoRoute {
                    start: context.start,
                    destination: context.destination,
                })?;
            if context.capture_debug {
                grid.debug(stage, &expanded, &expanded_centerline);
                debug::staged_line("grid_raw", stage, &path);
            }
            return Ok(SearchResult {
                path,
                centerline,
                expanded_cells,
                rows: grid.rows,
                columns: grid.columns,
                cell_size_m: grid.cell_size_m,
                timing: GridTiming {
                    layout,
                    endpoint_attachment,
                    obstacle_classification: grid.classification.obstacle,
                    obstacle_checks: grid.classification.obstacle_checks,
                    channel_classification: grid.classification.channel,
                    channel_checks: grid.classification.channel_checks,
                    edge_clearance: caches.clearance.elapsed,
                    edge_checks: caches.clearance.checks,
                    channel_edge: context.channel_edge.get(),
                    channel_edge_checks: context.channel_edge_checks.get(),
                    search: started.elapsed(),
                },
            });
        }

        if current.index == nodes.start() {
            expand_start(
                context,
                &mut grid,
                &topology,
                &start_links,
                &start_centerline,
                &mut frontier,
            );
            continue;
        }

        let point = node_point(current.index, nodes, &grid, context);
        expanded_cells += 1;
        if context.capture_debug {
            // Drawn as separate debug layers.
            if nodes.as_centerline(current.index).is_some() {
                expanded_centerline.push(point);
            } else {
                expanded.push(point);
            }
        }

        // A centerline vertex: step along the channel or back onto the lattice.
        if nodes.as_centerline(current.index).is_some() {
            centerline_expansions += 1;
            expand_centerline_node(
                current,
                point,
                context,
                &mut grid,
                &topology,
                &mut caches,
                &mut frontier,
            );
            continue;
        }

        expand_cell(
            current,
            point,
            context,
            &mut grid,
            &topology,
            &mut caches,
            &mut frontier,
        );
    }

    if context.capture_debug {
        grid.debug(stage, &expanded, &expanded_centerline);
    }
    log::warn!(
        "Grid search exhausted {} x {} cells at {:.0}m after {} expansions ({} on centerline vertices, of {} reachable; start linked to {} cells and {} vertices, destination to {} and {})",
        grid.columns,
        grid.rows,
        grid.cell_size_m,
        expanded_cells,
        centerline_expansions,
        nodes.centerline,
        start_links.len(),
        start_centerline.len(),
        destination_links_by_cell
            .iter()
            .filter(|linked| **linked)
            .count(),
        destination_centerline.len(),
    );
    let (width_km, height_km) = context.bbox.extent_km();
    Err(PlanError::Exhausted {
        start: context.start,
        destination: context.destination,
        width_km,
        height_km,
    })
}

/// The parts of one `search` that do not change while it runs.
struct Topology<'a> {
    nodes: Nodes,
    destination_node: usize,
    destination_by_centerline: &'a HashSet<usize>,
    destination_links_by_cell: &'a [bool],
}

/// Results of the edge and vertex checks made so far.
struct Caches<'a> {
    clearance: &'a mut Clearance,
    navigable: &'a mut [Option<bool>],
}

/// The A* frontier: best known cost and parent per node, and the open queue.
struct Frontier {
    best_cost: Vec<f64>,
    parent: Vec<Option<usize>>,
    open: BinaryHeap<OpenNode>,
}

impl Frontier {
    fn new(node_count: usize) -> Self {
        Self {
            best_cost: vec![f64::INFINITY; node_count],
            parent: vec![None; node_count],
            open: BinaryHeap::new(),
        }
    }

    fn seed(&mut self, node: usize, heuristic: f64) {
        self.best_cost[node] = 0.0;
        self.open.push(OpenNode {
            score: heuristic,
            cost: 0.0,
            index: node,
        });
    }

    fn pop(&mut self) -> Option<OpenNode> {
        self.open.pop()
    }

    /// Whether a cheaper way to `current` was found after it was queued.
    fn is_stale(&self, current: OpenNode) -> bool {
        current.cost > self.best_cost[current.index]
    }

    fn relax(&mut self, from: usize, to: usize, cost: f64, remaining: f64) {
        if cost < self.best_cost[to] {
            self.best_cost[to] = cost;
            self.parent[to] = Some(from);
            self.open.push(OpenNode {
                score: cost + remaining,
                cost,
                index: to,
            });
        }
    }
}

/// Expands the start node: every attachment cell, plus every centerline
/// vertex reached directly from the start point.
fn expand_start(
    context: &SearchContext<'_>,
    grid: &mut Grid,
    topology: &Topology<'_>,
    start_links: &[usize],
    start_centerline: &[(usize, f64)],
    frontier: &mut Frontier,
) {
    let start_node = topology.nodes.start();
    for next in start_links {
        let cell = grid.cell(*next, context.obstacles, context.channels);
        frontier.relax(
            start_node,
            *next,
            context.step_cost(context.start, cell.point, cell.channel),
            heuristic(cell.point, context.destination, context.min_rate()),
        );
    }
    // Centerline vertices are always in a channel.
    for (node, distance_m) in start_centerline {
        let to = topology.nodes.of_centerline(*node);
        let to_point = context
            .centerline
            .expect("centerline present")
            .node_point(*node);
        frontier.relax(
            start_node,
            to,
            distance_m * context.rate(context.start, to_point, true),
            heuristic(to_point, context.destination, context.min_rate()),
        );
    }
}

/// Expands a centerline vertex: along the channel, back onto the lattice, and
/// to the destination when linked to it.
fn expand_centerline_node(
    current: OpenNode,
    point: LonLat,
    context: &SearchContext<'_>,
    grid: &mut Grid,
    topology: &Topology<'_>,
    caches: &mut Caches<'_>,
    frontier: &mut Frontier,
) {
    let nodes = topology.nodes;
    let node = nodes.as_centerline(current.index).expect("centerline node");
    let centerline = context.centerline.expect("centerline present");

    for link in centerline.links(node) {
        let to = nodes.of_centerline(link.to);
        let to_point = centerline.node_point(link.to);
        // Skip vertices and steps blocked for this vessel.
        let reachable = *caches.navigable[link.to]
            .get_or_insert_with(|| !is_collision(to_point, context.obstacles));
        if !reachable {
            continue;
        }
        if !caches
            .clearance
            .between((current.index, to), (point, to_point), context.obstacles)
        {
            continue;
        }
        frontier.relax(
            current.index,
            to,
            current.cost + link.length_m * context.centerline_rate(link.class),
            heuristic(to_point, context.destination, context.min_rate()),
        );
    }

    for next in grid.attachment_cells(point, context.obstacles, context.channels) {
        let cell = grid.cell(next, context.obstacles, context.channels);
        frontier.relax(
            current.index,
            next,
            current.cost + context.step_cost(point, cell.point, cell.channel),
            heuristic(cell.point, context.destination, context.min_rate()),
        );
    }

    if topology.destination_by_centerline.contains(&node) {
        frontier.relax(
            current.index,
            topology.destination_node,
            current.cost + context.step_cost(point, context.destination, true),
            0.0,
        );
    }
}

/// Expands a lattice cell: to nearby centerline vertices, to its neighbours,
/// and to the destination when linked to it.
fn expand_cell(
    current: OpenNode,
    point: LonLat,
    context: &SearchContext<'_>,
    grid: &mut Grid,
    topology: &Topology<'_>,
    caches: &mut Caches<'_>,
    frontier: &mut Frontier,
) {
    let nodes = topology.nodes;

    if let Some(centerline) = context.centerline {
        let reach_m = (grid.cell_size_m * CENTERLINE_REACH_CELLS).max(CENTERLINE_REACH_M);
        for (node, distance_m) in centerline_links(context, point, reach_m) {
            let to = nodes.of_centerline(node);
            let to_point = centerline.node_point(node);
            frontier.relax(
                current.index,
                to,
                current.cost + distance_m * context.rate(point, to_point, true),
                heuristic(to_point, context.destination, context.min_rate()),
            );
        }
    }

    for next in grid.neighbours(current.index).collect::<Vec<_>>() {
        let cell = grid.cell(next, context.obstacles, context.channels);
        if cell.blocked {
            continue;
        }
        if !caches.clearance.between(
            (current.index, next),
            (point, cell.point),
            context.obstacles,
        ) {
            continue;
        }
        frontier.relax(
            current.index,
            next,
            current.cost + context.step_cost(point, cell.point, cell.channel),
            heuristic(cell.point, context.destination, context.min_rate()),
        );
    }
    if nodes.is_cell(current.index) && topology.destination_links_by_cell[current.index] {
        let cell = grid.cell(current.index, context.obstacles, context.channels);
        frontier.relax(
            current.index,
            topology.destination_node,
            current.cost + context.step_cost(point, context.destination, cell.channel),
            0.0,
        );
    }
}

/// The nearest centerline vertices within `reach_m` of `point` that a clear
/// straight line can reach, with the distance to each.
fn centerline_links(context: &SearchContext<'_>, point: LonLat, reach_m: f64) -> Vec<(usize, f64)> {
    let Some(centerline) = context.centerline else {
        return Vec::new();
    };
    centerline
        .nearest_nodes(point)
        .map(|(node, candidate)| (node, candidate, haversine_m(&point, &candidate)))
        // Sorted nearest first.
        .take_while(|(_, _, distance_m)| *distance_m <= reach_m)
        .filter(|(_, candidate, _)| !is_collision(*candidate, context.obstacles))
        .filter(|(_, candidate, _)| edge_between_clear_points(point, *candidate, context.obstacles))
        .take(CENTERLINE_LINKS)
        .map(|(node, _, distance_m)| (node, distance_m))
        .collect()
}

/// Obstacle checks for edges, cached per node pair and timed.
#[derive(Default)]
struct Clearance {
    known: HashMap<(usize, usize), bool>,
    elapsed: Duration,
    checks: usize,
}

impl Clearance {
    fn between(
        &mut self,
        edge: (usize, usize),
        points: (LonLat, LonLat),
        obstacles: &ObstacleIndex,
    ) -> bool {
        let (from, to) = edge;
        *self
            .known
            .entry((from.min(to), from.max(to)))
            .or_insert_with(|| {
                let started = Instant::now();
                let clear = edge_between_clear_points(points.0, points.1, obstacles);
                self.elapsed += started.elapsed();
                self.checks += 1;
                clear
            })
    }
}

fn heuristic(from: LonLat, destination: LonLat, min_rate: f64) -> f64 {
    haversine_m(&from, &destination) * min_rate
}

fn node_point(index: usize, nodes: Nodes, grid: &Grid, context: &SearchContext<'_>) -> LonLat {
    if index == nodes.start() {
        context.start
    } else if index == nodes.destination() {
        context.destination
    } else if let Some(node) = nodes.as_centerline(index) {
        context
            .centerline
            .expect("centerline present for a centerline node")
            .node_point(node)
    } else {
        grid.point(index)
    }
}

fn reconstruct(
    parent: &[Option<usize>],
    nodes: Nodes,
    grid: &Grid,
    context: &SearchContext<'_>,
) -> Option<(Vec<LonLat>, Vec<bool>)> {
    let mut indices = vec![nodes.destination()];
    while *indices.last()? != nodes.start() {
        indices.push(parent[*indices.last()?]?);
    }
    indices.reverse();

    // Skip repeated points in both lists.
    let mut path: Vec<LonLat> = Vec::with_capacity(indices.len());
    let mut centerline = Vec::with_capacity(indices.len());
    for index in indices {
        let point = node_point(index, nodes, grid, context);
        if path.last().copied() != Some(point) {
            path.push(point);
            centerline.push(nodes.as_centerline(index).is_some());
        }
    }
    Some((path, centerline))
}

#[derive(Clone, Copy, PartialEq)]
struct OpenNode {
    score: f64,
    cost: f64,
    index: usize,
}

impl Eq for OpenNode {}

impl Ord for OpenNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| other.cost.total_cmp(&self.cost))
            .then_with(|| other.index.cmp(&self.index))
    }
}

impl PartialOrd for OpenNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
