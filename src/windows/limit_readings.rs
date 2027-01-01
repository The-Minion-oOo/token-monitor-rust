//! The limit readings the app already has, in one shape for Home, the Dashboard, the
//! Edge Dock, the floating bubble and the tray. Nothing here starts a request.

use super::appearance::Palette;
use super::codex_limits::history::Sample;
use super::currency::written;
use super::hub_receiver::AccountIdentity;
use super::tool_limits::money;
use super::{limit_providers, limit_settings, tool_limits};
use crate::desktop_locale::{Language, language};
use crate::desktop_look::rows::{choices, menu};
use crate::hub::shared_settings::has_address;
use crate::tray_quota::{self, Observation, duration_label};
use crate::usage::Tool;
use chrono::{DateTime, Datelike, Local, TimeDelta, Utc};
use eframe::egui::Ui;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::cmp::Ordering;
use std::sync::Arc;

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
            .or_else(|| tool_limits::provider(id).map(|(id, _)| Self(id)))
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::CODEX | Self::CLAUDE => self.entry().settings_label,
            Self(id) => tool_limits::provider(id).map_or(id, |(_, label)| label),
        }
    }

    pub(super) fn id(self) -> &'static str {
        self.0
    }

    /// Where its readings come from, in the desktop app's words.
    pub(super) fn source(self) -> &'static str {
        match self {
            Self::CODEX => "RPC",
            Self::CLAUDE => "Local",
            Self(id) => tool_limits::source_name(id),
        }
    }

    /// The tool in the catalogue this provider belongs to.
    pub(super) fn entry(self) -> &'static limit_providers::Entry {
        limit_providers::find(self.0).expect("every provider is in the catalogue")
    }

    /// The logo of the service behind it. A third-party account can be one of several.
    pub(super) fn logo(self) -> &'static str {
        match self.0 {
            "newapi-account" | "newapi-key" => "newapi",
            "sub2api" => "sub2api",
            _ => self.entry().id,
        }
    }

    pub(super) fn short_label(self) -> &'static str {
        self.label().split(' ').next().unwrap_or_default()
    }

    fn vendor(self) -> &'static str {
        self.entry().color
    }

    pub(super) fn color(self, palette: Palette) -> eframe::egui::Color32 {
        palette.vendor(self.vendor())
    }

    /// The tracked tool behind the provider.
    pub(super) fn tool(self) -> Option<Tool> {
        let vendor = self.vendor();
        // The API credits have the color of Codex, which doesn't use them.
        if self.entry().id == limit_providers::OPENAI {
            return None;
        }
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

    /// Most providers name a window without giving its length.
    pub(super) fn from_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "5-hour" | "5h" | "five_hour" | "five-hour" | "session" => Self::Session,
            "daily" => Self::Daily,
            "weekly" => Self::Weekly,
            "monthly" => Self::Billing,
            _ => Self::Other,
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
    /// One window by its ID.
    Window(u32),
    #[default]
    #[serde(other)]
    Primary,
}

impl Choice {
    pub(super) const ALL: [(Self, &str); 7] = [
        (Self::Primary, "Automatic"),
        (Self::Secondary, "Secondary quota"),
        (Self::Session, "Session"),
        (Self::Daily, "Daily"),
        (Self::Weekly, "Weekly"),
        (Self::Billing, "Monthly"),
        (Self::Lowest, "Lowest remaining"),
    ];
}

/// How the last check of a provider ended.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Status {
    /// Nothing has been read and no check is on its way.
    #[default]
    Idle,
    /// The first check has not finished yet.
    Pending,
    Ready,
    SignedOut,
    /// A Cline app sign-in needs to be renewed in Cline.
    ClineSignedOut,
    /// The provider refused the saved credential, or it is damaged.
    Rejected,
    /// Its CLI, its local source or its credential is missing, or the CLI is too old.
    NotSetUp,
    /// WorkBuddy saved a session tagged as encrypted by the app.
    AppSessionEncrypted,
    RateLimited,
    Unavailable,
    /// The keyring of this computer is locked, or the user didn't let the app use it.
    Locked,
}

impl Status {
    /// Whether the last good reading stays, as an old one, until a later check.
    pub(super) fn passes(self) -> bool {
        matches!(self, Self::RateLimited | Self::Unavailable | Self::Locked)
    }
}

/// An enabled provider with its last good reading, which can be out of date.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct State {
    pub(super) provider: Provider,
    pub(super) status: Status,
    pub(super) quota: Option<Quota>,
    /// The saved account it belongs to. `None` for a sign-in on this computer.
    pub(super) account: Option<u64>,
    /// Codex on this computer is signed in to it.
    pub(super) signed_in: bool,
}

impl State {
    /// Takes over what another way to read the same account adds: its balance, or all of it
    /// while this one has no current reading.
    pub(super) fn join(&mut self, other: Self, now: DateTime<Utc>) {
        let current = |state: &Self| state.quota.as_ref()?.current(now);
        let Some(mut added) = current(&other) else {
            return;
        };
        if current(self).is_some() {
            added.windows.retain(|window| window.money.is_some());
            if let Some(own) = &mut self.quota {
                own.windows.append(&mut added.windows);
            }
            return;
        }
        added.provider = self.provider;
        // It stays the same account for a Hub.
        let own = self.quota.take().map(|own| own.accounts);
        if let Some(own) = own.filter(|own| !own.is_empty()) {
            added.accounts = own;
        }
        self.status = other.status;
        self.quota = Some(added);
    }
}

/// What a plan that ran out shows in place of an amount.
pub(super) const ENDED: &str = "Expired";

/// One account behind a reading. The key identifies it on the paired Hub, so it
/// stays out of logs and reports.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Account {
    pub(super) key: Option<AccountIdentity>,
    pub(super) plan: Option<String>,
    /// A prepaid balance, or `∞`.
    pub(super) credits: Option<String>,
    pub(super) reset_credits: Option<u64>,
    /// When the saved resets expire, the first one first.
    pub(super) reset_ends: Vec<DateTime<Utc>>,
    /// The address or the name in the provider's own answer. It isn't sent to a Hub.
    pub(super) name: Option<String>,
    /// Only for a reading of another computer.
    pub(super) origin: Option<Origin>,
}

/// What a Hub says about the reading of another computer.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Origin {
    /// Tells its account from the others of the provider.
    pub(super) key: Option<String>,
    /// The address or the name of the account.
    pub(super) name: Option<String>,
    pub(super) device: Option<String>,
    pub(super) source: Option<&'static str>,
}

/// The names of Token Monitor for windows that have a longer one here.
const NAMES: [(&str, &str, &str); 26] = [
    ("commandcode", "Monthly credits", "Monthly"),
    ("commandcode", "Purchased credits", "Top-up"),
    ("copilot", "Premium requests", "Premium"),
    ("copilot", "Chat requests", "Chat"),
    ("deepseek", "Available balance", "Balance"),
    ("factory", "Standard · 5-hour", "5-hour"),
    ("factory", "Standard · Weekly", "Weekly"),
    ("factory", "Standard · Monthly", "Monthly"),
    ("factory", "Droid Core · 5-hour", "Core 5-hour"),
    ("factory", "Droid Core · Weekly", "Core Weekly"),
    ("factory", "Droid Core · Monthly", "Core Monthly"),
    ("hark", "Daily tokens", "Daily"),
    ("hark", "Monthly tokens", "Monthly"),
    ("kiro", "Included plan credits", "Credits"),
    ("minimax", "5-hour", "5h"),
    ("ollama", "5-hour", "Session"),
    ("ollama", "Monthly included usage", "Included credits"),
    ("ollama", "Monthly included balance", "Included credits"),
    ("opencode", "5-hour", "Session"),
    ("opendesign", "5-hour", "Session"),
    ("openrouter", "Credits", "Balance"),
    ("openrouter", "Daily key limit", "Daily limit"),
    ("openrouter", "Weekly key limit", "Weekly limit"),
    ("openrouter", "Monthly key limit", "Monthly limit"),
    ("workbuddy", "Enterprise credits", "Credits"),
    ("workbuddy", "Personal credits", "Credits"),
];

