//! HTTP request types and validation.

use axum::{
    Json,
    extract::rejection::{JsonRejection, QueryRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use enc_routing::{
    BBox, LonLat, haversine_m,
    limits::{Range, stop_label},
};
use serde::{Deserialize, Serialize};

/// Parses `WEST,SOUTH,EAST,NORTH`.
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
    /// Height above the waterline in metres. Omitted: the server's
    /// default. With neither, bridges and overhead cables are ignored.
    pub air_draft: Option<f64>,
    pub corridor: Option<f64>,

    pub channels: Option<bool>,
    /// Price channels by class. false: every channel at 0.20.
    pub channel_classes: Option<bool>,
    pub grid_cell_m: Option<f64>,
    pub smooth: Option<bool>,
    pub tighten: Option<bool>,
    pub corner_radius_m: Option<f64>,
    pub centerline_nodes: Option<bool>,
    /// Waypoints: a straight leg may cost this fraction more.
    pub simplify: Option<f64>,
    /// Waypoints: preferred shortest leg, in metres.
    pub min_leg_m: Option<f64>,

    /// Route name for the GPX file.
    pub name: Option<String>,
    /// Name of the first waypoint. Default START.
    pub start_name: Option<String>,
    /// Name of the last waypoint. Default END.
    pub end_name: Option<String>,

    pub segments: Option<bool>,
    pub debug: Option<bool>,
}

#[derive(Deserialize)]
pub(crate) struct BboxQuery {
    /// WEST,SOUTH,EAST,NORTH
    pub bbox: String,
}

/// The requested value if it is inside `range`, or `default` when omitted.
pub(crate) fn check_or_default(
    range: &Range,
    name: &str,
    requested: Option<f64>,
    default: f64,
) -> Result<f64, ApiError> {
    requested.map_or(Ok(default), |value| Ok(range.check(name, value)?))
}

/// Rejects a request when any leg between two stops is longer than `max_km`.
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

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

#[derive(Debug)]
pub(crate) struct ApiError(pub StatusCode, pub String);

/// A message about an invalid setting.
impl From<String> for ApiError {
    fn from(message: String) -> Self {
        Self(StatusCode::BAD_REQUEST, message)
    }
}

/// A request body that cannot be read.
impl From<JsonRejection> for ApiError {
    fn from(rejection: JsonRejection) -> Self {
        Self(rejection.status(), rejection.body_text())
    }
}

/// A query string that cannot be read.
impl From<QueryRejection> for ApiError {
    fn from(rejection: QueryRejection) -> Self {
        Self(rejection.status(), rejection.body_text())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(ErrorBody { error: self.1 })).into_response()
    }
}
