//! GeoJSON for the channel centerline, labelled by the database's component id.
//!
//! Lives here rather than in `crate::geojson`, which stays free of anything
//! that needs a component label.

use std::collections::HashMap;

use super::LabeledCenterlineEdge;
use crate::geometry::haversine_m;

/// `edges` as a FeatureCollection, one LineString feature per edge, each
/// carrying the database `component` label as its `component` property.
///
/// Exactly one edge per component also carries `"anchor":true`. A component is
/// hundreds of short noded edges, so labelling every one of them would stamp
/// the same number across a channel hundreds of times; the client draws its
/// label only on the anchor. The longest edge is chosen because it is the one
/// with room to show a label and the least likely to be a tiny stub.
///
/// The caller is expected to have already fetched whole components for the
/// requested bbox — this only caps how much of that comes back. Above
/// `max_edges` the collection is cut short and marked `truncated`, because one
/// component can span a whole estuary and an uncapped response is unbounded.
pub fn to_geojson(edges: &[LabeledCenterlineEdge], max_edges: usize) -> String {
    let truncated = edges.len() > max_edges;
    let shown = &edges[..edges.len().min(max_edges)];

    // Chosen from what actually survives the cap, so the anchor can never be
    // an edge that was truncated away.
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
    let is_anchor: std::collections::HashSet<usize> =
        anchors.values().map(|(index, _)| *index).collect();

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
