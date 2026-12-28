//! Waypoints for a chart plotter: the route with as few points as possible.
//!
//! 1. A straight leg replaces a stretch of the route when it is clear of every
//!    obstacle and costs at most `simplify` more than the stretch.
//! 2. A waypoint with a leg shorter than `min_leg_m` is dropped when the new
//!    leg is clear and costs at most 25% more than the stretch it replaces.

use crate::{
    LonLat,
    channel::edge_channel_class,
    channel_class::ChannelRates,
    enc::{ChannelIndex, ObstacleIndex, collision::edge_between_clear_points},
    geometry::haversine_m,
};

/// Cost limit for dropping a short leg, relative to the stretch it replaces.
const MIN_LEG_SLACK: f64 = 1.25;
const COST_EPSILON: f64 = 1e-3;

pub(super) struct Thinning<'a> {
    pub obstacles: &'a ObstacleIndex,
    pub channels: Option<&'a ChannelIndex>,
    pub rates: &'a ChannelRates,
    pub simplify: f64,
    pub min_leg_m: f64,
}

impl Thinning<'_> {
    /// Cost of the straight leg from `from` to `to`: its length times the
    /// channel rate when the whole leg is in one class of channel.
    fn leg_cost(&self, from: LonLat, to: LonLat) -> f64 {
        let rate = self
            .channels
            .and_then(|channels| edge_channel_class(channels, from, to))
            .map_or(1.0, |class| self.rates.rate(class));
        haversine_m(&from, &to) * rate
    }

    fn clear(&self, from: LonLat, to: LonLat) -> bool {
        edge_between_clear_points(from, to, self.obstacles)
    }

    /// The waypoints of `path`. The first and last points are always kept.
    pub fn waypoints(&self, path: &[LonLat]) -> Vec<LonLat> {
        if path.len() <= 2 {
            return path.to_vec();
        }

        let mut cumulative = vec![0.0; path.len()];
        for index in 1..path.len() {
            cumulative[index] = cumulative[index - 1] + self.leg_cost(path[index - 1], path[index]);
        }
        let stretch = |a: usize, b: usize| cumulative[b] - cumulative[a];

        let slack = 1.0 + self.simplify.max(0.0);
        let mut keep = vec![0usize];
        let mut anchor = 0usize;
        let mut index = 2usize;
        while index < path.len() {
            let shortcut_fails = !self.clear(path[anchor], path[index])
                || self.leg_cost(path[anchor], path[index])
                    > stretch(anchor, index) * slack + COST_EPSILON;
            if shortcut_fails {
                anchor = index - 1;
                keep.push(anchor);
                index = anchor + 2;
            } else {
                index += 1;
            }
        }
        keep.push(path.len() - 1);

        if self.min_leg_m > 0.0 {
            self.merge_short_legs(path, &mut keep, &stretch);
        }
        keep.into_iter().map(|index| path[index]).collect()
    }

    /// Drops the waypoint with the shortest neighbouring leg while that leg is
    /// under `min_leg_m`. A waypoint that cannot be dropped is pinned.
    fn merge_short_legs(
        &self,
        path: &[LonLat],
        keep: &mut Vec<usize>,
        stretch: &dyn Fn(usize, usize) -> f64,
    ) {
        let mut pinned: Vec<usize> = Vec::new();
        while keep.len() > 2 {
            let mut pick = None;
            let mut shortest = self.min_leg_m;
            for k in 1..keep.len() - 1 {
                if pinned.contains(&keep[k]) {
                    continue;
                }
                let gap = haversine_m(&path[keep[k - 1]], &path[keep[k]])
                    .min(haversine_m(&path[keep[k]], &path[keep[k + 1]]));
                if gap < shortest {
                    shortest = gap;
                    pick = Some(k);
                }
            }
            let Some(pick) = pick else {
                break;
            };
            let (a, b) = (keep[pick - 1], keep[pick + 1]);
            let allowed = self.clear(path[a], path[b])
                && self.leg_cost(path[a], path[b]) <= stretch(a, b) * MIN_LEG_SLACK + COST_EPSILON;
            if allowed {
                keep.remove(pick);
            } else {
                pinned.push(keep[pick]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ChannelClass,
        test_support::{classed_channel_index, obstacle_index},
    };
    use geo::polygon;

    fn thinning<'a>(obstacles: &'a ObstacleIndex, rates: &'a ChannelRates) -> Thinning<'a> {
        Thinning {
            obstacles,
            channels: None,
            rates,
            simplify: 0.05,
            min_leg_m: 460.0,
        }
    }

    /// A gentle arc: every point is within 5% of the straight line.
    fn arc() -> Vec<LonLat> {
        (0..=20)
            .map(|i| {
                let t = f64::from(i) / 20.0;
                let bulge = if i == 20 {
                    0.0
                } else {
                    (t * std::f64::consts::PI).sin()
                };
                [t * 0.1, bulge * 0.002]
            })
            .collect()
    }

    #[test]
    fn a_gentle_arc_becomes_one_leg() {
        let obstacles = obstacle_index(Vec::new());
        let rates = ChannelRates::default();
        let waypoints = thinning(&obstacles, &rates).waypoints(&arc());
        assert_eq!(waypoints, vec![[0.0, 0.0], [0.1, 0.0]]);
    }

    #[test]
    fn a_leg_never_crosses_an_obstacle() {
        // An island under the middle of the arc.
        let obstacles = obstacle_index(vec![polygon![
            (x: 0.04, y: -0.01),
            (x: 0.06, y: -0.01),
            (x: 0.06, y:  0.001),
            (x: 0.04, y:  0.001),
            (x: 0.04, y: -0.01),
        ]]);
        let rates = ChannelRates::default();
        let path = vec![[0.0, 0.0], [0.05, 0.003], [0.1, 0.0]];
        let waypoints = thinning(&obstacles, &rates).waypoints(&path);
        assert_eq!(waypoints, path);
        for leg in waypoints.windows(2) {
            assert!(edge_between_clear_points(leg[0], leg[1], &obstacles));
        }
    }

    #[test]
    fn a_short_leg_is_merged() {
        let obstacles = obstacle_index(Vec::new());
        let rates = ChannelRates::default();
        // A 100 m dogleg near the start, sharper than 5% but under 25%.
        let path = vec![[0.0, 0.0], [0.0008, 0.0004], [0.05, 0.0]];
        let waypoints = thinning(&obstacles, &rates).waypoints(&path);
        assert_eq!(waypoints, vec![[0.0, 0.0], [0.05, 0.0]]);
    }

    #[test]
    fn a_turn_in_a_cheap_channel_is_kept() {
        let obstacles = obstacle_index(Vec::new());
        // An L-shaped small-craft channel. The straight shortcut leaves it.
        let channels = classed_channel_index(vec![
            (
                polygon![
                    (x: -0.001, y: -0.001),
                    (x:  0.051, y: -0.001),
                    (x:  0.051, y:  0.001),
                    (x: -0.001, y:  0.001),
                    (x: -0.001, y: -0.001),
                ],
                ChannelClass::SmallCraft,
            ),
            (
                polygon![
                    (x: 0.049, y: -0.001),
                    (x: 0.051, y: -0.001),
                    (x: 0.051, y:  0.051),
                    (x: 0.049, y:  0.051),
                    (x: 0.049, y: -0.001),
                ],
                ChannelClass::SmallCraft,
            ),
        ]);
        let rates = ChannelRates::default();
        let path = vec![[0.0, 0.0], [0.05, 0.0], [0.05, 0.05]];
        let waypoints = Thinning {
            channels: Some(&channels),
            ..thinning(&obstacles, &rates)
        }
        .waypoints(&path);
        assert_eq!(waypoints, path);
    }
}
