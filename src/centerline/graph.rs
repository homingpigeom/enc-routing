//! The centerline graph: vertices and the steps between them.

use rstar::{AABB, PointDistance, RTree, RTreeObject};

use crate::{LonLat, channel_class::ChannelClass, geometry::haversine_m};

use super::CenterlineEdge;

/// Centerline endpoints closer than this are joined into one vertex.
const NODE_SNAP_M: f64 = 5.0;

pub(super) struct CenterlineGraph {
    nodes: Vec<LonLat>,
    pub(super) edge_count: usize,
    adjacency: Vec<Vec<NodeLink>>,
    /// Vertex positions, for `nearest_nodes`.
    node_spatial: RTree<CenterlineNode>,
}

/// A step from one centerline vertex to a neighbouring one.
#[derive(Clone, Copy)]
pub struct NodeLink {
    pub to: usize,
    pub length_m: f64,
    /// The class of the channel this step runs along.
    pub class: ChannelClass,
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
    /// Squared distance in degrees, for sorting only.
    fn distance_2(&self, point: &LonLat) -> f64 {
        (self.point[0] - point[0]).powi(2) + (self.point[1] - point[1]).powi(2)
    }
}

impl CenterlineGraph {
    pub(super) fn new(input: &[(CenterlineEdge, ChannelClass)]) -> Self {
        let mut nodes = Vec::new();
        let mut junctions = RTree::new();
        let mut edges = Vec::new();

        for (points, class) in input {
            let length_m = haversine_m(&points[0], &points[1]);
            if length_m <= 0.01 {
                continue;
            }
            let from = node_id(points[0], &mut nodes, &mut junctions);
            let to = node_id(points[1], &mut nodes, &mut junctions);
            // Both ends joined into one vertex.
            if from == to {
                continue;
            }
            edges.push((from, to, length_m, *class));
        }

        let mut adjacency = vec![Vec::new(); nodes.len()];
        for &(from, to, length_m, class) in &edges {
            adjacency[from].push(NodeLink {
                to,
                length_m,
                class,
            });
            adjacency[to].push(NodeLink {
                to: from,
                length_m,
                class,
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
            edge_count: edges.len(),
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

    /// Centerline vertices, nearest first, without a distance limit.
    pub(super) fn nearest_nodes(&self, point: LonLat) -> impl Iterator<Item = (usize, LonLat)> {
        self.node_spatial
            .nearest_neighbor_iter(&point)
            .map(|node| (node.index, node.point))
    }
}

/// The vertex at `point`, reusing one within [`NODE_SNAP_M`].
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
