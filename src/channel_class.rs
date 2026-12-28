//! Channel classes and the cost of each.
//!
//! - Ship channels and safety fairways cost the same as open water.
//! - Small-craft channels cost the least, other channels a bit less than open
//!   water.
//! - Turning basins, anchorage basins and overview-chart outlines cost the
//!   same as open water.
//! - `scripts/data/sql/channel_class.sql` sets the class of each channel.

/// What a charted channel (fairway or dredged area) is for.
///
/// Ordered from least to most restrictive. Where channels overlap, the most
/// restrictive class applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChannelClass {
    /// Intracoastal Waterway, small craft and small boat harbours, marinas.
    SmallCraft,
    /// Any other charted channel.
    General,
    /// Turning basins, anchorage basins, overview-chart outlines.
    NotARoute,
    /// Ship channels and safety fairways.
    Ship,
}

impl ChannelClass {
    /// The `chan_class` column value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SmallCraft => "small_craft",
            Self::General => "general",
            Self::NotARoute => "none",
            Self::Ship => "ship",
        }
    }

    /// Parses the `chan_class` column. Anything else is [`ChannelClass::General`].
    pub fn parse(text: Option<&str>) -> Self {
        match text {
            Some("small_craft") => Self::SmallCraft,
            Some("ship") => Self::Ship,
            Some("none") => Self::NotARoute,
            _ => Self::General,
        }
    }
}

/// Cost per metre inside a channel of each class. Open water is 1.0. No rate
/// is above 1.0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelRates {
    pub small_craft: f64,
    pub general: f64,
    pub not_a_route: f64,
    pub ship: f64,
}

impl Default for ChannelRates {
    fn default() -> Self {
        Self {
            small_craft: 0.5,
            general: 0.8,
            not_a_route: 1.0,
            ship: 1.0,
        }
    }
}

impl ChannelRates {
    /// Every channel at 0.20.
    pub fn legacy() -> Self {
        Self::uniform(0.20)
    }

    /// The rates for a request: by class, or [`ChannelRates::legacy`] when
    /// `by_class` is false.
    pub fn select(by_class: bool) -> Self {
        if by_class {
            Self::default()
        } else {
            Self::legacy()
        }
    }

    /// Every class at `rate`, for tests and comparisons.
    pub fn uniform(rate: f64) -> Self {
        Self {
            small_craft: rate,
            general: rate,
            not_a_route: rate,
            ship: rate,
        }
    }

    pub fn rate(&self, class: ChannelClass) -> f64 {
        match class {
            ChannelClass::SmallCraft => self.small_craft,
            ChannelClass::General => self.general,
            ChannelClass::NotARoute => self.not_a_route,
            ChannelClass::Ship => self.ship,
        }
    }

    /// The lowest rate of any class.
    pub fn min(&self) -> f64 {
        self.small_craft
            .min(self.general)
            .min(self.not_a_route)
            .min(self.ship)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_column_and_falls_back_to_general() {
        assert_eq!(ChannelClass::parse(Some("ship")), ChannelClass::Ship);
        assert_eq!(
            ChannelClass::parse(Some("small_craft")),
            ChannelClass::SmallCraft
        );
        assert_eq!(ChannelClass::parse(Some("none")), ChannelClass::NotARoute);
        assert_eq!(ChannelClass::parse(Some("general")), ChannelClass::General);
        assert_eq!(ChannelClass::parse(Some("other")), ChannelClass::General);
        assert_eq!(ChannelClass::parse(None), ChannelClass::General);
    }

    #[test]
    fn as_str_parses_back() {
        for class in [
            ChannelClass::SmallCraft,
            ChannelClass::General,
            ChannelClass::NotARoute,
            ChannelClass::Ship,
        ] {
            assert_eq!(ChannelClass::parse(Some(class.as_str())), class);
        }
    }

    #[test]
    fn ship_is_the_most_restrictive_class() {
        let classes = [
            ChannelClass::General,
            ChannelClass::Ship,
            ChannelClass::SmallCraft,
            ChannelClass::NotARoute,
        ];
        assert_eq!(classes.iter().max(), Some(&ChannelClass::Ship));
        assert!(ChannelClass::NotARoute > ChannelClass::General);
        assert!(ChannelClass::General > ChannelClass::SmallCraft);
    }

    #[test]
    fn default_rates_pull_only_toward_small_craft_and_general_channels() {
        let rates = ChannelRates::default();
        assert_eq!(rates.rate(ChannelClass::Ship), 1.0);
        assert_eq!(rates.rate(ChannelClass::NotARoute), 1.0);
        assert!(rates.rate(ChannelClass::SmallCraft) < rates.rate(ChannelClass::General));
        assert!(rates.rate(ChannelClass::General) < 1.0);
        assert_eq!(rates.min(), rates.small_craft);
    }

    #[test]
    fn legacy_rates_ignore_the_class() {
        let legacy = ChannelRates::select(false);
        assert_eq!(legacy, ChannelRates::uniform(0.20));
        assert_eq!(legacy.rate(ChannelClass::Ship), 0.20);
        assert_eq!(legacy.rate(ChannelClass::SmallCraft), 0.20);
        assert_eq!(ChannelRates::select(true), ChannelRates::default());
    }
}
