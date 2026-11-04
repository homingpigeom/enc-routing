//! Distance and path primitives shared across the crate.
use geo::{Distance, Haversine, Length, LineString, Point};

/// Geographic coordinates in `[longitude, latitude]` order, in degrees.
pub type LonLat = [f64; 2];

pub fn haversine_m(a: &LonLat, b: &LonLat) -> f64 {
    Haversine.distance(Point::new(a[0], a[1]), Point::new(b[0], b[1]))
}

pub fn polyline_len(points: &[LonLat]) -> f64 {
    Haversine.length(&LineString::from(
        points
            .iter()
            .map(|point| (point[0], point[1]))
            .collect::<Vec<_>>(),
    ))
}

/// Linear interpolation in degree space. Exact enough over the short spans
/// this crate interpolates across, and it keeps endpoints bit-identical.
pub fn interpolate(from: LonLat, to: LonLat, fraction: f64) -> LonLat {
    [
        from[0] + (to[0] - from[0]) * fraction,
        from[1] + (to[1] - from[1]) * fraction,
    ]
}

/// Appends `point` unless it already sits at the end of `path`.
pub fn push_point(path: &mut Vec<LonLat>, point: LonLat) {
    if path.last().copied() != Some(point) {
        path.push(point);
    }
}

/// Appends `points`, skipping any that would repeat the preceding point.
pub fn append_points(path: &mut Vec<LonLat>, points: &[LonLat]) {
    for point in points {
        push_point(path, *point);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_degree_of_latitude() {
        let d = haversine_m(&[0.0, 39.0], &[0.0, 40.0]);
        assert!((d - 111_195.0).abs() < 500.0, "got {d}");
    }

    #[test]
    fn polyline_agrees_with_pairwise() {
        let a = [-76.5, 39.2];
        let b = [-76.3, 39.0];
        assert!((polyline_len(&[a, b]) - haversine_m(&a, &b)).abs() < 0.001);
    }

    #[test]
    fn polyline_sums_segments() {
        let pts = [[0.0, 0.0], [0.0, 1.0], [0.0, 2.0]];
        let total = polyline_len(&pts);
        let parts = haversine_m(&pts[0], &pts[1]) + haversine_m(&pts[1], &pts[2]);
        assert!((total - parts).abs() < 0.001);
    }

    #[test]
    fn degenerate_polylines_are_zero() {
        assert_eq!(polyline_len(&[]), 0.0);
        assert_eq!(polyline_len(&[[1.0, 2.0]]), 0.0);
    }

    #[test]
    fn interpolation_keeps_endpoints_exact() {
        let (from, to) = ([-76.5, 39.2], [-76.3, 39.0]);
        assert_eq!(interpolate(from, to, 0.0), from);
        assert_eq!(interpolate(from, to, 1.0), to);
        assert_eq!(interpolate(from, to, 0.5), [-76.4, 39.1]);
    }

    #[test]
    fn appending_skips_repeated_points() {
        let mut path = vec![[0.0, 0.0]];
        append_points(&mut path, &[[0.0, 0.0], [1.0, 1.0], [1.0, 1.0], [2.0, 2.0]]);
        assert_eq!(path, vec![[0.0, 0.0], [1.0, 1.0], [2.0, 2.0]]);
    }
}
