//! The limit readings the app already has, in one shape for the Edge Dock, the
//! floating bubble and the tray. Nothing here starts a request.

use super::{appearance::Palette, limit_settings, tool_limits};
use crate::tray_quota::{Observation, duration_label};
use crate::usage::Tool;
use chrono::{DateTime, Datelike, Local, TimeDelta, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A provider whose limits this version can read. Other names don't parse.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Provider(&'static str);

impl Provider {
    pub(super) const CODEX: Self = Self("codex");
    pub(super) const CLAUDE: Self = Self("claude");

    pub(super) fn find(id: &str) -> Option<Self> {
        [Self::CODEX, Self::CLAUDE]
            .into_iter()
            .find(|provider| provider.0 == id)
            .or_else(|| tool_limits::provider(id).map(|(id, _, _)| Self(id)))
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::CODEX => "Codex",
            Self::CLAUDE => "Claude Code",
            Self(id) => tool_limits::provider(id).map_or(id, |(_, label, _)| label),
        }
    }

    pub(super) fn short_label(self) -> &'static str {
        self.label().split(' ').next().unwrap_or_default()
    }

    fn vendor(self) -> &'static str {
        tool_limits::provider(self.0).map_or(self.0, |(_, _, vendor)| vendor)
    }

    pub(super) fn color(self, palette: Palette) -> eframe::egui::Color32 {
        palette.vendor(self.vendor())
    }

    /// The tracked tool behind the provider.
    pub(super) fn tool(self) -> Option<Tool> {
        let vendor = self.vendor();
        Tool::ALL.into_iter().find(|tool| tool.id() == vendor)
    }
}

impl Serialize for Provider {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0)
    }
}

impl<'de> Deserialize<'de> for Provider {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let id = String::deserialize(deserializer)?;
        Self::find(&id).ok_or_else(|| serde::de::Error::custom("unknown provider"))
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Kind {
    Session,
    Daily,
    Weekly,
    Billing,
    Other,
}

impl Kind {
    fn from_minutes(minutes: f64) -> Self {
        match minutes {
            m if m <= 0.0 => Self::Other,
            m if m < 1440.0 => Self::Session,
            m if m < 2880.0 => Self::Daily,
            m if m <= 10080.0 => Self::Weekly,
            _ => Self::Billing,
        }
    }
}

/// The window an item follows.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Choice {
    Secondary,
    Session,
    Daily,
    Weekly,
    Billing,
    Lowest,
    #[default]
    #[serde(other)]
    Primary,
}

impl Choice {
    pub(super) const ALL: [(Self, &str); 7] = [
        (Self::Primary, "Automatic"),
        (Self::Secondary, "Second window"),
        (Self::Session, "Session"),
        (Self::Daily, "Daily"),
        (Self::Weekly, "Weekly"),
        (Self::Billing, "Monthly"),
        (Self::Lowest, "Lowest remaining"),
    ];
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Window {
    pub(super) label: String,
    kind: Kind,
    /// A pool for one model or feature. It never stands for the whole account.
    extra: bool,
    pub(super) used: Option<f64>,
    /// A balance or another reading without a percentage.
    amount: Option<String>,
    pub(super) reset: Option<DateTime<Utc>>,
}

impl Window {
    pub(super) fn timed(minutes: u32, used: f64, reset: Option<DateTime<Utc>>) -> Self {
        Self {
            label: duration_label(minutes),
            kind: Kind::from_minutes(minutes.into()),
            extra: false,
            used: Some(used.clamp(0.0, 100.0)),
            amount: None,
            reset,
        }
    }

    pub(super) fn pool(mut self, name: Option<&str>) -> Self {
        if let Some(name) = name {
            self.label = format!("{name} {}", self.label);
            self.extra = true;
        }
        self
    }

    pub(super) fn named(
        label: String,
        minutes: Option<f64>,
        used: Option<f64>,
        amount: Option<String>,
        reset: Option<DateTime<Utc>>,
    ) -> Self {
        Self {
            label,
            kind: minutes.map_or(Kind::Other, Kind::from_minutes),
            extra: false,
            used: used.map(|used| used.clamp(0.0, 100.0)),
            amount,
            reset,
        }
    }

    pub(super) fn left(&self) -> Option<f64> {
        self.used.map(|used| 100.0 - used)
    }

