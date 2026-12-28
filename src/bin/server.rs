//! HTTP routing service and MapLibre host.

#[path = "server/api.rs"]
mod api;
#[path = "server/state.rs"]
mod state;

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::Result;
use axum::{
    Json, Router,
    extract::{
        Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use clap::Parser;
use tower_http::{services::ServeDir, trace::TraceLayer};

use enc_routing::{
    AnySource, BBox, ChannelConfig, ChannelRates, ChartSource, GridConfig, LoadOptions,
    PlanningWorld, geojson,
    gpx::{self, DEFAULT_END_NAME, DEFAULT_START_NAME},
    limits::{
        AIR_DRAFT, CORNER_RADIUS_M, CORRIDOR, DEFAULT_CORRIDOR, DRAFT, GRID_CELL_M, MIN_LEG_M,
        SIMPLIFY, check_point, stop_label,
    },
    plan_waypoints, polyline_len,
    source::NO_CHARTS,
};

use api::{ApiError, BboxQuery, RouteRequest, check_distance, check_or_default, parse_bbox};
use state::AppState;

static NEXT_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Parser)]
#[command(name = "enc-routing-server", version)]
struct Args {
    /// PostGIS URL or GeoPackage path.
    #[arg(long, env = "DATABASE_URL")]
    source: String,

    /// Pin the served area to WEST,SOUTH,EAST,NORTH at startup.
    #[arg(long, allow_hyphen_values = true, value_parser = parse_bbox)]
    region: Option<BBox>,

    /// Grid margin as a fraction of direct route length.
    #[arg(long, default_value_t = DEFAULT_CORRIDOR)]
    corridor: f64,

    /// Longest allowed leg between two stops, in kilometres. Requests cannot
    /// override it.
    #[arg(long, default_value_t = 300.0)]
    max_distance_km: f64,

    /// Vessel draft in metres.
    #[arg(long, default_value_t = 1.5)]
    draft: f64,

    /// Default height above the waterline in metres, checked against bridges
    /// and overhead cables. Omitted: they are ignored.
    #[arg(long)]
    air_draft: Option<f64>,

    /// Address and port to listen on.
    #[arg(long, default_value = "0.0.0.0:3000")]
    listen: String,

    /// Directory served at `/` for the viewer.
    #[arg(long, default_value = "web")]
    static_dir: String,

    /// Directory served at `/data` for PMTiles.
    #[arg(long, default_value = "data")]
    tiles_dir: String,

    /// Log per-request timing at INFO instead of DEBUG.
    #[arg(long)]
    timing: bool,
}

async fn route(
    State(state): State<Arc<AppState>>,
    request: Result<Json<RouteRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = request?;
    let request_id = NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed);
    enc_routing::log_context::async_request_scope(
        request_id,
        route_for_request(state, request, request_id),
    )
    .await
}

