//! PostGIS-backed chart source.

mod load;

use anyhow::{Context, Result};
use sqlx::{Row, postgres::PgPool};

use crate::{CenterlineEdge, LabeledCenterlineEdge, channel_class::ChannelClass, enc::BBox};

use super::{COVERAGE_MARGIN_DEG, ChartSource, Charts, LoadOptions, decode_centerline_edge};
use load::{load_channels, load_obstacles};

pub struct PostgisSource {
    pool: PgPool,
}

impl PostgisSource {
    pub async fn connect(url: &str) -> Result<Self> {
        Ok(Self {
            pool: PgPool::connect(url)
                .await
                .context("connect to Postgres; is the database running?")?,
        })
    }

    /// Whether any land or depth area is charted in `bbox`.
    pub async fn has_charts(&self, bbox: &BBox) -> Result<bool> {
        Ok(sqlx::query_scalar(HAS_CHARTS_SQL)
            .bind(bbox.min_x)
            .bind(bbox.min_y)
            .bind(bbox.max_x)
            .bind(bbox.max_y)
            .fetch_one(&self.pool)
            .await?)
    }

    pub async fn centerline_in_bbox(
        &self,
        bbox: &BBox,
    ) -> Result<Vec<(CenterlineEdge, ChannelClass)>> {
        let exists = sqlx::query_scalar::<_, bool>(
            "SELECT to_regclass('public.channel_centerline_edges') IS NOT NULL",
        )
        .fetch_one(&self.pool)
        .await?;
        if !exists {
            return Ok(Vec::new());
        }

        let rows = sqlx::query(PREBUILT_CENTERLINE_SQL)
            .bind(bbox.min_x)
            .bind(bbox.min_y)
            .bind(bbox.max_x)
            .bind(bbox.max_y)
            .fetch_all(&self.pool)
            .await?;
        let mut edges = Vec::with_capacity(rows.len());
        for row in &rows {
            let class =
                ChannelClass::parse(row.try_get::<Option<String>, _>("chan_class")?.as_deref());
            let wkb_bytes: Vec<u8> = row.try_get("geom")?;
            edges.extend(
                decode_centerline_edge(&wkb_bytes)
                    .into_iter()
                    .map(|points| (points, class)),
            );
        }
        Ok(edges)
    }

    /// All edges of every centerline component touching `bbox`, including edges
    /// outside it.
    pub async fn centerline_components_in_bbox(
        &self,
        bbox: &BBox,
    ) -> Result<Vec<LabeledCenterlineEdge>> {
        let exists = sqlx::query_scalar::<_, bool>(
            "SELECT to_regclass('public.channel_centerline_edges') IS NOT NULL",
        )
        .fetch_one(&self.pool)
        .await?;
        if !exists {
            return Ok(Vec::new());
        }

        let labels: Vec<i64> = sqlx::query_scalar(CENTERLINE_COMPONENTS_TOUCHING_SQL)
            .bind(bbox.min_x)
            .bind(bbox.min_y)
            .bind(bbox.max_x)
            .bind(bbox.max_y)
            .fetch_all(&self.pool)
            .await?;
        if labels.is_empty() {
            return Ok(Vec::new());
        }

        let rows = sqlx::query(CENTERLINE_EDGES_FOR_COMPONENTS_SQL)
            .bind(&labels)
            .fetch_all(&self.pool)
            .await?;
        let mut edges = Vec::with_capacity(rows.len());
        for row in &rows {
            let label: i64 = row.try_get("component")?;
            let wkb_bytes: Vec<u8> = row.try_get("geom")?;
            edges.extend(
                decode_centerline_edge(&wkb_bytes)
                    .into_iter()
                    .map(|points| LabeledCenterlineEdge { label, points }),
            );
        }
        Ok(edges)
    }
}

const HAS_CHARTS_SQL: &str = r#"
SELECT EXISTS (SELECT 1 FROM depare_merged WHERE geom && ST_MakeEnvelope($1, $2, $3, $4, 4326))
    OR EXISTS (SELECT 1 FROM lndare_merged WHERE geom && ST_MakeEnvelope($1, $2, $3, $4, 4326))
"#;

const PREBUILT_CENTERLINE_SQL: &str = r#"
SELECT chan_class, ST_AsBinary(geom) AS geom
FROM channel_centerline_edges
WHERE geom && ST_MakeEnvelope($1, $2, $3, $4, 4326)
ORDER BY id
"#;

const CENTERLINE_COMPONENTS_TOUCHING_SQL: &str = r#"
SELECT DISTINCT component
FROM channel_centerline_edges
WHERE component IS NOT NULL
  AND geom && ST_MakeEnvelope($1, $2, $3, $4, 4326)
"#;

const CENTERLINE_EDGES_FOR_COMPONENTS_SQL: &str = r#"
SELECT component, ST_AsBinary(geom) AS geom
FROM channel_centerline_edges
WHERE component = ANY($1)
ORDER BY id
"#;

impl ChartSource for PostgisSource {
    async fn load(&self, bbox: &BBox, options: &LoadOptions) -> Result<Charts> {
        let coverage = bbox.expanded(COVERAGE_MARGIN_DEG);
        let obstacles =
            load_obstacles(&self.pool, &coverage, options.draft_m, options.air_draft_m).await?;
        let channels = load_channels(&self.pool, &coverage).await?;
        Ok(Charts {
            bbox: coverage,
            obstacles,
            channels,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_has_the_expected_manoeuvring_margin() {
        let coverage = BBox {
            min_x: -76.5,
            min_y: 38.0,
            max_x: -76.0,
            max_y: 38.5,
        }
        .expanded(COVERAGE_MARGIN_DEG);
        assert_eq!(coverage.min_x, -76.55);
        assert_eq!(coverage.min_y, 37.95);
        assert_eq!(coverage.max_x, -75.95);
        assert_eq!(coverage.max_y, 38.55);
    }
}
