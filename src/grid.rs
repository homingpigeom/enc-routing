//! Deterministic, costed grid routing through navigable water.

use std::time::Duration;

use crate::LonLat;

mod layout;
mod search;

pub use layout::MIN_CELL_SIZE_M;
pub use search::plan;

#[derive(Clone, Copy)]
pub struct GridConfig {
    pub cell_size_m: f64,
    pub channel_cost: f64,
    pub smooth: bool,
    pub corner_radius_m: f64,
    pub timing: bool,
    /// Put prebuilt channel centerlines into the A* graph as nodes, rather
    /// than only map-matching to them afterwards. A uniform lattice cannot
    /// connect through a channel narrower than its own spacing; a centerline
    /// can, at any width. On by default, and inert when no centerline is
    /// available.
    pub centerline_nodes: bool,
    /// After shortcutting, re-sample the result and solve for the shortest
    /// chain between the samples, rather than keeping what the single greedy
    /// pass produced. On by default: the result is never longer than the
    /// greedy one.
    pub tighten: bool,
}

impl Default for GridConfig {
    fn default() -> Self {
        Self {
            cell_size_m: 100.0,
            channel_cost: 0.20,
            smooth: true,
            corner_radius_m: 500.0,
            timing: false,
            centerline_nodes: true,
            tighten: true,
        }
    }
}

/// A finished grid route. Per-pass geometry and counts live in `passes`;
/// `timing` is their sum.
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
    /// `edge_stays_in_channel` calls made to price a step into channel water.
    pub channel_edge: Duration,
    pub channel_edge_checks: usize,
    pub search: Duration,
}

#[cfg(test)]
mod tests {
    use geo::polygon;

    use super::*;
    use crate::{
        debug,
        enc::{BBox, collision::is_collision},
        test_support::{channel_index, obstacle_index},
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
            channel_cost: 0.01,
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

    /// These two tests pin the draft check on centerlines: the same centerline must
    /// be usable in open water and refused where it would cross something the
    /// vessel cannot pass.
    ///
    /// What stops it here is the edge check: a segment entering the bank has to
    /// cross its boundary. The destination check in the centerline expansion is
    /// defence in depth rather than the thing under test: every route onto a
    /// vertex already passes `is_collision` on the way in, so reaching a blocked
    /// vertex without crossing a boundary should not be possible. Removing that
    /// check leaves these tests passing, which is worth knowing before trusting
    /// them to cover it.
    fn straight_centerline() -> crate::CenterlineNetwork {
        let points: Vec<crate::LonLat> =
            (0..=16).map(|i| [0.01 + i as f64 * 0.005, 0.05]).collect();
        crate::CenterlineNetwork::new(points.windows(2).map(|w| [w[0], w[1]]).collect())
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
        // A bank straddling the centerline, spanning the whole search area so no
        // lattice detour exists either.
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

    /// A centerline bowed 10% longer than the straight line, inside a channel that
    /// covers the whole area. At 0.18 per metre against the lattice's 0.20 it is
    /// the cheaper route, but only an admissible heuristic finds it: priced at
    /// 0.20, every centerline node's estimate exceeds the straight lattice chain's
    /// and the destination is popped before the centerline is expanded.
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
        let interpolate = |from: crate::LonLat, to: crate::LonLat, t: f64| {
            [
                from[0] + (to[0] - from[0]) * t,
                from[1] + (to[1] - from[1]) * t,
            ]
        };
        let points: Vec<crate::LonLat> = (0..=16)
            .map(|i| interpolate(start, apex, i as f64 / 16.0))
            .chain((1..=16).map(|i| interpolate(apex, destination, i as f64 / 16.0)))
            .collect();
        let centerline =
            crate::CenterlineNetwork::new(points.windows(2).map(|w| [w[0], w[1]]).collect());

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
}
