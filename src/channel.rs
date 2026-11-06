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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelSection {
    pub start: LonLat,
    pub end: LonLat,
    pub in_channel: bool,
}

const CUT_EPSILON: f64 = 1e-10;

/// Splits the straight edge from `from` to `to` at every channel boundary it
/// crosses, and marks each piece as inside or outside a channel.
///
/// Crossings come from the index of individual boundary segments, so only the
/// segments whose envelope overlaps the edge's are tested. Testing every
/// segment of each nearby zone instead costs time proportional to the zone's
/// vertex count, and merged fairway polygons carry thousands.
pub fn edge_sections(channels: &ChannelIndex, from: LonLat, to: LonLat) -> Vec<ChannelSection> {
    if from == to {
        return Vec::new();
    }

    let edge = edge_line(from, to);
    let mut cuts = vec![0.0, 1.0];
    for boundary in channels
        .boundaries
        .locate_in_envelope_intersecting(&edge_envelope(from, to))
    {
        add_crossings(&mut cuts, edge, boundary.line, from, to);
    }
    sections_from_cuts(channels, from, to, cuts)
}

/// Adds the edge parameter of each point where `edge` meets `boundary`.
fn add_crossings(
    cuts: &mut Vec<f64>,
    edge: Line<f64>,
    boundary: Line<f64>,
    from: LonLat,
    to: LonLat,
) {
    match line_intersection(edge, boundary) {
        Some(LineIntersection::SinglePoint { intersection, .. }) => {
            add_cut(cuts, from, to, intersection);
        }
        Some(LineIntersection::Collinear { intersection }) => {
            add_cut(cuts, from, to, intersection.start);
            add_cut(cuts, from, to, intersection.end);
        }
        None => {}
    }
}

/// The pieces of the edge between consecutive cuts, each classified by its
/// midpoint.
fn sections_from_cuts(
    channels: &ChannelIndex,
    from: LonLat,
    to: LonLat,
    mut cuts: Vec<f64>,
) -> Vec<ChannelSection> {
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
    use geo::{LineString, Polygon, polygon};

    use super::*;
    use crate::test_support::channel_index;

    /// The previous `edge_sections`: every segment of each zone whose envelope
    /// overlaps the edge. Kept as the reference the indexed version must match.
    pub(super) fn edge_sections_by_ring_scan(
        channels: &ChannelIndex,
        from: LonLat,
        to: LonLat,
    ) -> Vec<ChannelSection> {
        if from == to {
            return Vec::new();
        }
        let edge = edge_line(from, to);
        let mut cuts = vec![0.0, 1.0];
        for zone in channels
            .tree
            .locate_in_envelope_intersecting(&edge_envelope(from, to))
        {
            let polygon = zone.polygon();
            for ring in std::iter::once(polygon.exterior()).chain(polygon.interiors()) {
                for boundary in ring.lines() {
                    add_crossings(&mut cuts, edge, boundary, from, to);
                }
            }
        }
        sections_from_cuts(channels, from, to, cuts)
    }

    /// A closed ring of `vertices` points around the origin, radius `radius`
    /// in degrees, with a superimposed wiggle so edges cross it at varied
    /// angles.
    pub(super) fn wiggly_ring(vertices: usize, radius: f64) -> LineString<f64> {
        let mut points: Vec<(f64, f64)> = (0..vertices)
            .map(|i| {
                let t = i as f64 / vertices as f64 * std::f64::consts::TAU;
                let r = radius * (1.0 + 0.2 * (t * 13.0).sin() + 0.05 * (t * 61.0).cos());
                (r * t.cos(), r * t.sin())
            })
            .collect();
        points.push(points[0]);
        LineString::from(points)
    }

    /// A fairway-like zone: a 3,000-vertex outer ring with a 500-vertex hole.
    pub(super) fn wiggly_channel(vertices: usize) -> ChannelIndex {
        channel_index(vec![Polygon::new(
            wiggly_ring(vertices, 0.01),
            vec![wiggly_ring(vertices / 6, 0.003)],
        )])
    }

    #[test]
    fn indexed_sections_match_the_ring_scan() {
        let channels = wiggly_channel(3_000);
        // A fixed linear congruential sequence: reproducible edges of up to
        // ~0.006° (about 600 m) scattered across, inside, and around the zone.
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut crossing = 0usize;
        for _ in 0..2_000 {
            let from = [next() * 0.03 - 0.015, next() * 0.03 - 0.015];
            let to = [
                from[0] + next() * 0.012 - 0.006,
                from[1] + next() * 0.012 - 0.006,
            ];
            let indexed = edge_sections(&channels, from, to);
            assert_eq!(
                indexed,
                edge_sections_by_ring_scan(&channels, from, to),
                "{from:?} -> {to:?}"
            );
            crossing += usize::from(indexed.len() > 1);
        }
        assert!(crossing > 200, "only {crossing} edges crossed a boundary");
    }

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

#[cfg(test)]
mod bench {
    use std::time::Instant;

    use super::tests::{edge_sections_by_ring_scan, wiggly_channel};
    use super::*;

    #[test]
    #[ignore = "measurement, not a correctness check; run with --release --ignored"]
    fn indexed_edge_sections_versus_ring_scan() {
        for vertices in [3_000usize, 30_000] {
            let channels = wiggly_channel(vertices);
            // Radial edges of ~400 m straddling the outer boundary, as a
            // coarse search step crossing a fairway edge does.
            let edges: Vec<(LonLat, LonLat)> = (0..2_000)
                .map(|i| {
                    let t = i as f64 / 2_000.0 * std::f64::consts::TAU;
                    let (cos, sin) = (t.cos(), t.sin());
                    ([0.0085 * cos, 0.0085 * sin], [0.0125 * cos, 0.0125 * sin])
                })
                .collect();

            let started = Instant::now();
            let mut old = 0usize;
            for (from, to) in &edges {
                old += edge_sections_by_ring_scan(&channels, *from, *to).len();
            }
            let scan = started.elapsed() / edges.len() as u32;

            let started = Instant::now();
            let mut new = 0usize;
            for (from, to) in &edges {
                new += edge_sections(&channels, *from, *to).len();
            }
            let indexed = started.elapsed() / edges.len() as u32;

            assert_eq!(old, new, "disagreement at {vertices} vertices");
            println!(
                "{vertices:>8} vertices: ring scan {scan:>10.1?}  indexed {indexed:>10.1?}  {:>5.1}x",
                scan.as_secs_f64() / indexed.as_secs_f64().max(1e-12),
            );
        }
    }
}
