//! Safe simplification and cubic-Bézier corner rounding for grid paths.

use crate::{
    LonLat,
    channel::edge_stays_in_channel,
    enc::{
        ChannelIndex, ObstacleIndex,
        collision::{edge_clear, is_collision},
    },
    geometry::{haversine_m, interpolate},
};

/// Spacing of the samples in `tighten_path`, in metres.
const TIGHTEN_SPACING_M: f64 = 2000.0;

const MIN_TURN_DEG: f64 = 5.0;
const MAX_LEG_FRACTION: f64 = 0.45;
const SHRINK: [f64; 8] = [1.0, 0.75, 0.5, 0.35, 0.25, 0.18, 0.125, 0.0625];
const CURVE_STEPS: usize = 12;

/// Shortens `path`: from each point, jumps to the farthest later point a clear
/// straight line can reach.
pub fn shorten_path(path: &[LonLat], obstacles: &ObstacleIndex) -> Vec<LonLat> {
    if path.len() <= 2 {
        return path.to_vec();
    }

    let mut result = vec![path[0]];
    let mut from = 0usize;
    while from + 1 < path.len() {
        let to = ((from + 1)..path.len())
            .rev()
            .find(|&to| edge_clear(path[from], path[to], obstacles))
            .unwrap_or(from + 1);
        result.push(path[to]);
        from = to;
    }
    result
}

/// Shortens an already shortened path further: the shortest chain of clear
/// edges between samples every `TIGHTEN_SPACING_M`.
pub fn tighten_path(path: &[LonLat], obstacles: &ObstacleIndex) -> Vec<LonLat> {
    tighten_path_with(path, TIGHTEN_SPACING_M, |from, to| {
        edge_clear(from, to, obstacles)
    })
}

/// Rounds the corners of a centerline. A curve must be clear of obstacles and,
/// when `channels` is given, stay inside them. Other corners stay sharp.
pub fn round_centerline_path(
    path: &[LonLat],
    obstacles: &ObstacleIndex,
    channels: Option<&ChannelIndex>,
    radius_m: f64,
) -> Vec<LonLat> {
    bezier_path_with(path, radius_m, |candidate| {
        candidate.windows(2).all(|edge| {
            edge_clear(edge[0], edge[1], obstacles)
                && channels.is_none_or(|channels| edge_stays_in_channel(channels, edge[0], edge[1]))
        })
    })
}

/// Rounds the corners of a path. A curve must be clear of obstacles. Other
/// corners stay sharp.
pub fn bezier_path(path: &[LonLat], obstacles: &ObstacleIndex, radius_m: f64) -> Vec<LonLat> {
    bezier_path_with(path, radius_m, |candidate| {
        candidate
            .iter()
            .all(|point| !is_collision(*point, obstacles))
            && candidate
                .windows(2)
                .all(|edge| edge_clear(edge[0], edge[1], obstacles))
    })
}

/// Samples `path` every `spacing_m` and returns the shortest chain of
/// `edge_is_clear` edges between the samples, in path order.
fn tighten_path_with(
    path: &[LonLat],
    spacing_m: f64,
    edge_is_clear: impl Fn(LonLat, LonLat) -> bool,
) -> Vec<LonLat> {
    if path.len() <= 2 {
        return path.to_vec();
    }

    let samples: Vec<LonLat> = path
        .windows(2)
        .flat_map(|edge| {
            let steps = ((haversine_m(&edge[0], &edge[1]) / spacing_m).ceil() as usize).max(1);
            (0..steps).map(move |step| interpolate(edge[0], edge[1], step as f64 / steps as f64))
        })
        .chain(std::iter::once(*path.last().expect("non-empty path")))
        .collect();

    let mut best_distance = vec![f64::INFINITY; samples.len()];
    let mut best_from = vec![usize::MAX; samples.len()];
    best_distance[0] = 0.0;
    for from in 0..samples.len() {
        if best_distance[from].is_infinite() {
            continue;
        }
        for to in (from + 1)..samples.len() {
            if edge_is_clear(samples[from], samples[to]) {
                let distance = best_distance[from] + haversine_m(&samples[from], &samples[to]);
                if distance < best_distance[to] {
                    best_distance[to] = distance;
                    best_from[to] = from;
                }
            }
        }
    }

    let mut chain = vec![samples.len() - 1];
    let mut at = samples.len() - 1;
    while best_from[at] != usize::MAX {
        at = best_from[at];
        chain.push(at);
    }
    chain.iter().rev().map(|&index| samples[index]).collect()
}

fn bezier_path_with(
    path: &[LonLat],
    radius_m: f64,
    curve_is_clear: impl Fn(&[LonLat]) -> bool,
) -> Vec<LonLat> {
    if path.len() <= 2 || radius_m <= 0.0 {
        return path.to_vec();
    }

    let mut result = vec![path[0]];
    let mut rounded = 0usize;
    for index in 1..path.len() - 1 {
        let (before, corner, after) = (path[index - 1], path[index], path[index + 1]);
        let curve = corner_curve(before, corner, after, radius_m, &result, &curve_is_clear);
        let Some(curve) = curve else {
            result.push(corner);
            continue;
        };
        result.extend(curve);
        rounded += 1;
    }
    result.push(*path.last().expect("non-empty path"));
    if rounded > 0 {
        log::debug!(
            "Bézier smoothing: rounded {rounded} corner(s), {} -> {} points",
            path.len(),
            result.len(),
        );
    }
    result
}

