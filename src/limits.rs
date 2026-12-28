//! Allowed values for route settings, shared by the CLI and the server.

use crate::{LonLat, grid::MIN_CELL_SIZE_M};

/// Default search margin as a fraction of the route's diagonal.
pub const DEFAULT_CORRIDOR: f64 = 0.75;

/// An inclusive range a setting must fall inside.
pub struct Range {
    pub low: f64,
    pub high: f64,
}

impl Range {
    /// Returns `value`, or an error that names the setting.
    pub fn check(&self, name: &str, value: f64) -> Result<f64, String> {
        if (self.low..=self.high).contains(&value) {
            Ok(value)
        } else {
            Err(format!(
                "{name} must be between {} and {}, got {value}",
                self.low, self.high
            ))
        }
    }
}

pub const DRAFT: Range = Range {
    low: 0.1,
    high: 30.0,
};
pub const AIR_DRAFT: Range = Range {
    low: 0.0,
    high: 100.0,
};
pub const SIMPLIFY: Range = Range {
    low: 0.0,
    high: 1.0,
};
pub const MIN_LEG_M: Range = Range {
    low: 0.0,
    high: 10_000.0,
};
pub const CORRIDOR: Range = Range {
    low: 0.05,
    high: 1.0,
};
pub const GRID_CELL_M: Range = Range {
    low: MIN_CELL_SIZE_M,
    high: 500.0,
};
pub const CORNER_RADIUS_M: Range = Range {
    low: 0.0,
    high: 2_000.0,
};

/// Rejects a point that is not a valid longitude and latitude.
pub fn check_point(label: &str, point: LonLat) -> Result<(), String> {
    if (-180.0..=180.0).contains(&point[0]) && (-90.0..=90.0).contains(&point[1]) {
        Ok(())
    } else {
        Err(format!("{label} {point:?} is not a valid lon,lat"))
    }
}

/// The name of a stop in error messages: `start`, `waypoint N` or
/// `destination`.
pub fn stop_label(index: usize, total: usize) -> String {
    if index == 0 {
        "start".to_string()
    } else if index == total - 1 {
        "destination".to_string()
    } else {
        format!("waypoint {index}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GridConfig, LoadOptions};

    #[test]
    fn ranges_bracket_the_defaults() {
        let grid = GridConfig::default();
        let cases = [
            (&DRAFT, LoadOptions::default().draft_m),
            (&CORRIDOR, DEFAULT_CORRIDOR),
            (&GRID_CELL_M, grid.cell_size_m),
            (&CORNER_RADIUS_M, grid.corner_radius_m),
            (&SIMPLIFY, grid.simplify),
            (&MIN_LEG_M, grid.min_leg_m),
        ];
        for (range, default) in cases {
            assert_eq!(range.check("setting", default), Ok(default));
        }
    }

    #[test]
    fn out_of_range_is_rejected() {
        for value in [0.0, 1.5, f64::NAN, f64::INFINITY] {
            assert!(CORRIDOR.check("corridor", value).is_err(), "{value} passed");
        }
    }

    #[test]
    fn points_must_be_finite_lon_lat() {
        assert!(check_point("start", [-76.5, 39.2]).is_ok());
        assert!(check_point("start", [f64::NAN, 39.2]).is_err());
        assert!(check_point("start", [-181.0, 39.2]).is_err());
        assert!(check_point("start", [-76.5, 91.0]).is_err());
    }
}
