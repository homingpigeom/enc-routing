use std::{cmp::Ordering, collections::BinaryHeap};

use rstar::{AABB, PointDistance, RTree, RTreeObject};

use crate::{
    LonLat,
    geometry::{append_points, haversine_m},
};

use super::{Anchor, CenterlineEdge};

/// How close two centerline endpoints must be to count as the same junction.
///
/// They are rarely bit-identical. `ST_ApproximateMedialAxis` emits branch tips
/// that are near-coincident rather than exactly shared: measured across one
/// Elizabeth River corridor the gaps run from 2 mm to 4.8 m, median 0.68 m,
/// and none of them straddle a tile boundary, so this is the straight-skeleton
/// construction rather than the per-tile UTM round trip.
///
/// Matching exactly split 86 of 220 junctions there, stranding A* partway down
/// a channel the chart shows as continuous. Snapping is a workaround: the
/// durable fix is to node the geometry once at build time so the endpoints are
/// genuinely shared.
const NODE_SNAP_M: f64 = 5.0;

pub(super) struct CenterlineGraph {
    nodes: Vec<LonLat>,
    pub(super) edges: Vec<GraphEdge>,
    pub(super) components: Vec<usize>,
    spatial: RTree<CenterlineSegment>,
    /// Node adjacency, built once. `path_between` assembles its own link table
    /// per call because it also splices in two anchors; A* walks this one.
    adjacency: Vec<Vec<NodeLink>>,
    /// Node positions, for "which centerline vertices are near this cell".
    node_spatial: RTree<CenterlineNode>,
}

/// A step from one centerline vertex to a neighbouring one.
#[derive(Clone, Copy)]
pub struct NodeLink {
    pub to: usize,
    pub length_m: f64,
}

#[derive(Clone, Copy)]
struct CenterlineNode {
    index: usize,
    point: LonLat,
}

impl RTreeObject for CenterlineNode {
    type Envelope = AABB<LonLat>;

    fn envelope(&self) -> Self::Envelope {
        AABB::from_point(self.point)
    }
}

impl PointDistance for CenterlineNode {
    /// Degree space, which is anisotropic, but good enough to rank candidates
    /// nearest-first; the caller re-measures in metres before accepting one.
    fn distance_2(&self, point: &LonLat) -> f64 {
        (self.point[0] - point[0]).powi(2) + (self.point[1] - point[1]).powi(2)
    }
}

impl CenterlineGraph {
    pub(super) fn new(input: &[CenterlineEdge]) -> Self {
        let mut nodes = Vec::new();
        let mut junctions = RTree::new();
        let mut edges = Vec::new();

        for points in input {
            let length_m = haversine_m(&points[0], &points[1]);
            if length_m <= 0.01 {
                continue;
            }
            let from = node_id(points[0], &mut nodes, &mut junctions);
            let to = node_id(points[1], &mut nodes, &mut junctions);
            // Both ends snapped to one junction: the edge is shorter than the
            // snap and has nothing left to contribute.
            if from == to {
                continue;
            }
            edges.push(GraphEdge {
                from,
                to,
                points: *points,
                length_m,
            });
        }

        let mut sets = DisjointSets::new(nodes.len());
        for edge in &edges {
            sets.union(edge.from, edge.to);
        }
        let components = (0..nodes.len()).map(|node| sets.find(node)).collect();
        let spatial = RTree::bulk_load(
            edges
                .iter()
                .enumerate()
                .map(|(index, edge)| CenterlineSegment::new(index, edge.points))
                .collect(),
        );

        let mut adjacency = vec![Vec::new(); nodes.len()];
        for edge in &edges {
            adjacency[edge.from].push(NodeLink {
                to: edge.to,
                length_m: edge.length_m,
            });
            adjacency[edge.to].push(NodeLink {
                to: edge.from,
                length_m: edge.length_m,
            });
        }
        let node_spatial = RTree::bulk_load(
            nodes
                .iter()
                .enumerate()
                .map(|(index, point)| CenterlineNode {
                    index,
                    point: *point,
                })
                .collect(),
        );

        Self {
            nodes,
            edges,
            components,
            spatial,
            adjacency,
            node_spatial,
        }
    }

