//! Channel presentation settings and the edge-versus-channel geometry tests
//! used by the search and by finishing.

use geo::line_intersection::{LineIntersection, line_intersection};
use geo::{Coord, Intersects, Line};
use rstar::AABB;

use crate::{
    LonLat,
    enc::{ChannelIndex, collision::in_channel},
    geometry::interpolate,
};

#[derive(Clone, Copy)]
pub struct ChannelConfig {
    pub enabled: bool,
    pub cleanup: bool,
}

impl Default for ChannelConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            cleanup: true,
        }
    }
}

#[derive(Clone, Copy)]
pub struct ChannelSection {
    pub start: LonLat,
    pub end: LonLat,
    pub in_channel: bool,
}

const CUT_EPSILON: f64 = 1e-10;

pub fn edge_sections(channels: &ChannelIndex, from: LonLat, to: LonLat) -> Vec<ChannelSection> {
    if from == to {
        return Vec::new();
    }

    let edge = edge_line(from, to);
    let envelope = edge_envelope(from, to);
    let mut cuts = vec![0.0, 1.0];

    for zone in channels.tree.locate_in_envelope_intersecting(&envelope) {
        for ring in std::iter::once(zone.polygon().exterior()).chain(zone.polygon().interiors()) {
            for boundary in ring.lines() {
                match line_intersection(edge, boundary) {
                    Some(LineIntersection::SinglePoint { intersection, .. }) => {
                        add_cut(&mut cuts, from, to, intersection);
                    }
                    Some(LineIntersection::Collinear { intersection }) => {
                        add_cut(&mut cuts, from, to, intersection.start);
                        add_cut(&mut cuts, from, to, intersection.end);
                    }
                    None => {}
                }
            }
        }
    }

    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() <= CUT_EPSILON);
    cuts.windows(2)
        .filter_map(|cut| {
            let (start_t, end_t) = (cut[0], cut[1]);
            (end_t - start_t > CUT_EPSILON).then(|| {
                let start = interpolate(from, to, start_t);
                let end = interpolate(from, to, end_t);
                let midpoint = interpolate(from, to, (start_t + end_t) / 2.0);
                ChannelSection {
                    start,
                    end,
                    in_channel: in_channel(midpoint, channels),
                }
            })
        })
        .collect()
}

/// Whether the straight edge from `from` to `to` is inside a channel over its
/// whole length.
///
/// An edge that crosses no channel boundary is wholly inside or wholly
/// outside, so a single midpoint test decides it; only an edge that straddles
/// a boundary is cut into sections. The envelope query is a sound reject,
/// because a boundary segment crossing the edge must have an overlapping
/// envelope. The distinction matters because this runs once per relaxed A*
/// edge, against fairway polygons carrying upwards of a thousand ring
/// segments each.
pub fn edge_stays_in_channel(channels: &ChannelIndex, from: LonLat, to: LonLat) -> bool {
    if from == to {
        return false;
    }

    let edge = edge_line(from, to);
    let straddles = channels
        .boundaries
        .locate_in_envelope_intersecting(&edge_envelope(from, to))
        .any(|boundary| boundary.line.intersects(&edge));
    if !straddles {
        return in_channel(interpolate(from, to, 0.5), channels);
    }

    let sections = edge_sections(channels, from, to);
    !sections.is_empty() && sections.iter().all(|section| section.in_channel)
}

fn edge_line(from: LonLat, to: LonLat) -> Line<f64> {
    Line::new(
        Coord {
            x: from[0],
            y: from[1],
        },
        Coord { x: to[0], y: to[1] },
    )
}

fn edge_envelope(from: LonLat, to: LonLat) -> AABB<LonLat> {
    AABB::from_corners(
        [from[0].min(to[0]), from[1].min(to[1])],
        [from[0].max(to[0]), from[1].max(to[1])],
    )
}

fn add_cut(cuts: &mut Vec<f64>, from: LonLat, to: LonLat, point: Coord<f64>) {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let fraction = if dx.abs() >= dy.abs() {
        (point.x - from[0]) / dx
    } else {
        (point.y - from[1]) / dy
    };
    if fraction.is_finite() && (-CUT_EPSILON..=1.0 + CUT_EPSILON).contains(&fraction) {
        cuts.push(fraction.clamp(0.0, 1.0));
    }
}

#[cfg(test)]
mod tests {
    use geo::polygon;

    use super::*;
    use crate::test_support::channel_index;

    fn channel_box() -> ChannelIndex {
        channel_index(vec![polygon![
            (x: 0.003, y: -0.001),
            (x: 0.007, y: -0.001),
            (x: 0.007, y:  0.001),
            (x: 0.003, y:  0.001),
            (x: 0.003, y: -0.001),
        ]])
    }

    #[test]
    fn an_edge_entirely_outside_the_channel_is_one_section() {
        let channels = channel_index(vec![polygon![
            (x: 0.00, y: 0.05),
            (x: 0.01, y: 0.05),
            (x: 0.01, y: 0.06),
            (x: 0.00, y: 0.06),
            (x: 0.00, y: 0.05),
        ]]);
        let sections = edge_sections(&channels, [0.0, 0.0], [0.01, 0.0]);

        assert_eq!(sections.len(), 1);
        assert!(!sections[0].in_channel);
        assert_eq!(sections[0].start, [0.0, 0.0]);
        assert_eq!(sections[0].end, [0.01, 0.0]);
    }

    #[test]
    fn an_edge_entirely_inside_the_channel_is_one_section() {
        let channels = channel_box();
        let sections = edge_sections(&channels, [0.004, 0.0], [0.006, 0.0]);

        assert_eq!(sections.len(), 1);
        assert!(sections[0].in_channel);
        assert!(edge_stays_in_channel(&channels, [0.004, 0.0], [0.006, 0.0]));
    }

    #[test]
    fn an_edge_crossing_the_channel_splits_into_water_channel_water() {
        let channels = channel_box();
        let sections = edge_sections(&channels, [0.0, 0.0], [0.01, 0.0]);

        assert_eq!(sections.len(), 3);
        assert!(!sections[0].in_channel);
        assert!(sections[1].in_channel);
        assert!(!sections[2].in_channel);

        assert_eq!(sections[0].start, [0.0, 0.0]);
        assert!((sections[0].end[0] - 0.003).abs() < 1e-9);
        assert!((sections[1].start[0] - 0.003).abs() < 1e-9);
        assert!((sections[1].end[0] - 0.007).abs() < 1e-9);
        assert!((sections[2].start[0] - 0.007).abs() < 1e-9);
        assert_eq!(sections[2].end, [0.01, 0.0]);
    }

    #[test]
    fn edge_stays_in_channel_is_false_once_it_leaves() {
        let channels = channel_box();
        assert!(!edge_stays_in_channel(&channels, [0.0, 0.0], [0.01, 0.0]));
    }

    #[test]
    fn a_degenerate_edge_has_no_sections_and_is_not_in_channel() {
        let channels = channel_box();
        assert!(edge_sections(&channels, [0.005, 0.0], [0.005, 0.0]).is_empty());
        assert!(!edge_stays_in_channel(
            &channels,
            [0.005, 0.0],
            [0.005, 0.0]
        ));
    }
}
