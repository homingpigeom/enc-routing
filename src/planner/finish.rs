//! Finishing: shortening and rounding for the lattice parts of a raw grid
//! route, rounding only for the parts on a centerline.

use std::time::{Duration, Instant};

use super::RouteSegment;
use crate::{
    LonLat,
    enc::{ChannelIndex, ObstacleIndex},
    geometry::append_points,
    grid::GridConfig,
    smooth::{bezier_path, round_centerline_path, shorten_path, tighten_path},
};

#[derive(Clone, Copy, Default)]
pub(super) struct OpenWaterTiming {
    pub(super) shortening: Duration,
    pub(super) tightening: Duration,
    pub(super) bezier_smoothing: Duration,
}

/// Shortens and rounds the path between centerlines. Parts on a centerline are
/// only rounded.
///
/// Returns the path, whether each point is on a centerline, and the timing.
pub(super) fn shorten_between_centerlines(
    segments: &[RouteSegment],
    obstacles: &ObstacleIndex,
    channels: Option<&ChannelIndex>,
    config: &GridConfig,
) -> (Vec<LonLat>, Vec<bool>, OpenWaterTiming) {
    let mut path: Vec<LonLat> = Vec::new();
    let mut from_centerline = Vec::new();
    let mut timing = OpenWaterTiming::default();

    let mut index = 0;
    while index < segments.len() {
        let on_centerline = segments[index].on_centerline;
        let mut run: Vec<LonLat> = Vec::new();
        while index < segments.len() && segments[index].on_centerline == on_centerline {
            append_points(&mut run, &segments[index].points);
            index += 1;
        }

        let finished = if on_centerline {
            if config.smooth {
                let smoothing_started = Instant::now();
                let smoothed =
                    round_centerline_path(&run, obstacles, channels, config.corner_radius_m);
                timing.bezier_smoothing += smoothing_started.elapsed();
                smoothed
            } else {
                run
            }
        } else {
            let shortening_started = Instant::now();
            let shortened = shorten_path(&run, obstacles);
            timing.shortening += shortening_started.elapsed();
            let shortened = if config.tighten {
                let tightening_started = Instant::now();
                let tightened = tighten_path(&shortened, obstacles);
                timing.tightening += tightening_started.elapsed();
                tightened
            } else {
                shortened
            };
            if config.smooth {
                let smoothing_started = Instant::now();
                let smoothed = bezier_path(&shortened, obstacles, config.corner_radius_m);
                timing.bezier_smoothing += smoothing_started.elapsed();
                smoothed
            } else {
                shortened
            }
        };

        for point in finished {
            if path.last().copied() != Some(point) {
                path.push(point);
                from_centerline.push(on_centerline);
            }
        }
    }

    (path, from_centerline, timing)
}