async fn route_for_request(
    state: Arc<AppState>,
    request: RouteRequest,
    request_id: u64,
) -> Result<Response, ApiError> {
    let request_started = Instant::now();
    let stops: Vec<enc_routing::LonLat> = std::iter::once(request.start)
        .chain(request.waypoints.iter().flatten().copied())
        .chain(std::iter::once(request.destination))
        .collect();
    log::info!(
        "Route request: {:.5},{:.5} -> {:.5},{:.5}{}",
        request.start[0],
        request.start[1],
        request.destination[0],
        request.destination[1],
        if stops.len() > 2 {
            format!(" through {} waypoint(s)", stops.len() - 2)
        } else {
            String::new()
        },
    );
    for (index, point) in stops.iter().enumerate() {
        check_point(&stop_label(index, stops.len()), *point)?;
    }
    check_distance(&stops, state.max_distance_km)?;

    let corridor = check_or_default(&CORRIDOR, "corridor", request.corridor, state.corridor)?;
    let bbox = request_bbox(&state, &stops, corridor)?;
    let options = LoadOptions {
        draft_m: check_or_default(&DRAFT, "draft", request.draft, state.options.draft_m)?,
        air_draft_m: match request.air_draft {
            Some(value) => Some(AIR_DRAFT.check("air_draft", value)?),
            None => state.options.air_draft_m,
        },
    };
    let channel = channel_config(&request, &state);
    let grid = grid_config(&request, &state)?;
    let setup_elapsed = request_started.elapsed();

    let want_segments = request.segments.unwrap_or(false);
    let want_debug = request.debug.unwrap_or(false);
    let charts_started = Instant::now();
    if !state
        .source
        .has_charts(&bbox)
        .await
        .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
    {
        return Err(ApiError(StatusCode::NOT_FOUND, NO_CHARTS.to_string()));
    }
    let chart_lease = state.charts_for(&bbox, &options).await?;
    let charts_elapsed = charts_started.elapsed();
    let centerline_started = Instant::now();
    let centerline = if grid.centerline_nodes {
        let centerline_bbox = bbox.expanded(enc_routing::source::COVERAGE_MARGIN_DEG);
        match state.source.centerline_in_bbox(&centerline_bbox).await {
            Ok(Some(edges)) => {
                let centerline = enc_routing::CenterlineNetwork::new(edges);
                (!centerline.is_empty()).then(|| Arc::new(centerline))
            }
            Ok(None) => None,
            Err(error) => {
                log::warn!(
                    "Prebuilt channel centerline unavailable; searching the grid only: {error}"
                );
                None
            }
        }
    } else {
        None
    };
    let centerline_elapsed = centerline_started.elapsed();
    if let Some(centerline) = &centerline {
        log::info!(
            "Loaded prebuilt channel centerline: {} edges",
            centerline.edge_count()
        );
    }
    let (planned, debug, planner_elapsed, peak_bytes) = tokio::task::spawn_blocking(move || {
        let _request_scope = enc_routing::log_context::request_scope(request_id);
        if want_debug {
            enc_routing::debug::start_capture();
        }
        enc_routing::alloc::reset_peak();

        let world = PlanningWorld {
            bbox: &bbox,
            obstacles: &chart_lease.charts.obstacles,
            channels: Some(&chart_lease.charts.channels),
            centerline: centerline.as_deref(),
        };
        let planner_started = Instant::now();
        let waypoints = request.waypoints.unwrap_or_default();
        let result = plan_waypoints(
            request.start,
            &waypoints,
            request.destination,
            corridor,
            &world,
            &grid,
            &channel,
        );
        let planner_elapsed = planner_started.elapsed();
        let peak_bytes = enc_routing::alloc::peak_bytes();
        enc_routing::debug::memory(peak_bytes);
        let debug = enc_routing::debug::take_capture();
        let result = result.map(|route| {
            let gpx = gpx::route_file(
                &route.waypoints,
                request.name.as_deref(),
                request.start_name.as_deref().unwrap_or(DEFAULT_START_NAME),
                request.end_name.as_deref().unwrap_or(DEFAULT_END_NAME),
            );
            (route, gpx)
        });
        (result, debug, planner_elapsed, peak_bytes)
    })
    .await
    .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;

    match planned {
        Ok((route, gpx)) => {
            let output_started = Instant::now();
            let members = plotter_members(&gpx, &route.waypoints)?;
            let body = if want_segments {
                geojson::segments_with(&route.segments, &debug, &members)
            } else {
                geojson::line_string_with(&route.path, &debug, &members)
            };
            let output_elapsed = output_started.elapsed();
            log_route_breakdown(&route, request_started.elapsed());
            log_request_timing(
                grid.timing,
                &RequestTiming {
                    setup: setup_elapsed,
                    chart_access: chart_lease.access.label(),
                    chart_load: charts_elapsed,
                    centerline_load: centerline_elapsed,
                    planner: planner_elapsed,
                    response: output_elapsed,
                    total: request_started.elapsed(),
                    peak_bytes,
                },
            );
            Ok(([("content-type", "application/geo+json")], body).into_response())
        }
        Err(error) => {
            log::warn!(
                "Route request failed after {:.1?}: {error}",
                request_started.elapsed()
            );
            log_request_timing(
                grid.timing,
                &RequestTiming {
                    setup: setup_elapsed,
                    chart_access: chart_lease.access.label(),
                    chart_load: charts_elapsed,
                    centerline_load: centerline_elapsed,
                    planner: planner_elapsed,
                    response: Duration::ZERO,
                    total: request_started.elapsed(),
                    peak_bytes,
                },
            );
            Err(ApiError(plan_error_status(&error), error.to_string()))
        }
    }
}

