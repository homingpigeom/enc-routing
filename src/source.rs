//! Chart-data sources.

use anyhow::Result;
use geo::Geometry;
use geozero::wkb::{self, FromWkb};

use crate::{
    CenterlineEdge, LabeledCenterlineEdge,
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

/// Chart data is loaded for this much more than the requested area on every
/// side, so a route can manoeuvre against obstacles just outside its corridor.
pub const COVERAGE_MARGIN_DEG: f64 = 0.05;

pub struct Charts {
    pub bbox: BBox,
    pub obstacles: ObstacleIndex,
    pub channels: ChannelIndex,
}

pub struct LoadOptions {
    pub draft_m: f64,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self { draft_m: 1.5 }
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
            anyhow::bail!("built without the `postgres` feature — pass a snapshot file");
        }

        #[cfg(feature = "snapshot")]
        return Ok(Self::Snapshot(SnapshotSource::open(spec).await?));
        #[cfg(not(feature = "snapshot"))]
        anyhow::bail!("built without the `snapshot` feature — pass a postgres:// URL");
    }

    /// Prebuilt channel centerlines covering `bbox`, or `None` from a source
    /// that cannot carry them.
    pub async fn centerline_in_bbox(&self, bbox: &BBox) -> Result<Option<Vec<CenterlineEdge>>> {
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

/// Splits one WKB LineString into its two-point centerline edges. Anything
/// else decodes to nothing: the centerline table holds LineStrings only.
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
