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
    /// Longest allowed leg between two stops, in kilometres.
    pub max_distance_km: f64,
}

struct CacheEntry {
    charts: Arc<Charts>,
    options: LoadOptions,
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

    /// Charts covering `bbox` for the draft and air draft in `options`: the
    /// pinned region if it was loaded with the same ones, else a cached load,
    /// else a new load.
    pub(crate) async fn charts_for(
        &self,
        bbox: &BBox,
        options: &LoadOptions,
    ) -> Result<ChartLease, ApiError> {
        if let Some(pinned) = &self.pinned
            && self.options == *options
        {
            return Ok(ChartLease {
                charts: pinned.clone(),
                access: ChartAccess::Pinned,
            });
        }

        let mut cache = self.cache.lock().await;
        if let Some(hit) = cache
            .iter()
            .find(|entry| entry.options == *options && covers(&entry.charts.bbox, bbox))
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
                options: *options,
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
