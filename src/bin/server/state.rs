//! Shared server state and chart cache.

use std::sync::Arc;

use enc_routing::{AnySource, BBox, ChannelConfig, ChartSource, Charts, GridConfig, LoadOptions};

use super::api::ApiError;

const CACHE_SIZE: usize = 4;

#[derive(Clone, Copy)]
pub(crate) enum ChartAccess {
    Pinned,
    CacheHit,
    Loaded,
}

impl ChartAccess {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Pinned => "pinned",
            Self::CacheHit => "cache hit",
            Self::Loaded => "loaded",
        }
    }
}

pub(crate) struct ChartLease {
    pub(crate) charts: Arc<Charts>,
    pub(crate) access: ChartAccess,
}

pub(crate) struct AppState {
    pub source: AnySource,
    pub options: LoadOptions,
    pub corridor: f64,
    pub pinned: Option<Arc<Charts>>,
    cache: tokio::sync::Mutex<Vec<CacheEntry>>,
    pub grid: GridConfig,
    pub channel: ChannelConfig,
    /// Hard ceiling on the great-circle distance of any single leg of a
    /// request (start to first waypoint, waypoint to waypoint, ..., last
    /// waypoint to destination), in kilometres. Server-operator controlled;
    /// never overridable by the client (unlike `corridor`/`draft`).
    pub max_distance_km: f64,
}

struct CacheEntry {
    charts: Arc<Charts>,
    draft_m: f64,
}

impl AppState {
    pub(crate) fn new(
        source: AnySource,
        options: LoadOptions,
        corridor: f64,
        pinned: Option<Arc<Charts>>,
        grid: GridConfig,
        channel: ChannelConfig,
        max_distance_km: f64,
    ) -> Self {
        Self {
            source,
            options,
            corridor,
            pinned,
            cache: tokio::sync::Mutex::new(Vec::new()),
            grid,
            channel,
            max_distance_km,
        }
    }

    pub(crate) async fn charts_for(
        &self,
        bbox: &BBox,
        options: &LoadOptions,
    ) -> Result<ChartLease, ApiError> {
        if let Some(pinned) = &self.pinned {
            return Ok(ChartLease {
                charts: pinned.clone(),
                access: ChartAccess::Pinned,
            });
        }

        let mut cache = self.cache.lock().await;
        if let Some(hit) = cache
            .iter()
            .find(|entry| entry.draft_m == options.draft_m && covers(&entry.charts.bbox, bbox))
        {
            return Ok(ChartLease {
                charts: hit.charts.clone(),
                access: ChartAccess::CacheHit,
            });
        }

        let charts = Arc::new(self.source.load(bbox, options).await.map_err(|error| {
            ApiError(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                error.to_string(),
            )
        })?);
        cache.insert(
            0,
            CacheEntry {
                charts: charts.clone(),
                draft_m: options.draft_m,
            },
        );
        cache.truncate(CACHE_SIZE);
        Ok(ChartLease {
            charts,
            access: ChartAccess::Loaded,
        })
    }
}

fn covers(outer: &BBox, inner: &BBox) -> bool {
    outer.min_x <= inner.min_x
        && outer.min_y <= inner.min_y
        && outer.max_x >= inner.max_x
        && outer.max_y >= inner.max_y
}