fn shown_name(provider: &str, window: &Window) -> Option<String> {
    if provider == "claude" && window.minutes == 10_080 {
        // The week of one model is called like the model.
        let model = window.label.strip_suffix(&duration_label(window.minutes))?;
        return Some(model.trim().to_owned()).filter(|model| !model.is_empty());
    }
    if provider == "cursor" && window.label == "Included usage" {
        let week = window
            .length
            .is_some_and(|length| length <= TimeDelta::days(8));
        return Some(if week { "Weekly" } else { "Monthly" }.into());
    }
    current_name(provider, &window.label).map(Into::into)
}

/// Whether the amount of a limit stands below its bar. Token Monitor leaves it out where the
/// percentage says enough.
fn shows_amount(provider: &str, window: &Window) -> bool {
    let own = [
        "hark",
        "kimi",
        "kiro",
        "minimax",
        "mistral",
        "notion",
        "qoder",
        "openrouter",
        "vercel",
    ];
    match provider {
        "commandcode" => matches!(window.label.as_str(), "Monthly credits" | "Monthly"),
        "zai" | "zaiteam" | "zed" => true,
        _ => own.contains(&provider) || matches!(window.foot, Some(Foot::Lead(_))),
    }
}

/// The name that took the place of an earlier one.
pub(super) fn current_name(provider: &str, label: &str) -> Option<&'static str> {
    let mut names = NAMES.iter();
    let found = names.find(|(own, old, _)| (*own, *old) == (provider, label));
    found.map(|(_, _, name)| *name)
}

/// What a limit counts, for the line below its bar.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Foot {
    /// Such as `120/500`.
    Count {
        used: f64,
        limit: f64,
    },
    /// Such as `124M / 305M`.
    Tokens {
        used: f64,
        limit: f64,
    },
    /// Such as `$47.42 / $70.00`.
    Money {
        used: f64,
        limit: f64,
        currency: String,
    },
    Text(String),
    /// Stands at the top in place of the percentage, such as `$2.35 / $20.00`.
    Lead(String),
}

impl Foot {
    /// Counts what is used or what is left, as the bar does.
    pub(super) fn text(&self, show_used: bool, compact: impl Fn(u128) -> String) -> String {
        let shown = |used: f64, limit: f64| {
            if show_used {
                used
            } else {
                (limit - used).max(0.0)
            }
        };
        match self {
            Self::Count { used, limit } => {
                let plain = |value: f64| ((value * 100.0).round() / 100.0).to_string();
                format!("{}/{}", plain(shown(*used, *limit)), plain(*limit))
            }
            Self::Tokens { used, limit } => {
                let count = |value: f64| compact(value.max(0.0).round() as u128);
                format!("{} / {}", count(shown(*used, *limit)), count(*limit))
            }
            Self::Money {
                used,
                limit,
                currency,
            } => {
                let money = |value: f64| written(currency, &format!("{value:.2}"));
                format!("{} / {}", money(shown(*used, *limit)), money(*limit))
            }
            Self::Text(text) => text.clone(),
            Self::Lead(_) => String::new(),
        }
    }
}

/// Credits a window counts, for adding up several accounts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Credits {
    pub(super) used: f64,
    pub(super) limit: f64,
    pub(super) left: f64,
}

/// The name of the row that says it, also in the list of usage items.
pub(super) const SPEND: &str = "Spend";

/// What was spent from a balance.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Spend {
    pub(super) currency: String,
    /// What the spend of the days is worked out from when the provider doesn't give it.
    pub(super) counter: Option<Counter>,
    pub(super) today: Option<f64>,
    /// The last seven days with today.
    pub(super) week: Option<f64>,
    pub(super) month: Option<f64>,
    pub(super) total: Option<f64>,
    /// When the app began to add up the total. `None` if the provider gives it.
    pub(super) since: Option<DateTime<Utc>>,
}

/// An amount that moves with each use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Counter {
    /// It gets smaller, and a top-up makes it larger.
    Left(f64),
    /// It gets larger.
    Spent(f64),
}

impl Spend {
    /// The row below a balance: its summary, and the parts for the info mark when they say
    /// more than the summary.
    pub(super) fn note(&self, language: Language) -> Option<Window> {
        let amount = |value: f64| written(&self.currency, &money(value));
        let parts = [
            ("Today", self.today),
            ("Week", self.week),
            ("Month", self.month),
            ("All time", self.total),
        ];
        let parts = parts.into_iter();
        let mut parts: Vec<_> = parts
            .filter_map(|(period, value)| Some((period, amount(value?))))
            .collect();
        let main = |period: &str| matches!(period, "Today" | "Month");
        let preferred = parts.iter().any(|(period, _)| main(period));
        let shown = parts
            .iter()
            .filter(|(period, _)| !preferred || main(period));
        let shown = shown.take(2).map(|(period, amount)| match *period {
            "Today" => language.fill("Today {value}", &[("value", amount)]),
            "Month" => language.fill("Month {value}", &[("value", amount)]),
            period => format!("{} {amount}", language.phrase(period)),
        });
        let shown: Vec<_> = shown.collect();
        if shown.is_empty() {
            return None;
        }
        // An amount the app adds up itself says when that began.
        if let Some(since) = self.since.filter(|_| self.total.is_some())
            && let Some((_, total)) = parts.last_mut()
        {
            let date = since.with_timezone(&Local).format("%Y-%m-%d");
            let since = language.fill("since {date}", &[("date", &date)]);
            *total = format!("{total} ({since})");
        }
        let more = parts.len() > shown.len() || self.since.is_some();
        let summary = shown.join(" · ");
        let mut row = Window::named(SPEND.into(), None, None, Some(summary), None);
        row.note_only = true;
        let details = parts.into_iter();
        let details = details.map(|(period, amount)| LocalDetail::Text(period, amount));
        row.local_details = more.then(|| details.collect());
        Some(row)
    }
}

pub(super) const ANTIGRAVITY_WEEKLY_BLOCK: &str =
    "You have hit your weekly limit, the 5-hour limit does not currently apply.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AntigravityLane {
    Unreported,
    Unavailable,
    BlockedByWeekly,
}

/// Grouped Antigravity labels use a period suffix. Legacy labels name only a model.
pub(super) fn antigravity_group(label: &str, kind: Kind) -> Option<&str> {
    let (group, period) = label.trim().rsplit_once(char::is_whitespace)?;
    if !matches!(kind, Kind::Session | Kind::Weekly) || Kind::from_name(period) != kind {
        return None;
    }
    let group = group.trim_end().trim_end_matches('·').trim_end();
    (!group.is_empty()).then_some(group)
}

