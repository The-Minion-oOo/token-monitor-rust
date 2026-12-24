use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Choices for the minutes between scans of the daily history behind the trend views.
pub const TREND_MINUTES: [u64; 5] = [5, 10, 15, 30, 60];
pub const DEFAULT_TREND_MINUTES: u64 = 15;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cadence {
    #[default]
    Live,
    Smart,
    Every5Minutes,
    Every15Minutes,
    Every30Minutes,
}

impl Cadence {
    pub const CHOICES: [Self; 5] = [
        Self::Live,
        Self::Smart,
        Self::Every5Minutes,
        Self::Every15Minutes,
        Self::Every30Minutes,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Live => "Live watch",
            Self::Smart => "Smart (10 minutes)",
            Self::Every5Minutes => "Every 5 minutes",
            Self::Every15Minutes => "Every 15 minutes",
            Self::Every30Minutes => "Every 30 minutes",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Live => "Collect when watched usage files change.",
            Self::Smart => "Collect after agent activity, with checks every 10 minutes.",
            _ => "Collect at this interval instead of watching files.",
        }
    }

    pub fn interval(self) -> Duration {
        Duration::from_secs(match self {
            Self::Live | Self::Every5Minutes => 300,
            Self::Smart => 600,
            Self::Every15Minutes => 900,
            Self::Every30Minutes => 1800,
        })
    }

    pub fn watches_sources(self) -> bool {
        matches!(self, Self::Live | Self::Smart)
    }
}
