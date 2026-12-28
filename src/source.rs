//! Chart-data sources.

use anyhow::Result;
use geo::Geometry;
use geozero::wkb::{self, FromWkb};

use crate::{
    CenterlineEdge, LabeledCenterlineEdge,
    channel_class::ChannelClass,
    enc::{BBox, ChannelIndex, ObstacleIndex},
};

#[cfg(feature = "postgres")]
pub mod postgres;

#[cfg(feature = "snapshot")]
pub mod snapshot;

#[cfg(feature = "postgres")]
pub use postgres::PostgisSource;

#[cfg(feature = "snapshot")]
pub use snapshot::SnapshotSource;

/// Chart data is loaded this far past the search area on every side.
pub const COVERAGE_MARGIN_DEG: f64 = 0.05;

/// The error for a search area without chart data.
pub const NO_CHARTS: &str =
    "no chart data in the search area; check that the coordinates are longitude,latitude";

pub struct Charts {
    pub bbox: BBox,
    pub obstacles: ObstacleIndex,
    pub channels: ChannelIndex,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoadOptions {
    pub draft_m: f64,
    /// Height above the waterline. Bridges and overhead cables lower than this
    /// are obstacles. `None`: they are ignored.
    pub air_draft_m: Option<f64>,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            draft_m: 1.5,
            air_draft_m: None,
        }
    }
}

impl LoadOptions {
    /// The bridge and cable rule in use, for the log.
    pub fn overhead_summary(&self) -> String {
        match self.air_draft_m {
            Some(air_draft_m) => {
                format!("Air draft {air_draft_m} m: lower bridges and overhead cables are blocked")
            }
            None => "No air draft set: bridges and overhead cables are ignored".to_string(),
        }
    }
}

/// The obstacle source label for an `overhead_merged` row's `kind`.
#[cfg_attr(not(any(feature = "postgres", feature = "snapshot")), allow(dead_code))]
fn overhead_source(kind: Option<&str>) -> &'static str {
    match kind {
        Some("cblohd") => "cblohd",
        Some("pipohd") => "pipohd",
        _ => "bridge",
    }
}

#[allow(async_fn_in_trait)]
pub trait ChartSource {
    async fn load(&self, bbox: &BBox, options: &LoadOptions) -> Result<Charts>;
}

pub enum AnySource {
    #[cfg(feature = "postgres")]
    Postgres(PostgisSource),
    #[cfg(feature = "snapshot")]
    Snapshot(SnapshotSource),
}

impl AnySource {
    pub async fn open(spec: &str) -> Result<Self> {
        let is_url = spec.starts_with("postgres://") || spec.starts_with("postgresql://");

        if is_url {
            #[cfg(feature = "postgres")]
            return Ok(Self::Postgres(PostgisSource::connect(spec).await?));
            #[cfg(not(feature = "postgres"))]
            anyhow::bail!("built without the `postgres` feature; pass a snapshot file");
        }

        #[cfg(feature = "snapshot")]
        return Ok(Self::Snapshot(SnapshotSource::open(spec).await?));
        #[cfg(not(feature = "snapshot"))]
        anyhow::bail!("built without the `snapshot` feature; pass a postgres:// URL");
    }

    /// Whether any land or depth area is charted in `bbox`.
    pub async fn has_charts(&self, bbox: &BBox) -> Result<bool> {
        match self {
            #[cfg(feature = "postgres")]
            Self::Postgres(source) => source.has_charts(bbox).await,
            #[cfg(feature = "snapshot")]
            Self::Snapshot(source) => source.has_charts(bbox).await,
        }
    }

    /// Prebuilt channel centerlines covering `bbox`, each edge with the class
    /// of its channel, or `None` from a source that cannot carry them.
    pub async fn centerline_in_bbox(
        &self,
        bbox: &BBox,
    ) -> Result<Option<Vec<(CenterlineEdge, ChannelClass)>>> {
        match self {
            #[cfg(feature = "postgres")]
            Self::Postgres(source) => source.centerline_in_bbox(bbox).await.map(Some),
            #[cfg(feature = "snapshot")]
            Self::Snapshot(source) => source.centerline_in_bbox(bbox).await.map(Some),
        }
    }

    /// Whole prebuilt channel-centerline components touching `bbox`, each edge
    /// carrying its database `component` label, or `None` from a source that
    /// cannot carry them.
    pub async fn centerline_components_in_bbox(
        &self,
        bbox: &BBox,
    ) -> Result<Option<Vec<LabeledCenterlineEdge>>> {
        match self {
            #[cfg(feature = "postgres")]
            Self::Postgres(source) => source.centerline_components_in_bbox(bbox).await.map(Some),
            #[cfg(feature = "snapshot")]
            Self::Snapshot(source) => source.centerline_components_in_bbox(bbox).await.map(Some),
        }
    }
}

/// Splits a WKB LineString into two-point edges. Empty for anything else.
#[cfg_attr(not(any(feature = "postgres", feature = "snapshot")), allow(dead_code))]
fn decode_centerline_edge(wkb_bytes: &[u8]) -> Vec<CenterlineEdge> {
    let mut cursor = std::io::Cursor::new(wkb_bytes);
    let Ok(geometry) = Geometry::from_wkb(&mut cursor, wkb::WkbDialect::Wkb) else {
        return Vec::new();
    };
    let Geometry::LineString(line) = geometry else {
        return Vec::new();
    };
    line.0
        .windows(2)
        .map(|segment| [[segment[0].x, segment[0].y], [segment[1].x, segment[1].y]])
        .collect()
}

impl ChartSource for AnySource {
    async fn load(&self, bbox: &BBox, options: &LoadOptions) -> Result<Charts> {
        match self {
            #[cfg(feature = "postgres")]
            Self::Postgres(source) => source.load(bbox, options).await,
            #[cfg(feature = "snapshot")]
            Self::Snapshot(source) => source.load(bbox, options).await,
        }
    }
}