/// Provider details shown on the reading computer. They are not totals or Hub fields.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum LocalDetail {
    Text(&'static str, String),
    Count(&'static str, u64),
}

impl LocalDetail {
    pub(super) fn text(&self, language: Language) -> String {
        let (label, value) = match self {
            Self::Text(label, value) => (*label, std::borrow::Cow::Borrowed(value.as_str())),
            Self::Count(label, value) => (*label, language.count(value).into()),
        };
        format!("{} · {value}", language.phrase(label))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct TypeSafeUsage {
    pub(super) today: Option<u64>,
    pub(super) week: Option<u64>,
    pub(super) month: u64,
    pub(super) input: Option<u64>,
    pub(super) output: Option<u64>,
    pub(super) requests: Option<u64>,
    pub(super) estimate: Option<f64>,
}

impl TypeSafeUsage {
    fn details(&self) -> Arc<[LocalDetail]> {
        let counters = [
            ("Today Tokens", self.today),
            ("Last 7 days", self.week),
            ("Month tokens", Some(self.month)),
            ("Input tokens", self.input),
            ("Output tokens", self.output),
            ("Requests", self.requests),
        ];
        let mut rows: Vec<_> = counters
            .into_iter()
            .filter_map(|(label, count)| Some(LocalDetail::Count(label, count?)))
            .collect();
        if let Some(estimate) = self.estimate {
            let value = if 0.0 < estimate && estimate < 0.00005 {
                "<$0.0001".into()
            } else {
                format!("${estimate:.4}")
            };
            rows.push(LocalDetail::Text("Estimated spend", value));
        }
        rows.into()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Window {
    /// Its account's place in `Quota::accounts`.
    pub(super) owner: usize,
    /// What the provider adds, such as `$5.00 used of $20.00`.
    pub(super) detail: Option<String>,
    pub(super) local_details: Option<Arc<[LocalDetail]>>,
    /// The detail gives an exact amount spent or enough amounts to calculate it.
    pub(super) spend_detail: bool,
    /// The provider supplied a number without a quota meter.
    pub(super) note_only: bool,
    pub(super) foot: Option<Foot>,
    pub(super) typesafe_usage: Option<Arc<TypeSafeUsage>>,
    pub(super) label: String,
    /// What the screen calls it in place of its label, which stays the same in the history.
    pub(super) shown: Option<String>,
    /// The length of a Codex or Claude window. Zero for the other providers.
    pub(super) minutes: u32,
    /// How long it runs before it resets, when that is known.
    pub(super) length: Option<TimeDelta>,
    pub(super) kind: Kind,
    /// It covers everything the account can use. A pool for one model or
    /// feature doesn't, so an empty one says nothing about the rest.
    account: bool,
    /// A pool a provider reports beside the account's own windows.
    pub(super) extra: bool,
    pub(super) used: Option<f64>,
    pub(super) antigravity_lane: Option<AntigravityLane>,
    /// A balance or another reading without a percentage.
    pub(super) amount: Option<String>,
    /// The currency and the number of a balance, or of what was `spent`.
    pub(super) money: Option<(String, String)>,
    /// A prepaid credit balance with its own unit and no denominator.
    pub(super) credit_balance: Option<f64>,
    pub(super) spent: bool,
    pub(super) spend: Option<Spend>,
    pub(super) credits: Option<Credits>,
    pub(super) reset: Option<DateTime<Utc>>,
    pub(super) end: End,
}

/// What happens at the `reset` of a window.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum End {
    /// It fills up again.
    #[default]
    Reset,
    /// What is left goes.
    Expiry,
    /// Some of it fills up and some goes.
    Mixed,
}

impl End {
    /// The names a Hub uses.
    const NAMES: [(Self, &str); 3] = [
        (Self::Reset, "reset"),
        (Self::Expiry, "expiry"),
        (Self::Mixed, "mixed"),
    ];

    pub(super) fn name(self) -> &'static str {
        Self::NAMES[self as usize].1
    }

    /// An unknown name counts as a reset.
    pub(super) fn from_name(name: Option<&str>) -> Self {
        let mut names = Self::NAMES.into_iter();
        let named = names.find(|(_, own)| Some(*own) == name);
        named.map_or(Self::Reset, |(end, _)| end)
    }
}

/// A Codex plan in the words of the desktop app. Codex names its three Pro tiers by price.
pub(super) fn codex_plan(name: &str) -> Option<String> {
    if name.len() > 64 || has_address(name) || name.contains(char::is_control) {
        return None;
    }
    let name = name.to_lowercase();
    let words = name.split(|letter: char| letter.is_whitespace() || "_-".contains(letter));
    let words = words.filter(|word| !word.is_empty());
    let words = words.skip_while(|word| ["codex", "chatgpt", "openai"].contains(word));
    let words: Vec<_> = words.collect();
    Some(match words.join(" ").as_str() {
        "" => return None,
        "pro" => "Pro 200".into(),
        "prolite" | "pro lite" => "Pro 100".into(),
        "promax" | "pro max" => "Pro 500".into(),
        "teams" => "Team".into(),
        "enterprise cbp usage based" => "Enterprise".into(),
        "self serve business usage based" => "Business".into(),
        _ => {
            let shown = words.iter().map(|word| match *word {
                "ai" | "api" | "cbp" | "gpt" | "k12" => word.to_uppercase(),
                word => {
                    let mut letters = word.chars();
                    let first = letters.next().into_iter().flat_map(char::to_uppercase);
                    first.chain(letters).collect()
                }
            });
            shown.collect::<Vec<_>>().join(" ")
        }
    })
}

/// Credits with two decimals. Other texts stay as they are.
pub(super) fn credits_text(credits: &str) -> String {
    match credits.parse::<f64>() {
        Ok(credits) if credits.is_finite() => format!("{credits:.2}"),
        _ => credits.to_owned(),
    }
}

/// A percentage with the word that says which way it counts, or an amount.
pub(super) fn reading(language: Language, window: &Window, show_used: bool) -> String {
    let value = window.value(language, show_used);
    match window.used {
        Some(used) => {
            let word = limit_settings::shown(used, show_used).1;
            format!("{value} {}", language.phrase(word))
        }
        None => value,
    }
}

/// The length of a window of so many minutes.
pub(super) fn lasting(minutes: f64) -> Option<TimeDelta> {
    TimeDelta::try_seconds((minutes * 60.0) as i64).filter(|length| *length > TimeDelta::zero())
}

/// Whether a provider can mean this reset. A wrong unit gives one that local time or a
/// chart has no room for.
pub(super) fn plausible(reset: &DateTime<Utc>) -> bool {
    (2000..2100).contains(&reset.year())
}

impl Window {
    pub(super) fn timed(minutes: u32, used: f64, reset: Option<DateTime<Utc>>) -> Self {
        Self {
            owner: 0,
            detail: None,
            local_details: None,
            label: duration_label(minutes),
            minutes,
            length: lasting(minutes.into()),
            kind: Kind::from_minutes(minutes.into()),
            account: true,
            extra: false,
            used: Some(used.clamp(0.0, 100.0)),
            antigravity_lane: None,
            amount: None,
            money: None,
            credit_balance: None,
            spent: false,
            spend_detail: false,
            note_only: false,
            foot: None,
            shown: None,
            typesafe_usage: None,
            credits: None,
            spend: None,
            reset: reset.filter(plausible),
            end: End::Reset,
        }
    }

    pub(super) fn pool(mut self, name: Option<&str>) -> Self {
        if let Some(name) = name {
            self.label = format!("{name} {}", self.label);
            self.account = false;
            self.extra = true;
        }
        self
    }

    /// The additional pool before `timed` appended the window's length.
    pub(super) fn additional_name(&self) -> Option<&str> {
        let label = self.label.trim();
        let name = if self.minutes > 0 {
            let duration = duration_label(self.minutes);
            if label == duration {
                return None;
            }
            label
                .strip_suffix(&duration)
                .and_then(|name| name.strip_suffix(' '))
                .unwrap_or(label)
                .trim_end()
        } else {
            label
        };
        (!name.is_empty()).then_some(name)
    }

    pub(super) fn named(
        label: String,
        minutes: Option<f64>,
        used: Option<f64>,
        amount: Option<String>,
        reset: Option<DateTime<Utc>>,
    ) -> Self {
        let (pool, name) = label.rsplit_once(" · ").unwrap_or(("", &label));
        let named = Kind::from_name(name);
        let usual = match named {
            // A session can have any length. The other names of this kind say five hours.
            Kind::Session if !name.trim().eq_ignore_ascii_case("session") => 300.0,
            Kind::Daily => 1440.0,
            Kind::Weekly => 10080.0,
            _ => 0.0,
        };
        Self {
            owner: 0,
            detail: None,
            local_details: None,
            kind: minutes.map_or(named, Kind::from_minutes),
            // Factory calls the account's own pool Standard.
            account: named != Kind::Other && matches!(pool, "" | "Standard"),
            extra: pool == "Droid Core",
            label,
            minutes: 0,
            length: lasting(minutes.unwrap_or(usual)),
            used: used.map(|used| used.clamp(0.0, 100.0)),
            antigravity_lane: None,
            amount,
            money: None,
            credit_balance: None,
            spent: false,
            spend_detail: false,
            note_only: false,
            foot: None,
            shown: None,
            typesafe_usage: None,
            credits: None,
            spend: None,
            reset: reset.filter(plausible),
            end: End::Reset,
        }
    }

    pub(super) fn balance_in_credits(credits: f64) -> Self {
        let mut row = Self::named(
            "Credits".into(),
            None,
            None,
            Some(format!("{credits:.4}")),
            None,
        );
        row.credit_balance = Some(credits);
        row.note_only = true;
        row
    }

    pub(super) fn typesafe_tokens(usage: Arc<TypeSafeUsage>) -> Self {
        let mut row = Self::named("Tokens".into(), None, None, None, None);
        row.local_details = Some(usage.details());
        row.typesafe_usage = Some(usage);
        row.note_only = true;
        row
    }

    pub(super) fn left(&self) -> Option<f64> {
        self.used.map(|used| 100.0 - used)
    }

    /// The same, with nothing left of a balance that is used up.
    pub(super) fn left_or_empty(&self) -> Option<f64> {
        if self.note_only && self.credit_balance.is_none() {
            return None;
        }
        self.left().or_else(|| {
            let amount = match (&self.money, self.credit_balance) {
                (Some((_, total)), _) => total.parse().ok()?,
                (None, credits) => credits?,
            };
            (!self.spent && amount <= 0.0).then_some(0.0)
        })
    }

    pub(super) fn shows_meter(&self) -> bool {
        !self.note_only
            && !(self.spent && self.used.is_none())
            && (self.antigravity_lane.is_none() || self.used.is_some())
    }

    /// A custom readout can select a quota or a monetary balance.
    pub(super) fn custom_remaining(&self) -> Option<f64> {
        if self.spent || !self.shows_meter() {
            return None;
        }
        self.left().or_else(|| {
            self.money
                .as_ref()
                .map(|_| f64::from(self.meter_share(false)) * 100.0)
        })
    }

    /// A top-up meter uses the remaining funds and this month's spend for display.
    pub(super) fn meter_share(&self, show_used: bool) -> f32 {
        if let Some(used) = self.used {
            return (limit_settings::shown(used, show_used).0 / 100.0) as f32;
        }
        let Some((currency, amount)) = self.money.as_ref().filter(|_| !self.spent) else {
            return 1.0;
        };
        let Ok(funds) = amount.parse::<f64>() else {
            return 1.0;
        };
        if !funds.is_finite() {
            return 1.0;
        }
        if funds <= 0.0 {
            return 0.0;
        }
        let month = self
            .typesafe_usage
            .as_ref()
            .and_then(|usage| usage.estimate)
            .or_else(|| {
                self.spend
                    .as_ref()
                    .filter(|spend| currency.eq_ignore_ascii_case(&spend.currency))
                    .and_then(|spend| spend.month)
            })
            .filter(|month| month.is_finite())
            .unwrap_or_default()
            .max(0.0);
        (1.0 / (1.0 + month / funds)) as f32
    }

    /// The name in the limits views. `short` names every window by its period, as Home does.
    pub(super) fn title(&self, language: Language, short: bool) -> String {
        if let Some(shown) = &self.shown {
            return language.phrase(shown).into();
        }
        let period = match self.kind {
            Kind::Session => "Session",
            Kind::Daily => "Daily",
            Kind::Weekly => "Weekly",
            Kind::Billing => "Monthly",
            Kind::Other => "",
        };
        if self.minutes > 0 {
            let duration = duration_label(self.minutes);
            let pool = self.label.strip_suffix(&duration).unwrap_or_default();
            let known = matches!(self.minutes, 300 | 1440 | 10080 | 43200);
            let period = if known {
                language.phrase(period)
            } else {
                &duration
            };
            return format!("{pool}{period}");
        }
        let generic = short && Kind::from_name(&self.label) != Kind::Other;
        let name = if generic { period } else { &self.label };
        language.phrase(name).into()
    }

    /// The same after a restart, and for the same window of another account.
    pub(super) fn id(&self) -> u32 {
        use sha2::{Digest, Sha256};
        let name = format!("{} {}", self.minutes, self.label);
        let hash = Sha256::digest(name.as_bytes());
        let (first, _) = hash.split_first_chunk().expect("a hash has 32 bytes");
        u32::from_be_bytes(*first)
    }

    /// The reading without its label, such as `64%` or `$12.50`.
    pub(super) fn value(&self, language: Language, show_used: bool) -> String {
        match (self.used, &self.amount) {
            (Some(used), _) => format!("{:.0}%", limit_settings::shown(used, show_used).0.round()),
            (None, Some(amount)) => language.refill(&["Credits {amount}", ENDED], amount),
            (None, None) => "--".into(),
        }
    }

    /// The label and the reading, such as `5h 64% left`.
    pub(super) fn brief(&self, language: Language, show_used: bool) -> String {
        let reading = reading(language, self, show_used);
        format!("{} {reading}", language.phrase(&self.label))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Quota {
    pub(super) provider: Provider,
    /// Empty when the source names no account.
    pub(super) accounts: Vec<Account>,
    /// The windows of every account.
    pub(super) windows: Vec<Window>,
    pub(super) checked: DateTime<Utc>,
    /// When the reading is too old.
    expires: DateTime<Utc>,
    /// When it expires or one of its windows resets.
    pub(super) until: DateTime<Utc>,
    /// It is the last one of another computer and too old, but there is no newer one.
    pub(super) stale: bool,
    /// The fingerprint of a sign-in on this computer whose spend is added up.
    pub(super) sign_in: Option<[u8; 32]>,
    /// Earlier readings of the same account, the newest first.
    pub(super) history: Arc<[Sample]>,
    /// Tells the account from the others of the tool on the surfaces outside the window.
    pub(super) owner: Owner,
}

/// Whose reading it is, once the app has named the accounts.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Owner {
    /// The same after a restart. It says nothing about the account itself.
    pub(super) id: u64,
    pub(super) name: Option<String>,
    /// What tells its name from a similar one while addresses are masked.
    pub(super) mark: Option<String>,
    /// The tool is signed in to another account now.
    pub(super) away: bool,
}

/// Which account of a tool an item outside the window reads.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum AccountChoice {
    Current,
    One(u64),
    #[default]
    #[serde(other)]
    Lowest,
}

impl AccountChoice {
    pub(super) fn picks(self, quota: &Quota) -> bool {
        match self {
            Self::Lowest => true,
            Self::Current => !quota.owner.away,
            Self::One(id) => quota.owner.id == id,
        }
    }

    /// The choice in the settings of an item. A tool with one account has none.
    pub(super) fn options(&mut self, ui: &mut Ui, provider: Provider, quotas: &[Quota]) {
        let own = quotas.iter().filter(|quota| quota.provider == provider);
        let accounts: Vec<_> = own.map(|quota| &quota.owner).collect();
        if accounts.len() < 2 && *self == Self::Lowest {
            return;
        }
        let one = match *self {
            Self::One(id) => id,
            _ => accounts.first().map_or(0, |owner| owner.id),
        };
        let modes = [
            (Self::Lowest, "Lowest remaining"),
            (Self::Current, "Current account"),
            (Self::One(one), "Specific account"),
        ];
        choices(ui, "Account", self, &modes);
        if let Self::One(id) = self {
            account_menu(ui, id, &accounts);
        }
    }
}

/// Chooses one of a tool's accounts.
pub(super) fn account_menu(ui: &mut Ui, id: &mut u64, accounts: &[&Owner]) {
    let names = account_names(ui, accounts);
    let shown = accounts.iter().position(|owner| owner.id == *id);
    let shown = shown.map_or("No matching account", |index| &names[index]);
    if let Some(index) = menu(ui, "Choose account", shown, names.iter()) {
        *id = accounts[index].id;
    }
}

pub(super) fn account_names(ui: &Ui, accounts: &[&Owner]) -> Vec<String> {
    let (language, mask) = (language(ui), limit_settings::masks_emails(ui.ctx()));
    let name = |(index, owner): (usize, &&Owner)| owner.label(language, index, mask);
    accounts.iter().enumerate().map(name).collect()
}

impl Owner {
    /// `index` is its place among the accounts of the tool.
    pub(super) fn label(&self, language: Language, index: usize, mask: bool) -> String {
        match &self.name {
            Some(name) if mask => {
                let name = limit_settings::mask_emails(name);
                match &self.mark {
                    Some(mark) => format!("{name} · {mark}"),
                    None => name,
                }
            }
            Some(name) => name.clone(),
            None => language.fill("Account {number}", &[("number", &(index + 1))]),
        }
    }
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
        Self::read(provider, checked, max_age, windows).current(now)
    }

    /// The reading as it came, even without a window that still counts.
    pub(super) fn read(
        provider: Provider,
        checked: DateTime<Utc>,
        max_age: TimeDelta,
        windows: impl IntoIterator<Item = Window>,
    ) -> Self {
        let expires = checked + max_age;
        let mut windows: Vec<_> = windows.into_iter().collect();
        for window in &mut windows {
            window.shown = shown_name(provider.entry().id, window);
            if !shows_amount(provider.entry().id, window) {
                window.foot = None;
            }
        }
        Self {
            provider,
            accounts: Vec::new(),
            windows,
            checked,
            expires,
            until: expires,
            stale: false,
            sign_in: None,
            history: Arc::default(),
            owner: Owner::default(),
        }
    }

    /// The same reading later, without the windows that have reset.
    pub(super) fn current(&self, now: DateTime<Utc>) -> Option<Self> {
        if self.checked > now || now >= self.expires {
            return None;
        }
        self.kept(now)
    }

    /// The same without the windows that have reset, however old the reading is.
    pub(super) fn kept(&self, now: DateTime<Utc>) -> Option<Self> {
        let mut quota = self.clone();
        let running = |window: &Window| window.reset.is_none_or(|reset| reset > now);
        quota.windows.retain(running);
        let resets = quota.windows.iter().filter_map(|window| window.reset);
        quota.until = resets.fold(self.expires, DateTime::min);
        (!quota.windows.is_empty()).then_some(quota)
    }

    /// Whether two readings reset at the same times, which those of two accounts rarely do.
    /// `None` when they have no running window in common.
    pub(super) fn resets_with(&self, other: &Self, now: DateTime<Utc>) -> Option<bool> {
        // An unused window has no fixed reset.
        let resets = |quota: &Self| -> Vec<_> {
            let running = |window: &&Window| window.used.is_some_and(|used| used > 0.0);
            let windows = quota.windows.iter().filter(running);
            let resets = windows.filter_map(|window| Some((window.length?, window.reset?)));
            resets.filter(|(_, reset)| *reset > now).collect()
        };
        let mut both = [resets(self), resets(other)];
        // One of them can have pools that the other doesn't know.
        both.sort_by_key(Vec::len);
        let mut same = None;
        for (length, reset) in &both[0] {
            let pools = both[1].iter().filter(|(other, _)| other == length);
            let mut pools = pools.map(|(_, other)| (*other - *reset).abs()).peekable();
            if pools.peek().is_some() {
                let found = pools.any(|apart| apart <= TimeDelta::minutes(2));
                same = Some(found && same != Some(false));
            }
        }
        same
    }

    /// Keeps the chart when a check couldn't tell whose reading this is. Nothing is saved under
    /// an account for it.
    pub(super) fn keep_chart(&mut self, last: &Self, now: DateTime<Utc>) {
        let named = self.accounts.iter().any(|account| account.key.is_some());
        if !named && self.history.is_empty() && self.resets_with(last, now) != Some(false) {
            self.history = Arc::clone(&last.history);
        }
    }

    /// The last reading of another computer after it grew old, without the windows that have
    /// reset since then.
    fn last(&self, now: DateTime<Utc>) -> Option<Self> {
        self.accounts.first()?.origin.as_ref()?;
        // The same end all day, so that nothing is drawn again for it.
        let days = (now - self.checked).num_days() + 1;
        let expires = self.checked + TimeDelta::days(days);
        let mut quota = Self {
            expires,
            ..self.clone()
        };
        quota = quota.current(now)?;
        quota.stale = true;
        Some(quota)
    }

    pub(super) fn expires(&self) -> DateTime<Utc> {
        self.expires
    }

    /// Keeps a reading at least this long after its check, for an interval that got longer.
    pub(super) fn keep_for(&mut self, max_age: TimeDelta) {
        self.expires = self.expires.max(self.checked + max_age);
        self.until = self.expires;
    }

    /// The reading of each account on its own, so that no surface takes one account's
    /// window for another's.
    pub(super) fn by_account(&self) -> impl Iterator<Item = Self> {
        (0..self.accounts.len().max(1)).map(|owner| {
            let mut quota = self.clone();
            quota.accounts = self.accounts.get(owner).cloned().into_iter().collect();
            quota.windows.retain(|window| window.owner == owner);
            for window in &mut quota.windows {
                window.owner = 0;
            }
            quota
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
        let age = tray_quota::MAX_AGE;
        let mut quota = Self::new(Provider::CODEX, reading.at(), age, windows, now)?;
        let plan = reading.plan.as_deref().and_then(codex_plan);
        quota.accounts.extend(plan.map(|plan| Account {
            plan: Some(plan),
            ..Default::default()
        }));
        Some(quota)
    }

    /// The provider and its first two windows on one line.
    pub(super) fn summary(&self, language: Language, show_used: bool) -> String {
        let windows = [Choice::Primary, Choice::Secondary].map(|choice| self.window(choice));
        let mut text = String::from(self.provider.label());
        for window in windows.into_iter().flatten() {
            text.push_str(" · ");
            text.push_str(&window.brief(language, show_used));
        }
        if self.stale {
            text.push_str(" · ");
            text.push_str(language.phrase("Stale"));
        }
        text
    }

    /// The account's own windows.
    pub(super) fn account(&self) -> impl Iterator<Item = &Window> {
        self.windows.iter().filter(|window| window.account)
    }

    /// One window of each kind, shortest first and those without a percentage
    /// last. The account's own window stands for its kind, then the tightest pool.
    fn ranked(&self) -> Vec<&Window> {
        let mut windows: Vec<_> = self
            .windows
            .iter()
            .filter(|window| !window.extra && window.shows_meter())
            .collect();
        windows.sort_by(|a, b| window_order(a, b));
        windows.dedup_by(|next, kept| next.kind == kept.kind && next.kind != Kind::Other);
        windows.sort_by_key(|window| window.used.is_none());
        windows
    }

    pub(super) fn window(&self, choice: Choice) -> Option<&Window> {
        let windows = self.ranked();
        let kind = match choice {
            Choice::Primary => {
                return windows
                    .first()
                    .copied()
                    .or_else(|| lowest(self.windows.iter()));
            }
            Choice::Secondary => return windows.get(1).copied(),
            Choice::Lowest => return lowest(windows.into_iter()),
            Choice::Window(id) => return self.windows.iter().find(|window| window.id() == id),
            Choice::Session => Kind::Session,
            Choice::Daily => Kind::Daily,
            Choice::Weekly => Kind::Weekly,
            Choice::Billing => Kind::Billing,
        };
        windows.into_iter().find(|window| window.kind == kind)
    }

    /// The window for a headline. An account window with nothing left stops
    /// every other one, so it replaces an automatic choice.
    pub(super) fn headline(&self, choice: Choice) -> Option<&Window> {
        let mut account = self.account().filter(|_| choice == Choice::Primary);
        let spent = account.find(|window| window.left() == Some(0.0));
        spent.or_else(|| self.window(choice))
    }

    /// The window for an item the user put together. The second one is the next of any kind.
    fn chosen(&self, choice: Choice) -> Option<&Window> {
        let left = |window: &Window| window.custom_remaining().unwrap_or(f64::INFINITY);
        let mut metered = self
            .windows
            .iter()
            .filter(|window| !window.extra && window.custom_remaining().is_some());
        if choice == Choice::Lowest {
            return metered.min_by(|a, b| left(a).total_cmp(&left(b)));
        }
        if !matches!(choice, Choice::Primary | Choice::Secondary) {
            return self
                .window(choice)
                .filter(|window| window.custom_remaining().is_some());
        }
        let first = metered.clone().min_by(|a, b| window_order(a, b))?;
        match choice {
            Choice::Primary => Some(first),
            _ => metered.find(|window| !std::ptr::eq(*window, first)),
        }
    }
}

fn window_order(a: &Window, b: &Window) -> Ordering {
    let rank = |window: &Window| (window.kind, !window.account);
    let used = |window: &Window| window.used.filter(|_| window.kind != Kind::Other);
    rank(a)
        .cmp(&rank(b))
        .then_with(|| used(b).partial_cmp(&used(a)).unwrap_or(Ordering::Equal))
}

fn lowest<'a>(windows: impl Iterator<Item = &'a Window>) -> Option<&'a Window> {
    windows
        .filter(|window| window.used.is_some())
        .min_by(|a, b| b.used.partial_cmp(&a.used).unwrap())
}

/// The states of the enabled tools in order. A tool without any says it isn't set up, and
/// one of its checks that found no sign-in is left out beside another that did.
pub(super) fn arrange(shown: Vec<&limit_providers::Entry>, states: Vec<State>) -> Vec<State> {
    let own = |entry: &limit_providers::Entry| {
        let own = states.iter();
        let own = own.filter(|state| state.provider.entry().id == entry.id);
        let mut own: Vec<_> = own.cloned().collect();
        if own.is_empty() {
            let provider = entry.adapters.first().and_then(|id| Provider::find(id));
            own.extend(provider.map(|provider| State {
                provider,
                status: Status::NotSetUp,
                quota: None,
                account: None,
                signed_in: false,
            }));
        }
        let missing = |state: &State| state.status == Status::NotSetUp && state.account.is_none();
        let found = own.iter().any(|state| !missing(state));
        let mut first = true;
        own.retain(|state| !missing(state) || (!found && std::mem::take(&mut first)));
        if entry.id == limit_providers::CODEX {
            own = once(own);
        }
        own
    };
    shown.into_iter().flat_map(own).collect()
}

/// Two Codex folders can be signed in to the same account and workspace, which counts once.
fn once(states: Vec<State>) -> Vec<State> {
    let key = |state: &State| state.quota.as_ref()?.accounts.first()?.key.clone();
    let mut kept: Vec<State> = Vec::new();
    for state in states {
        let same = key(&state);
        match kept
            .iter_mut()
            .find(|own| same.is_some() && key(own) == same)
        {
            Some(own) => own.signed_in |= state.signed_in,
            None => kept.push(state),
        }
    }
    kept
}

/// The current reading of each account. The last one of another computer stands in for a
/// provider without any.
pub(super) fn current(states: Vec<State>, now: DateTime<Utc>) -> Vec<Quota> {
    let quotas = states.iter().filter_map(|state| state.quota.as_ref());
    running(quotas.flat_map(Quota::by_account), now)
}

/// The same for readings of one account each.
pub(super) fn running(accounts: impl Iterator<Item = Quota>, now: DateTime<Utc>) -> Vec<Quota> {
    let read = accounts.filter_map(|quota| quota.current(now).or_else(|| quota.last(now)));
    let mut read: Vec<_> = read.collect();
    let id = |quota: &Quota| quota.provider.entry().id;
    let current: Vec<_> = read.iter().filter(|quota| !quota.stale).map(id).collect();
    read.retain(|quota| !quota.stale || !current.contains(&id(quota)));
    read
}

/// The account with the least left in the chosen window, as in the desktop app. One that
/// only has an amount comes after those with a percentage, and an old reading after all others.
pub(super) fn lowest_account<'a>(
    quotas: impl IntoIterator<Item = &'a Quota>,
    provider: Option<Provider>,
    choice: Choice,
) -> Option<(&'a Quota, &'a Window)> {
    lowest_of(
        quotas,
        provider,
        |quota| quota.headline(choice),
        Window::left,
    )
}

/// The same for an item the user put together. It shows the chosen window even while another
/// one is empty, and no old reading.
pub(super) fn lowest_chosen<'a>(
    quotas: impl IntoIterator<Item = &'a Quota>,
    provider: Option<Provider>,
    choice: Choice,
) -> Option<(&'a Quota, &'a Window)> {
    let quotas = quotas.into_iter().filter(|quota| !quota.stale);
    lowest_of(
        quotas,
        provider,
        |quota| quota.chosen(choice),
        Window::custom_remaining,
    )
}

