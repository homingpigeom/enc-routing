//! Loads obstacles and channels from PostGIS.

use anyhow::Result;
use sqlx::{PgPool, Row};

use crate::{
    channel_class::ChannelClass,
    enc::model::{
        BBox, ChannelIndex, LAND_SOURCE, Obstacle, ObstacleIndex, append_channel_polygons,
        append_polygons, append_polygons_with,
    },
    source::overhead_source,
};

/// Loads obstacles from the merged tables.
pub async fn load_obstacles(
    pool: &PgPool,
    bbox: &BBox,
    draft_m: f64,
    air_draft_m: Option<f64>,
) -> Result<ObstacleIndex> {
    let required = [
        "lndare_merged",
        "depare_merged",
        "obstrn_merged",
        "wrecks_merged",
        "fairwy_merged",
        "drgare_merged",
        "resare_merged",
        "overhead_merged",
    ];
    for table in required {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM information_schema.tables \
             WHERE table_name = $1)",
        )
        .bind(table)
        .fetch_one(pool)
        .await?;
        if !exists {
            anyhow::bail!(
                "{table} does not exist; run scripts/data/merge_bands.sh \
                 first. Routing against the raw tables would let coarse chart \
                 bands close off navigable water."
            );
        }
    }

    let mut obstacles: Vec<Obstacle> = Vec::new();

    let land_rows = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT ST_AsBinary(geom) FROM lndare_merged \
         WHERE geom && ST_MakeEnvelope($1,$2,$3,$4, 4326)",
    )
    .bind(bbox.min_x)
    .bind(bbox.min_y)
    .bind(bbox.max_x)
    .bind(bbox.max_y)
    .fetch_all(pool)
    .await?;

    for wkb_bytes in &land_rows {
        append_polygons(&mut obstacles, wkb_bytes, LAND_SOURCE)?;
    }
    let land_count = obstacles.len();

    let depth_rows = sqlx::query(
        "SELECT drval1::float8, drval2::float8, ST_AsBinary(geom) AS wkb FROM depare_merged \
         WHERE geom && ST_MakeEnvelope($1,$2,$3,$4, 4326) AND drval2 < $5",
    )
    .bind(bbox.min_x)
    .bind(bbox.min_y)
    .bind(bbox.max_x)
    .bind(bbox.max_y)
    .bind(draft_m)
    .fetch_all(pool)
    .await?;

    for row in &depth_rows {
        let wkb_bytes: Vec<u8> = row.try_get("wkb")?;
        let range = (row.try_get("drval1")?, row.try_get("drval2")?);
        append_polygons_with(&mut obstacles, &wkb_bytes, "depare", Some(range))?;
    }
    let depth_count = obstacles.len() - land_count;

    let obstrn_rows = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT ST_AsBinary(geom) FROM obstrn_merged \
         WHERE geom && ST_MakeEnvelope($1,$2,$3,$4, 4326) \
         AND (valsou IS NULL OR valsou < $5)",
    )
    .bind(bbox.min_x)
    .bind(bbox.min_y)
    .bind(bbox.max_x)
    .bind(bbox.max_y)
    .bind(draft_m)
    .fetch_all(pool)
    .await?;

    for wkb_bytes in &obstrn_rows {
        append_polygons(&mut obstacles, wkb_bytes, "obstrn")?;
    }

    let wrecks_rows = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT ST_AsBinary(geom) FROM wrecks_merged \
         WHERE geom && ST_MakeEnvelope($1,$2,$3,$4, 4326) \
         AND (valsou IS NULL OR valsou < $5)",
    )
    .bind(bbox.min_x)
    .bind(bbox.min_y)
    .bind(bbox.max_x)
    .bind(bbox.max_y)
    .bind(draft_m)
    .fetch_all(pool)
    .await?;

    for wkb_bytes in &wrecks_rows {
        append_polygons(&mut obstacles, wkb_bytes, "wrecks")?;
    }
    let hazard_count = obstacles.len() - land_count - depth_count;

    // Restricted areas where entry is prohibited; merge_bands.sh keeps no others.
    let resare_rows = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT ST_AsBinary(geom) FROM resare_merged \
         WHERE geom && ST_MakeEnvelope($1,$2,$3,$4, 4326)",
    )
    .bind(bbox.min_x)
    .bind(bbox.min_y)
    .bind(bbox.max_x)
    .bind(bbox.max_y)
    .fetch_all(pool)
    .await?;

    for wkb_bytes in &resare_rows {
        append_polygons(&mut obstacles, wkb_bytes, "resare")?;
    }
    let resare_count = obstacles.len() - land_count - depth_count - hazard_count;

    // Bridges and overhead cables lower than the air draft, and
    // bridges with no charted clearance. Ignored without an air draft.
    let overhead_rows = sqlx::query(
        "SELECT kind, ST_AsBinary(geom) AS wkb FROM overhead_merged \
         WHERE geom && ST_MakeEnvelope($1,$2,$3,$4, 4326) \
         AND $5::float8 IS NOT NULL \
         AND (clearance IS NULL OR clearance < $5)",
    )
    .bind(bbox.min_x)
    .bind(bbox.min_y)
    .bind(bbox.max_x)
    .bind(bbox.max_y)
    .bind(air_draft_m)
    .fetch_all(pool)
    .await?;

    for row in &overhead_rows {
        let kind = overhead_source(row.try_get::<Option<String>, _>("kind")?.as_deref());
        let wkb_bytes: Vec<u8> = row.try_get("wkb")?;
        append_polygons(&mut obstacles, &wkb_bytes, kind)?;
    }
    log::info!(
        "Loaded {} obstacles ({} land, {} shallow, {} obstrn/wrecks, {} prohibited areas, \
         {} bridges/cables)",
        obstacles.len(),
        land_count,
        depth_count,
        hazard_count,
        resare_count,
        obstacles.len() - land_count - depth_count - hazard_count - resare_count,
    );

    Ok(ObstacleIndex::new(obstacles))
}

/// Loads channel zones from the merged tables.
pub async fn load_channels(pool: &PgPool, bbox: &BBox) -> Result<ChannelIndex> {
    let mut zones: Vec<Obstacle> = Vec::new();

    let mut fairwy_count = 0usize;
    for (sql, source) in [
        (
            "SELECT chan_class, ST_AsBinary(geom) AS wkb FROM fairwy_merged \
             WHERE geom && ST_MakeEnvelope($1,$2,$3,$4, 4326)",
            "fairwy",
        ),
        (
            "SELECT chan_class, ST_AsBinary(geom) AS wkb FROM drgare_merged \
             WHERE geom && ST_MakeEnvelope($1,$2,$3,$4, 4326)",
            "drgare",
        ),
    ] {
        let rows = sqlx::query(sql)
            .bind(bbox.min_x)
            .bind(bbox.min_y)
            .bind(bbox.max_x)
            .bind(bbox.max_y)
            .fetch_all(pool)
            .await?;

        for row in &rows {
            let class =
                ChannelClass::parse(row.try_get::<Option<String>, _>("chan_class")?.as_deref());
            let wkb_bytes: Vec<u8> = row.try_get("wkb")?;
            append_channel_polygons(&mut zones, &wkb_bytes, source, class)?;
        }
        if source == "fairwy" {
            fairwy_count = zones.len();
        }
    }

    log::info!(
        "Loaded {} channel zones ({} fairways, {} dredged areas)",
        zones.len(),
        fairwy_count,
        zones.len() - fairwy_count,
    );

    Ok(ChannelIndex::new(zones))
}
