//! Index builders shared by the crate's unit tests.

use geo::Polygon;

use crate::{
    channel_class::ChannelClass,
    enc::{ChannelIndex, ObstacleIndex, model::Obstacle},
};

/// An obstacle index over `polygons`; pass an empty vector for open water.
pub(crate) fn obstacle_index(polygons: Vec<Polygon<f64>>) -> ObstacleIndex {
    ObstacleIndex::new(
        polygons
            .into_iter()
            .filter_map(|polygon| Obstacle::new(polygon, "test", None))
            .collect(),
    )
}

/// A channel index over `polygons`, standing in for merged fairway zones.
pub(crate) fn channel_index(polygons: Vec<Polygon<f64>>) -> ChannelIndex {
    ChannelIndex::new(
        polygons
            .into_iter()
            .filter_map(|polygon| Obstacle::new(polygon, "fairwy", None))
            .collect(),
    )
}

/// A channel index whose zones each carry a class.
pub(crate) fn classed_channel_index(zones: Vec<(Polygon<f64>, ChannelClass)>) -> ChannelIndex {
    ChannelIndex::new(
        zones
            .into_iter()
            .filter_map(|(polygon, class)| {
                Obstacle::new(polygon, "fairwy", None).map(|zone| zone.with_class(class))
            })
            .collect(),
    )
}
