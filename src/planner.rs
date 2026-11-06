//! Grid search, channel-centerline replacement, and Bézier finishing.

mod finish;

use std::time::{Duration, Instant};

use crate::{
    CenterlineNetwork, LonLat,
    channel::{ChannelConfig, edge_sections},
    enc::{BBox, ChannelIndex, ObstacleIndex},
    geometry::{append_points, polyline_len},
    grid::{GridConfig, plan as plan_grid},
};
use finish::{replace_channel_zigzags, shorten_between_centerlines};

pub struct PlanningWorld<'a> {
    pub bbox: &'a BBox,
    pub obstacles: &'a ObstacleIndex,
    pub channels: Option<&'a ChannelIndex>,
    pub centerline: Option<&'a CenterlineNetwork>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SegmentSource {
    Channel(usize),
    GridWater(usize),
}

#[derive(Clone, Copy, Debug)]
pub enum Endpoint {
    Start,
    Destination,
}

#[derive(Clone, Debug)]
pub enum PlanError {
    Blocked {
        endpoint: Endpoint,
        point: LonLat,
        source: &'static str,
        depth: Option<(Option<f64>, Option<f64>)>,
    },
    Unreachable {
        endpoint: Endpoint,
        point: LonLat,
    },
    NoRoute {
        start: LonLat,
        destination: LonLat,
    },
    Exhausted {
        start: LonLat,
        destination: LonLat,
        width_km: f64,
        height_km: f64,
    },
    /// One leg of a multi-stop (`plan_waypoints`) route failed. `leg` is 1-indexed
    /// (leg 1 is start -> the first waypoint) so the message matches how a
    /// caller would count their own waypoints.
    Leg {
        leg: usize,
        legs: usize,
        source: Box<PlanError>,
    },
}

impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Endpoint::Start => write!(f, "start"),
            Endpoint::Destination => write!(f, "destination"),
        }
    }
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlanError::Blocked {
                endpoint,
                point,
                source,
                depth,
            } => {
                write!(
                    f,
                    "{endpoint} point [{:.6}, {:.6}] is inside a {source} obstacle",
                    point[0], point[1]
                )?;
                if let Some((min, max)) = depth {
                    write!(f, " (depth range {min:?}..{max:?})")?;
                }
                Ok(())
            }
            PlanError::Unreachable { endpoint, point } => write!(
                f,
                "{endpoint} point [{:.6}, {:.6}] has no safe cell or channel to attach to",
                point[0], point[1]
            ),
            PlanError::NoRoute { .. } => {
                write!(
                    f,
                    "route search reached the destination but failed to reconstruct a path"
                )
            }
            PlanError::Exhausted {
                width_km,
                height_km,
                ..
            } => {
                write!(
                    f,
                    "no route found within a {width_km:.0} x {height_km:.0} km search area, try a larger corridor"
                )
            }
            PlanError::Leg { leg, legs, source } => {
                write!(f, "leg {leg} of {legs}: {source}")
            }
        }
    }
}

