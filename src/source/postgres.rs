//! PostGIS-backed chart source — the server-side path.

mod load;

use anyhow::{Context, Result};
use geo::Geometry;
use geozero::wkb::{self, FromWkb};
use sqlx::{Row, postgres::PgPool};

use crate::{CenterlineEdge, LabeledCenterlineEdge, enc::BBox};

use super::{COVERAGE_MARGIN_DEG, ChartSource, Charts, LoadOptions};
use load::{load_channels, load_obstacles};

pub struct PostgisSource {
    pool: PgPool,
}

impl PostgisSource {
    pub async fn connect(url: &str) -> Result<Self> {
        Ok(Self {
            pool: PgPool::connect(url)
                .await
                .context("connect to Postgres — is the database running?")?,
        })
    }

    pub async fn centerline_in_bbox(&self, bbox: &BBox) -> Result<Vec<CenterlineEdge>> {
        let exists = sqlx::query_scalar::<_, bool>(
            "SELECT to_regclass('public.channel_centerline_edges') IS NOT NULL",
        )
        .fetch_one(&self.pool)
        .await?;
        if !exists {
            return Ok(Vec::new());
        }

        let rows = sqlx::query_scalar::<_, Vec<u8>>(PREBUILT_CENTERLINE_SQL)
            .bind(bbox.min_x)
            .bind(bbox.min_y)
            .bind(bbox.max_x)
            .bind(bbox.max_y)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .into_iter()
            .flat_map(|wkb| decode_centerline_edge(&wkb))
            .collect())
    }

    /// Whole channel-centerline components touching `bbox`, labelled by the
    /// database `component` column.
    ///
    /// Two queries: first find which components touch the box, then fetch
    /// every edge of those components regardless of where it falls. A
    /// component is therefore never cut at the view boundary, whereas a
    /// one-row-per-tile slice would make a channel appear to end at a tile
    /// seam.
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

const PREBUILT_CENTERLINE_SQL: &str = r#"
SELECT ST_AsBinary(geom)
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

impl ChartSource for PostgisSource {
    async fn load(&self, bbox: &BBox, options: &LoadOptions) -> Result<Charts> {
        let coverage = bbox.expanded(COVERAGE_MARGIN_DEG);
        let obstacles = load_obstacles(&self.pool, &coverage, options.draft_m).await?;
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
