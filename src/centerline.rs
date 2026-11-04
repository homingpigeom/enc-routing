//! Channel-centerline map matching.

use std::collections::HashMap;

use crate::{
    LonLat,
    enc::{ObstacleIndex, collision::edge_clear},
    geometry::{append_points, haversine_m, interpolate, polyline_len},
};

mod export;
mod graph;

pub use export::to_geojson;
use graph::CenterlineGraph;
pub use graph::NodeLink;

pub type CenterlineEdge = [LonLat; 2];

/// One prebuilt centerline edge plus the component label assigned to it by
/// `scripts/data/build_channel_centerline.sh`'s connected-components pass.
///
/// The label is carried from the database rather than recomputed here, so it
/// stays the same across requests and across the tile boundaries a bbox query
/// crosses — the whole reason `/centerline` can promise whole components.
#[derive(Clone, Copy)]
pub struct LabeledCenterlineEdge {
    pub label: i64,
    pub points: CenterlineEdge,
}

pub struct CenterlineNetwork {
    graph: CenterlineGraph,
}

impl CenterlineNetwork {
    pub fn new(edges: Vec<CenterlineEdge>) -> Self {
        Self {
            graph: CenterlineGraph::new(&edges),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.graph.edges.is_empty()
    }

    pub fn edge_count(&self) -> usize {
        self.graph.edges.len()
    }

    /// Number of distinct centerline vertices. These become A* nodes when
    /// `GridConfig::centerline_nodes` is on.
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

    pub fn map_match(
        &self,
        route: &[LonLat],
        obstacles: &ObstacleIndex,
    ) -> Option<CenterlineReplacement> {
        if route.len() < 2 || self.is_empty() {
            return None;
        }
        // No pair of anchors can span more than the route itself, so a route
        // shorter than the minimum can never yield a replacement. Bailing here
        // skips the anchor sampling — and the log line — for every sliver.
        if polyline_len(route) < MIN_REPLACED_SPAN_M {
            return None;
        }

        let anchors = self.route_anchors(route, obstacles);
        let mut by_component: HashMap<usize, (Anchor, Anchor)> = HashMap::new();
        for anchor in anchors.iter().copied() {
            let component = self.graph.components[self.graph.edges[anchor.edge_index].from];
            by_component
                .entry(component)
                .and_modify(|(entry, exit)| {
                    if anchor.route_distance_m < entry.route_distance_m {
                        *entry = anchor;
                    }
                    if anchor.route_distance_m > exit.route_distance_m {
                        *exit = anchor;
                    }
                })
                .or_insert((anchor, anchor));
        }
        log::debug!(
            "Channel map match: {} sampled anchors across {} component(s)",
            anchors.len(),
            by_component.len()
        );

        let mut best: Option<CenterlineReplacement> = None;
        for (entry, exit) in by_component.into_values() {
            let replaced_span_m = exit.route_distance_m - entry.route_distance_m;
            if replaced_span_m < MIN_REPLACED_SPAN_M {
                continue;
            }
            let Some(centerline_path) = self.graph.path_between(entry, exit) else {
                continue;
            };
            let centerline_span_m = polyline_len(&centerline_path);
            let replacement_span_m = haversine_m(&entry.route_point, &entry.point)
                + centerline_span_m
                + haversine_m(&exit.point, &exit.route_point);
            if replacement_span_m > replaced_span_m * (1.0 + MAX_LENGTH_INCREASE) {
                continue;
            }

            let mut path = route[..=entry.route_edge].to_vec();
            append_points(&mut path, &[entry.route_point, entry.point]);
            append_points(&mut path, &centerline_path);
            append_points(&mut path, &[exit.point, exit.route_point]);
            append_points(&mut path, &route[exit.route_edge + 1..]);
            if !path
                .windows(2)
                .all(|edge| edge_clear(edge[0], edge[1], obstacles))
            {
                continue;
            }

            let candidate = CenterlineReplacement {
                path,
                replaced_span_m,
                replacement_span_m,
                centerline_span_m,
            };
            let replace_best = best.as_ref().is_none_or(|current| {
                candidate.replaced_span_m > current.replaced_span_m
                    || (candidate.replaced_span_m == current.replaced_span_m
                        && candidate.replacement_span_m < current.replacement_span_m)
            });
            if replace_best {
                best = Some(candidate);
            }
        }
        best
    }

    fn route_anchors(&self, route: &[LonLat], obstacles: &ObstacleIndex) -> Vec<Anchor> {
        let mut anchors = Vec::new();
        let mut route_distance_m = 0.0;

        for (route_edge, edge) in route.windows(2).enumerate() {
            let edge_length_m = haversine_m(&edge[0], &edge[1]);
            let steps = (edge_length_m / ANCHOR_SPACING_M).ceil().max(1.0) as usize;
            for step in 0..=steps {
                if route_edge > 0 && step == 0 {
                    continue;
                }
                let route_fraction = step as f64 / steps as f64;
                let route_point = interpolate(edge[0], edge[1], route_fraction);
                let Some((edge_index, fraction, point, distance_m)) =
                    self.graph.nearest_edge(route_point)
                else {
                    continue;
                };
                if distance_m <= MAX_ANCHOR_DISTANCE_M && edge_clear(route_point, point, obstacles)
                {
                    anchors.push(Anchor {
                        route_edge,
                        route_distance_m: route_distance_m + edge_length_m * route_fraction,
                        route_point,
                        edge_index,
                        fraction,
                        point,
                    });
                }
            }
            route_distance_m += edge_length_m;
        }
        anchors
    }
}

pub struct CenterlineReplacement {
    pub path: Vec<LonLat>,
    pub replaced_span_m: f64,
    pub replacement_span_m: f64,
    pub centerline_span_m: f64,
}

const MAX_ANCHOR_DISTANCE_M: f64 = 750.0;
const ANCHOR_SPACING_M: f64 = 250.0;
const MIN_REPLACED_SPAN_M: f64 = 500.0;
const MAX_LENGTH_INCREASE: f64 = 0.30;

#[derive(Clone, Copy)]
pub(crate) struct Anchor {
    pub(crate) route_edge: usize,
    pub(crate) route_distance_m: f64,
    pub(crate) route_point: LonLat,
    pub(crate) edge_index: usize,
    pub(crate) fraction: f64,
    pub(crate) point: LonLat,
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_support::obstacle_index;

