use geo::{Coord, Intersects, Line, Rect};
use rstar::{AABB, RTree};

use crate::LonLat;

use super::model::{ChannelIndex, Obstacle, ObstacleBoundary, ObstacleIndex};

/// Counts how many of `polygon`'s edges a ray cast east from `point` crosses.
/// An odd count means the point is inside.
///
/// Only the edges near the ray are fetched from `boundaries`, so the cost is
/// set by the local edge density rather than by the polygon's total vertex
/// count — the whole reason this exists instead of `Polygon::contains`, which
/// walks every vertex and cost ~40µs on merged ENC polygons.
fn ray_crossings_odd(
    point: LonLat,
    polygon: &Obstacle,
    boundaries: &RTree<ObstacleBoundary>,
) -> bool {
    // Every edge of the polygon lies west of its own eastern extent, so the
    // ray never needs to run past it.
    if point[0] > polygon.max_x() {
        return false;
    }
    let ray = AABB::from_corners([point[0], point[1]], [polygon.max_x(), point[1]]);
    let crossings = boundaries
        .locate_in_envelope_intersecting(&ray)
        .filter(|boundary| boundary.polygon == polygon.id())
        .filter(|boundary| crosses_ray(boundary.line, point))
        .count();
    crossings % 2 == 1
}

/// Whether `line` crosses the eastward ray from `point`.
///
/// The y-comparison is half-open, which is what makes the count correct when
/// the ray passes exactly through a vertex (counted once, not twice) and when
/// an edge is horizontal (never counted).
fn crosses_ray(line: Line<f64>, point: LonLat) -> bool {
    let (start, end) = (line.start, line.end);
    if (start.y > point[1]) == (end.y > point[1]) {
        return false;
    }
    let fraction = (point[1] - start.y) / (end.y - start.y);
    point[0] < start.x + fraction * (end.x - start.x)
}

pub fn collision_obstacle(point: LonLat, index: &ObstacleIndex) -> Option<&Obstacle> {
    index
        .tree
        .locate_in_envelope_intersecting(&AABB::from_point(point))
        .find(|obstacle| ray_crossings_odd(point, obstacle, &index.boundaries))
}
pub fn is_collision(point: LonLat, index: &ObstacleIndex) -> bool {
    collision_obstacle(point, index).is_some()
}

/// Checks an arbitrary edge against obstacles.
pub fn edge_clear(from: LonLat, to: LonLat, index: &ObstacleIndex) -> bool {
    !is_collision(from, index)
        && !is_collision(to, index)
        && edge_between_clear_points(from, to, index)
}

/// Checks an edge with known-clear endpoints.
pub fn edge_between_clear_points(from: LonLat, to: LonLat, index: &ObstacleIndex) -> bool {
    let line = Line::new(
        geo::Coord {
            x: from[0],
            y: from[1],
        },
        geo::Coord { x: to[0], y: to[1] },
    );

    let envelope = AABB::from_corners(
        [from[0].min(to[0]), from[1].min(to[1])],
        [from[0].max(to[0]), from[1].max(to[1])],
    );

    for boundary in index.boundaries.locate_in_envelope_intersecting(&envelope) {
        if boundary.line.intersects(&line) {
            return false;
        }
    }
    true
}

pub fn in_channel(point: LonLat, channels: &ChannelIndex) -> bool {
    channels
        .tree
        .locate_in_envelope_intersecting(&AABB::from_point(point))
        .any(|zone| ray_crossings_odd(point, zone, &channels.boundaries))
}

