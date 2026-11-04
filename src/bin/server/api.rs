//! HTTP request types and validation.

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use enc_routing::{BBox, LonLat, grid::MIN_CELL_SIZE_M, haversine_m};
use serde::{Deserialize, Serialize};

/// Parses the `--region` argument: `WEST,SOUTH,EAST,NORTH`.
pub(crate) fn parse_bbox(text: &str) -> Result<BBox, String> {
    let values: Vec<f64> = text
        .split(',')
        .map(|part| {
            part.trim()
                .parse::<f64>()
                .map_err(|_| format!("bad number in `{text}`"))
        })
        .collect::<Result<_, _>>()?;
    match values.as_slice() {
        [west, south, east, north] => Ok(BBox {
            min_x: *west,
            min_y: *south,
            max_x: *east,
            max_y: *north,
        }),
        _ => Err("expected WEST,SOUTH,EAST,NORTH".into()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RouteRequest {
    pub start: LonLat,
    pub destination: LonLat,
    /// Required intermediate stops, in order, between `start` and `destination`.
    pub waypoints: Option<Vec<LonLat>>,

    pub draft: Option<f64>,
    pub corridor: Option<f64>,

    pub channels: Option<bool>,
    pub channel_cleanup: Option<bool>,
    pub grid_cell_m: Option<f64>,
    pub smooth: Option<bool>,
    pub tighten: Option<bool>,
    pub corner_radius_m: Option<f64>,
    pub centerline_nodes: Option<bool>,

    pub segments: Option<bool>,
    pub debug: Option<bool>,
}

#[derive(Deserialize)]
pub(crate) struct BboxQuery {
    /// WEST,SOUTH,EAST,NORTH
    pub bbox: String,
}

/// An inclusive range an optional request field must fall inside.
pub(crate) struct Range {
    pub low: f64,
    pub high: f64,
}

impl Range {
    pub(crate) fn check(
        &self,
        name: &str,
        requested: Option<f64>,
        default: f64,
    ) -> Result<f64, ApiError> {
        let Some(value) = requested else {
            return Ok(default);
        };
        if !value.is_finite() || value < self.low || value > self.high {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "{name} must be between {} and {}, got {value}",
                    self.low, self.high
                ),
            ));
        }
        Ok(value)
    }
}

pub(crate) const DRAFT: Range = Range {
    low: 0.1,
    high: 30.0,
};
pub(crate) const CORRIDOR: Range = Range {
    low: 0.05,
    high: 1.0,
};
pub(crate) const GRID_CELL_M: Range = Range {
    low: MIN_CELL_SIZE_M,
    high: 500.0,
};
pub(crate) const CORNER_RADIUS_M: Range = Range {
    low: 0.0,
    high: 2_000.0,
};

pub(crate) fn check_point(label: &str, point: LonLat) -> Result<(), ApiError> {
    let valid = point[0].is_finite()
        && point[1].is_finite()
        && (-180.0..=180.0).contains(&point[0])
        && (-90.0..=90.0).contains(&point[1]);
    if valid {
        Ok(())
    } else {
        Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("{label} {point:?} is not a valid lon,lat"),
        ))
    }
}

/// Rejects a request if any single leg (start -> first waypoint, waypoint ->
/// waypoint, ..., last waypoint -> destination) exceeds the server's
/// configured ceiling. Unlike `corridor`/`draft`, this limit is not
/// client-overridable. Legs run independently and in parallel, so the limit
/// is per-leg rather than a summed total: a route may have as many
/// waypoints as it likes as long as no single hop is too long.
pub(crate) fn check_distance(stops: &[LonLat], max_km: f64) -> Result<(), ApiError> {
    for (index, pair) in stops.windows(2).enumerate() {
        let distance_km = haversine_m(&pair[0], &pair[1]) / 1000.0;
        if distance_km > max_km {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "leg {} ({} to {}) is {distance_km:.1} km, over the {max_km} km limit",
                    index + 1,
                    stop_label(index, stops.len()),
                    stop_label(index + 1, stops.len()),
                ),
            ));
        }
    }
    Ok(())
}

/// A human label for one stop in a sequence, for error messages: `"start"`,
/// `"destination"`, or `"waypoint N"` (1-indexed among the waypoints) for
/// anything between.
pub(crate) fn stop_label(index: usize, total: usize) -> String {
    if index == 0 {
        "start".to_string()
    } else if index == total - 1 {
        "destination".to_string()
    } else {
        format!("waypoint {index}")
    }
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

#[derive(Debug)]
pub(crate) struct ApiError(pub StatusCode, pub String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(ErrorBody { error: self.1 })).into_response()
    }
}