    /// The reading without its label, such as `64%` or `$12.50`.
    pub(super) fn value(&self, show_used: bool) -> String {
        match (self.used, &self.amount) {
            (Some(used), _) => format!("{:.0}%", limit_settings::shown(used, show_used).0),
            (None, Some(amount)) => amount.clone(),
            (None, None) => "--".into(),
        }
    }

    /// The label and the reading, such as `5h 64% left`.
    fn brief(&self, show_used: bool) -> String {
        let mut text = format!("{} {}", self.label, self.value(show_used));
        if let Some(used) = self.used {
            text.push(' ');
            text.push_str(limit_settings::shown(used, show_used).1);
        }
        text
    }

    /// One card row. The reset is a clock time, so an open card needs no timer.
    pub(super) fn row(&self, show_used: bool) -> String {
        let mut row = self.brief(show_used);
        if let Some(reset) = self.reset {
            let reset = reset.with_timezone(&Local);
            let format = if reset.num_days_from_ce() == Local::now().num_days_from_ce() {
                "%H:%M"
            } else {
                "%b %-d, %H:%M"
            };
            row.push_str(&format!(" · resets {}", reset.format(format)));
        }
        row
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Quota {
    pub(super) provider: Provider,
    pub(super) windows: Vec<Window>,
    /// When the reading is too old or one of its windows resets.
    pub(super) until: DateTime<Utc>,
}

impl Quota {
    /// `None` once the reading is out of date or every window has reset.
    pub(super) fn new(
        provider: Provider,
        checked: DateTime<Utc>,
        max_age: TimeDelta,
        windows: impl IntoIterator<Item = Window>,
        now: DateTime<Utc>,
    ) -> Option<Self> {
        let expiry = checked + max_age;
        if checked > now || now >= expiry {
            return None;
        }
        let windows: Vec<_> = windows
            .into_iter()
            .filter(|window| window.reset.is_none_or(|reset| reset > now))
            .collect();
        let until = windows
            .iter()
            .filter_map(|window| window.reset)
            .fold(expiry, DateTime::min);
        (!windows.is_empty()).then_some(Self {
            provider,
            windows,
            until,
        })
    }

    pub(super) fn local_codex(reading: &Observation, now: DateTime<Utc>) -> Option<Self> {
        let windows = reading.current(now).0.map(|window| {
            Window::timed(
                window.window_minutes,
                window.used_percent,
                window.reset_at(),
            )
        });
        Self::new(
            Provider::CODEX,
            reading.at(),
            crate::tray_quota::MAX_AGE,
            windows,
            now,
        )
    }

    /// The provider and its first two windows on one line.
    pub(super) fn summary(&self, show_used: bool) -> String {
        let windows = [Choice::Primary, Choice::Secondary].map(|choice| self.window(choice));
        let mut text = String::from(self.provider.label());
        for window in windows.into_iter().flatten() {
            text.push_str(" · ");
            text.push_str(&window.brief(show_used));
        }
        text
    }

    pub(super) fn window(&self, choice: Choice) -> Option<&Window> {
        let mut windows: Vec<_> = self.windows.iter().filter(|window| !window.extra).collect();
        windows.sort_by_key(|window| (window.used.is_none(), window.kind));
        let kind = match choice {
            Choice::Primary => {
                return windows
                    .first()
                    .copied()
                    .or_else(|| self.lowest(self.windows.iter()));
            }
            Choice::Secondary => return windows.get(1).copied(),
            Choice::Lowest => return self.lowest(windows.into_iter()),
            Choice::Session => Kind::Session,
            Choice::Daily => Kind::Daily,
            Choice::Weekly => Kind::Weekly,
            Choice::Billing => Kind::Billing,
        };
        windows.into_iter().find(|window| window.kind == kind)
    }

    fn lowest<'a>(&self, windows: impl Iterator<Item = &'a Window>) -> Option<&'a Window> {
        windows
            .filter(|window| window.used.is_some())
            .min_by(|a, b| b.used.partial_cmp(&a.used).unwrap())
    }

