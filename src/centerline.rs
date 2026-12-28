//! The channel-centerline network searched by A*.

use crate::{LonLat, channel_class::ChannelClass};

mod export;
mod graph;

pub use export::to_geojson;
use graph::CenterlineGraph;
pub use graph::NodeLink;

pub type CenterlineEdge = [LonLat; 2];

/// A centerline edge with its `component` label from the database.
#[derive(Clone, Copy)]
pub struct LabeledCenterlineEdge {
    pub label: i64,
    pub points: CenterlineEdge,
}

pub struct CenterlineNetwork {
    graph: CenterlineGraph,
}

impl CenterlineNetwork {
    /// A network from prebuilt edges, each with the class of the channel it
    /// runs along.
    pub fn new(edges: Vec<(CenterlineEdge, ChannelClass)>) -> Self {
        Self {
            graph: CenterlineGraph::new(&edges),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.graph.edge_count == 0
    }

    pub fn edge_count(&self) -> usize {
        self.graph.edge_count
    }

    /// Number of distinct centerline vertices.
    pub fn node_count(&self) -> usize {
        self.graph.node_count()
    }

    pub fn node_point(&self, node: usize) -> LonLat {
        self.graph.node_point(node)
    }

    /// The centerline steps leading out of `node`.
    pub fn links(&self, node: usize) -> &[NodeLink] {
        self.graph.links(node)
    }

    /// Centerline vertices nearest to `point` first.
    pub fn nearest_nodes(&self, point: LonLat) -> impl Iterator<Item = (usize, LonLat)> {
        self.graph.nearest_nodes(point)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod export {
        use super::*;

        fn edge(label: i64, a: [f64; 2], b: [f64; 2]) -> LabeledCenterlineEdge {
            LabeledCenterlineEdge {
                label,
                points: [a, b],
            }
        }

        #[test]
        fn emits_one_feature_per_edge_with_its_label() {
            let json = to_geojson(&[edge(7, [0.0, 0.0], [1.0, 1.0])], 10);
            assert!(json.contains(r#""component":7"#));
            assert_eq!(json.matches(r#""type":"Feature""#).count(), 1);
        }

        #[test]
        fn caps_at_max_edges_and_marks_truncated() {
            let edges = vec![
                edge(1, [0.0, 0.0], [1.0, 0.0]),
                edge(2, [0.0, 0.0], [0.0, 1.0]),
            ];
            let json = to_geojson(&edges, 1);
            assert!(json.contains(r#""truncated":true"#));
            assert_eq!(json.matches(r#""type":"Feature""#).count(), 1);
        }

        #[test]
        fn anchors_one_edge_per_component_and_picks_the_longest() {
            let edges = vec![
                // Component 1: the second edge is the longer of the two.
                edge(1, [0.0, 0.0], [0.001, 0.0]),
                edge(1, [0.0, 0.1], [0.010, 0.1]),
                // Component 2: only one edge, so it anchors by default.
                edge(2, [1.0, 1.0], [1.002, 1.0]),
            ];
            let json = to_geojson(&edges, 10);

            assert_eq!(json.matches(r#""anchor":true"#).count(), 2, "{json}");
            assert_eq!(json.matches(r#""anchor":false"#).count(), 1, "{json}");
            // The long component-1 edge is the anchored one, not the short one.
            let long_edge = json.split(r#""type":"Feature""#).nth(2).unwrap();
            assert!(long_edge.contains(r#""anchor":true"#), "{json}");
        }

        #[test]
        fn an_anchor_is_never_an_edge_the_cap_removed() {
            // The longest edge is past the cap.
            let edges = vec![
                edge(1, [0.0, 0.0], [0.001, 0.0]),
                edge(1, [0.0, 0.1], [0.500, 0.1]),
            ];
            let json = to_geojson(&edges, 1);

            assert!(json.contains(r#""truncated":true"#), "{json}");
            assert_eq!(json.matches(r#""anchor":true"#).count(), 1, "{json}");
        }

        #[test]
        fn not_truncated_when_within_cap() {
            let edges = vec![edge(1, [0.0, 0.0], [1.0, 0.0])];
            let json = to_geojson(&edges, 10);
            assert!(json.contains(r#""truncated":false"#));
        }
    }
}