/// The `gpx` and `waypoints` members of the route response.
fn plotter_members(gpx: &str, waypoints: &[enc_routing::LonLat]) -> Result<Vec<String>, ApiError> {
    let encode = |value: Result<String, serde_json::Error>| {
        value.map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
    };
    Ok(vec![
        format!(r#""gpx":{}"#, encode(serde_json::to_string(gpx))?),
        format!(
            r#""waypoints":{}"#,
            encode(serde_json::to_string(waypoints))?
        ),
    ])
}

/// The HTTP status for a `PlanError`. A failed leg uses the status of its
/// cause.
fn plan_error_status(error: &enc_routing::planner::PlanError) -> StatusCode {
    use enc_routing::planner::PlanError;
    match error {
        PlanError::Blocked { .. } | PlanError::Unreachable { .. } | PlanError::SamePoint { .. } => {
            StatusCode::BAD_REQUEST
        }
        PlanError::NoRoute { .. } | PlanError::Exhausted { .. } => StatusCode::NOT_FOUND,
        PlanError::Leg { source, .. } => plan_error_status(source),
    }
}

/// Wall-clock split of one request, for the timing summary.
struct RequestTiming<'a> {
    setup: Duration,
    chart_access: &'a str,
    chart_load: Duration,
    centerline_load: Duration,
    planner: Duration,
    response: Duration,
    total: Duration,
    peak_bytes: usize,
}

/// Logs the request timing, at INFO when `wanted`, else at DEBUG.
fn log_request_timing(wanted: bool, timing: &RequestTiming<'_>) {
    let level = if wanted {
        log::Level::Info
    } else {
        log::Level::Debug
    };
    log::log!(
        level,
        "Timing summary (request): total {:.1?}: setup {:.1?}; charts ({}) {:.1?}; centerline {:.1?}; planner {:.1?}; GeoJSON encoding {:.1?}; peak heap {:.1} MB",
        timing.total,
        timing.setup,
        timing.chart_access,
        timing.chart_load,
        timing.centerline_load,
        timing.planner,
        timing.response,
        timing.peak_bytes as f64 / 1e6,
    );
}

/// Logs the route summary. `elapsed` is the whole request time.
fn log_route_breakdown(route: &enc_routing::RouteResult, elapsed: Duration) {
    log::info!("Route planned in {elapsed:.1?}: {}", route.summary());

    // The path and the segments must have the same length.
    let finished_m = polyline_len(&route.path);
    let leg_m = route
        .segments
        .iter()
        .fold(0.0, |total, segment| total + polyline_len(&segment.points));
    if (finished_m - leg_m).abs() > 1.0 {
        log::warn!(
            "Route path and display segments disagree: {:.1} km stitched vs {:.1} km summed",
            finished_m / 1000.0,
            leg_m / 1000.0,
        );
    }
}

fn request_bbox(
    state: &AppState,
    stops: &[enc_routing::LonLat],
    corridor: f64,
) -> Result<BBox, ApiError> {
    let mut bbox = BBox::corridor_through(stops, corridor);
    if let Some(charts) = &state.pinned {
        bbox = bbox.clamped_to(&charts.bbox);
    }
    for (index, point) in stops.iter().enumerate() {
        if !bbox.contains(*point) {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "{} {point:?} is outside the served region",
                    stop_label(index, stops.len())
                ),
            ));
        }
    }
    Ok(bbox)
}

fn channel_config(request: &RouteRequest, state: &AppState) -> ChannelConfig {
    ChannelConfig {
        enabled: request.channels.unwrap_or(state.channel.enabled),
    }
}

fn grid_config(request: &RouteRequest, state: &AppState) -> Result<GridConfig, ApiError> {
    Ok(GridConfig {
        cell_size_m: check_or_default(
            &GRID_CELL_M,
            "grid_cell_m",
            request.grid_cell_m,
            state.grid.cell_size_m,
        )?,
        smooth: request.smooth.unwrap_or(state.grid.smooth),
        tighten: request.tighten.unwrap_or(state.grid.tighten),
        centerline_nodes: request
            .centerline_nodes
            .unwrap_or(state.grid.centerline_nodes),
        corner_radius_m: check_or_default(
            &CORNER_RADIUS_M,
            "corner_radius_m",
            request.corner_radius_m,
            state.grid.corner_radius_m,
        )?,
        channel_rates: request
            .channel_classes
            .map_or(state.grid.channel_rates, ChannelRates::select),
        simplify: check_or_default(&SIMPLIFY, "simplify", request.simplify, state.grid.simplify)?,
        min_leg_m: check_or_default(
            &MIN_LEG_M,
            "min_leg_m",
            request.min_leg_m,
            state.grid.min_leg_m,
        )?,
        ..state.grid
    })
}

/// Most edges in one `/centerline` response.
const MAX_CENTERLINE_EDGES: usize = 20_000;