impl SegmentSource {
    pub fn label(&self) -> String {
        match self {
            Self::Channel(number) => format!("channel-{number}"),
            Self::GridWater(number) => format!("grid-water-{number}"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct RouteSegment {
    pub source: SegmentSource,
    pub points: Vec<LonLat>,
    /// This run came off a charted centerline. Finishing leaves it alone:
    /// shortcutting would cut the corners the survey recorded, and rounding
    /// would pull the route off the centre of the channel.
    pub on_centerline: bool,
}

impl RouteSegment {
    pub fn label(&self) -> String {
        match self.source {
            SegmentSource::Channel(number) => format!("Channel {number}"),
            SegmentSource::GridWater(number) => format!("Open water {number}"),
        }
    }
}

#[derive(Clone)]
pub struct RouteResult {
    pub path: Vec<LonLat>,
    pub segments: Vec<RouteSegment>,
    pub timing: RouteTiming,
}

impl RouteResult {
    /// The one line worth logging at INFO about a finished route. Binaries own
    /// their INFO output, so both print this rather than wording it twice.
    pub fn summary(&self) -> String {
        let channels = self
            .segments
            .iter()
            .filter(|segment| matches!(segment.source, SegmentSource::Channel(_)));
        let channel_count = channels.clone().count();
        let channel_m = channels.fold(0.0, |total, segment| total + polyline_len(&segment.points));
        format!(
            "{:.1} km, {} points, {:.1} km across {} channel section(s), {} display segment(s)",
            polyline_len(&self.path) / 1000.0,
            self.path.len(),
            channel_m / 1000.0,
            channel_count,
            self.segments.len(),
        )
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RouteTiming {
    pub grid_layout: Duration,
    pub endpoint_attachment: Duration,
    pub grid_search: Duration,
    pub channel_split: Duration,
    pub map_matching: Duration,
    pub channel_cleanup: Duration,
    pub open_water_shortening: Duration,
    pub open_water_tightening: Duration,
    pub bezier_smoothing: Duration,
    pub stitch: Duration,
    pub total: Duration,
}

pub struct PlanRequest<'world, 'data> {
    pub start: LonLat,
    pub destination: LonLat,
    pub world: &'world PlanningWorld<'data>,
    pub grid_config: &'world GridConfig,
    pub channel_config: &'world ChannelConfig,
}

pub fn plan(request: PlanRequest<'_, '_>) -> Result<RouteResult, PlanError> {
    let started = Instant::now();
    crate::debug::bbox("grid_bounds", request.world.bbox);
    let channels = request
        .channel_config
        .enabled
        .then_some(request.world.channels)
        .flatten();

    let searched = plan_grid(
        request.start,
        request.destination,
        request.world.bbox,
        request.world.obstacles,
        channels,
        request.world.centerline,
        request.grid_config,
    )?;
    let split_started = Instant::now();
    let mut segments = split_segments(&searched.path, &searched.centerline, channels);
    let channel_split = split_started.elapsed();

    let channel_finish = replace_channel_zigzags(
        &mut segments,
        request.channel_config,
        if request.grid_config.smooth {
            request.grid_config.corner_radius_m
        } else {
            0.0
        },
        request.grid_config.tighten,
        channels,
        request.world.centerline,
        request.world.obstacles,
    );

    // Shortening changes the geometry, so the display split is recomputed from
    // the result rather than carried over from before it.
    let (shortened, from_centerline, water_finish) =
        shorten_between_centerlines(&segments, request.world.obstacles, request.grid_config);
    let stitch_started = Instant::now();
    let segments = split_segments(&shortened, &from_centerline, channels);
    let path = stitch(&segments);
    let stitch = stitch_started.elapsed();

    let timing = RouteTiming {
        grid_layout: searched.timing.layout,
        endpoint_attachment: searched.timing.endpoint_attachment,
        grid_search: searched.timing.search,
        channel_split,
        map_matching: channel_finish.map_matching,
        channel_cleanup: channel_finish.cleanup,
        open_water_shortening: water_finish.shortening,
        open_water_tightening: water_finish.tightening,
        bezier_smoothing: water_finish.bezier_smoothing,
        stitch,
        total: started.elapsed(),
    };

    let result = RouteResult {
        path,
        segments,
        timing,
    };
    log_timing_summary(&result.timing, &searched, request.grid_config.timing);

    Ok(result)
}

/// Plans a route through an ordered sequence of required stops: `start`,
/// then each of `waypoints` in order, then `destination`. Legs don't
/// interact: each one's search keeps its own start and destination fixed at
/// the exact input coordinate (see `node_point` in `grid::search`), and
/// finishing (shortening/smoothing) never moves a leg's endpoint, so two legs
/// sharing a waypoint always meet at the identical `LonLat` regardless of
/// what order or how many at once they're computed in. That's what makes it
/// sound to plan every leg concurrently, one OS thread each, via
/// `std::thread::scope`; only merging the results back together (segment
/// renumbering, timing totals, `stitch`'s point-level dedupe at each join)
/// has to happen in order, afterward.
///
/// `world.bbox` is treated as the outer region whose obstacles/channels/
/// centerline were loaded, not the search area itself: each leg gets its own
/// `BBox::corridor(leg_start, leg_destination, corridor)`, clamped inside
/// `world.bbox`. Without this, a route with waypoints spread far apart
/// would have every leg's coarse grid search span the whole route instead of
/// just that leg.
pub fn plan_waypoints(
    start: LonLat,
    waypoints: &[LonLat],
    destination: LonLat,
    corridor: f64,
    world: &PlanningWorld<'_>,
    grid_config: &GridConfig,
    channel_config: &ChannelConfig,
) -> Result<RouteResult, PlanError> {
    let stops: Vec<LonLat> = std::iter::once(start)
        .chain(waypoints.iter().copied())
        .chain(std::iter::once(destination))
        .collect();
    let legs = stops.len() - 1;

    // Computed up front so the bboxes outlive the scoped threads below that
    // borrow them (each leg needs its own; see the doc comment above).
    let leg_bboxes: Vec<BBox> = stops
        .windows(2)
        .map(|pair| BBox::corridor(pair[0], pair[1], corridor).clamped_to(world.bbox))
        .collect();

    // Debug capture (`debug::start_capture`/`take_capture`, used by the
    // server to return search geometry alongside the route) is thread-local,
    // so a leg running on its own thread wouldn't be seen by the
    // orchestrating thread's capture buffer otherwise. Each leg opens its
    // own capture if the orchestrating thread has one open, and hands its
    // features back to be merged in afterward.
    let was_capturing = crate::debug::capturing();
    // The `[route-N]` log tag is thread-local as well, so each leg re-applies
    // the orchestrating thread's request ID.
    let request_id = crate::log_context::current_request_id();

    // One thread per leg. `thread::scope` blocks until every spawned thread
    // finishes, which is what lets these closures borrow `world`/
    // `grid_config`/`channel_config`/`leg_bboxes` directly instead of
    // cloning or wrapping them in `Arc`. Each thread resets and reads its
    // own (always-fresh) allocator peak alongside its `plan()` call, since
    // peak tracking is thread-local and wouldn't otherwise see work done
    // off the orchestrating thread.
    let mut leg_results: Vec<(Result<RouteResult, PlanError>, usize, Vec<String>)> =
        std::thread::scope(|scope| {
            let handles: Vec<_> = stops
                .windows(2)
                .zip(&leg_bboxes)
                .map(|(pair, leg_bbox)| {
                    scope.spawn(move || {
                        let _request_scope = request_id.map(crate::log_context::request_scope);
                        let leg_world = PlanningWorld {
                            bbox: leg_bbox,
                            obstacles: world.obstacles,
                            channels: world.channels,
                            centerline: world.centerline,
                        };
                        crate::alloc::reset_peak();
                        if was_capturing {
                            crate::debug::start_capture();
                        }
                        let result = plan(PlanRequest {
                            start: pair[0],
                            destination: pair[1],
                            world: &leg_world,
                            grid_config,
                            channel_config,
                        });
                        let features = if was_capturing {
                            crate::debug::take_capture()
                        } else {
                            Vec::new()
                        };
                        (result, crate::alloc::peak_bytes(), features)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("leg thread panicked"))
                .collect()
        });

    // Fold every leg's peak into the orchestrating thread's own tracker
    // before the merge below, so a request that ultimately fails on one leg
    // still reports what the other, already-finished legs actually used.
    // Same reasoning for re-merging each leg's captured debug features here.
    let total_leg_peak: usize = leg_results.iter().map(|(_, peak, _)| *peak).sum();
    crate::alloc::add_external_peak(total_leg_peak);
    for (_, _, features) in &mut leg_results {
        crate::debug::extend_capture(std::mem::take(features));
    }

    let mut path = Vec::new();
    let mut segments = Vec::new();
    let mut timing = RouteTiming::default();
    let mut channel_offset = 0;
    let mut water_offset = 0;

    for (leg_index, (leg_result, _peak, _features)) in leg_results.into_iter().enumerate() {
        let leg = leg_result.map_err(|error| PlanError::Leg {
            leg: leg_index + 1,
            legs,
            source: Box::new(error),
        })?;

        append_points(&mut path, &leg.path);

        let mut leg_channel_count = 0;
        let mut leg_water_count = 0;
        for mut segment in leg.segments {
            segment.source = match segment.source {
                SegmentSource::Channel(number) => {
                    leg_channel_count = leg_channel_count.max(number);
                    SegmentSource::Channel(number + channel_offset)
                }
                SegmentSource::GridWater(number) => {
                    leg_water_count = leg_water_count.max(number);
                    SegmentSource::GridWater(number + water_offset)
                }
            };
            segments.push(segment);
        }
        channel_offset += leg_channel_count;
        water_offset += leg_water_count;

        timing.grid_layout += leg.timing.grid_layout;
        timing.endpoint_attachment += leg.timing.endpoint_attachment;
        timing.grid_search += leg.timing.grid_search;
        timing.channel_split += leg.timing.channel_split;
        timing.map_matching += leg.timing.map_matching;
        timing.channel_cleanup += leg.timing.channel_cleanup;
        timing.open_water_shortening += leg.timing.open_water_shortening;
        timing.open_water_tightening += leg.timing.open_water_tightening;
        timing.bezier_smoothing += leg.timing.bezier_smoothing;
        timing.stitch += leg.timing.stitch;
        timing.total += leg.timing.total;
    }

    Ok(RouteResult {
        path,
        segments,
        timing,
    })
}

/// Mean cost of one check, or zero when none ran.
fn per_check(total: Duration, checks: usize) -> Duration {
    u32::try_from(checks)
        .ok()
        .and_then(|checks| total.checked_div(checks))
        .unwrap_or(Duration::ZERO)
}

/// Emits the timing breakdown at INFO when the caller asked for timing, and at
/// DEBUG otherwise, so it is always recoverable without ever being forced on.
fn log_timing_summary(timing: &RouteTiming, grid: &crate::grid::GridRoute, wanted: bool) {
    let level = if wanted {
        log::Level::Info
    } else {
        log::Level::Debug
    };
    if !log::log_enabled!(level) {
        return;
    }

    // Classification and clearance happen inside the A* loop, so they are
    // reported as a breakdown of it rather than alongside. Per-check averages
    // are included because the rate, not the total, says which test is slow.
    log::log!(
        level,
        "Timing summary (planner): A* loop {:.1?} across {} pass(es), of which obstacle tests {:.1?} over {} cells ({:.1?} each), channel tests {:.1?} over {} cells ({:.1?} each), grid-edge clearance {:.1?} over {} checks ({:.1?} each), channel-edge tests {:.1?} over {} edges ({:.1?} each); plus layout {:.1?} and endpoint links {:.1?}",
        timing.grid_search,
        grid.passes.len(),
        grid.timing.obstacle_classification,
        grid.timing.obstacle_checks,
        per_check(
            grid.timing.obstacle_classification,
            grid.timing.obstacle_checks
        ),
        grid.timing.channel_classification,
        grid.timing.channel_checks,
        per_check(
            grid.timing.channel_classification,
            grid.timing.channel_checks
        ),
        grid.timing.edge_clearance,
        grid.timing.edge_checks,
        per_check(grid.timing.edge_clearance, grid.timing.edge_checks),
        grid.timing.channel_edge,
        grid.timing.channel_edge_checks,
        per_check(grid.timing.channel_edge, grid.timing.channel_edge_checks),
        timing.grid_layout,
        timing.endpoint_attachment,
    );
    for pass in &grid.passes {
        log::log!(
            level,
            "Timing summary (planner): {} A* loop {:.1?} ({} × {} cells at {:.0}m; {} expanded), of which obstacle tests {:.1?} over {} cells ({:.1?} each), channel tests {:.1?} over {} cells ({:.1?} each), channel-edge tests {:.1?} over {} edges ({:.1?} each)",
            pass.name,
            pass.timing.search,
            pass.columns,
            pass.rows,
            pass.cell_size_m,
            pass.expanded_cells,
            pass.timing.obstacle_classification,
            pass.timing.obstacle_checks,
            per_check(
                pass.timing.obstacle_classification,
                pass.timing.obstacle_checks
            ),
            pass.timing.channel_classification,
            pass.timing.channel_checks,
            per_check(
                pass.timing.channel_classification,
                pass.timing.channel_checks
            ),
            pass.timing.channel_edge,
            pass.timing.channel_edge_checks,
            per_check(pass.timing.channel_edge, pass.timing.channel_edge_checks),
        );
    }
    log::log!(
        level,
        "Timing summary (planner): path split {:.1?}; channel map matching {:.1?}; channel cleanup {:.1?}; open-water shortcutting {:.1?}; open-water tightening {:.1?}; Bézier smoothing {:.1?}; stitch {:.1?}; planner total {:.1?}",
        timing.channel_split,
        timing.map_matching,
        timing.channel_cleanup,
        timing.open_water_shortening,
        timing.open_water_tightening,
        timing.bezier_smoothing,
        timing.stitch,
        timing.total,
    );
}

fn split_segments(
    path: &[LonLat],
    centerline: &[bool],
    channels: Option<&ChannelIndex>,
) -> Vec<RouteSegment> {
    let Some(channels) = channels else {
        return vec![RouteSegment {
            source: SegmentSource::GridWater(1),
            points: path.to_vec(),
            on_centerline: false,
        }];
    };
    if path.len() < 2 {
        return Vec::new();
    }

    let mut result: Vec<RouteSegment> = Vec::new();
    let mut channel_number = 0usize;
    let mut water_number = 0usize;
    for (index, edge) in path.windows(2).enumerate() {
        // Only an edge with a centerline vertex at both ends is centerline
        // geometry; the connector leading onto one is not.
        let on_centerline = centerline
            .get(index)
            .zip(centerline.get(index + 1))
            .is_some_and(|(from, to)| *from && *to);
        for section in edge_sections(channels, edge[0], edge[1]) {
            let continues = result.last().is_some_and(|segment| {
                segment.on_centerline == on_centerline
                    && matches!(
                        (&segment.source, section.in_channel),
                        (SegmentSource::Channel(_), true) | (SegmentSource::GridWater(_), false)
                    )
            });
            if continues {
                result
                    .last_mut()
                    .expect("segment exists")
                    .points
                    .push(section.end);
                continue;
            }
            let source = if section.in_channel {
                channel_number += 1;
                SegmentSource::Channel(channel_number)
            } else {
                water_number += 1;
                SegmentSource::GridWater(water_number)
            };
            result.push(RouteSegment {
                source,
                points: vec![section.start, section.end],
                on_centerline,
            });
        }
    }
    result
}

fn stitch(segments: &[RouteSegment]) -> Vec<LonLat> {
    let mut path = Vec::new();
    for segment in segments {
        append_points(&mut path, &segment.points);
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    use geo::polygon;

    use crate::test_support::{channel_index, obstacle_index};
    use crate::{channel::ChannelConfig, grid::GridConfig};

    const A: LonLat = [0.0, 0.0];
    const B: LonLat = [0.01, 0.0];

    #[test]
    fn a_clear_route_without_channel_guidance_is_grid_water() {
        let obstacles = obstacle_index(Vec::new());
        let bbox = BBox {
            min_x: -0.01,
            min_y: -0.01,
            max_x: 0.02,
            max_y: 0.01,
        };
        let world = PlanningWorld {
            bbox: &bbox,
            obstacles: &obstacles,
            channels: None,
            centerline: None,
        };

        let config = ChannelConfig::default();
        let result = plan(PlanRequest {
            start: A,
            destination: B,
            world: &world,
            grid_config: &GridConfig::default(),
            channel_config: &config,
        })
        .expect("the grid should route clear water");

        assert_eq!(result.path.first(), Some(&A));
        assert_eq!(result.path.last(), Some(&B));
        assert!(matches!(
            result.segments.as_slice(),
            [RouteSegment {
                source: SegmentSource::GridWater(1),
                ..
            }]
        ));
    }

    #[test]
    fn plan_waypoints_passes_through_every_stop_in_order() {
        let obstacles = obstacle_index(Vec::new());
        let bbox = BBox {
            min_x: -0.01,
            min_y: -0.01,
            max_x: 0.02,
            max_y: 0.01,
        };
        let world = PlanningWorld {
            bbox: &bbox,
            obstacles: &obstacles,
            channels: None,
            centerline: None,
        };
        const WAYPOINT: LonLat = [0.005, 0.0];

        let config = ChannelConfig::default();
        let result = plan_waypoints(
            A,
            &[WAYPOINT],
            B,
            0.25,
            &world,
            &GridConfig::default(),
            &config,
        )
        .expect("the grid should route clear water through the waypoint");

        assert_eq!(result.path.first(), Some(&A));
        assert_eq!(result.path.last(), Some(&B));
        assert_eq!(
            result
                .path
                .iter()
                .filter(|&&point| point == WAYPOINT)
                .count(),
            1,
            "the shared waypoint should appear once, not duplicated at the leg join"
        );
    }

    #[test]
    fn plan_waypoints_with_no_stops_matches_plan() {
        let obstacles = obstacle_index(Vec::new());
        let bbox = BBox {
            min_x: -0.01,
            min_y: -0.01,
            max_x: 0.02,
            max_y: 0.01,
        };
        let world = PlanningWorld {
            bbox: &bbox,
            obstacles: &obstacles,
            channels: None,
            centerline: None,
        };
        let config = ChannelConfig::default();

        let direct = plan(PlanRequest {
            start: A,
            destination: B,
            world: &world,
            grid_config: &GridConfig::default(),
            channel_config: &config,
        })
        .expect("direct route");
        let routed = plan_waypoints(A, &[], B, 0.25, &world, &GridConfig::default(), &config)
            .expect("zero-waypoint route");

        assert_points(&routed.path, &direct.path);
    }

    #[test]
    fn display_segments_follow_channel_coverage_not_component_ids() {
        let index = channel_index(vec![polygon![
            (x: 0.003, y: -0.001),
            (x: 0.007, y: -0.001),
            (x: 0.007, y:  0.001),
            (x: 0.003, y:  0.001),
            (x: 0.003, y: -0.001),
        ]]);
        let path = vec![[0.0, 0.0], [0.01, 0.0]];

        let segments = split_segments(&path, &[false; 2], Some(&index));

        assert!(matches!(segments[0].source, SegmentSource::GridWater(1)));
        assert!(matches!(segments[1].source, SegmentSource::Channel(1)));
        assert!(matches!(segments[2].source, SegmentSource::GridWater(2)));
        assert_points(&segments[0].points, &[[0.0, 0.0], [0.003, 0.0]]);
        assert_points(&segments[1].points, &[[0.003, 0.0], [0.007, 0.0]]);
        assert_points(&segments[2].points, &[[0.007, 0.0], [0.01, 0.0]]);
    }

    fn assert_points(got: &[LonLat], want: &[LonLat]) {
        assert_eq!(got.len(), want.len());
        for (got, want) in got.iter().zip(want) {
            assert!((got[0] - want[0]).abs() < 1e-12, "{got:?} vs {want:?}");
            assert!((got[1] - want[1]).abs() < 1e-12, "{got:?} vs {want:?}");
        }
    }
}
