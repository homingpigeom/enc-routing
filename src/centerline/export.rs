//! GeoJSON for the channel centerline.

use std::collections::{HashMap, HashSet};

use super::LabeledCenterlineEdge;
use crate::geometry::haversine_m;

/// `edges` as a FeatureCollection, one LineString per edge with its `component`
/// label. The longest edge of each component has `"anchor":true`; the viewer
/// puts the label there.
///
/// Above `max_edges` the collection is cut short and marked `truncated`.
pub fn to_geojson(edges: &[LabeledCenterlineEdge], max_edges: usize) -> String {
    let truncated = edges.len() > max_edges;
    let shown = &edges[..edges.len().min(max_edges)];

    // The longest shown edge of each component.
    let mut anchors: HashMap<i64, (usize, f64)> = HashMap::new();
    for (index, edge) in shown.iter().enumerate() {
        let length_m = haversine_m(&edge.points[0], &edge.points[1]);
        anchors
            .entry(edge.label)
            .and_modify(|best| {
                if length_m > best.1 {
                    *best = (index, length_m);
                }
            })
            .or_insert((index, length_m));
    }
    let is_anchor: HashSet<usize> = anchors.values().map(|(index, _)| *index).collect();

    let features: Vec<String> = shown
        .iter()
        .enumerate()
        .map(|(index, edge)| {
            format!(
                r#"{{"type":"Feature","geometry":{{"type":"LineString","coordinates":[[{},{}],[{},{}]]}},"properties":{{"component":{},"anchor":{}}}}}"#,
                edge.points[0][0],
                edge.points[0][1],
                edge.points[1][0],
                edge.points[1][1],
                edge.label,
                is_anchor.contains(&index),
            )
        })
        .collect();

    format!(
        r#"{{"type":"FeatureCollection","truncated":{},"features":[{}]}}"#,
        truncated,
        features.join(",")
    )
}