fn lowest_of<'a>(
    quotas: impl IntoIterator<Item = &'a Quota>,
    provider: Option<Provider>,
    window: impl Fn(&'a Quota) -> Option<&'a Window>,
    remaining: impl Fn(&Window) -> Option<f64>,
) -> Option<(&'a Quota, &'a Window)> {
    let left = |window: &Window| remaining(window).unwrap_or(f64::INFINITY);
    quotas
        .into_iter()
        .filter(|quota| provider.is_none_or(|provider| quota.provider == provider))
        .filter_map(|quota| Some((quota, window(quota)?)))
        .min_by(|a, b| (a.0.stale.cmp(&b.0.stale)).then(left(a.1).total_cmp(&left(b.1))))
}

/// One account of each provider in their order: the one with the shortest window, then the
/// one with the least left in it.
pub(super) fn leading(quotas: &[Quota]) -> Vec<&Quota> {
    let mut leading: Vec<(&Quota, &Window)> = Vec::new();
    let left = |window: &Window| window.left().unwrap_or(f64::INFINITY);
    let rank = |a: &Window, b: &Window| a.kind.cmp(&b.kind).then(left(a).total_cmp(&left(b)));
    for quota in quotas {
        let Some(window) = quota.window(Choice::Primary) else {
            continue;
        };
        let mut known = leading.iter_mut();
        match known.find(|(known, _)| known.provider == quota.provider) {
            Some(known) if rank(window, known.1).is_lt() => *known = (quota, window),
            Some(_) => (),
            None => leading.push((quota, window)),
        }
    }
    let mut leading: Vec<_> = leading.into_iter().map(|(quota, _)| quota).collect();
    leading.sort_by_key(|quota| quota.stale);
    leading
}