    #[test]
    fn replaces_a_nearby_detour_with_a_connected_centerline_path() {
        let raw = vec![[0.0, 0.0], [0.005, 0.002], [0.01, 0.0]];
        let centerline = CenterlineNetwork::new(vec![[[0.0, 0.0], [0.01, 0.0]]]);
        let replacement = centerline
            .map_match(&raw, &obstacle_index(Vec::new()))
            .expect("nearby centerline should match");

        assert_eq!(replacement.path.first(), raw.first());
        assert_eq!(replacement.path.last(), raw.last());
        assert!(replacement.replacement_span_m < replacement.replaced_span_m);
        assert!(replacement.path.len() <= 3, "{:?}", replacement.path);
    }

    #[test]
    fn samples_anchors_inside_a_long_shortened_route_leg() {
        let raw = vec![[0.0, 0.0], [0.04, 0.0]];
        let centerline = CenterlineNetwork::new(vec![[[0.01, 0.0005], [0.03, 0.0005]]]);

        let replacement = centerline
            .map_match(&raw, &obstacle_index(Vec::new()))
            .expect("interior route samples should create anchors");

        assert!(replacement.replaced_span_m > 1_000.0);
        assert!(replacement.path.len() > raw.len());
    }

    #[test]
    fn ignores_a_centerline_that_is_not_near_the_route() {
        let raw = vec![[0.0, 0.0], [0.01, 0.0], [0.02, 0.0]];
        let centerline = CenterlineNetwork::new(vec![[[0.0, 0.02], [0.02, 0.02]]]);

        assert!(
            centerline
                .map_match(&raw, &obstacle_index(Vec::new()))
                .is_none()
        );
    }

    #[test]
    fn rejects_a_substantially_longer_centerline_detour() {
        let raw = vec![[0.0, 0.0], [0.02, 0.0]];
        let centerline = CenterlineNetwork::new(vec![
            [[0.0, 0.0], [0.0, 0.01]],
            [[0.0, 0.01], [0.02, 0.01]],
            [[0.02, 0.01], [0.02, 0.0]],
        ]);

        assert!(
            centerline
                .map_match(&raw, &obstacle_index(Vec::new()))
                .is_none()
        );
    }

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
            // The longest edge of component 1 sits past the cap, so the anchor must
            // fall back to one that survives rather than vanishing.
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
