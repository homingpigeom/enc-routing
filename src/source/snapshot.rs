//! GeoPackage-backed chart source.

use anyhow::{Context, Result};
use sqlx::{Row, SqlitePool, sqlite::SqlitePoolOptions};

use crate::{
    CenterlineEdge, LabeledCenterlineEdge,
    channel_class::ChannelClass,
    enc::{
        BBox, ChannelIndex, ObstacleIndex,
        model::{
            LAND_SOURCE, Obstacle, append_channel_polygons, append_polygons, append_polygons_with,
        },
    },
};

use super::{
    COVERAGE_MARGIN_DEG, ChartSource, Charts, LoadOptions, decode_centerline_edge, overhead_source,
};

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

pub struct SnapshotSource {
    pool: SqlitePool,
    /// Whether the snapshot has centerlines.
    has_centerline: bool,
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
            "resare_merged",
            "overhead_merged",
        ] {
            if !table_exists(&pool, table).await? {
                anyhow::bail!(
                    "{path} has no {table}; re-export it with \
                     scripts/data/export_snapshot.sh after running the merge \
                     scripts. A snapshot without band priority resolved would \
                     let coarse chart bands close off navigable water."
                );
            }
        }

        let has_centerline = table_exists(&pool, "channel_centerline_edges").await?;
        if !has_centerline {
            log::warn!(
                "{path} has no channel_centerline_edges; routing without \
                 centerlines; re-export it with scripts/data/export_snapshot.sh"
            );
        }

        Ok(Self {
            pool,
            has_centerline,
        })
    }

    /// Whether any land or depth area is charted in `bbox`.
    pub async fn has_charts(&self, bbox: &BBox) -> Result<bool> {
        for sql in [
            spatial!("depare_merged", "1", "LIMIT 1"),
            spatial!("lndare_merged", "1", "LIMIT 1"),
        ] {
            let row = sqlx::query(sql)
                .bind(bbox.min_x)
                .bind(bbox.min_y)
                .bind(bbox.max_x)
                .bind(bbox.max_y)
                .fetch_optional(&self.pool)
                .await?;
            if row.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub async fn centerline_in_bbox(
        &self,
        bbox: &BBox,
    ) -> Result<Vec<(CenterlineEdge, ChannelClass)>> {
        if !self.has_centerline {
            return Ok(Vec::new());
        }
        let rows = sqlx::query(spatial!(
            "channel_centerline_edges",
            "chan_class, geom",
            "ORDER BY fid"
        ))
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
            let blob: Vec<u8> = row.try_get("geom")?;
            edges.extend(
                decode_centerline_edge(gpkg_wkb(&blob)?)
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
        if !self.has_centerline {
            return Ok(Vec::new());
        }
        let rows = sqlx::query(CENTERLINE_COMPONENTS_SQL)
            .bind(bbox.min_x)
            .bind(bbox.min_y)
            .bind(bbox.max_x)
            .bind(bbox.max_y)
            .fetch_all(&self.pool)
            .await?;
        let mut edges = Vec::with_capacity(rows.len());
        for row in &rows {
            let label: i64 = row.try_get("component")?;
            let blob: Vec<u8> = row.try_get("geom")?;
            edges.extend(
                decode_centerline_edge(gpkg_wkb(&blob)?)
                    .into_iter()
                    .map(|points| LabeledCenterlineEdge { label, points }),
            );
        }
        Ok(edges)
    }
}

async fn table_exists(pool: &SqlitePool, table: &str) -> Result<bool> {
    let found: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1")
            .bind(table)
            .fetch_one(pool)
            .await?;
    Ok(found > 0)
}

const CENTERLINE_COMPONENTS_SQL: &str = "\
SELECT component, geom FROM channel_centerline_edges
WHERE component IN (
    SELECT component FROM channel_centerline_edges
    WHERE component IS NOT NULL
      AND fid IN (SELECT id FROM rtree_channel_centerline_edges_geom
                  WHERE maxx >= ?1 AND minx <= ?3 AND maxy >= ?2 AND miny <= ?4)
)
ORDER BY fid";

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
            let range = (row.try_get("drval1")?, row.try_get("drval2")?);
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

        let hazard_count = obstacles.len() - land_count - depth_count;

        // Restricted areas where entry is prohibited; merge_bands.sh keeps no others.
        let rows = bind!(spatial!("resare_merged", "geom"))
            .fetch_all(&self.pool)
            .await?;
        for row in &rows {
            let blob: Vec<u8> = row.try_get("geom")?;
            append_polygons(&mut obstacles, gpkg_wkb(&blob)?, "resare")?;
        }
        let resare_count = obstacles.len() - land_count - depth_count - hazard_count;

        // Bridges and overhead cables lower than the air draft, and
        // bridges with no charted clearance. Ignored without an air draft.
        let rows = bind!(spatial!(
            "overhead_merged",
            "kind, geom",
            "AND ?5 IS NOT NULL AND (clearance IS NULL OR clearance < ?5)"
        ))
        .bind(options.air_draft_m)
        .fetch_all(&self.pool)
        .await?;
        for row in &rows {
            let kind = overhead_source(row.try_get::<Option<String>, _>("kind")?.as_deref());
            let blob: Vec<u8> = row.try_get("geom")?;
            append_polygons(&mut obstacles, gpkg_wkb(&blob)?, kind)?;
        }

        log::info!(
            "Loaded {} obstacles ({land_count} land, {depth_count} shallow, \
             {hazard_count} obstrn/wrecks, {resare_count} prohibited areas, \
             {} bridges/cables)",
            obstacles.len(),
            obstacles.len() - land_count - depth_count - hazard_count - resare_count,
        );

        let mut zones: Vec<Obstacle> = Vec::new();
        let mut fairwy_count = 0usize;
        for (sql, label) in [
            (spatial!("fairwy_merged", "chan_class, geom"), "fairwy"),
            (spatial!("drgare_merged", "chan_class, geom"), "drgare"),
        ] {
            let rows = bind!(sql).fetch_all(&self.pool).await?;
            for row in &rows {
                let class =
                    ChannelClass::parse(row.try_get::<Option<String>, _>("chan_class")?.as_deref());
                let blob: Vec<u8> = row.try_get("geom")?;
                append_channel_polygons(&mut zones, gpkg_wkb(&blob)?, label, class)?;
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

    /// One centerline row: its `component` label and its vertices.
    type FixtureEdge = (Option<i64>, &'static [[f64; 2]]);

    /// A LineString as a GeoPackage blob: an 8-byte header with no envelope,
    /// then little-endian WKB.
    fn gpkg_line(points: &[[f64; 2]]) -> Vec<u8> {
        let mut blob = vec![b'G', b'P', 0, 0b0000_0001];
        blob.extend_from_slice(&4326i32.to_le_bytes());
        blob.push(1);
        blob.extend_from_slice(&2u32.to_le_bytes());
        blob.extend_from_slice(&(points.len() as u32).to_le_bytes());
        for point in points {
            blob.extend_from_slice(&point[0].to_le_bytes());
            blob.extend_from_slice(&point[1].to_le_bytes());
        }
        blob
    }

    /// A closed square around `centre` as a GeoPackage Polygon blob.
    fn gpkg_square(centre: [f64; 2], half: f64) -> Vec<u8> {
        let [x, y] = centre;
        let ring = [
            [x - half, y - half],
            [x + half, y - half],
            [x + half, y + half],
            [x - half, y + half],
            [x - half, y - half],
        ];
        let mut blob = vec![b'G', b'P', 0, 0b0000_0001];
        blob.extend_from_slice(&4326i32.to_le_bytes());
        blob.push(1);
        blob.extend_from_slice(&3u32.to_le_bytes());
        blob.extend_from_slice(&1u32.to_le_bytes());
        blob.extend_from_slice(&(ring.len() as u32).to_le_bytes());
        for point in ring {
            blob.extend_from_slice(&point[0].to_le_bytes());
            blob.extend_from_slice(&point[1].to_le_bytes());
        }
        blob
    }

    const OBSTACLE_RTREES: [&str; 8] = [
        "CREATE VIRTUAL TABLE rtree_lndare_merged_geom USING rtree(id, minx, maxx, miny, maxy)",
        "CREATE VIRTUAL TABLE rtree_depare_merged_geom USING rtree(id, minx, maxx, miny, maxy)",
        "CREATE VIRTUAL TABLE rtree_obstrn_merged_geom USING rtree(id, minx, maxx, miny, maxy)",
        "CREATE VIRTUAL TABLE rtree_wrecks_merged_geom USING rtree(id, minx, maxx, miny, maxy)",
        "CREATE VIRTUAL TABLE rtree_fairwy_merged_geom USING rtree(id, minx, maxx, miny, maxy)",
        "CREATE VIRTUAL TABLE rtree_drgare_merged_geom USING rtree(id, minx, maxx, miny, maxy)",
        "CREATE VIRTUAL TABLE rtree_resare_merged_geom USING rtree(id, minx, maxx, miny, maxy)",
        "CREATE VIRTUAL TABLE rtree_overhead_merged_geom USING rtree(id, minx, maxx, miny, maxy)",
    ];

    /// One `overhead_merged` row: kind, clearance, centre of a small square.
    type FixtureSpan = (&'static str, Option<f64>, [f64; 2]);

    /// Writes a snapshot with R-trees on every merged table, one prohibited
    /// area around `resare`, and the given bridges and cables.
    async fn write_obstacle_snapshot(
        name: &str,
        resare: [f64; 2],
        spans: &[FixtureSpan],
    ) -> String {
        let path = write_snapshot(name, None).await;
        let pool = SqlitePoolOptions::new()
            .connect(&format!("sqlite:{path}?mode=rw"))
            .await
            .expect("reopen snapshot");
        for create in OBSTACLE_RTREES {
            sqlx::query(create).execute(&pool).await.unwrap();
        }
        let half = 0.001;
        let rows = std::iter::once(("resare_merged", None, None, resare)).chain(spans.iter().map(
            |(kind, clearance, centre)| ("overhead_merged", Some(*kind), *clearance, *centre),
        ));
        for (fid, (table, kind, clearance, centre)) in rows.enumerate() {
            let fid = fid as i64 + 1;
            let blob = gpkg_square(centre, half);
            if table == "resare_merged" {
                sqlx::query("INSERT INTO resare_merged (fid, geom) VALUES (?1, ?2)")
                    .bind(fid)
                    .bind(blob)
                    .execute(&pool)
                    .await
                    .unwrap();
            } else {
                sqlx::query(
                    "INSERT INTO overhead_merged (fid, geom, kind, clearance) VALUES (?1, ?2, ?3, ?4)",
                )
                .bind(fid)
                .bind(blob)
                .bind(kind)
                .bind(clearance)
                .execute(&pool)
                .await
                .unwrap();
            }
            let rtree_insert = if table == "resare_merged" {
                "INSERT INTO rtree_resare_merged_geom VALUES (?1, ?2, ?3, ?4, ?5)"
            } else {
                "INSERT INTO rtree_overhead_merged_geom VALUES (?1, ?2, ?3, ?4, ?5)"
            };
            sqlx::query(rtree_insert)
                .bind(fid)
                .bind(centre[0] - half)
                .bind(centre[0] + half)
                .bind(centre[1] - half)
                .bind(centre[1] + half)
                .execute(&pool)
                .await
                .unwrap();
        }
        pool.close().await;
        path
    }

    const RESARE_AT: [f64; 2] = [0.1, 0.1];
    const LOW_BRIDGE: [f64; 2] = [0.2, 0.1];
    const HIGH_BRIDGE: [f64; 2] = [0.3, 0.1];
    const UNKNOWN_BRIDGE: [f64; 2] = [0.4, 0.1];
    const LOW_CABLE: [f64; 2] = [0.5, 0.1];
    const SPANS: &[FixtureSpan] = &[
        ("bridge", Some(4.0), LOW_BRIDGE),
        ("bridge", Some(20.0), HIGH_BRIDGE),
        ("bridge", None, UNKNOWN_BRIDGE),
        ("cblohd", Some(5.0), LOW_CABLE),
    ];

    async fn load_obstacles_for(name: &str, air_draft_m: Option<f64>) -> Charts {
        let path = write_obstacle_snapshot(name, RESARE_AT, SPANS).await;
        let source = SnapshotSource::open(&path).await.expect("open snapshot");
        let options = LoadOptions {
            draft_m: 1.5,
            air_draft_m,
        };
        let charts = source.load(&query_box(), &options).await.expect("load");
        let _ = std::fs::remove_file(path);
        charts
    }

    fn blocked_by(charts: &Charts, point: [f64; 2]) -> Option<&'static str> {
        crate::enc::collision::collision_obstacle(point, &charts.obstacles)
            .map(|obstacle| obstacle.source)
    }

    #[tokio::test]
    async fn a_prohibited_area_is_an_obstacle() {
        let charts = load_obstacles_for("resare", None).await;
        assert_eq!(blocked_by(&charts, RESARE_AT), Some("resare"));
        assert_eq!(blocked_by(&charts, [0.1, 0.3]), None);
    }

    #[tokio::test]
    async fn spans_lower_than_the_air_draft_are_obstacles() {
        let charts = load_obstacles_for("overhead-power", Some(5.5)).await;
        assert_eq!(blocked_by(&charts, LOW_BRIDGE), Some("bridge"));
        assert_eq!(blocked_by(&charts, HIGH_BRIDGE), None);
        assert_eq!(blocked_by(&charts, UNKNOWN_BRIDGE), Some("bridge"));
        assert_eq!(blocked_by(&charts, LOW_CABLE), Some("cblohd"));
    }

    #[tokio::test]
    async fn only_an_area_with_land_or_depths_has_charts() {
        let path = write_obstacle_snapshot("has-charts", RESARE_AT, &[]).await;
        let source = SnapshotSource::open(&path).await.expect("open snapshot");
        assert!(!source.has_charts(&query_box()).await.unwrap());

        let pool = SqlitePoolOptions::new()
            .connect(&format!("sqlite:{path}?mode=rw"))
            .await
            .expect("reopen snapshot");
        sqlx::query("INSERT INTO depare_merged VALUES (1, ?1, 3.0, 5.0)")
            .bind(gpkg_square([0.1, 0.1], 0.001))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO rtree_depare_merged_geom VALUES (1, 0.099, 0.101, 0.099, 0.101)")
            .execute(&pool)
            .await
            .unwrap();
        assert!(source.has_charts(&query_box()).await.unwrap());
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn without_an_air_draft_bridges_and_cables_are_ignored() {
        let charts = load_obstacles_for("overhead-none", None).await;
        for span in [LOW_BRIDGE, HIGH_BRIDGE, UNKNOWN_BRIDGE, LOW_CABLE] {
            assert_eq!(blocked_by(&charts, span), None);
        }
        assert_eq!(blocked_by(&charts, RESARE_AT), Some("resare"));
    }

    #[tokio::test]
    async fn a_lower_air_draft_passes_under_more_spans() {
        let charts = load_obstacles_for("overhead-low", Some(2.5)).await;
        assert_eq!(blocked_by(&charts, LOW_BRIDGE), None);
        assert_eq!(blocked_by(&charts, LOW_CABLE), None);
        assert_eq!(blocked_by(&charts, UNKNOWN_BRIDGE), Some("bridge"));
    }

    #[tokio::test]
    async fn a_clearance_equal_to_the_air_draft_is_enough() {
        let charts = load_obstacles_for("overhead-equal", Some(20.0)).await;
        assert_eq!(blocked_by(&charts, HIGH_BRIDGE), None);
        let charts = load_obstacles_for("overhead-higher", Some(20.1)).await;
        assert_eq!(blocked_by(&charts, HIGH_BRIDGE), Some("bridge"));
    }

    /// Writes a snapshot with the required (empty) tables and, when
    /// `centerline` is given, a `channel_centerline_edges` layer with its
    /// R-tree, laid out as `ogr2ogr` writes them.
    async fn write_snapshot(name: &str, centerline: Option<&[FixtureEdge]>) -> String {
        let path = std::env::temp_dir()
            .join(format!("enc-routing-{name}-{}.gpkg", std::process::id()))
            .to_string_lossy()
            .into_owned();
        let _ = std::fs::remove_file(&path);
        let pool = SqlitePoolOptions::new()
            .connect(&format!("sqlite:{path}?mode=rwc"))
            .await
            .expect("create snapshot");

        for create in [
            "CREATE TABLE lndare_merged (fid INTEGER PRIMARY KEY, geom BLOB)",
            "CREATE TABLE depare_merged (fid INTEGER PRIMARY KEY, geom BLOB, drval1 REAL, drval2 REAL)",
            "CREATE TABLE obstrn_merged (fid INTEGER PRIMARY KEY, geom BLOB, valsou REAL)",
            "CREATE TABLE wrecks_merged (fid INTEGER PRIMARY KEY, geom BLOB, valsou REAL)",
            "CREATE TABLE fairwy_merged (fid INTEGER PRIMARY KEY, geom BLOB, chan_class TEXT)",
            "CREATE TABLE drgare_merged (fid INTEGER PRIMARY KEY, geom BLOB, chan_class TEXT)",
            "CREATE TABLE resare_merged (fid INTEGER PRIMARY KEY, geom BLOB)",
            "CREATE TABLE overhead_merged (fid INTEGER PRIMARY KEY, geom BLOB, kind TEXT, clearance REAL)",
        ] {
            sqlx::query(create).execute(&pool).await.unwrap();
        }

        if let Some(edges) = centerline {
            sqlx::query(
                "CREATE TABLE channel_centerline_edges \
                 (fid INTEGER PRIMARY KEY, component INTEGER, chan_class TEXT, geom BLOB)",
            )
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "CREATE VIRTUAL TABLE rtree_channel_centerline_edges_geom \
                 USING rtree(id, minx, maxx, miny, maxy)",
            )
            .execute(&pool)
            .await
            .unwrap();
            for (fid, (component, points)) in edges.iter().enumerate() {
                let fid = fid as i64 + 1;
                sqlx::query(
                    "INSERT INTO channel_centerline_edges (fid, component, chan_class, geom) \
                     VALUES (?1, ?2, 'ship', ?3)",
                )
                .bind(fid)
                .bind(*component)
                .bind(gpkg_line(points))
                .execute(&pool)
                .await
                .unwrap();
                let xs = points.iter().map(|p| p[0]);
                let ys = points.iter().map(|p| p[1]);
                sqlx::query(
                    "INSERT INTO rtree_channel_centerline_edges_geom VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .bind(fid)
                .bind(xs.clone().fold(f64::INFINITY, f64::min))
                .bind(xs.fold(f64::NEG_INFINITY, f64::max))
                .bind(ys.clone().fold(f64::INFINITY, f64::min))
                .bind(ys.fold(f64::NEG_INFINITY, f64::max))
                .execute(&pool)
                .await
                .unwrap();
            }
        }
        pool.close().await;
        path
    }

    fn query_box() -> BBox {
        BBox {
            min_x: -0.5,
            min_y: -0.5,
            max_x: 2.0,
            max_y: 2.0,
        }
    }

    /// Component 1 runs from inside the query box to well outside it;
    /// component 2 lies entirely outside; one unlabelled edge lies inside.
    const EDGES: &[FixtureEdge] = &[
        (Some(1), &[[0.0, 0.0], [1.0, 0.0]]),
        (Some(1), &[[1.0, 0.0], [5.0, 0.0]]),
        (Some(1), &[[5.0, 0.0], [7.0, 0.0], [9.0, 0.0]]),
        (Some(2), &[[10.0, 10.0], [11.0, 10.0]]),
        (None, &[[0.5, 0.5], [0.6, 0.6]]),
    ];

    #[tokio::test]
    async fn loads_centerline_edges_in_the_box() {
        let path = write_snapshot("centerline-bbox", Some(EDGES)).await;
        let source = SnapshotSource::open(&path).await.expect("open snapshot");

        let edges = source.centerline_in_bbox(&query_box()).await.unwrap();

        assert_eq!(
            edges,
            vec![
                ([[0.0, 0.0], [1.0, 0.0]], ChannelClass::Ship),
                ([[1.0, 0.0], [5.0, 0.0]], ChannelClass::Ship),
                ([[0.5, 0.5], [0.6, 0.6]], ChannelClass::Ship),
            ]
        );
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn loads_whole_components_touching_the_box() {
        let path = write_snapshot("centerline-components", Some(EDGES)).await;
        let source = SnapshotSource::open(&path).await.expect("open snapshot");

        let edges = source
            .centerline_components_in_bbox(&query_box())
            .await
            .unwrap();

        // All of component 1, including the multi-vertex edge outside the box;
        // nothing from component 2 or the unlabelled edge.
        let found: Vec<(i64, [[f64; 2]; 2])> =
            edges.iter().map(|edge| (edge.label, edge.points)).collect();
        assert_eq!(
            found,
            vec![
                (1, [[0.0, 0.0], [1.0, 0.0]]),
                (1, [[1.0, 0.0], [5.0, 0.0]]),
                (1, [[5.0, 0.0], [7.0, 0.0]]),
                (1, [[7.0, 0.0], [9.0, 0.0]]),
            ]
        );
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn a_snapshot_without_centerlines_still_opens() {
        let path = write_snapshot("no-centerline", None).await;
        let source = SnapshotSource::open(&path).await.expect("open snapshot");

        assert!(
            source
                .centerline_in_bbox(&query_box())
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            source
                .centerline_components_in_bbox(&query_box())
                .await
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_file(path);
    }
}
