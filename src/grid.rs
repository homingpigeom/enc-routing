//! Deterministic, costed grid routing through navigable water.

use std::time::Duration;

use crate::{LonLat, channel_class::ChannelRates};

mod layout;
mod search;

pub use layout::MIN_CELL_SIZE_M;
pub use search::plan;

#[derive(Clone, Copy)]
pub struct GridConfig {
    pub cell_size_m: f64,
    /// Cost per metre inside a channel, by what the channel is for.
    pub channel_rates: ChannelRates,
    pub smooth: bool,
    pub corner_radius_m: f64,
    pub timing: bool,
    /// Use channel centerlines as A* nodes.
    pub centerline_nodes: bool,
    /// Shorten the route a second time (`smooth::tighten_path`).
    pub tighten: bool,
    /// Waypoints: a straight leg may cost this fraction more than the stretch
    /// it replaces.
    pub simplify: f64,
    /// Waypoints: preferred shortest leg, in metres.
    pub min_leg_m: f64,
}

impl Default for GridConfig {
    fn default() -> Self {
        Self {
            cell_size_m: 100.0,
            channel_rates: ChannelRates::default(),
            smooth: true,
            corner_radius_m: 500.0,
            timing: false,
            centerline_nodes: true,
            tighten: true,
            simplify: 0.05,
            min_leg_m: 460.0,
        }
    }
}

/// A finished grid route. `timing` is the sum over `passes`.
pub struct GridRoute {
    pub path: Vec<LonLat>,
    /// Parallel to `path`: whether each point came from a charted centerline.
    pub centerline: Vec<bool>,
    pub timing: GridTiming,
    pub passes: Vec<GridPass>,
}

#[derive(Clone, Copy, Debug)]
pub struct GridPass {
    pub name: &'static str,
    pub expanded_cells: usize,
    pub rows: usize,
    pub columns: usize,
    pub cell_size_m: f64,
    pub timing: GridTiming,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct GridTiming {
    pub layout: Duration,
    pub endpoint_attachment: Duration,
    pub obstacle_classification: Duration,
    pub obstacle_checks: usize,
    pub channel_classification: Duration,
    pub channel_checks: usize,
    pub edge_clearance: Duration,
    pub edge_checks: usize,
    /// `edge_channel_class` calls made to price a step into channel water.
    pub channel_edge: Duration,
    pub channel_edge_checks: usize,
    pub search: Duration,
}

#[cfg(test)]
mod tests {
    use geo::polygon;

    use super::*;
    use crate::{
        channel_class::ChannelClass,
        debug,
        enc::{BBox, collision::is_collision},
        geometry::interpolate,
        test_support::{channel_index, classed_channel_index, obstacle_index},
    };

    fn bbox() -> BBox {
        BBox {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 0.1,
            max_y: 0.1,
        }
    }

    #[test]
    fn routes_around_a_blocked_grid_cell() {
        let obstacles = obstacle_index(vec![polygon![
            (x: 0.04, y: 0.00),
            (x: 0.06, y: 0.00),
            (x: 0.06, y: 0.07),
            (x: 0.04, y: 0.07),
            (x: 0.04, y: 0.00),
        ]]);
        let config = GridConfig {
            cell_size_m: 500.0,
            ..GridConfig::default()
        };

        let route = plan(
            [0.01, 0.01],
            [0.09, 0.01],
            &bbox(),
            &obstacles,
            None,
            None,
            &config,
        )
        .expect("route around obstacle");

        assert!(route.path.len() > 2);
        assert!(
            route
                .path
                .iter()
                .all(|point| !is_collision(*point, &obstacles))
        );
    }