/// Whether the box from `lower` to `upper` meets any channel zone.
///
/// A box meets a zone when the zone's boundary runs through it, or when the box
/// sits wholly inside the zone — in which case no boundary is nearby and the
/// centre decides it.
pub fn rect_touches_channel(lower: LonLat, upper: LonLat, channels: &ChannelIndex) -> bool {
    let envelope = AABB::from_corners(lower, upper);
    let rect = Rect::new(
        Coord {
            x: lower[0],
            y: lower[1],
        },
        Coord {
            x: upper[0],
            y: upper[1],
        },
    );
    if channels
        .boundaries
        .locate_in_envelope_intersecting(&envelope)
        .any(|boundary| boundary.line.intersects(&rect))
    {
        return true;
    }
    let centre = [(lower[0] + upper[0]) / 2.0, (lower[1] + upper[1]) / 2.0];
    in_channel(centre, channels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{channel_index, obstacle_index};
    use geo::{LineString, Polygon, polygon};

    fn square_obstacle() -> ObstacleIndex {
        obstacle_index(vec![polygon![
            (x: -5.0, y: -5.0),
            (x:  5.0, y: -5.0),
            (x:  5.0, y:  5.0),
            (x: -5.0, y:  5.0),
            (x: -5.0, y: -5.0),
        ]])
    }

    #[test]
    fn point_inside_obstacle() {
        let index = square_obstacle();
        assert!(is_collision([0.0, 0.0], &index));
        assert!(is_collision([4.9, 4.9], &index));
    }

    #[test]
    fn point_outside_obstacle() {
        let index = square_obstacle();
        assert!(!is_collision([6.0, 0.0], &index));
        assert!(!is_collision([0.0, 6.0], &index));
        assert!(!is_collision([100.0, 100.0], &index));
    }

    #[test]
    fn edge_clear_no_collision() {
        let index = square_obstacle();
        assert!(edge_clear([10.0, 0.0], [20.0, 0.0], &index));
    }

    #[test]
    fn edge_blocked_through_obstacle() {
        let index = square_obstacle();
        assert!(!edge_clear([-10.0, 0.0], [10.0, 0.0], &index));
    }

    #[test]
    fn edge_blocked_starts_inside() {
        let index = square_obstacle();
        assert!(!edge_clear([0.0, 0.0], [20.0, 0.0], &index));
    }

    #[test]
    fn edge_clear_around_obstacle() {
        let index = square_obstacle();
        assert!(edge_clear([-10.0, 6.0], [10.0, 6.0], &index));
    }

    /// The indexed ray cast must agree with `Polygon::contains`, which is what
    /// it replaced. Points on a boundary are excluded: `contains` treats them
    /// as outside, and parity counting is undefined there.
    #[test]
    fn ray_casting_agrees_with_polygon_containment() {
        use geo::{Contains, Relate};

        let shapes = [
            // Convex.
            polygon![(x: 0.0, y: 0.0), (x: 4.0, y: 0.0), (x: 4.0, y: 3.0), (x: 0.0, y: 3.0), (x: 0.0, y: 0.0)],
            // Concave, so a ray can cross the same polygon four times.
            polygon![
                (x: 0.0, y: 0.0), (x: 6.0, y: 0.0), (x: 6.0, y: 6.0), (x: 4.0, y: 6.0),
                (x: 4.0, y: 2.0), (x: 2.0, y: 2.0), (x: 2.0, y: 6.0), (x: 0.0, y: 6.0),
                (x: 0.0, y: 0.0)
            ],
            // With a hole.
            Polygon::new(
                LineString::from(vec![
                    (0.0, 0.0),
                    (8.0, 0.0),
                    (8.0, 8.0),
                    (0.0, 8.0),
                    (0.0, 0.0),
                ]),
                vec![LineString::from(vec![
                    (2.0, 2.0),
                    (6.0, 2.0),
                    (6.0, 6.0),
                    (2.0, 6.0),
                    (2.0, 2.0),
                ])],
            ),
            // A spike, to put vertices exactly on ray lines.
            polygon![(x: 0.0, y: 0.0), (x: 5.0, y: 0.0), (x: 2.5, y: 5.0), (x: 0.0, y: 0.0)],
        ];

        for (shape, polygon) in shapes.iter().enumerate() {
            let index = obstacle_index(vec![polygon.clone()]);
            // A lattice stepped to land on vertices, edge midpoints and
            // interiors alike, plus coordinates outside the shape entirely.
            for i in -2..=34 {
                for j in -2..=34 {
                    let point = [i as f64 * 0.25, j as f64 * 0.25];
                    let probe = geo::Point::new(point[0], point[1]);
                    // Skip the boundary: the two definitions legitimately differ there.
                    if polygon.relate(&probe).is_intersects() && !polygon.contains(&probe) {
                        continue;
                    }
                    assert_eq!(
                        is_collision(point, &index),
                        polygon.contains(&probe),
                        "shape {shape} disagreed at {point:?}",
                    );
                }
            }
        }
    }

    #[test]
    fn a_box_meets_a_zone_it_overlaps_contains_or_sits_inside() {
        let zone = channel_index(vec![polygon![
            (x: 0.0, y: 0.0), (x: 10.0, y: 0.0), (x: 10.0, y: 10.0), (x: 0.0, y: 10.0), (x: 0.0, y: 0.0)
        ]]);

        // Straddling the edge.
        assert!(rect_touches_channel([-1.0, 5.0], [1.0, 6.0], &zone));
        // Wholly inside, so no boundary is nearby and the centre decides.
        assert!(rect_touches_channel([4.0, 4.0], [6.0, 6.0], &zone));
        // Swallowing the zone entirely.
        assert!(rect_touches_channel([-5.0, -5.0], [15.0, 15.0], &zone));
        // Clear of it.
        assert!(!rect_touches_channel([20.0, 20.0], [21.0, 21.0], &zone));
    }

    #[test]
    fn a_box_inside_a_hole_does_not_meet_the_zone() {
        let zone = channel_index(vec![Polygon::new(
            LineString::from(vec![
                (0.0, 0.0),
                (10.0, 0.0),
                (10.0, 10.0),
                (0.0, 10.0),
                (0.0, 0.0),
            ]),
            vec![LineString::from(vec![
                (3.0, 3.0),
                (7.0, 3.0),
                (7.0, 7.0),
                (3.0, 7.0),
                (3.0, 3.0),
            ])],
        )]);

        assert!(!rect_touches_channel([4.5, 4.5], [5.5, 5.5], &zone));
        assert!(rect_touches_channel([1.0, 1.0], [2.0, 2.0], &zone));
    }

    #[test]
    fn boundary_index_respects_polygon_holes() {
        let donut = Polygon::new(
            LineString::from(vec![
                (-1.0, -1.0),
                (1.0, -1.0),
                (1.0, 1.0),
                (-1.0, 1.0),
                (-1.0, -1.0),
            ]),
            vec![LineString::from(vec![
                (-0.25, -0.25),
                (0.25, -0.25),
                (0.25, 0.25),
                (-0.25, 0.25),
                (-0.25, -0.25),
            ])],
        );
        let index = obstacle_index(vec![donut]);

        assert!(edge_clear([-0.2, 0.0], [0.2, 0.0], &index));
        assert!(!edge_clear([0.0, 0.0], [0.8, 0.0], &index));
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use crate::test_support::obstacle_index;
    use geo::{Contains, LineString, Polygon};
    use std::time::Instant;

    fn coastline(vertices: usize) -> Polygon<f64> {
        let points: Vec<(f64, f64)> = (0..vertices)
            .map(|i| {
                let t = i as f64 / vertices as f64 * std::f64::consts::TAU;
                let r = 1.0 + 0.2 * (t * 13.0).sin() + 0.05 * (t * 61.0).cos();
                (r * t.cos(), r * t.sin())
            })
            .collect();
        let mut closed = points.clone();
        closed.push(points[0]);
        Polygon::new(LineString::from(closed), vec![])
    }

    #[test]
    #[ignore = "measurement, not a correctness check; run with --release --ignored"]
    fn indexed_ray_cast_versus_polygon_contains() {
        for vertices in [5_000usize, 50_000, 200_000] {
            let polygon = coastline(vertices);
            let index = obstacle_index(vec![polygon.clone()]);
            let probes: Vec<[f64; 2]> = (0..2_000)
                .map(|i| {
                    let t = i as f64 / 2_000.0 * std::f64::consts::TAU;
                    [0.6 * t.cos(), 0.6 * t.sin()]
                })
                .collect();

            let started = Instant::now();
            let mut old = 0usize;
            for probe in &probes {
                if polygon.contains(&geo::Point::new(probe[0], probe[1])) {
                    old += 1;
                }
            }
            let contains = started.elapsed() / probes.len() as u32;

            let started = Instant::now();
            let mut new = 0usize;
            for probe in &probes {
                if is_collision(*probe, &index) {
                    new += 1;
                }
            }
            let indexed = started.elapsed() / probes.len() as u32;

            assert_eq!(old, new, "disagreement at {vertices} vertices");
            println!(
                "{vertices:>8} vertices: contains {contains:>10.1?}  indexed {indexed:>10.1?}  {:>5.1}x",
                contains.as_secs_f64() / indexed.as_secs_f64().max(1e-12),
            );
        }
    }
}
