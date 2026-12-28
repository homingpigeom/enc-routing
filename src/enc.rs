//! Obstacles and channels from ENC data.

pub mod collision;
pub mod model;

pub use model::{BBox, CORRIDOR_MIN_MARGIN_DEG, ChannelIndex, LAND_SOURCE, ObstacleIndex};
