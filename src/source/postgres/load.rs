use anyhow::Result;
use sqlx::{PgPool, Row};

use crate::enc::model::{
    BBox, ChannelIndex, LAND_SOURCE, Obstacle, ObstacleIndex, append_polygons, append_polygons_with,
};

/// Load obstacles from the band-priority merged tables.
pub async fn load_obstacles(pool: &PgPool, bbox: &BBox, draft_m: f64) -> Result<ObstacleIndex> {
    let required = [
        "lndare_merged",
        "depare_merged",
        "obstrn_merged",
        "wrecks_merged",
        "fairwy_merged",
        "drgare_merged",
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
                "{table} does not exist — run scripts/data/merge_bands.sh \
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
        "SELECT drval1, drval2, ST_AsBinary(geom) AS wkb FROM depare_merged \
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
        let range = (row.try_get("drval1").ok(), row.try_get("drval2").ok());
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
    log::info!(
        "Loaded {} obstacles ({} land, {} shallow, {} obstrn/wrecks)",
        obstacles.len(),
        land_count,
        depth_count,
        obstacles.len() - land_count - depth_count,
    );

    Ok(ObstacleIndex::new(obstacles))
}

/// Load channel zones from the band-priority merged tables.
///
/// `load_obstacles` has already checked that every merged table exists, so a
/// failure here is a real query error rather than a missing-table condition.
pub async fn load_channels(pool: &PgPool, bbox: &BBox) -> Result<ChannelIndex> {
    let mut zones: Vec<Obstacle> = Vec::new();

    let fairwy_rows = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT ST_AsBinary(geom) FROM fairwy_merged \
         WHERE geom && ST_MakeEnvelope($1,$2,$3,$4, 4326)",
    )
    .bind(bbox.min_x)
    .bind(bbox.min_y)
    .bind(bbox.max_x)
    .bind(bbox.max_y)
    .fetch_all(pool)
    .await?;

    for wkb_bytes in &fairwy_rows {
        append_polygons(&mut zones, wkb_bytes, "fairwy")?;
    }
    let fairwy_count = zones.len();

    let drgare_rows = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT ST_AsBinary(geom) FROM drgare_merged \
         WHERE geom && ST_MakeEnvelope($1,$2,$3,$4, 4326)",
    )
    .bind(bbox.min_x)
    .bind(bbox.min_y)
    .bind(bbox.max_x)
    .bind(bbox.max_y)
    .fetch_all(pool)
    .await?;

    for wkb_bytes in &drgare_rows {
        append_polygons(&mut zones, wkb_bytes, "drgare")?;
    }

    log::info!(
        "Loaded {} channel zones ({} fairways, {} dredged areas)",
        zones.len(),
        fairwy_count,
        zones.len() - fairwy_count,
    );

    Ok(ChannelIndex::new(zones))
}
