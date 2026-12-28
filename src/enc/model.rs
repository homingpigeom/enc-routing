//! Bounding boxes, obstacles and their spatial indexes.

use anyhow::Result;
use geo::{BoundingRect, Line, Polygon};
use geozero::wkb::{self, FromWkb};
use rstar::{AABB, RTree, RTreeObject};

use crate::{LonLat, channel_class::ChannelClass};

pub const LAND_SOURCE: &str = "lndare (land)";

/// Smallest margin around a route, in degrees.
pub const CORRIDOR_MIN_MARGIN_DEG: f64 = 0.1;

#[derive(Clone, Debug)]
pub struct BBox {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl BBox {
    pub fn from_points(a: LonLat, b: LonLat, margin: f64) -> Self {
        Self {
            min_x: a[0].min(b[0]) - margin,
            min_y: a[1].min(b[1]) - margin,
            max_x: a[0].max(b[0]) + margin,
            max_y: a[1].max(b[1]) + margin,
        }
    }

    /// The search area for a route: the box around both ends, grown by `fraction`
    /// of the distance between them, at least [`CORRIDOR_MIN_MARGIN_DEG`].
    pub fn corridor(a: LonLat, b: LonLat, fraction: f64) -> Self {
        let span = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        Self::from_points(a, b, (span * fraction).max(CORRIDOR_MIN_MARGIN_DEG))
    }

    /// The search area for a route with waypoints: the box around every stop,
    /// grown by `fraction` of its diagonal, at least [`CORRIDOR_MIN_MARGIN_DEG`].
    pub fn corridor_through(stops: &[LonLat], fraction: f64) -> Self {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for point in stops {
            min_x = min_x.min(point[0]);
            min_y = min_y.min(point[1]);
            max_x = max_x.max(point[0]);
            max_y = max_y.max(point[1]);
        }
        let span = ((max_x - min_x).powi(2) + (max_y - min_y).powi(2)).sqrt();
        let margin = (span * fraction).max(CORRIDOR_MIN_MARGIN_DEG);
        Self {
            min_x: min_x - margin,
            min_y: min_y - margin,
            max_x: max_x + margin,
            max_y: max_y + margin,
        }
    }

    pub fn contains(&self, point: LonLat) -> bool {
        point[0] >= self.min_x
            && point[0] <= self.max_x
            && point[1] >= self.min_y
            && point[1] <= self.max_y
    }

    /// The part of this box inside `outer`.
    pub fn clamped_to(&self, outer: &BBox) -> Self {
        Self {
            min_x: self.min_x.max(outer.min_x),
            min_y: self.min_y.max(outer.min_y),
            max_x: self.max_x.min(outer.max_x),
            max_y: self.max_y.min(outer.max_y),
        }
    }

    /// Grows the box by `margin_deg` on every side.
    pub fn expanded(&self, margin_deg: f64) -> Self {
        Self {
            min_x: self.min_x - margin_deg,
            min_y: self.min_y - margin_deg,
            max_x: self.max_x + margin_deg,
            max_y: self.max_y + margin_deg,
        }
    }

    pub fn extent_km(&self) -> (f64, f64) {
        let lat = (self.min_y + self.max_y) / 2.0;
        (
            (self.max_x - self.min_x) * 111.32 * lat.to_radians().cos(),
            (self.max_y - self.min_y) * 110.57,
        )
    }
}

#[derive(Clone)]
pub struct Obstacle {
    polygon: Polygon<f64>,
    pub source: &'static str,
    pub depth: Option<(Option<f64>, Option<f64>)>,
    /// What a channel zone is for; `None` on obstacles.
    pub class: Option<ChannelClass>,
    envelope: AABB<LonLat>,
    /// Position in the index. Set when the index is built.
    id: usize,
}

impl RTreeObject for Obstacle {
    type Envelope = AABB<LonLat>;

    fn envelope(&self) -> Self::Envelope {
        self.envelope
    }
}

impl Obstacle {
    pub fn new(
        polygon: Polygon<f64>,
        source: &'static str,
        depth: Option<(Option<f64>, Option<f64>)>,
    ) -> Option<Self> {
        let rect = polygon.bounding_rect()?;
        let envelope =
            AABB::from_corners([rect.min().x, rect.min().y], [rect.max().x, rect.max().y]);
        Some(Self {
            polygon,
            source,
            depth,
            class: None,
            envelope,
            id: 0,
        })
    }

    /// The same polygon as a channel zone of `class`.
    pub fn with_class(mut self, class: ChannelClass) -> Self {
        self.class = Some(class);
        self
    }