    pub(super) fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub(super) fn node_point(&self, node: usize) -> LonLat {
        self.nodes[node]
    }

    pub(super) fn links(&self, node: usize) -> &[NodeLink] {
        &self.adjacency[node]
    }

    /// Centerline vertices, nearest first. Unbounded: the caller stops once
    /// candidates are further than it cares about.
    pub(super) fn nearest_nodes(&self, point: LonLat) -> impl Iterator<Item = (usize, LonLat)> {
        self.node_spatial
            .nearest_neighbor_iter(&point)
            .map(|node| (node.index, node.point))
    }

    pub(super) fn nearest_edge(&self, point: LonLat) -> Option<(usize, f64, LonLat, f64)> {
        let segment = self.spatial.nearest_neighbor(&point)?;
        let (fraction, projected) = project_on_segment(point, segment.points[0], segment.points[1]);
        Some((
            segment.index,
            fraction,
            projected,
            haversine_m(&point, &projected),
        ))
    }

    pub(super) fn path_between(&self, entry: Anchor, exit: Anchor) -> Option<Vec<LonLat>> {
        let entry_node = self.nodes.len();
        let exit_node = entry_node + 1;
        let mut links = vec![Vec::new(); self.nodes.len() + 2];

        for edge in &self.edges {
            add_link(
                &mut links,
                edge.from,
                edge.to,
                edge.length_m,
                [edge.points[0], edge.points[1]],
            );
            add_link(
                &mut links,
                edge.to,
                edge.from,
                edge.length_m,
                [edge.points[1], edge.points[0]],
            );
        }
        add_anchor_links(&mut links, entry_node, entry, self);
        add_anchor_links(&mut links, exit_node, exit, self);
        if entry.edge_index == exit.edge_index {
            let edge = &self.edges[entry.edge_index];
            let distance_m = (exit.fraction - entry.fraction).abs() * edge.length_m;
            add_link(
                &mut links,
                entry_node,
                exit_node,
                distance_m,
                [entry.point, exit.point],
            );
            add_link(
                &mut links,
                exit_node,
                entry_node,
                distance_m,
                [exit.point, entry.point],
            );
        }

        shortest_path(&links, entry_node, exit_node)
    }
}

pub(super) struct GraphEdge {
    pub(super) from: usize,
    to: usize,
    points: CenterlineEdge,
    length_m: f64,
}

#[derive(Clone, Copy)]
struct CenterlineSegment {
    index: usize,
    points: CenterlineEdge,
    envelope: AABB<LonLat>,
}

impl CenterlineSegment {
    fn new(index: usize, points: CenterlineEdge) -> Self {
        Self {
            index,
            points,
            envelope: AABB::from_corners(
                [
                    points[0][0].min(points[1][0]),
                    points[0][1].min(points[1][1]),
                ],
                [
                    points[0][0].max(points[1][0]),
                    points[0][1].max(points[1][1]),
                ],
            ),
        }
    }
}

impl RTreeObject for CenterlineSegment {
    type Envelope = AABB<LonLat>;

    fn envelope(&self) -> Self::Envelope {
        self.envelope
    }
}

impl PointDistance for CenterlineSegment {
    fn distance_2(&self, point: &LonLat) -> f64 {
        let (_, projected) = project_on_segment(*point, self.points[0], self.points[1]);
        (point[0] - projected[0]).powi(2) + (point[1] - projected[1]).powi(2)
    }
}

/// The junction at `point`, reusing one already within [`NODE_SNAP_M`].
///
/// Nearest-neighbour rather than a rounded key: rounding still splits two
/// points that happen to fall either side of a bucket edge, which is the very
/// failure this exists to prevent.
fn node_id(point: LonLat, nodes: &mut Vec<LonLat>, junctions: &mut RTree<CenterlineNode>) -> usize {
    if let Some(existing) = junctions.nearest_neighbor(&point)
        && haversine_m(&existing.point, &point) <= NODE_SNAP_M
    {
        return existing.index;
    }
    let index = nodes.len();
    nodes.push(point);
    junctions.insert(CenterlineNode { index, point });
    index
}

