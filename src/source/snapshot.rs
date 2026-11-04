//! GeoPackage-backed chart source.

use anyhow::{Context, Result};
use sqlx::{Row, SqlitePool, sqlite::SqlitePoolOptions};

use crate::enc::{
    BBox, ChannelIndex, ObstacleIndex,
    model::{LAND_SOURCE, Obstacle, append_polygons, append_polygons_with},
};

use super::{COVERAGE_MARGIN_DEG, ChartSource, Charts, LoadOptions};

pub struct SnapshotSource {
    pool: SqlitePool,
}

impl SnapshotSource {
    pub async fn open(path: &str) -> Result<Self> {
        if !std::path::Path::new(path).exists() {
            anyhow::bail!("snapshot not found: {path}");
        }
        let pool = SqlitePoolOptions::new()
            .connect(&format!("sqlite:{path}?mode=ro"))
            .await
            .with_context(|| format!("opening {path}"))?;

        for table in [
            "lndare_merged",
            "depare_merged",
            "obstrn_merged",
            "wrecks_merged",
            "fairwy_merged",
            "drgare_merged",
        ] {
            let found: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            )
            .bind(table)
            .fetch_one(&pool)
            .await?;
            if found == 0 {
                anyhow::bail!(
                    "{path} has no {table} — re-export it with \
                     scripts/data/export_snapshot.sh after running the merge \
                     scripts. A snapshot without band priority resolved would \
                     let coarse chart bands close off navigable water."
                );
            }
        }

        Ok(Self { pool })
    }
}

macro_rules! spatial {
    ($table:literal, $cols:literal) => {
        spatial!($table, $cols, "")
    };
    ($table:literal, $cols:literal, $extra:literal) => {
        concat!(
            "SELECT ",
            $cols,
            " FROM ",
            $table,
            " WHERE fid IN (SELECT id FROM rtree_",
            $table,
            "_geom",
            " WHERE maxx >= ?1 AND minx <= ?3 AND maxy >= ?2 AND miny <= ?4) ",
            $extra
        )
    };
}

fn gpkg_wkb(blob: &[u8]) -> Result<&[u8]> {
    if blob.len() < 8 || &blob[0..2] != b"GP" {
        anyhow::bail!("not a GeoPackage geometry blob");
    }
    let envelope = match (blob[3] >> 1) & 0b111 {
        0 => 0,
        1 => 32,
        2 | 3 => 48,
        4 => 64,
        other => anyhow::bail!("unknown GPKG envelope code {other}"),
    };
    let start = 8 + envelope;
    blob.get(start..)
        .context("GPKG blob shorter than its header")
}

impl ChartSource for SnapshotSource {
    async fn load(&self, bbox: &BBox, options: &LoadOptions) -> Result<Charts> {
        let coverage = bbox.expanded(COVERAGE_MARGIN_DEG);

        macro_rules! bind {
            ($sql:expr) => {
                sqlx::query($sql)
                    .bind(coverage.min_x)
                    .bind(coverage.min_y)
                    .bind(coverage.max_x)
                    .bind(coverage.max_y)
            };
        }

        let mut obstacles: Vec<Obstacle> = Vec::new();

        let rows = bind!(spatial!("lndare_merged", "geom"))
            .fetch_all(&self.pool)
            .await?;
        for row in &rows {
            let blob: Vec<u8> = row.try_get("geom")?;
            append_polygons(&mut obstacles, gpkg_wkb(&blob)?, LAND_SOURCE)?;
        }
        let land_count = obstacles.len();

        let rows = bind!(spatial!(
            "depare_merged",
            "geom, drval1, drval2",
            "AND drval2 < ?5"
        ))
        .bind(options.draft_m)
        .fetch_all(&self.pool)
        .await?;
        for row in &rows {
            let blob: Vec<u8> = row.try_get("geom")?;
            let range = (row.try_get("drval1").ok(), row.try_get("drval2").ok());
            append_polygons_with(&mut obstacles, gpkg_wkb(&blob)?, "depare", Some(range))?;
        }
        let depth_count = obstacles.len() - land_count;

        for (sql, label) in [
            (
                spatial!(
                    "obstrn_merged",
                    "geom",
                    "AND (valsou IS NULL OR valsou < ?5)"
                ),
                "obstrn",
            ),
            (
                spatial!(
                    "wrecks_merged",
                    "geom",
                    "AND (valsou IS NULL OR valsou < ?5)"
                ),
                "wrecks",
            ),
        ] {
            let rows = bind!(sql)
                .bind(options.draft_m)
                .fetch_all(&self.pool)
                .await?;
            for row in &rows {
                let blob: Vec<u8> = row.try_get("geom")?;
                append_polygons(&mut obstacles, gpkg_wkb(&blob)?, label)?;
            }
        }

        log::info!(
            "Loaded {} obstacles ({land_count} land, {depth_count} shallow, {} obstrn/wrecks)",
            obstacles.len(),
            obstacles.len() - land_count - depth_count,
        );

        let mut zones: Vec<Obstacle> = Vec::new();
        let mut fairwy_count = 0usize;
        for (sql, label) in [
            (spatial!("fairwy_merged", "geom"), "fairwy"),
            (spatial!("drgare_merged", "geom"), "drgare"),
        ] {
            let rows = bind!(sql).fetch_all(&self.pool).await?;
            for row in &rows {
                let blob: Vec<u8> = row.try_get("geom")?;
                append_polygons(&mut zones, gpkg_wkb(&blob)?, label)?;
            }
            if label == "fairwy" {
                fairwy_count = zones.len();
            }
        }
        log::info!(
            "Loaded {} channel zones ({fairwy_count} fairways, {} dredged areas)",
            zones.len(),
            zones.len() - fairwy_count,
        );

        Ok(Charts {
            bbox: coverage,
            obstacles: ObstacleIndex::new(obstacles),
            channels: ChannelIndex::new(zones),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_header_with_no_envelope() {
        let mut blob = vec![b'G', b'P', 0, 0b0000_0000, 0, 0, 0, 0];
        blob.extend_from_slice(&[1, 2, 3]);
        assert_eq!(gpkg_wkb(&blob).unwrap(), &[1, 2, 3]);
    }

    #[test]
    fn strips_header_with_xy_envelope() {
        let mut blob = vec![b'G', b'P', 0, 0b0000_0010, 0, 0, 0, 0];
        blob.extend_from_slice(&[0u8; 32]);
        blob.extend_from_slice(&[9, 9]);
        assert_eq!(gpkg_wkb(&blob).unwrap(), &[9, 9]);
    }

    #[test]
    fn rejects_non_gpkg() {
        assert!(gpkg_wkb(&[0, 1, 2, 3, 4, 5, 6, 7]).is_err());
    }
}
