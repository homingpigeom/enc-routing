//! Finishing stages run on a raw grid route: centerline map-matching and
//! cleanup for channel sections, shortening and rounding for everything else.

use std::time::{Duration, Instant};

use super::{RouteSegment, SegmentSource};
use crate::{
    CenterlineNetwork, LonLat,
    channel::ChannelConfig,
    enc::{ChannelIndex, ObstacleIndex},
    geometry::append_points,
    grid::GridConfig,
    smooth::{bezier_path, clean_channel_path, shorten_path, smooth_channel_path, tighten_path},
};

pub(super) fn replace_channel_zigzags(
    segments: &mut [RouteSegment],
    config: &ChannelConfig,
    corner_radius_m: f64,
    tighten: bool,
    channels: Option<&ChannelIndex>,
    centerline: Option<&CenterlineNetwork>,
    obstacles: &ObstacleIndex,
) -> ChannelFinishTiming {
    let mut timing = ChannelFinishTiming::default();
    if !config.enabled {
        return timing;
    }

    for segment in segments
        .iter_mut()
        .filter(|segment| matches!(segment.source, SegmentSource::Channel(_)))
    {
        // A run the search already took off the centerline has nothing to
        // gain from being matched back onto it.
        if let Some(centerline) = centerline.filter(|_| !segment.on_centerline) {
            let started = Instant::now();
            let replacement = centerline.map_match(&segment.points, obstacles);
            timing.map_matching += started.elapsed();
            if let Some(replacement) = replacement {
                log::debug!(
                    "Channel centerline: replaced {:.1} km grid zigzag with {:.1} km ({:.1} km on centerline)",
                    replacement.replaced_span_m / 1000.0,
                    replacement.replacement_span_m / 1000.0,
                    replacement.centerline_span_m / 1000.0,
                );
                segment.points = replacement.path;
                // The segment is now centerline-derived: `map_match` samples
                // its entry and exit anchors across the full span, leaving at
                // most a negligible unmatched sliver at either end. Without
                // this flag, `shorten_between_centerlines` reads the stale
                // `false` and shortcuts the segment as raw grid zigzag,
                // discarding the surveyed shape it was just matched to.
                segment.on_centerline = true;
            }
        }
        if config.cleanup
            && let Some(channels) = channels
        {
            let started = Instant::now();
            // A charted centerline is eased but never shortcut; a grid
            // staircase gets the full treatment, shortcutting included.
            segment.points = if segment.on_centerline {
                smooth_channel_path(&segment.points, obstacles, channels, corner_radius_m)
            } else {
                clean_channel_path(
                    &segment.points,
                    obstacles,
                    channels,
                    corner_radius_m,
                    tighten,
                )
            };
            timing.cleanup += started.elapsed();
        }
    }
    timing
}

#[derive(Default)]
pub(super) struct ChannelFinishTiming {
    pub(super) map_matching: Duration,
    pub(super) cleanup: Duration,
}

#[derive(Clone, Copy, Default)]
pub(super) struct OpenWaterTiming {
    pub(super) shortening: Duration,
    pub(super) tightening: Duration,
    pub(super) bezier_smoothing: Duration,
}

/// Shortens everything between centerlines, then re-rounds it.
///
/// Works on maximal runs rather than on display segments. A run is split for
/// display wherever it crosses a channel-zone boundary, and shortcutting one
/// piece at a time cannot cut across those joins, so a route that briefly
/// clips a channel retains a kink at every crossing. On one Chesapeake route
/// the longest in-between run spanned two display segments and 16 points;
/// taken whole it shortcuts to 2 points and 2.2 km less.
///
/// Centerline runs pass through untouched: their shape is surveyed, not an
/// artefact of the lattice.
pub(super) fn shorten_between_centerlines(
    segments: &[RouteSegment],
    obstacles: &ObstacleIndex,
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
            run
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