    /// The window for a headline. An account window with nothing left stops
    /// every other one, so it replaces an automatic choice.
    pub(super) fn headline(&self, choice: Choice) -> Option<&Window> {
        let spent = (choice == Choice::Primary)
            .then(|| self.window(Choice::Lowest))
            .flatten()
            .filter(|window| window.left() == Some(0.0));
        spent.or_else(|| self.window(choice))
    }
}

pub(super) fn find(quotas: &[Quota], provider: Provider) -> Option<&Quota> {
    quotas.iter().find(|quota| quota.provider == provider)
}

/// Codex and Claude Code, then every provider with a reading or already in use.
pub(super) fn offered(quotas: &[Quota], used: Option<Provider>) -> Vec<Provider> {
    let mut offered = vec![Provider::CODEX, Provider::CLAUDE];
    for provider in quotas.iter().map(|quota| quota.provider).chain(used) {
        if !offered.contains(&provider) {
            offered.push(provider);
        }
    }
    offered
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::windows) fn quota(provider: Provider, windows: Vec<Window>) -> Quota {
        let now = Utc::now();
        Quota::new(provider, now, TimeDelta::minutes(5), windows, now).unwrap()
    }

    #[test]
    fn windows_follow_the_choice_and_a_spent_one_leads() {
        let codex = |session, weekly| {
            quota(
                Provider::CODEX,
                vec![
                    Window::timed(300, 99.0, None).pool(Some("Spark")),
                    Window::timed(10080, weekly, None),
                    Window::timed(300, session, None),
                ],
            )
        };
        let reading = codex(36.0, 58.0);
        let value = |choice| reading.headline(choice).map(|window| window.value(false));
        assert_eq!(value(Choice::Primary).unwrap(), "64%");
        assert_eq!(value(Choice::Secondary).unwrap(), "42%");
        assert_eq!(value(Choice::Lowest).unwrap(), "42%");
        assert_eq!(value(Choice::Weekly).unwrap(), "42%");
        assert_eq!(value(Choice::Billing), None);
        let primary = reading.window(Choice::Primary).unwrap();
        assert_eq!(primary.value(true), "36%");
        assert_eq!(
            (primary.row(false), primary.row(true)),
            ("5h 64% left".into(), "5h 36% used".into())
        );
        let spent = codex(0.0, 100.0);
        assert_eq!(spent.headline(Choice::Primary).unwrap().value(false), "0%");
        assert_eq!(
            spent.headline(Choice::Session).unwrap().value(false),
            "100%"
        );
    }

    #[test]
    fn a_reading_expires_and_drops_windows_that_have_reset() {
        let now = Utc::now();
        let soon = now + TimeDelta::minutes(2);
        let windows = || {
            [
                Window::timed(300, 10.0, Some(soon)),
                Window::timed(10080, 20.0, Some(now + TimeDelta::days(2))),
            ]
        };
        let read = |at| Quota::new(Provider::CLAUDE, now, TimeDelta::minutes(5), windows(), at);
        let first = read(now).unwrap();
        assert_eq!((first.windows.len(), first.until), (2, soon));
        let later = read(soon).unwrap();
        assert_eq!(later.windows.len(), 1);
        assert_eq!(later.until, now + TimeDelta::minutes(5));
        assert!(read(now + TimeDelta::minutes(5)).is_none());
        assert!(read(now - TimeDelta::seconds(1)).is_none());
    }

    #[test]
    fn balances_keep_their_own_text_and_unknown_providers_do_not_parse() {
        let balance = Window::named("Balance".into(), None, None, Some("USD 12.50".into()), None);
        assert_eq!(balance.value(true), "USD 12.50");
        assert_eq!(balance.row(false), "Balance USD 12.50");
        assert_eq!(balance.left(), None);
        for id in ["codex", "claude", "deepseek"] {
            let saved = serde_json::to_string(&Provider::find(id).unwrap()).unwrap();
            assert_eq!(saved, format!("\"{id}\""));
            assert_eq!(
                serde_json::from_str::<Provider>(&saved).unwrap(),
                Provider::find(id).unwrap()
            );
        }
        assert!(serde_json::from_str::<Provider>("\"from-2030\"").is_err());
        assert_eq!(
            serde_json::from_str::<Choice>("\"fortnight\"").unwrap(),
            Choice::Primary
        );
        assert_eq!(Provider::CLAUDE.tool(), Some(Tool::Claude));
    }
}