    #[test]
    fn lowers_the_cost_of_channel_cells() {
        let obstacles = obstacle_index(Vec::new());
        let channels = channel_index(vec![polygon![
            (x: 0.00, y: 0.03),
            (x: 0.10, y: 0.03),
            (x: 0.10, y: 0.05),
            (x: 0.00, y: 0.05),
            (x: 0.00, y: 0.03),
        ]]);
        let config = GridConfig {
            cell_size_m: 500.0,
            channel_rates: ChannelRates::uniform(0.01),
            ..GridConfig::default()
        };

        let route = plan(
            [0.01, 0.01],
            [0.09, 0.01],
            &bbox(),
            &obstacles,
            Some(&channels),
            None,
            &config,
        )
        .expect("route through preferred channel cells");

        assert!(
            route.path.iter().any(|point| point[1] >= 0.03),
            "route: {:?}",
            route.path
        );
    }

    #[test]
    fn captures_each_grid_search_stage() {
        let obstacles = obstacle_index(Vec::new());
        let config = GridConfig {
            cell_size_m: 100.0,
            ..GridConfig::default()
        };

        debug::start_capture();
        let route = plan(
            [0.01, 0.01],
            [0.09, 0.09],
            &bbox(),
            &obstacles,
            None,
            None,
            &config,
        );
        let features = debug::take_capture();

        assert!(route.is_ok(), "debug features: {features:#?}");
        assert!(
            features.iter().any(|feature| feature.contains("coarse")),
            "debug features: {features:#?}"
        );
        assert!(
            features
                .iter()
                .any(|feature| feature.contains("fine-initial"))
        );
    }

    /// A straight centerline across the search area.
    fn straight_centerline() -> crate::CenterlineNetwork {
        let points: Vec<LonLat> = (0..=16).map(|i| [0.01 + i as f64 * 0.005, 0.05]).collect();
        crate::CenterlineNetwork::new(
            points
                .windows(2)
                .map(|w| ([w[0], w[1]], ChannelClass::General))
                .collect(),
        )
    }

    fn centerline_config() -> GridConfig {
        GridConfig {
            cell_size_m: 500.0,
            centerline_nodes: true,
            ..GridConfig::default()
        }
    }

    #[test]
    fn a_centerline_carries_the_route_through_clear_water() {
        let obstacles = obstacle_index(Vec::new());
        let centerline = straight_centerline();

        let route = plan(
            [0.01, 0.05],
            [0.09, 0.05],
            &bbox(),
            &obstacles,
            None,
            Some(&centerline),
            &centerline_config(),
        )
        .expect("the centerline should carry an otherwise clear route");

        assert!(route.path.len() >= 2);
        assert!(
            route
                .centerline
                .iter()
                .any(|from_centerline| *from_centerline),
            "the route should have used centerline vertices: {:?}",
            route.path
        );
    }

    #[test]
    fn a_centerline_does_not_punch_through_an_obstacle() {
        // A bank across the centerline and the whole search area.
        let obstacles = obstacle_index(vec![polygon![
            (x: 0.040, y: -0.01),
            (x: 0.060, y: -0.01),
            (x: 0.060, y:  0.11),
            (x: 0.040, y:  0.11),
            (x: 0.040, y: -0.01),
        ]]);

        let route = plan(
            [0.01, 0.05],
            [0.09, 0.05],
            &bbox(),
            &obstacles,
            None,
            Some(&straight_centerline()),
            &centerline_config(),
        );

        assert!(
            route.is_err(),
            "the centerline crosses a blocking bank and must not be routed over: {:?}",
            route.map(|found| found.path),
        );
    }