/// Largest area of one `/centerline` request, in square degrees.
const MAX_CENTERLINE_AREA_DEG2: f64 = 4.0;

/// The channel centerlines in a map view, as GeoJSON. Returns whole components,
/// including edges outside the view.
async fn centerline_graph(
    State(state): State<Arc<AppState>>,
    query: Result<Query<BboxQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(query) = query?;
    let bbox = parse_bbox(&query.bbox).map_err(|error| ApiError(StatusCode::BAD_REQUEST, error))?;
    check_point("south-west", [bbox.min_x, bbox.min_y])?;
    check_point("north-east", [bbox.max_x, bbox.max_y])?;

    let area = (bbox.max_x - bbox.min_x) * (bbox.max_y - bbox.min_y);
    if !(0.0..=MAX_CENTERLINE_AREA_DEG2).contains(&area) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("view is {area:.1} deg2, limit is {MAX_CENTERLINE_AREA_DEG2}; zoom in"),
        ));
    }

    let edges = state
        .source
        .centerline_components_in_bbox(&bbox)
        .await
        .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .unwrap_or_default();
    let body = enc_routing::centerline_geojson(&edges, MAX_CENTERLINE_EDGES);

    Ok(([("content-type", "application/geo+json")], body).into_response())
}

async fn health() -> &'static str {
    "ok"
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    enc_routing::log_context::init_logger();

    DRAFT
        .check("--draft", args.draft)
        .and(CORRIDOR.check("--corridor", args.corridor))
        .and(
            args.air_draft
                .map_or(Ok(0.0), |value| AIR_DRAFT.check("--air-draft", value)),
        )
        .map_err(anyhow::Error::msg)?;

    let options = LoadOptions {
        draft_m: args.draft,
        air_draft_m: args.air_draft,
    };
    log::info!("Request default: {}", options.overhead_summary());
    let source = AnySource::open(&args.source).await?;
    let pinned = match &args.region {
        Some(region) => {
            let (width, height) = region.extent_km();
            log::info!("Pinned region: {width:.0} x {height:.0} km");
            Some(Arc::new(source.load(region, &options).await?))
        }
        None => {
            log::info!("Serving everything in the source; loading per request");
            None
        }
    };

    let state = Arc::new(AppState::new(
        source,
        options,
        args.corridor,
        pinned,
        GridConfig {
            timing: args.timing,
            ..GridConfig::default()
        },
        ChannelConfig::default(),
        args.max_distance_km,
    ));
    let app = Router::new()
        .route("/route", post(route))
        .route("/centerline", get(centerline_graph))
        .route("/health", get(health))
        .with_state(state)
        .nest_service("/data", ServeDir::new(&args.tiles_dir))
        .fallback_service(ServeDir::new(&args.static_dir))
        .layer(TraceLayer::new_for_http());

    let listener = tokio::net::TcpListener::bind(&args.listen).await?;
    log::info!(
        "Listening on {}: / from {}, /data from {}",
        args.listen,
        args.static_dir,
        args.tiles_dir,
    );
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omitted_fields_take_the_default() {
        let check = |requested| check_or_default(&CORRIDOR, "corridor", requested, 0.25);
        assert_eq!(check(None).unwrap(), 0.25);
        assert_eq!(check(Some(0.5)).unwrap(), 0.5);
        assert_eq!(check(Some(2.0)).unwrap_err().0, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn distance_within_limit_is_accepted() {
        assert!(check_distance(&[[-76.5, 39.2], [-76.4, 39.1]], 300.0).is_ok());
    }

    #[test]
    fn distance_beyond_limit_is_rejected() {
        // Baltimore to roughly mid-Atlantic, about 500 km, over a 300 km limit.
        assert!(check_distance(&[[-76.5, 39.2], [-70.0, 39.2]], 300.0).is_err());
    }

    #[test]
    fn distance_allows_many_legs_if_each_is_within_limit() {
        // Five legs of about 86 km each.
        let stops = [
            [-76.5, 39.2],
            [-75.5, 39.2],
            [-74.5, 39.2],
            [-73.5, 39.2],
            [-72.5, 39.2],
            [-71.5, 39.2],
        ];
        assert!(check_distance(&stops, 300.0).is_ok());
    }

    #[test]
    fn distance_rejects_one_long_leg_among_short_ones() {
        let stops = [[-76.5, 39.2], [-75.5, 39.2], [-69.5, 39.2]];
        assert!(check_distance(&stops, 300.0).is_err());
    }
}