/// The account a provider is signed in to, or else its first one.
pub(super) fn find<'a>(
    quotas: impl IntoIterator<Item = &'a Quota>,
    provider: Provider,
) -> Option<&'a Quota> {
    let own = quotas
        .into_iter()
        .filter(|quota| quota.provider == provider);
    own.min_by_key(|quota| quota.owner.away)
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
    fn codex_plans_have_the_names_of_the_desktop_app() {
        for (name, shown) in [
            ("plus", Some("Plus")),
            ("pro", Some("Pro 200")),
            ("prolite", Some("Pro 100")),
            ("ChatGPT_Pro-Max", Some("Pro 500")),
            ("self_serve_business_usage_based", Some("Business")),
            ("edu_k12", Some("Edu K12")),
            ("chatgpt", None),
            ("ada@example.com", None),
        ] {
            assert_eq!(codex_plan(name).as_deref(), shown, "{name}");
        }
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
        let value = |choice| {
            reading
                .headline(choice)
                .map(|window| window.value(Language::English, false))
        };
        assert_eq!(value(Choice::Primary).unwrap(), "64%");
        assert_eq!(value(Choice::Secondary).unwrap(), "42%");
        assert_eq!(value(Choice::Lowest).unwrap(), "42%");
        assert_eq!(value(Choice::Weekly).unwrap(), "42%");
        assert_eq!(value(Choice::Billing), None);
        let primary = reading.window(Choice::Primary).unwrap();
        assert_eq!(primary.value(Language::English, true), "36%");
        assert_eq!(
            (
                primary.brief(Language::English, false),
                primary.brief(Language::English, true)
            ),
            ("5h 64% left".into(), "5h 36% used".into())
        );
        let spent = codex(0.0, 100.0);
        assert_eq!(
            spent
                .headline(Choice::Primary)
                .unwrap()
                .value(Language::English, false),
            "0%"
        );
        assert_eq!(
            spent
                .headline(Choice::Session)
                .unwrap()
                .value(Language::English, false),
            "100%"
        );
    }

    #[test]
    fn only_an_account_window_marks_a_provider_as_spent() {
        let agy = Provider::find("antigravity").unwrap();
        let factory = Provider::find("factory").unwrap();
        let read = |provider, rows: &[(&str, f64)]| {
            let window = |(label, used): &(&str, f64)| {
                Window::named((*label).into(), None, Some(*used), None, None)
            };
            quota(provider, rows.iter().map(window).collect())
        };
        let value = |quota: &Quota, choice| {
            quota
                .headline(choice)
                .map(|window| window.value(Language::English, false))
        };

        let pools = read(
            agy,
            &[("Gemini Pro · 5h", 30.0), ("Other models · weekly", 100.0)],
        );
        assert_eq!(value(&pools, Choice::Primary).unwrap(), "70%");
        assert_eq!(value(&pools, Choice::Weekly).unwrap(), "0%");

        let rows = [
            ("Droid Core · Monthly", 100.0),
            ("Standard · 5-hour", 20.0),
            ("Standard · Monthly", 40.0),
        ];
        let core = read(factory, &rows);
        assert_eq!(value(&core, Choice::Primary).unwrap(), "80%");
        assert_eq!(value(&core, Choice::Lowest).unwrap(), "60%");
        let spent = read(factory, &[rows[1], ("Standard · Monthly", 100.0)]);
        assert_eq!(value(&spent, Choice::Primary).unwrap(), "0%");
        assert_eq!(value(&spent, Choice::Session).unwrap(), "80%");
    }

    #[test]
    fn one_account_leads_and_its_windows_stay_together() {
        let provider = Provider::find("deepseek").unwrap();
        let read = |session, weekly| {
            let windows = [(300, session), (10_080, weekly)];
            let windows = windows.map(|(minutes, used)| Window::timed(minutes, used, None));
            quota(provider, windows.into())
        };
        // The first has less left this week, the second in this session.
        let quotas = [read(10.0, 90.0), read(50.0, 20.0)];
        let lowest = |choice| {
            let (quota, window) = lowest_account(&quotas, Some(provider), choice).unwrap();
            (quota == &quotas[1], window.used)
        };
        assert_eq!(lowest(Choice::Primary), (true, Some(50.0)));
        assert_eq!(lowest(Choice::Weekly), (false, Some(90.0)));
        assert!(lowest_account(&quotas, Some(Provider::CODEX), Choice::Primary).is_none());
        assert_eq!(leading(&quotas), [&quotas[1]]);
        assert_eq!(
            quotas[1].summary(Language::English, false),
            "DeepSeek · 5h 50% left · 7d 80% left"
        );
        assert_eq!(
            quotas[1].summary(Language::Japanese, true),
            "DeepSeek · 5h 50% 使用 · 7d 20% 使用"
        );
        // A spent week stops that account, so it leads.
        let spent = [read(10.0, 100.0), read(50.0, 20.0)];
        let (first, window) = lowest_account(&spent, None, Choice::Primary).unwrap();
        assert_eq!((first == &spent[0], window.left()), (true, Some(0.0)));
        // An account without the short window comes after one that has it.
        let weekly = quota(provider, vec![Window::timed(10_080, 99.0, None)]);
        let mixed = [weekly, read(5.0, 5.0)];
        assert_eq!(leading(&mixed), [&mixed[1]]);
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
        assert_eq!(first.current(soon), read(soon));
        assert_eq!((first.windows.len(), first.until), (2, soon));
        let later = read(soon).unwrap();
        assert_eq!(later.windows.len(), 1);
        assert_eq!(later.until, now + TimeDelta::minutes(5));
        assert!(read(now + TimeDelta::minutes(5)).is_none());
        assert!(read(now - TimeDelta::seconds(1)).is_none());
    }

    #[test]
    fn accounts_stay_apart_and_a_missing_sign_in_is_shown_only_alone() {
        let provider = Provider::find("deepseek").unwrap();
        let read = |used, plan: Option<&str>| {
            let mut quota = quota(provider, vec![Window::timed(300, used, None)]);
            quota.accounts.extend(plan.map(|plan| Account {
                plan: Some(plan.into()),
                ..Default::default()
            }));
            quota
        };
        let state = |quota| State {
            provider,
            status: Status::Ready,
            quota: Some(quota),
            account: None,
            signed_in: false,
        };
        // One check can report several accounts.
        let mut both = read(20.0, Some("Pro"));
        both.accounts.push(Account::default());
        both.windows.push(Window {
            owner: 1,
            ..Window::timed(300, 30.0, None)
        });
        let states = [read(10.0, None), both].map(state);
        let split = current(states.into(), Utc::now());
        let used = |quota: &Quota| quota.windows[0].used.unwrap();
        assert_eq!(
            split.iter().map(used).collect::<Vec<_>>(),
            [10.0, 20.0, 30.0]
        );
        assert_eq!(split[1].accounts[0].plan.as_deref(), Some("Pro"));
        assert!(split.iter().all(|quota| quota.accounts.len() <= 1));

        let state = |id: &str, status, account| State {
            provider: Provider::find(id).unwrap(),
            status,
            quota: None,
            account,
            signed_in: false,
        };
        let shown = |states| -> Vec<_> {
            let entry = |id| limit_providers::find(id).unwrap();
            arrange(vec![entry("minimax"), entry("qoder")], states)
                .into_iter()
                .map(|state| (state.provider.0, state.status, state.account))
                .collect()
        };
        let missing = ("qoder", Status::NotSetUp, None);
        assert_eq!(shown(vec![])[0], ("minimax", Status::NotSetUp, None));
        let states = vec![
            state("minimax", Status::NotSetUp, None),
            state("minimax-cn", Status::Ready, None),
        ];
        assert_eq!(
            shown(states),
            [("minimax-cn", Status::Ready, None), missing]
        );
        let states = vec![
            state("minimax", Status::NotSetUp, None),
            state("minimax-cn", Status::NotSetUp, None),
        ];
        let alone = ("minimax", Status::NotSetUp, None);
        assert_eq!(shown(states), [alone, missing]);
        let states = vec![
            state("minimax", Status::Rejected, Some(1)),
            state("minimax", Status::Ready, Some(2)),
        ];
        let accounts = [
            ("minimax", Status::Rejected, Some(1)),
            ("minimax", Status::Ready, Some(2)),
            missing,
        ];
        assert_eq!(shown(states), accounts);

        // The active Codex profile stands for another folder with the same account.
        let codex = |account: Option<u64>, key: Option<&str>, signed_in| {
            let key = key.map(|key| AccountIdentity {
                provider: crate::windows::hub_receiver::AccountProvider::Codex,
                key: key.into(),
            });
            let mut quota = quota(Provider::CODEX, vec![Window::timed(300, 1.0, None)]);
            quota.accounts = vec![Account {
                key,
                ..Account::default()
            }];
            State {
                quota: Some(quota),
                signed_in,
                ..state("codex", Status::Ready, account)
            }
        };
        let states = vec![
            codex(Some(2), Some("one"), false),
            codex(Some(1), Some("one"), true),
            codex(Some(3), Some("two"), false),
            codex(Some(4), None, false),
            codex(Some(5), None, false),
        ];
        let kept = arrange(vec![limit_providers::find("codex").unwrap()], states);
        let kept: Vec<_> = kept
            .iter()
            .map(|own| (own.account, own.signed_in))
            .collect();
        assert_eq!(
            kept,
            [
                (Some(2), true),
                (Some(3), false),
                (Some(4), false),
                (Some(5), false)
            ]
        );
    }

    #[test]
    fn balance_meters_use_remaining_funds_and_matching_month_spend() {
        let samples = [
            ("4", Some(("USD", 6.0)), 0.4),
            ("4", Some(("CNY", 6.0)), 1.0),
            ("4", Some(("USD", 0.0)), 1.0),
            ("4", Some(("USD", -5.0)), 1.0),
            ("4", Some(("USD", f64::INFINITY)), 1.0),
            ("4", None, 1.0),
            ("0", Some(("USD", 12.0)), 0.0),
            ("0", None, 0.0),
            ("-5", Some(("USD", 0.0)), 0.0),
        ];
        for (amount, spend, expected) in samples {
            let mut window = Window::named("Balance".into(), None, None, None, None);
            window.money = Some(("USD".into(), amount.into()));
            window.spend = spend.map(|(currency, month)| Spend {
                currency: currency.into(),
                month: Some(month),
                ..Spend::default()
            });
            assert_eq!(window.meter_share(false), expected, "{amount} {spend:?}");
            assert_eq!(window.meter_share(true), expected);
            assert_eq!(window.left(), None);
        }

        let mut window = Window::named("Balance".into(), None, Some(77.0), None, None);
        window.money = Some(("USD".into(), "0".into()));
        assert_eq!(window.meter_share(false), 0.23);
        assert_eq!(window.meter_share(true), 0.77);

        window.used = None;
        window.spent = true;
        assert_eq!(window.meter_share(false), 1.0);
        window.money = None;
        window.amount = Some("∞".into());
        assert_eq!(window.meter_share(false), 1.0);
    }

    #[test]
    fn balances_keep_their_own_text_and_unknown_providers_do_not_parse() {
        let balance = Window::named("Balance".into(), None, None, Some("$12.50".into()), None);
        assert_eq!(balance.value(Language::English, true), "$12.50");
        let amount = Some("Credits 12".into());
        let credits = Window::named("Balance".into(), None, None, amount, None);
        assert_eq!(credits.value(Language::English, true), "Credits 12");
        assert_eq!(credits.value(Language::Spanish, true), "Créditos 12");
        assert_eq!(balance.brief(Language::English, false), "Balance $12.50");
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

#[cfg(test)]
mod foot_tests {
    use super::*;

    #[test]
    fn the_line_below_a_bar_counts_like_the_bar() {
        let compact = |count: u128| format!("{}M", count / 1_000_000);
        let both = |foot: Foot| [true, false].map(|used| foot.text(used, compact));
        let (used, limit) = (120.0, 500.0);
        assert_eq!(both(Foot::Count { used, limit }), ["120/500", "380/500"]);
        let (used, limit) = (10.25, 20.5);
        assert_eq!(both(Foot::Count { used, limit }), ["10.25/20.5"; 2]);
        let (used, limit) = (181e6, 305e6);
        let tokens = Foot::Tokens { used, limit };
        assert_eq!(both(tokens), ["181M / 305M", "124M / 305M"]);
        let money = |currency: &str| Foot::Money {
            used: 80.0,
            limit: 70.0,
            currency: currency.into(),
        };
        assert_eq!(both(money("USD")), ["$80.00 / $70.00", "$0.00 / $70.00"]);
        assert_eq!(both(money("SEK"))[1], "SEK 0.00 / SEK 70.00");
    }

    #[test]
    fn a_spend_row_sums_up_and_keeps_the_rest_for_its_mark() {
        let row = |spend: Spend| {
            let spend = Spend {
                currency: "USD".into(),
                ..spend
            };
            let row = spend.note(Language::English)?;
            let details = row.local_details.iter().flat_map(|rows| rows.iter());
            let details: Vec<_> = details.map(|row| row.text(Language::English)).collect();
            Some((row.value(Language::English, false), details.join(", ")))
        };
        let (today, month) = (Some(0.42), Some(12.1));
        let short = Spend {
            today,
            month,
            ..Default::default()
        };
        assert_eq!(
            row(short.clone()),
            Some(("Today $0.42 · Month $12.10".into(), "".into()))
        );
        let full = Spend {
            week: Some(5.0),
            total: Some(40.0),
            ..short
        };
        let all = "Today · $0.42, Week · $5.00, Month · $12.10, All time · $40.00";
        assert_eq!(
            row(full),
            Some(("Today $0.42 · Month $12.10".into(), all.into()))
        );
        let total = Spend {
            total: Some(9.0),
            since: Some("2026-12-01T12:00:00Z".parse().unwrap()),
            ..Default::default()
        };
        let since = "All time · $9.00 (since 2026-12-01)";
        assert_eq!(row(total), Some(("All time $9.00".into(), since.into())));
        assert_eq!(row(Spend::default()), None);
    }

    #[test]
    fn an_empty_balance_has_nothing_left() {
        let balance = |amount: &str| {
            let mut window = Window::named("Balance".into(), None, None, None, None);
            window.money = Some(("USD".into(), amount.into()));
            window
        };
        assert_eq!(balance("0.00").left_or_empty(), Some(0.0));
        assert_eq!(balance("-1.25").left_or_empty(), Some(0.0));
        assert_eq!(balance("0.01").left_or_empty(), None);
        let mut spent = balance("0.00");
        spent.spent = true;
        assert_eq!(spent.left_or_empty(), None);
        let half = Window::named("Weekly".into(), None, Some(50.0), None, None);
        assert_eq!(half.left_or_empty(), Some(50.0));
    }

    #[test]
    fn a_window_has_the_name_and_the_amount_of_token_monitor() {
        let now = Utc::now();
        let read = |check: &str, window: Window| {
            let provider = Provider::find(check).unwrap();
            let mut quota = Quota::read(provider, now, TimeDelta::hours(1), [window]);
            quota.windows.remove(0)
        };
        let named = |check: &str, label: &str, minutes: Option<f64>| {
            let mut window = Window::named(label.into(), minutes, Some(20.0), None, None);
            window.foot = Some(Foot::Count {
                used: 1.0,
                limit: 5.0,
            });
            let window = read(check, window);
            // The history finds it under the label it always had.
            assert_eq!(window.label, label);
            let title = window.title(Language::English, false);
            (title, window.foot.is_some())
        };
        let copilot = named("copilot", "Premium requests", None);
        assert_eq!(copilot, ("Premium".into(), false));
        assert_eq!(named("kiro", "Bonus", None), ("Bonus".into(), true));
        let kiro = named("kiro", "Included plan credits", None);
        assert_eq!(kiro, ("Credits".into(), true));
        let cursor = |minutes| named("cursor", "Included usage", minutes).0;
        assert_eq!(cursor(Some(10_080.0)), "Weekly");
        assert_eq!(cursor(None), "Monthly");
        let claude = |pool| {
            let window = Window::timed(10_080, 5.0, None).pool(pool);
            read("claude-web", window).title(Language::English, false)
        };
        assert_eq!(claude(Some("Fable")), "Fable");
        assert_eq!(claude(None), "Weekly");
    }
}