    /// A centerline 10% longer than the straight line, inside a general channel.
    /// It is cheaper per metre, so the route should follow it.
    #[test]
    fn the_cheaper_centerline_wins_over_a_straight_lattice_route() {
        let obstacles = obstacle_index(Vec::new());
        let channels = channel_index(vec![polygon![
            (x: 0.0, y: 0.0),
            (x: 0.1, y: 0.0),
            (x: 0.1, y: 0.1),
            (x: 0.0, y: 0.1),
            (x: 0.0, y: 0.0),
        ]]);
        let (start, destination) = ([0.01, 0.05], [0.09, 0.05]);
        let apex = [0.05, 0.05 + (0.044_f64.powi(2) - 0.04_f64.powi(2)).sqrt()];
        let points: Vec<LonLat> = (0..=16)
            .map(|i| interpolate(start, apex, i as f64 / 16.0))
            .chain((1..=16).map(|i| interpolate(apex, destination, i as f64 / 16.0)))
            .collect();
        let centerline = crate::CenterlineNetwork::new(
            points
                .windows(2)
                .map(|w| ([w[0], w[1]], ChannelClass::General))
                .collect(),
        );

        let route = plan(
            start,
            destination,
            &bbox(),
            &obstacles,
            Some(&channels),
            Some(&centerline),
            &centerline_config(),
        )
        .expect("an open channel should carry a route");

        assert!(
            route.centerline.iter().filter(|on| **on).count() > 16,
            "the route should follow the cheaper centerline: {:?}",
            route.path
        );
    }

    /// A channel band just north of the straight line between start and
    /// destination, of the given class, at the default rates.
    fn route_beside_a_channel(class: ChannelClass) -> GridRoute {
        let obstacles = obstacle_index(Vec::new());
        let channels = classed_channel_index(vec![(
            polygon![
                (x: 0.00, y: 0.015),
                (x: 0.10, y: 0.015),
                (x: 0.10, y: 0.025),
                (x: 0.00, y: 0.025),
                (x: 0.00, y: 0.015),
            ],
            class,
        )]);
        let config = GridConfig {
            cell_size_m: 500.0,
            ..GridConfig::default()
        };
        plan(
            [0.01, 0.01],
            [0.09, 0.01],
            &bbox(),
            &obstacles,
            Some(&channels),
            None,
            &config,
        )
        .expect("open water")
    }

    #[test]
    fn a_small_craft_channel_draws_the_route_in() {
        let route = route_beside_a_channel(ChannelClass::SmallCraft);
        assert!(
            route.path.iter().any(|point| point[1] >= 0.015),
            "route: {:?}",
            route.path
        );
    }

    #[test]
    fn a_ship_channel_does_not_draw_the_route_in() {
        let route = route_beside_a_channel(ChannelClass::Ship);
        assert!(
            route.path.iter().all(|point| point[1] < 0.015),
            "route: {:?}",
            route.path
        );
    }

    /// A bank across the whole area with a cut narrower than a grid cell, charted
    /// as a ship channel. The centerline is the only way through.
    #[test]
    fn a_ship_centerline_still_carries_the_only_way_through() {
        let bank = |south: f64, north: f64| {
            polygon![
                (x: 0.040, y: south),
                (x: 0.060, y: south),
                (x: 0.060, y: north),
                (x: 0.040, y: north),
                (x: 0.040, y: south),
            ]
        };
        let obstacles = obstacle_index(vec![bank(-0.01, 0.0498), bank(0.0502, 0.11)]);
        let channels = classed_channel_index(vec![(
            polygon![
                (x: 0.035, y: 0.0498),
                (x: 0.065, y: 0.0498),
                (x: 0.065, y: 0.0502),
                (x: 0.035, y: 0.0502),
                (x: 0.035, y: 0.0498),
            ],
            ChannelClass::Ship,
        )]);
        let points: Vec<LonLat> = (0..=16).map(|i| [0.01 + i as f64 * 0.005, 0.05]).collect();
        let centerline = crate::CenterlineNetwork::new(
            points
                .windows(2)
                .map(|w| ([w[0], w[1]], ChannelClass::Ship))
                .collect(),
        );

        let route = plan(
            [0.01, 0.05],
            [0.09, 0.05],
            &bbox(),
            &obstacles,
            Some(&channels),
            Some(&centerline),
            &centerline_config(),
        )
        .expect("the ship channel's centerline is the only way through the bank");

        assert!(
            route.centerline.iter().any(|on| *on),
            "the route should pass on the centerline: {:?}",
            route.path
        );
    }
}
