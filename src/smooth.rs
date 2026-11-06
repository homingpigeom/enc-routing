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

/// How far ahead a shortcut may reach, in points, when tidying a lattice
/// staircase inside a channel.
///
/// Bounded, unlike the open-water pass: these runs are already bounded by the
/// channel, every candidate chord must also stay inside it, and a long chord
/// would cut the corner off a bend the channel has.
const LOOK_AHEAD_IN_CHANNEL: usize = 160;

/// Spacing, in metres, at which an already-shortened path is re-sampled
/// before the search for a shorter chain between its points.
///
/// `shorten_path_with` is greedy: from each point it takes the farthest
/// visible point, commits, and continues from there. That is not always the
/// shortest chain available, because a nearer jump can admit a longer one
/// after it. Re-sampling the straight runs and solving for the shortest path
/// between the samples measured 170.3 km against 179.7 km on one route, with
/// no other change.
///
/// Cost is one `edge_clear` call per pair of samples, so it grows with the
/// square of the sample count. On that route 500 m spacing recovered the full
/// 9.4 km in 1.7 s and 2000 m recovered 8.9 km in 0.2 s.
const TIGHTEN_SPACING_M: f64 = 2000.0;

const MIN_TURN_DEG: f64 = 5.0;
const MAX_LEG_FRACTION: f64 = 0.45;
const SHRINK: [f64; 8] = [1.0, 0.75, 0.5, 0.35, 0.25, 0.18, 0.125, 0.0625];
const CURVE_STEPS: usize = 12;

/// Shortens a run of raw lattice staircase between two centerlines, or the
/// whole path where no centerline is involved.
///
/// The reach is the whole path. A fixed point cap confines the search to
/// chords inside one window of that length, and on a long open-water leg the
/// staircase is longer than any such window, which leaves the result short of
/// the straight line an unobstructed chord would give. One chord test is one
/// indexed clearance check, roughly 280 ns.
pub fn shorten_path(path: &[LonLat], obstacles: &ObstacleIndex) -> Vec<LonLat> {
    shorten_path_with(path, path.len(), |from, to| edge_clear(from, to, obstacles))
}

/// Second pass over a shortened path: the shortest chain of obstacle-clear
/// edges between samples every [`TIGHTEN_SPACING_M`]. Kept separate from
/// `shorten_path` so the two can be timed apart.
pub fn tighten_path(path: &[LonLat], obstacles: &ObstacleIndex) -> Vec<LonLat> {
    tighten_path_with(path, TIGHTEN_SPACING_M, |from, to| {
        edge_clear(from, to, obstacles)
    })
}

pub fn clean_channel_path(
    path: &[LonLat],
    obstacles: &ObstacleIndex,
    channels: &ChannelIndex,
    radius_m: f64,
    tighten: bool,
) -> Vec<LonLat> {
    if path.len() <= 2 {
        return path.to_vec();
    }

    let shortened = shorten_path_with(path, LOOK_AHEAD_IN_CHANNEL, |from, to| {
        edge_clear(from, to, obstacles) && edge_stays_in_channel(channels, from, to)
    });
    let shortened = if tighten {
        tighten_path_with(&shortened, TIGHTEN_SPACING_M, |from, to| {
            edge_clear(from, to, obstacles) && edge_stays_in_channel(channels, from, to)
        })
    } else {
        shortened
    };
    let result = bezier_path_with(&shortened, radius_m, |candidate| {
        candidate.windows(2).all(|edge| {
            edge_clear(edge[0], edge[1], obstacles)
                && edge_stays_in_channel(channels, edge[0], edge[1])
        })
    });
    log::debug!(
        "Channel cleanup: shortcut {} -> {} points, rounded to {}",
        path.len(),
        shortened.len(),
        result.len(),
    );
    result
}

/// Eases the corners of a charted centerline without shortcutting it.
///
/// `clean_channel_path` shortcuts first, which is correct for a grid
/// staircase but not here: a straight line between two centerline points can
/// lie inside the channel and still discard the bends the survey recorded.
/// Rounding is therefore applied to the geometry as given, and a corner that
/// cannot be rounded safely is left sharp.
pub fn smooth_channel_path(
    path: &[LonLat],
    obstacles: &ObstacleIndex,
    channels: &ChannelIndex,
    radius_m: f64,
) -> Vec<LonLat> {
    let result = bezier_path_with(path, radius_m, |candidate| {
        candidate.windows(2).all(|edge| {
            edge_clear(edge[0], edge[1], obstacles)
                && edge_stays_in_channel(channels, edge[0], edge[1])
        })
    });
    log::debug!(
        "Centerline smoothing: {} -> {} points, no shortcutting",
        path.len(),
        result.len(),
    );
    result
}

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

fn shorten_path_with(
    path: &[LonLat],
    look_ahead: usize,
    edge_is_clear: impl Fn(LonLat, LonLat) -> bool,
) -> Vec<LonLat> {
    if path.len() <= 2 {
        return path.to_vec();
    }

    let mut result = vec![path[0]];
    let mut from = 0usize;
    while from + 1 < path.len() {
        let last = (from + look_ahead).min(path.len() - 1);
        let to = ((from + 1)..=last)
            .rev()
            .find(|&to| edge_is_clear(path[from], path[to]))
            .unwrap_or(from + 1);
        result.push(path[to]);
        from = to;
    }
    result
}

/// Re-samples `path`'s straight runs every `spacing_m` and returns the
/// shortest chain of `edge_is_clear` edges between the resulting points.
///
/// Samples keep the input path's index order, so a clear edge always runs
/// from an earlier sample to a later one. The candidate edges therefore form
/// a directed acyclic graph, and one left-to-right pass yields the shortest
/// path through it rather than a greedy approximation.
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
    use crate::test_support::{channel_index, obstacle_index};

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
        // The obstacle blocks the direct chords past either corner, so
        // greedy shortcutting is left with a square detour: up, across,
        // down. Its edges still leave room for a shallower diagonal cut past
        // each corner, which the greedy pass cannot reach because it is
        // restricted to the path's own vertices.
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

    #[test]
    fn channel_cleanup_shortcuts_only_within_the_channel() {
        let channels = channel_index(vec![polygon![
            (x: 0.0, y: -0.002),
            (x: 0.01, y: -0.002),
            (x: 0.01, y: 0.002),
            (x: 0.0, y: 0.002),
            (x: 0.0, y: -0.002),
        ]]);
        let path = vec![[0.001, 0.0], [0.004, 0.0], [0.007, 0.0]];

        assert_eq!(
            clean_channel_path(&path, &obstacle_index(Vec::new()), &channels, 500.0, true),
            vec![path[0], path[2]],
        );
    }
}