fn corner_curve(
    before: LonLat,
    corner: LonLat,
    after: LonLat,
    radius_m: f64,
    existing: &[LonLat],
    curve_is_clear: &impl Fn(&[LonLat]) -> bool,
) -> Option<Vec<LonLat>> {
    let turn = turn_angle_deg(before, corner, after);
    if turn < MIN_TURN_DEG {
        return None;
    }
    let wanted_trim = radius_m * (turn.to_radians() / 2.0).tan();
    let leg_limit =
        MAX_LEG_FRACTION * haversine_m(&before, &corner).min(haversine_m(&corner, &after));

    for scale in SHRINK {
        let trim = wanted_trim.min(leg_limit) * scale;
        if trim < 1.0 {
            break;
        }
        let entry = step_toward(corner, before, trim);
        let exit = step_toward(corner, after, trim);
        let controls = [
            entry,
            interpolate(entry, corner, 2.0 / 3.0),
            interpolate(exit, corner, 2.0 / 3.0),
            exit,
        ];
        let curve: Vec<LonLat> = (0..=CURVE_STEPS)
            .map(|step| cubic(controls, step as f64 / CURVE_STEPS as f64))
            .collect();
        let mut candidate = Vec::with_capacity(curve.len() + 2);
        candidate.push(*existing.last()?);
        candidate.extend_from_slice(&curve);
        candidate.push(after);
        if curve_is_clear(&candidate) {
            return Some(curve);
        }
    }
    None
}

fn cubic(control: [LonLat; 4], t: f64) -> LonLat {
    let u = 1.0 - t;
    let weights = [
        u.powi(3),
        3.0 * u.powi(2) * t,
        3.0 * u * t.powi(2),
        t.powi(3),
    ];
    let mut point = [0.0, 0.0];
    for (control, weight) in control.into_iter().zip(weights) {
        point[0] += control[0] * weight;
        point[1] += control[1] * weight;
    }
    point
}

fn step_toward(from: LonLat, toward: LonLat, distance_m: f64) -> LonLat {
    let length_m = haversine_m(&from, &toward);
    if length_m == 0.0 {
        from
    } else {
        interpolate(from, toward, (distance_m / length_m).clamp(0.0, 1.0))
    }
}

fn turn_angle_deg(before: LonLat, corner: LonLat, after: LonLat) -> f64 {
    let scale = corner[1].to_radians().cos();
    let incoming = [(corner[0] - before[0]) * scale, corner[1] - before[1]];
    let outgoing = [(after[0] - corner[0]) * scale, after[1] - corner[1]];
    let cross = incoming[0] * outgoing[1] - incoming[1] * outgoing[0];
    let dot = incoming[0] * outgoing[0] + incoming[1] * outgoing[1];
    if cross == 0.0 && dot == 0.0 {
        0.0
    } else {
        cross.atan2(dot).abs().to_degrees()
    }
}

#[cfg(test)]
mod tests {
    use geo::polygon;

    use super::*;
    use crate::test_support::obstacle_index;

    #[test]
    fn shortening_removes_a_clear_grid_staircase() {
        let path = vec![[0.0, 0.0], [0.001, 0.0], [0.001, 0.001], [0.002, 0.001]];
        assert_eq!(
            shorten_path(&path, &obstacle_index(Vec::new())),
            vec![path[0], path[3]]
        );
    }

    #[test]
    fn tightening_finds_a_shorter_chain_than_the_greedy_pass_alone() {
        // The obstacle leaves the greedy pass with a square detour. Tightening
        // cuts its corners.
        let path = vec![[0.0, 0.0], [0.0, 0.1], [0.2, 0.1], [0.2, 0.0]];
        let obstacles = obstacle_index(vec![polygon![
            (x: 0.05, y: -0.01),
            (x: 0.15, y: -0.01),
            (x: 0.15, y: 0.03),
            (x: 0.05, y: 0.03),
            (x: 0.05, y: -0.01),
        ]]);

        let untightened = shorten_path(&path, &obstacles);
        let tightened = tighten_path(&untightened, &obstacles);

        assert_eq!(untightened.first(), path.first());
        assert_eq!(untightened.last(), path.last());
        assert_eq!(tightened.first(), path.first());
        assert_eq!(tightened.last(), path.last());

        let length = |p: &[LonLat]| -> f64 {
            p.windows(2)
                .map(|edge| haversine_m(&edge[0], &edge[1]))
                .sum()
        };
        assert!(
            length(&tightened) < length(&untightened),
            "tightened length {} should be shorter than untightened {}",
            length(&tightened),
            length(&untightened),
        );
    }

    #[test]
    fn bezier_rounding_keeps_endpoints_and_clearance() {
        let path = vec![[0.0, 0.0], [0.01, 0.0], [0.01, 0.01]];
        let result = bezier_path(&path, &obstacle_index(Vec::new()), 200.0);
        assert_eq!(result.first(), path.first());
        assert_eq!(result.last(), path.last());
        assert!(result.len() > path.len());
    }

    #[test]
    fn bezier_keeps_a_blocked_corner_sharp() {
        let obstacles = obstacle_index(vec![polygon![
            (x: 0.006, y: 0.001),
            (x: 0.011, y: 0.001),
            (x: 0.011, y: 0.006),
            (x: 0.006, y: 0.006),
            (x: 0.006, y: 0.001),
        ]]);
        let path = vec![[0.0, 0.0], [0.01, 0.0], [0.01, 0.01]];
        let result = bezier_path(&path, &obstacles, 500.0);
        assert!(result.contains(&path[1]));
    }
}
