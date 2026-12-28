//! Maritime route planning over ENC data.

pub mod alloc;
pub mod centerline;
pub mod channel;
pub mod channel_class;
pub mod debug;
pub mod enc;
pub mod geojson;
pub mod geometry;
pub mod gpx;
pub mod grid;
pub mod limits;
pub mod log_context;
pub mod planner;
pub mod smooth;
pub mod source;

#[cfg(test)]
mod test_support;

pub use centerline::{
    CenterlineEdge, CenterlineNetwork, LabeledCenterlineEdge, NodeLink,
    to_geojson as centerline_geojson,
};
pub use channel::ChannelConfig;
pub use channel_class::{ChannelClass, ChannelRates};
pub use enc::BBox;
pub use geometry::{LonLat, haversine_m, polyline_len};
pub use grid::GridConfig;
pub use planner::{
    PlanError, PlanRequest, PlanningWorld, RouteResult, RouteSegment, RouteTiming, SegmentSource,
    plan, plan_waypoints,
};
pub use source::{AnySource, ChartSource, Charts, LoadOptions};