    pub fn polygon(&self) -> &Polygon<f64> {
        &self.polygon
    }

    pub(crate) fn id(&self) -> usize {
        self.id
    }

    /// Eastern edge of the bounding box.
    pub(crate) fn max_x(&self) -> f64 {
        self.envelope.upper()[0]
    }

    fn boundary_segments(&self) -> impl Iterator<Item = ObstacleBoundary> + '_ {
        std::iter::once(self.polygon.exterior())
            .chain(self.polygon.interiors().iter())
            .flat_map(|ring| ring.lines())
            .filter(|line| line.start != line.end)
            .map(move |line| ObstacleBoundary::new(line, self.id))
    }
}

pub struct ObstacleIndex {
    pub tree: RTree<Obstacle>,
    pub(crate) boundaries: RTree<ObstacleBoundary>,
}

impl ObstacleIndex {
    pub fn new(obstacles: Vec<Obstacle>) -> Self {
        let (tree, boundaries) = index_polygons(obstacles);
        Self { tree, boundaries }
    }
}

/// Numbers the polygons and builds the polygon tree and the edge tree.
fn index_polygons(mut polygons: Vec<Obstacle>) -> (RTree<Obstacle>, RTree<ObstacleBoundary>) {
    for (id, polygon) in polygons.iter_mut().enumerate() {
        polygon.id = id;
    }
    let boundaries = polygons
        .iter()
        .flat_map(Obstacle::boundary_segments)
        .collect();
    (RTree::bulk_load(polygons), RTree::bulk_load(boundaries))
}

#[derive(Clone, Copy)]
pub(crate) struct ObstacleBoundary {
    pub(crate) line: Line<f64>,
    /// The id of the polygon this edge belongs to.
    pub(crate) polygon: usize,
    envelope: AABB<LonLat>,
}

impl ObstacleBoundary {
    fn new(line: Line<f64>, polygon: usize) -> Self {
        Self {
            envelope: AABB::from_corners(
                [line.start.x.min(line.end.x), line.start.y.min(line.end.y)],
                [line.start.x.max(line.end.x), line.start.y.max(line.end.y)],
            ),
            line,
            polygon,
        }
    }
}

impl RTreeObject for ObstacleBoundary {
    type Envelope = AABB<LonLat>;

    fn envelope(&self) -> Self::Envelope {
        self.envelope
    }
}

pub struct ChannelIndex {
    pub tree: RTree<Obstacle>,
    pub(crate) boundaries: RTree<ObstacleBoundary>,
}

impl ChannelIndex {
    pub fn new(zones: Vec<Obstacle>) -> Self {
        let (tree, boundaries) = index_polygons(zones);
        Self { tree, boundaries }
    }
}

pub(crate) fn append_polygons(
    obstacles: &mut Vec<Obstacle>,
    wkb_bytes: &[u8],
    source: &'static str,
) -> Result<()> {
    append_polygons_with(obstacles, wkb_bytes, source, None)
}

/// Appends the polygons of a channel zone, each tagged with `class`.
pub(crate) fn append_channel_polygons(
    zones: &mut Vec<Obstacle>,
    wkb_bytes: &[u8],
    source: &'static str,
    class: ChannelClass,
) -> Result<()> {
    let first = zones.len();
    append_polygons(zones, wkb_bytes, source)?;
    for zone in &mut zones[first..] {
        zone.class = Some(class);
    }
    Ok(())
}

pub(crate) fn append_polygons_with(
    obstacles: &mut Vec<Obstacle>,
    wkb_bytes: &[u8],
    source: &'static str,
    depth: Option<(Option<f64>, Option<f64>)>,
) -> Result<()> {
    let mut cursor = std::io::Cursor::new(wkb_bytes);
    let geom = geo::Geometry::from_wkb(&mut cursor, wkb::WkbDialect::Wkb)
        .map_err(|error| anyhow::anyhow!("WKB decode error: {error}"))?;

    match geom {
        geo::Geometry::Polygon(polygon) => {
            if let Some(obstacle) = Obstacle::new(polygon, source, depth) {
                obstacles.push(obstacle);
            }
        }
        geo::Geometry::MultiPolygon(multi) => {
            for polygon in multi.0 {
                if let Some(obstacle) = Obstacle::new(polygon, source, depth) {
                    obstacles.push(obstacle);
                }
            }
        }
        _ => {} // skip non-polygon geometries (points, lines)
    }

    Ok(())
}