fn project_on_segment(point: LonLat, start: LonLat, end: LonLat) -> (f64, LonLat) {
    let lon_scale = point[1].to_radians().cos();
    let dx = (end[0] - start[0]) * lon_scale;
    let dy = end[1] - start[1];
    let length_sq = dx * dx + dy * dy;
    let fraction = if length_sq == 0.0 {
        0.0
    } else {
        (((point[0] - start[0]) * lon_scale * dx + (point[1] - start[1]) * dy) / length_sq)
            .clamp(0.0, 1.0)
    };
    (
        fraction,
        [
            start[0] + (end[0] - start[0]) * fraction,
            start[1] + (end[1] - start[1]) * fraction,
        ],
    )
}

#[derive(Clone)]
struct Link {
    to: usize,
    cost: f64,
    points: CenterlineEdge,
}

fn add_link(links: &mut [Vec<Link>], from: usize, to: usize, cost: f64, points: CenterlineEdge) {
    links[from].push(Link { to, cost, points });
}

fn add_anchor_links(
    links: &mut [Vec<Link>],
    anchor_node: usize,
    anchor: Anchor,
    graph: &CenterlineGraph,
) {
    let edge = &graph.edges[anchor.edge_index];
    for (node, point, distance_m) in [
        (edge.from, edge.points[0], anchor.fraction * edge.length_m),
        (
            edge.to,
            edge.points[1],
            (1.0 - anchor.fraction) * edge.length_m,
        ),
    ] {
        add_link(links, anchor_node, node, distance_m, [anchor.point, point]);
        add_link(links, node, anchor_node, distance_m, [point, anchor.point]);
    }
}

#[derive(Clone, Copy, PartialEq)]
struct QueueEntry {
    cost: f64,
    node: usize,
}

impl Eq for QueueEntry {}

impl Ord for QueueEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .cost
            .total_cmp(&self.cost)
            .then_with(|| self.node.cmp(&other.node))
    }
}

impl PartialOrd for QueueEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn shortest_path(links: &[Vec<Link>], start: usize, destination: usize) -> Option<Vec<LonLat>> {
    let mut cost = vec![f64::INFINITY; links.len()];
    let mut previous: Vec<Option<(usize, CenterlineEdge)>> = vec![None; links.len()];
    let mut queue = BinaryHeap::new();
    cost[start] = 0.0;
    queue.push(QueueEntry {
        cost: 0.0,
        node: start,
    });

    while let Some(current) = queue.pop() {
        if current.node == destination {
            break;
        }
        if current.cost > cost[current.node] {
            continue;
        }
        for link in &links[current.node] {
            let next_cost = current.cost + link.cost;
            if next_cost < cost[link.to] {
                cost[link.to] = next_cost;
                previous[link.to] = Some((current.node, link.points));
                queue.push(QueueEntry {
                    cost: next_cost,
                    node: link.to,
                });
            }
        }
    }

    previous[destination].as_ref()?;
    let mut chunks = Vec::new();
    let mut current = destination;
    while current != start {
        let (parent, points) = previous[current]?;
        chunks.push(points);
        current = parent;
    }

    let mut path = Vec::new();
    for points in chunks.into_iter().rev() {
        append_points(&mut path, &points);
    }
    Some(path)
}

struct DisjointSets {
    parent: Vec<usize>,
}

impl DisjointSets {
    fn new(size: usize) -> Self {
        Self {
            parent: (0..size).collect(),
        }
    }

    fn find(&mut self, node: usize) -> usize {
        if self.parent[node] != node {
            self.parent[node] = self.find(self.parent[node]);
        }
        self.parent[node]
    }

    fn union(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.parent[b] = a;
        }
    }
}
