use super::{Period, Text, desktop_locale};
use crate::desktop_look::icons;
use crate::device_kind::Kind;
use crate::hub::history::dashboard::trends::TrendDays;
use crate::hub::history::dashboard::{DerivedRange, DeviceHistories};
use crate::hub::{AggregatePeriod, DeviceAccounting, DeviceReport, DeviceSummary};
use crate::live_rate::{Rate, RateUnit};
use crate::usage::{ByTool, OverviewCounts};
use crate::windows::appearance::Palette;
use crate::windows::usage_query::Answer;
use crate::windows::{device_icons, popups};
use chrono::{DateTime, Days, NaiveDate, Utc};
use eframe::egui::{self, Rect, Ui};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::windows) enum Source {
    Hosted,
    Connected(uuid::Uuid),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::windows) struct Feed {
    pub source: Source,
    pub local_id: Option<Arc<str>>,
    pub devices: Arc<[DeviceSummary]>,
    pub published_at: Option<DateTime<Utc>>,
    pub ready: bool,
}

impl Feed {
    pub fn peers(&self) -> impl Iterator<Item = &DeviceSummary> {
        self.devices
            .iter()
            .filter(|device| self.local_id.as_deref() != Some(&device.id))
    }

    /// What a device reported, while the Hub can still confirm it.
    pub fn accounting<'a>(
        &self,
        device: &'a DeviceSummary,
        key: &str,
        now: DateTime<Utc>,
    ) -> Option<&'a DeviceAccounting> {
        if self.ready {
            device.accounting(key, now)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
enum Scope {
    #[default]
    All,
    Local,
    Peer(String),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(in crate::windows) struct State {
    feed: Option<Feed>,
    scope: Scope,
    generation: u64,
}

#[derive(Clone)]
pub(in crate::windows) struct RetainedTrends {
    pub days: Arc<TrendDays>,
    pub partial: bool,
    pub missing_detail: Arc<[NaiveDate]>,
}

impl PartialEq for RetainedTrends {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.days, &other.days)
            && self.partial == other.partial
            && self.missing_detail == other.missing_detail
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::windows) struct Usage {
    pub tokens: Option<u128>,
    pub counts: OverviewCounts,
    pub price: Option<(f64, u128, u128)>,
    pub parts: Option<[u128; 5]>,
    pub tools: Option<ByTool<u128>>,
    pub sources: usize,
    reported: usize,
    cost_invalid: bool,
}

impl Usage {
    pub fn from_local(
        tokens: Option<u128>,
        price: Option<(f64, u128, u128)>,
        parts: Option<[u128; 5]>,
        tools: Option<ByTool<u128>>,
    ) -> Self {
        let cost_invalid = price.is_some_and(|(usd, _, _)| !usd.is_finite());
        let price =
            price
                .filter(|_| !cost_invalid)
                .zip(tokens)
                .map(|((usd, covered, unpriced), total)| {
                    (
                        usd,
                        total,
                        (unpriced + total.saturating_sub(covered)).min(total),
                    )
                });
        Self {
            tokens,
            counts: OverviewCounts::default(),
            price,
            parts,
            tools,
            sources: 1,
            reported: usize::from(tokens.is_some()),
            cost_invalid,
        }
    }

    pub fn add(&mut self, usage: Option<&DeviceAccounting>) {
        self.add_counts(
            usage,
            usage.map_or_else(OverviewCounts::default, |usage| usage.counts),
        );
    }

    fn add_counts(&mut self, usage: Option<&DeviceAccounting>, counts: OverviewCounts) {
        self.sources += 1;
        let Some(usage) = usage else {
            self.counts = OverviewCounts::default();
            return;
        };
        self.counts = if self.sources == 1 {
            counts
        } else {
            self.counts.add(counts)
        };
        self.reported += 1;
        let tokens = u128::from(usage.tokens);
        let previous = self.tokens.unwrap_or(0);
        self.tokens = Some(previous + tokens);

        let usd = usage.cost_usd.as_ref().and_then(serde_json::Number::as_f64);
        let unknown = usd.map_or(tokens, |_| u128::from(usage.unpriced_tokens.unwrap_or(0)));
        let (current, priced_total, unpriced) = self.price.unwrap_or((0.0, previous, previous));
        if !self.cost_invalid && (usd.is_some() || self.price.is_some()) {
            let sum = current + usd.unwrap_or(0.0);
            self.price =
                sum.is_finite()
                    .then_some((sum, priced_total + tokens, unpriced + unknown));
            self.cost_invalid = self.price.is_none();
        }

        let read = u128::from(usage.cache_read.unwrap_or(0)).min(tokens);
        let write = u128::from(usage.cache_write.unwrap_or(0)).min(tokens - read);
        let output = u128::from(usage.output.unwrap_or(0)).min(tokens - read - write);
        let remaining = tokens - read - write - output;
        let unclassified = usage
            .unclassified
            .map(u128::from)
            .unwrap_or(if usage.token_components { 0 } else { remaining })
            .min(remaining);
        let current = self.parts.unwrap_or([0, 0, 0, 0, previous]);
        let extra = [remaining - unclassified, read, write, output, unclassified];
        self.parts = Some(std::array::from_fn(|index| current[index] + extra[index]));
        if let Some(clients) = &usage.clients {
            let current = self.tools.get_or_insert([0; crate::usage::Tool::ALL.len()]);
            for (total, tokens) in current.iter_mut().zip(clients.iter()) {
                *total += u128::from(*tokens);
            }
        }
    }

    pub fn partial(self) -> bool {
        self.reported < self.sources && self.tokens.is_some()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::windows) enum Mode {
    All,
    Local,
    Peer,
}

pub(in crate::windows) type LifetimeDays = BTreeMap<NaiveDate, u128>;

#[derive(PartialEq)]
pub(in crate::windows) struct Picker {
    pub generation: u64,
    pub period: Period,
    total: Option<u128>,
    local: Option<u128>,
    peers: BTreeMap<String, Option<u128>>,
    rates: BTreeMap<String, (Rate, Instant)>,
    partial: bool,
}

impl Picker {
    /// The tokens of a device and its share of all.
    fn amounts(&self, ui: &Ui, tokens: Option<u128>) -> [String; 2] {
        let language = desktop_locale::language(ui);
        let units = crate::windows::detail_tokens::Mode::read(ui);
        let share = tokens
            .zip(self.total.filter(|&total| total > 0 && !self.partial))
            .map(|(tokens, total)| format!("{:.0}%", tokens as f64 * 100.0 / total as f64));
        let amount = tokens.map(|tokens| units.compact_count(tokens, language));
        [amount, share].map(|text| text.unwrap_or_else(|| "—".to_owned()))
    }

    /// How fast a device writes, while that is known.
    fn rate(&self, ui: &Ui, id: &str) -> Option<String> {
        let (rate, expiry) = self.rates.get(id)?;
        let left = expiry.checked_duration_since(Instant::now())?;
        ui.ctx().request_repaint_after(left);
        let unit = RateUnit::TokensPerSecond;
        let rate = crate::windows::token_rate::amount(ui, rate.value(unit));
        Some(format!("{rate} {}", unit.label()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(in crate::windows) struct Evidence {
    mode: Mode,
    period: Period,
    devices: usize,
    total: Option<u128>,
    price: Option<(f64, u128, u128)>,
    tool_tokens: Option<u128>,
    partial: bool,
}

impl State {
    pub(in crate::windows) fn picker(
        &self,
        period: Period,
        local: Usage,
        histories: Option<&DeviceHistories>,
        rates: BTreeMap<String, (Rate, Instant)>,
        now: DateTime<Utc>,
    ) -> Picker {
        let all = Self {
            scope: Scope::All,
            ..self.clone()
        };
        let account = |scope: &Self, own| match period.derived() {
            Some(range) => histories
                .and_then(|history| scope.retained_usage(range, history, own, now))
                .unwrap_or_default(),
            None => scope.usage(period, own, now),
        };
        let overall = account(&all, local);
        let peers: BTreeMap<_, _> = all
            .peers()
            .map(|peer| {
                (
                    peer.id.clone(),
                    account(&all.alone(&peer.id), Usage::default()).tokens,
                )
            })
            .collect();
        let reported = local.tokens.and_then(|local| {
            peers
                .values()
                .try_fold(local, |total, &tokens| total.checked_add(tokens?))
        });
        Picker {
            generation: self.generation,
            period,
            total: overall.tokens,
            local: local.tokens,
            partial: overall.partial() || reported.is_none() || reported != overall.tokens,
            peers,
            rates,
        }
    }

    pub(in crate::windows) fn sync(&mut self, feed: Option<Feed>) -> bool {
        if feed == self.feed {
            return false;
        }
        let source = self.feed.as_ref().map(|feed| feed.source);
        let was_scoped = self.scoped();
        let was_ready = self.feed.as_ref().is_some_and(|feed| feed.ready);
        let prior_scope = self.scope.clone();
        self.feed = feed;
        if self.feed.as_ref().map(|feed| feed.source) != source
            || !self.available()
            || matches!(&self.scope, Scope::Peer(id) if self.peer(id).is_none())
        {
            self.scope = Scope::All;
        }
        self.generation = self.generation.wrapping_add(1);
        source != self.feed.as_ref().map(|feed| feed.source)
            || was_scoped != self.scoped()
            || was_ready != self.feed.as_ref().is_some_and(|feed| feed.ready)
            || prior_scope != self.scope
    }

    fn peer(&self, id: &str) -> Option<&DeviceSummary> {
        self.feed.as_ref()?.peers().find(|peer| peer.id == id)
    }

    /// The other devices that are chosen.
    pub(in crate::windows) fn peers(&self) -> impl Iterator<Item = &DeviceSummary> {
        let peers = self.feed.iter().flat_map(Feed::peers);
        peers.filter(|peer| match &self.scope {
            Scope::All => true,
            Scope::Local => false,
            Scope::Peer(id) => id == &peer.id,
        })
    }

    pub(in crate::windows) fn current_peers(&self) -> impl Iterator<Item = &DeviceSummary> {
        self.feed
            .iter()
            .filter(|feed| feed.ready)
            .flat_map(Feed::peers)
    }

    /// Two Hubs can each know a device by the same ID, usually the name of the computer.
    pub(in crate::windows) fn note_key(&self, id: &str) -> String {
        match self.feed.as_ref().map(|feed| feed.source) {
            Some(Source::Connected(hub)) => format!("{hub}:{id}"),
            _ => format!("host:{id}"),
        }
    }

    pub(super) fn available(&self) -> bool {
        self.feed
            .as_ref()
            .is_some_and(|feed| feed.peers().next().is_some())
    }

    pub(in crate::windows) fn scoped(&self) -> bool {
        self.available() && self.scope != Scope::Local
    }

    pub(in crate::windows) fn generation(&self) -> u64 {
        self.generation
    }

    pub(in crate::windows) fn mode(&self) -> Mode {
        match self.scope {
            Scope::All => Mode::All,
            Scope::Local => Mode::Local,
            Scope::Peer(_) => Mode::Peer,
        }
    }

    pub(super) fn evidence(&self, period: Period, usage: &Usage) -> Evidence {
        Evidence {
            mode: self.mode(),
            period,
            devices: usage.sources,
            total: usage.tokens,
            price: usage.price,
            partial: usage.partial(),
            tool_tokens: usage.tools.as_ref().map(|tools| tools.iter().sum()),
        }
    }

    /// Where the picker has a device. `None` is this computer.
    pub(in crate::windows) fn place(&self, id: Option<&str>) -> Option<usize> {
        let Some(id) = id else { return Some(1) };
        let mut peers = self.feed.as_ref()?.peers();
        peers.position(|peer| peer.id == id).map(|place| place + 2)
    }

    pub(in crate::windows) fn select(&mut self, index: usize) -> bool {
        if !self.available() {
            return false;
        }
        let next = match index {
            0 => Scope::All,
            1 => Scope::Local,
            index => {
                let Some(peer) = self
                    .feed
                    .as_ref()
                    .and_then(|feed| feed.peers().nth(index - 2))
                else {
                    return false;
                };
                Scope::Peer(peer.id.clone())
            }
        };
        if self.scope == next {
            return false;
        }
        self.scope = next;
        self.generation = self.generation.wrapping_add(1);
        true
    }

    pub(in crate::windows) fn local_usage(&self) -> bool {
        !matches!(self.scope, Scope::Peer(_))
    }

    /// The same Hub with one other device chosen.
    pub(in crate::windows) fn alone(&self, id: &str) -> Self {
        Self {
            scope: Scope::Peer(id.to_owned()),
            ..self.clone()
        }
    }

    pub(in crate::windows) fn source(&self) -> Option<Source> {
        self.feed.as_ref().map(|feed| feed.source)
    }

    pub(super) fn rate_source(&self) -> Option<Source> {
        let feed = self.feed.as_ref()?;
        (feed.ready && feed.peers().next().is_some()).then_some(feed.source)
    }

    pub(in crate::windows) fn uses_hosted_hub(&self) -> bool {
        self.feed
            .as_ref()
            .is_some_and(|feed| feed.source == Source::Hosted)
    }

    pub(in crate::windows) fn retained_trends(
        &self,
        histories: &DeviceHistories,
        local: Option<&TrendDays>,
        today: NaiveDate,
    ) -> Option<RetainedTrends> {
        let feed = self.feed.as_ref().filter(|feed| feed.ready)?;
        if !histories.matches(&feed.devices) {
            return None;
        }
        let first = today.checked_sub_days(Days::new(369))?;
        let last = crate::hub::history::dashboard::trends::latest_producer_date(today);
        match &self.scope {
            Scope::Peer(id) => {
                let (days, missing_detail) = histories.device(id)?.trend_days()?;
                Some(RetainedTrends {
                    days: Arc::clone(days),
                    partial: false,
                    missing_detail: Arc::clone(missing_detail),
                })
            }
            Scope::Local => None,
            Scope::All => {
                let peers: Vec<_> = feed
                    .peers()
                    .map(|peer| {
                        histories
                            .device(&peer.id)
                            .and_then(|history| history.trend_days())
                    })
                    .collect();
                let mut days = TrendDays::new();
                for source in local.into_iter().chain(
                    peers
                        .iter()
                        .filter_map(|source| source.map(|(days, _)| days.as_ref())),
                ) {
                    for (&day, usage) in source.range(first..=last) {
                        days.entry(day).or_default().add(usage);
                    }
                }
                Some(RetainedTrends {
                    days: Arc::new(days),
                    partial: local.is_none() || peers.iter().any(Option::is_none),
                    missing_detail: peers
                        .iter()
                        .flatten()
                        .flat_map(|(_, missing)| missing.iter().copied())
                        .collect(),
                })
            }
        }
    }

    pub(in crate::windows) fn retained_usage(
        &self,
        range: DerivedRange,
        histories: &DeviceHistories,
        local: Usage,
        now: DateTime<Utc>,
    ) -> Option<Usage> {
        let feed = self.feed.as_ref().filter(|feed| feed.ready)?;
        if !histories.matches(&feed.devices) {
            return None;
        }
        let mut total = match self.scope {
            Scope::Local => return Some(local),
            Scope::All if local.tokens.is_some() => local,
            Scope::All => return None,
            Scope::Peer(_) => Usage::default(),
        };
        for peer in self.peers() {
            let history = histories.device(&peer.id)?;
            let rows = history.derived(peer, range, now)?;
            let (sources, reported) = (total.sources + 1, total.reported + 1);
            total.tokens.get_or_insert(0);
            for (day, value) in rows {
                let counts = value
                    .counts
                    .with_fallback(history.day_counts(day, value.tokens).unwrap_or_default());
                total.add_counts(Some(value), counts);
            }
            total.sources = sources;
            total.reported = reported;
        }
        Some(total)
    }

    pub(in crate::windows) fn next_history_day(
        &self,
        histories: &DeviceHistories,
        now: DateTime<Utc>,
    ) -> Option<DateTime<Utc>> {
        self.peers()
            .filter_map(|peer| histories.device(&peer.id)?.next_day_change(now))
            .min()
    }

    pub(in crate::windows) fn usage(
        &self,
        period: Period,
        local: Usage,
        now: DateTime<Utc>,
    ) -> Usage {
        self.usage_with_history(period, local, None, now)
    }

    pub(in crate::windows) fn usage_with_history(
        &self,
        period: Period,
        local: Usage,
        histories: Option<&DeviceHistories>,
        now: DateTime<Utc>,
    ) -> Usage {
        if period.derived().is_some() {
            return Usage::default();
        }
        let key = period.hub_key();
        let Some(feed) = &self.feed else {
            return local;
        };
        let histories = histories.filter(|histories| histories.matches(&feed.devices));
        let add = |totals: &mut Usage, device: &DeviceSummary, usage: Option<&DeviceAccounting>| {
            let counts = usage.map_or_else(OverviewCounts::default, |usage| {
                let native = usage.counts;
                if native.messages.is_some() && native.active_ms.is_some() {
                    return native;
                }
                let retained = histories
                    .and_then(|history| history.device(&device.id))
                    .and_then(|history| history.counts(key, device, usage.tokens, now))
                    .unwrap_or_default();
                native.with_fallback(retained)
            });
            totals.add_counts(usage, counts);
        };
        match &self.scope {
            Scope::Local => local,
            Scope::All => {
                let mut totals = local;
                for device in feed.peers() {
                    if !feed.ready {
                        totals.add(None);
                        continue;
                    }
                    match device.aggregate_period(key, feed.published_at, now) {
                        AggregatePeriod::Current(usage) => add(&mut totals, device, usage),
                        AggregatePeriod::Excluded => (),
                        AggregatePeriod::AwaitingPublication => return Usage::default(),
                    }
                }
                totals
            }
            Scope::Peer(id) => {
                let mut totals = Usage::default();
                if let Some(peer) = self.peer(id) {
                    add(&mut totals, peer, feed.accounting(peer, key, now));
                } else {
                    totals.add(None);
                }
                totals
            }
        }
    }

    /// Reads the reports covered by the same device periods as the dashboard total.
    pub(in crate::windows) fn peer_report(
        &self,
        period: Period,
        histories: Option<&DeviceHistories>,
        now: DateTime<Utc>,
    ) -> Option<DeviceReport> {
        let feed = self.feed.as_ref().filter(|feed| feed.ready)?;
        let mut combined = DeviceReport::default();
        for peer in self.peers() {
            if let Some(range) = period.derived() {
                let histories = histories.filter(|histories| histories.matches(&feed.devices))?;
                combined.add(&histories.device(&peer.id)?.report(peer, range, now)?);
            } else {
                let key = period.hub_key();
                let usage = match self.scope {
                    Scope::All => match peer.aggregate_period(key, feed.published_at, now) {
                        AggregatePeriod::Current(usage) => usage?,
                        AggregatePeriod::Excluded => continue,
                        AggregatePeriod::AwaitingPublication => return None,
                    },
                    _ => feed.accounting(peer, key, now)?,
                };
                let report = peer
                    .report(key)
                    .filter(|report| report.tokens() == usage.tokens);
                if let Some(report) = report {
                    combined.add(report);
                } else {
                    combined.add(&DeviceReport::without_models(usage));
                }
            }
        }
        Some(combined)
    }

    pub(in crate::windows) fn lifetime_days(
        &self,
        histories: &DeviceHistories,
        local: Option<&LifetimeDays>,
        mut today: NaiveDate,
        now: DateTime<Utc>,
    ) -> Option<(NaiveDate, LifetimeDays)> {
        let feed = self.feed.as_ref().filter(|feed| feed.ready)?;
        if !histories.matches(&feed.devices) {
            return None;
        }
        let mut dates = match self.scope {
            Scope::All | Scope::Local => local?.clone(),
            Scope::Peer(_) => LifetimeDays::new(),
        };
        for peer in self.peers() {
            let usage = feed.accounting(peer, "allTime", now)?;
            let history = histories.device(&peer.id)?;
            if let Some(day) = history.today(now) {
                today = if self.local_usage() {
                    today.max(day)
                } else {
                    day
                };
            }
            for (day, tokens) in history.lifetime_days(usage.tokens)? {
                *dates.entry(day).or_default() += tokens;
            }
        }
        Some((today, dates))
    }

    pub(in crate::windows) fn lifetime_model<'a>(
        &self,
        histories: &'a DeviceHistories,
        now: DateTime<Utc>,
    ) -> Option<&'a str> {
        let Scope::Peer(id) = &self.scope else {
            return None;
        };
        let feed = self.feed.as_ref().filter(|feed| feed.ready)?;
        if !histories.matches(&feed.devices) {
            return None;
        }
        let peer = self.peer(id)?;
        let usage = feed.accounting(peer, "allTime", now)?;
        histories.device(id)?.lifetime_model(usage.tokens)
    }

    /// The models of the chosen devices. `local` answers for this computer. The other devices
    /// report their models for today, the month and all time, and `days` has their history.
    pub(in crate::windows) fn model_totals(
        &self,
        period: Period,
        local: impl FnOnce() -> Answer,
        days: Result<&DeviceHistories, Answer>,
        now: DateTime<Utc>,
    ) -> Answer {
        if !self.scoped() {
            return local();
        }
        let Some(feed) = self.feed.as_ref().filter(|feed| feed.ready) else {
            return Answer::Unavailable;
        };
        let range = match period.derived() {
            Some(range) => match days {
                Ok(days) if days.matches(&feed.devices) => Some((range, days)),
                Ok(_) => return Answer::Checking,
                Err(answer) => return answer,
            },
            None => None,
        };
        let key = period.hub_key();
        let all = self.scope == Scope::All;
        let mut rows = Vec::new();
        if all {
            match local() {
                Answer::Ready(own) => rows = own.to_vec(),
                answer => return answer,
            }
        }
        for peer in feed.peers() {
            if matches!(&self.scope, Scope::Peer(id) if *id != peer.id) {
                continue;
            }
            if let Some((range, days)) = range {
                let device = days.device(&peer.id);
                match device.and_then(|device| device.models(peer, range, now)) {
                    Some(models) => rows.extend(models),
                    None => return Answer::Missing,
                }
                continue;
            }
            match peer.aggregate_period(key, feed.published_at, now) {
                AggregatePeriod::Excluded if all => {}
                AggregatePeriod::Current(Some(_)) => match peer.models(key) {
                    Some(models) => rows.extend_from_slice(models),
                    None => return Answer::Unavailable,
                },
                _ => return Answer::Unavailable,
            }
        }
        // The order would tell which rows come from the same device.
        rows.sort_by(|a, b| (&a.name, a.tokens).cmp(&(&b.name, b.tokens)));
        Answer::Ready(rows.into())
    }

    pub(super) fn label(&self, language: desktop_locale::Language) -> Option<&str> {
        if !self.available() {
            return None;
        }
        Some(match &self.scope {
            Scope::All => language.text(Text::DashboardAllDevices),
            Scope::Local => crate::windows::devices::computer_name(),
            Scope::Peer(id) => &self.peer(id)?.name,
        })
    }

    pub(super) fn draw(
        &self,
        ui: &mut Ui,
        width: f32,
        period: Period,
        font: egui::FontId,
        picker: Option<&Picker>,
    ) -> (Rect, Option<usize>, bool) {
        let language = desktop_locale::language(ui);
        let Some(label) = self.label(language) else {
            return (Rect::ZERO, None, false);
        };
        let title = language.text(Text::DashboardDevices);
        let (_, trigger) = ui.allocate_exact_size(egui::vec2(width, 26.0), egui::Sense::click());
        let trigger = trigger.on_hover_text(label);
        let kind = match &self.scope {
            Scope::All => None,
            Scope::Local => Some(device_icons::this(ui.ctx())),
            Scope::Peer(id) => self
                .peer(id)
                .map(|peer| device_icons::peer(ui.ctx(), id, peer.kind)),
        };
        let look = crate::desktop_look::Look::of(ui);
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&trigger));
        if open || trigger.hovered() || trigger.has_focus() {
            ui.painter()
                .rect_filled(trigger.rect, 6, look.overlay(0.09));
        }
        let (left, right) = (trigger.rect.left() + 7.0, trigger.rect.right() - 7.0);
        let middle = trigger.rect.center().y;
        device_sign(ui, kind, egui::pos2(left + 6.0, middle), look.text);
        crate::windows::dashboard_drawer::text(
            ui,
            egui::pos2(left + 18.0, middle),
            egui::Align2::LEFT_CENTER,
            label,
            font,
            look.text,
            (right - left - 34.0).max(1.0),
        );
        let arrow =
            Rect::from_center_size(egui::pos2(right - 5.0, middle), egui::Vec2::splat(10.0));
        let icon = if open {
            icons::CHEVRON_UP
        } else {
            icons::CHEVRON_DOWN
        };
        icons::paint(ui.painter(), icon, arrow, look.text.gamma_multiply(0.65));
        trigger.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{title}, {label}"))
        });
        let width = (ui.ctx().viewport_rect().width() - 16.0).clamp(1.0, 250.0);
        let height = (ui.ctx().viewport_rect().height() - 70.0).max(1.0);
        let picker =
            picker.filter(|picker| picker.generation == self.generation && picker.period == period);
        let popup_id = egui::Popup::default_response_id(&trigger);
        let was_open = egui::Popup::is_id_open(ui.ctx(), popup_id);
        let opened = egui::Popup::menu(&trigger)
            .align(egui::RectAlign::BOTTOM_START)
            .gap(6.0)
            .width(width)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(egui::Frame::popup(ui.style()).corner_radius(popups::DASHBOARD_MENU))
            .accessible_name(title)
            .show(|ui| {
                ui.set_width((width - 14.0).max(1.0));
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .show(ui, |ui| {
                        let mut choice = None;
                        let mut controls = Vec::new();
                        let mut selected_index = 0;
                        for (index, key, name) in [
                            (0, Scope::All, language.text(Text::DashboardAllDevices)),
                            (1, Scope::Local, crate::windows::devices::computer_name()),
                        ] {
                            let selected = self.scope == key;
                            let tokens = |picker: &Picker| {
                                let tokens = if index == 0 {
                                    picker.total
                                } else {
                                    picker.local
                                };
                                picker.amounts(ui, tokens)
                            };
                            let amounts = picker.map(tokens);
                            let (kind, sub) = if index == 0 {
                                let (online, total) = self.feed.as_ref().map_or((1, 1), |feed| {
                                    let online = feed
                                        .peers()
                                        .filter(|peer| feed.ready && !peer.stale)
                                        .count()
                                        + 1;
                                    (online, feed.peers().count() + 1)
                                });
                                let availability = language
                                    .phrase("{online}/{total} online")
                                    .replace("{online}", &language.count(online as u128))
                                    .replace("{total}", &language.count(total as u128));
                                (None, availability)
                            } else {
                                let you = language.text(Text::DashboardYou);
                                let system = crate::this_system::release().0;
                                let kind = device_icons::this(ui.ctx());
                                (Some(kind), format!("{you} · {system}"))
                            };
                            let response = row(ui, kind, [name, &sub], amounts, selected);
                            if index == 0 {
                                ui.separator();
                            }
                            if selected {
                                selected_index = index;
                            }
                            if response.clicked() {
                                choice = Some(index);
                            }
                            controls.push(response);
                        }
                        if let Some(feed) = &self.feed {
                            let key = match period {
                                Period::Today => Some("today"),
                                Period::Month => Some("month"),
                                Period::AllTime => Some("allTime"),
                                _ => None,
                            };
                            let now = Utc::now();
                            for (index, device) in feed.peers().enumerate() {
                                ui.push_id(&device.id, |ui| {
                                    let selected =
                                        matches!(&self.scope, Scope::Peer(id) if *id == device.id);
                                    let amounts = match picker {
                                        Some(picker) => {
                                            let tokens = picker.peers.get(&device.id);
                                            Some(picker.amounts(ui, tokens.copied().flatten()))
                                        }
                                        None => key
                                            .filter(|_| feed.ready)
                                            .and_then(|key| device.accounting(key, now))
                                            .map(|amount| {
                                                [language.count(amount.tokens), String::new()]
                                            }),
                                    };
                                    let sub = if device.stale {
                                        language.phrase("Stale").to_owned()
                                    } else {
                                        picker
                                            .and_then(|picker| picker.rate(ui, &device.id))
                                            .unwrap_or_else(|| device.system.clone())
                                    };
                                    let kind =
                                        device_icons::peer(ui.ctx(), &device.id, device.kind);
                                    let names = [device.name.as_str(), &sub];
                                    let response = row(ui, Some(kind), names, amounts, selected);
                                    if selected {
                                        selected_index = index + 2;
                                    }
                                    if response.clicked() {
                                        choice = Some(index + 2);
                                    }
                                    controls.push(response);
                                });
                            }
                        }
                        if picker.is_some_and(|picker| picker.partial) {
                            ui.small(language.text(Text::DashboardPartialDevices));
                        }
                        let focused = controls
                            .iter()
                            .position(egui::Response::has_focus)
                            .unwrap_or(selected_index);
                        let next = ui.input_mut(|input| {
                            use egui::{Key, Modifiers};
                            if input.consume_key(Modifiers::NONE, Key::ArrowDown) {
                                Some((focused + 1) % controls.len())
                            } else if input.consume_key(Modifiers::NONE, Key::ArrowUp) {
                                Some((focused + controls.len() - 1) % controls.len())
                            } else if input.consume_key(Modifiers::NONE, Key::Home) {
                                Some(0)
                            } else if input.consume_key(Modifiers::NONE, Key::End) {
                                Some(controls.len() - 1)
                            } else {
                                None
                            }
                        });
                        if let Some(next) = next.or_else(|| (!was_open).then_some(selected_index)) {
                            let control = &controls[next];
                            ui.memory_mut(|memory| {
                                memory.move_focus(egui::FocusDirection::None);
                                memory.request_focus(control.id);
                            });
                            control.scroll_to_me(None);
                        }
                        if choice.is_some() {
                            ui.close();
                        }
                        choice
                    })
                    .inner
            });
        let choice = opened.as_ref().and_then(|popup| popup.inner);
        if choice.is_some() || (was_open && ui.input(|input| input.key_pressed(egui::Key::Escape)))
        {
            trigger.request_focus();
        }
        if choice.is_some() {
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
        (trigger.rect, choice, opened.is_some())
    }
}

/// The icon of a device, or the one for all of them.
fn device_sign(ui: &Ui, kind: Option<Kind>, center: egui::Pos2, color: egui::Color32) {
    match kind {
        Some(kind) => device_icons::paint(ui, kind, center, 12.0, color),
        None => {
            crate::desktop_look::marks::paint_named(ui, "system-fleet", center, 12.0, color);
        }
    }
}

/// A device with its name above what it is or does, and at the end its tokens and their share.
fn row(
    ui: &mut Ui,
    kind: Option<Kind>,
    [name, sub]: [&str; 2],
    amounts: Option<[String; 2]>,
    selected: bool,
) -> egui::Response {
    use crate::desktop_look::{font, scaled};
    use egui::{Align2, pos2};

    let size = [ui.available_width(), scaled(ui, 40.0)];
    let button = ui.add_sized(size, egui::Button::selectable(selected, ""));
    let palette = Palette::workspace(ui);
    let ink = if selected {
        palette.accent
    } else {
        palette.text
    };
    let quiet = palette.secondary;
    let middle = button.rect.center().y;
    device_sign(ui, kind, pos2(button.rect.left() + 16.0, middle), ink);
    let write = |x: f32, down: f32, align, words: &str, size: f32, color, room: f32| {
        let at = pos2(x, middle + scaled(ui, down));
        let font = font(ui, size);
        crate::windows::dashboard_drawer::text(ui, at, align, words, font, color, room.max(1.0))
    };
    let mut right = button.rect.right() - 8.0;
    if let Some([amount, share]) = &amounts {
        if !share.is_empty() {
            write(right, 0.0, Align2::RIGHT_CENTER, share, 10.0, quiet, 60.0);
            right -= scaled(ui, 28.0) + 8.0;
        }
        let ink = ink.gamma_multiply(0.9);
        let taken = write(right, 0.0, Align2::RIGHT_CENTER, amount, 11.0, ink, 110.0);
        right = taken.left() - 8.0;
    }
    let left = button.rect.left() + 32.0;
    for (words, down, size, color) in [(name, -8.0, 11.5, ink), (sub, 8.0, 10.0, quiet)] {
        write(
            left,
            down,
            Align2::LEFT_CENTER,
            words,
            size,
            color,
            right - left,
        );
    }
    let [amount, share] = amounts.unwrap_or_default();
    let label = [name, sub, &amount, &share];
    let label: Vec<_> = label.into_iter().filter(|part| !part.is_empty()).collect();
    let label = label.join(", ");
    button.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &label));
    button.on_hover_text(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::ModelTotal;
    use serde_json::json;

    fn now() -> DateTime<Utc> {
        "2026-12-16T13:00:00Z".parse().unwrap()
    }

    fn fixture(source: Source, ready: bool) -> Feed {
        Feed {
            source,
            local_id: Some("local-copy".into()),
            published_at: Some(now()),
            devices: DeviceSummary::read(&json!([
                {"deviceId":"local-copy", "hostname":"Fixture", "periods":{"today":{"totalTokens":999}}},
                {"deviceId":"peer-1", "hostname":"Peer", "periods":{"today":{"totalTokens":20,"costUsd":0.1,"unpricedTokens":0,"clients":{"codex":20}},"month":{"totalTokens":80}}},
                {"deviceId":"peer-2", "hostname":"Peer", "periods":{"today":{"totalTokens":30,"cacheReadTokens":0,"cacheWriteTokens":0,"outputTokens":0,"unclassifiedTokens":20,"capabilities":{"tokenComponents":false},"clients":{"claude":30}},"month":{"totalTokens":60,"outputTokens":10,"capabilities":{"tokenComponents":true}}}}
            ]), now()).into(),
            ready,
        }
    }

    #[test]
    fn review_a_one_arrow_moves_to_the_adjacent_device() {
        use egui::{Event, Key, Modifiers, PointerButton, RawInput};
        let mut state = State::default();
        state.sync(Some(fixture(Source::Hosted, true)));
        let ctx = egui::Context::default();
        let frame = |events| {
            let mut drawn = None;
            let mut output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(500.0, 400.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    drawn =
                        Some(state.draw(ui, 240.0, Period::Today, egui::FontId::default(), None))
                },
            );
            output.textures_delta.clear();
            drawn.unwrap()
        };
        let key = |key, pressed| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let pointer = frame(vec![]).0.center();
        for pressed in [true, false] {
            let (.., open) = frame(vec![
                Event::PointerMoved(pointer),
                Event::PointerButton {
                    pos: pointer,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
            assert_eq!(open, !pressed);
        }
        frame(vec![Event::PointerGone]);
        frame(vec![key(Key::ArrowDown, true)]);
        let (_, choice, _) = frame(vec![key(Key::ArrowDown, false), key(Key::Enter, true)]);
        assert_eq!(choice, Some(1));
        assert!(!frame(vec![key(Key::Enter, false)]).2);
        assert!(
            frame(vec![key(Key::Enter, true)]).2,
            "focus returned to the picker"
        );
        frame(vec![key(Key::Enter, false)]);
        frame(vec![key(Key::End, true)]);
        frame(vec![key(Key::End, false), key(Key::ArrowUp, true)]);
        let (_, choice, _) = frame(vec![key(Key::ArrowUp, false), key(Key::Enter, true)]);
        assert_eq!(choice, Some(2));
        frame(vec![key(Key::Enter, false)]);
        assert!(frame(vec![key(Key::Enter, true)]).2);
        frame(vec![key(Key::Enter, false), key(Key::End, true)]);
        frame(vec![key(Key::End, false), key(Key::Home, true)]);
        let (_, choice, _) = frame(vec![key(Key::Home, false), key(Key::Enter, true)]);
        assert_eq!(choice, Some(0));
        frame(vec![key(Key::Enter, false)]);
        assert!(frame(vec![key(Key::Enter, true)]).2);
        frame(vec![key(Key::Enter, false), key(Key::Escape, true)]);
        assert!(!frame(vec![key(Key::Escape, false)]).2);
        assert!(
            frame(vec![key(Key::Enter, true)]).2,
            "Escape returned focus"
        );
    }

    #[test]
    fn retained_all_keeps_idle_peer_and_rejects_unavailable_or_active_peers() {
        let local = Usage::from_local(Some(10), Some((0.05, 10, 0)), Some([10, 0, 0, 0, 0]), None);
        let active = json!({"deviceId":"peer-1", "hostname":"Active", "periodWindows":{"timeZone":"UTC", "today":{"key":"2026-12-16", "endsAt":"2026-12-17T00:00:00Z"}}, "historyAvailable":true, "history":{"daily":[{"date":"2026-12-15", "tokens":50, "cost":0.25}]}});
        let aggregate_with = |peer: &serde_json::Value| {
            let wire =
                json!({"devices":[{"deviceId":"local-copy", "hostname":"Fixture"}, active, peer]});
            let histories = DeviceHistories::read(&wire).unwrap();
            let mut state = State::default();
            state.sync(Some(Feed {
                source: Source::Hosted,
                local_id: Some("local-copy".into()),
                published_at: Some(now()),
                devices: Arc::from(DeviceSummary::read(&wire["devices"], now())),
                ready: true,
            }));
            state.retained_usage(DerivedRange::Yesterday, &histories, local, now())
        };
        let idle = json!({"deviceId":"peer-2", "hostname":"Idle", "historyAvailable":true, "history":{"daily":[]}, "periods":{"today":{"totalTokens":0}, "month":{"totalTokens":0}, "allTime":{"totalTokens":0}}});
        let all = aggregate_with(&idle).expect("verified idle peer contributes nothing");
        assert_eq!(all.tokens, Some(60));
        let (usd, tokens, unpriced) = all.price.expect("active peer price preserved");
        assert!((usd - 0.30).abs() < 1e-9);
        assert_eq!((tokens, unpriced), (60, 0));

        assert!(!all.partial());

        let mut disabled = idle.clone();
        disabled["historyAvailable"] = json!(false);
        assert!(aggregate_with(&disabled).is_none());

        let mut positive = idle.clone();
        positive["periods"]["today"]["totalTokens"] = json!(5);
        positive["periodWindows"] = json!({"today":{"endsAt":"2026-12-16T00:00:00Z"}});
        assert!(aggregate_with(&positive).is_none());

        let mut retained_today = idle.clone();
        retained_today["retainedToday"] = json!({"totalTokens":5});
        assert!(aggregate_with(&retained_today).is_none());

        let mut compact = idle.clone();
        compact["history"]["dailyTotals"] = json!([{"date":"2026-12-15","tokens":5}]);
        compact["history"]["summary"] = json!({"activeDaysComplete":false});
        assert!(aggregate_with(&compact).is_none());

        let mut missing_all_time = idle;
        missing_all_time["periods"]
            .as_object_mut()
            .unwrap()
            .remove("allTime");
        assert!(aggregate_with(&missing_all_time).is_none());
    }

    #[test]
    fn all_replaces_the_local_copy_and_peer_never_uses_aggregate_fields() {
        let mut state = State::default();
        state.sync(Some(fixture(Source::Hosted, true)));
        let local = Usage::from_local(Some(10), Some((0.05, 10, 0)), Some([10, 0, 0, 0, 0]), None);
        let all = state.usage(Period::Today, local, now());
        assert_eq!(all.sources, 3);
        assert_eq!(all.tokens, Some(60));
        let (usd, tokens, unpriced) = all.price.unwrap();
        assert!((usd - 0.15).abs() < 1e-9);
        assert_eq!((tokens, unpriced), (60, 30));
        assert_eq!(all.parts, Some([20, 0, 0, 0, 40]));
        let tools = all.tools.unwrap();
        assert_eq!(tools.into_iter().sum::<u128>(), 50);
        assert!(!all.partial());

        assert!(state.select(3));
        let peer = state.usage(Period::Today, local, now());
        assert_eq!(peer.tokens, Some(30));
        assert_eq!(peer.price, None);
        assert_eq!(peer.parts, Some([10, 0, 0, 0, 20]));
        assert_eq!(
            state.usage(Period::Month, local, now()).parts,
            Some([50, 0, 0, 10, 0])
        );
        assert_eq!(state.usage(Period::Week, local, now()).tokens, None);
        assert!(state.select(2));
        assert_eq!(state.usage(Period::Month, local, now()).tokens, Some(80));
        assert!(state.select(1));
        assert!(!state.scoped());
    }

    #[test]
    fn peer_attribution_follows_scope_and_excludes_the_local_copy() {
        let mut state = State::default();
        state.sync(Some(fixture(Source::Hosted, true)));
        let all = state.peer_report(Period::Today, None, now()).unwrap();
        assert_eq!(all.tokens(), 50);
        assert_eq!(all.tools[&crate::usage::Tool::Codex].tokens.total(), 20);
        assert_eq!(all.tools[&crate::usage::Tool::Claude].tokens.total(), 30);
        assert!(state.select(2));
        let one = state.peer_report(Period::Today, None, now()).unwrap();
        assert_eq!(one.tokens(), 20);
        assert_eq!(one.tools.len(), 1);
        assert!(state.peer_report(Period::Week, None, now()).is_none());
        state.sync(Some(fixture(Source::Hosted, false)));
        assert!(state.peer_report(Period::Today, None, now()).is_none());
    }

    #[test]
    fn picker_keeps_fleet_figures_when_scoped_to_one_peer() {
        let mut scope = State::default();
        scope.sync(Some(fixture(Source::Hosted, true)));
        let local = Usage::from_local(Some(10), None, None, None);
        assert!(scope.select(2));
        let picker = scope.picker(Period::Today, local, None, Default::default(), now());
        assert_eq!(picker.total, Some(60));
        assert_eq!(picker.local, Some(10));
        assert_eq!(picker.peers["peer-1"], Some(20));
        assert_eq!(picker.peers["peer-2"], Some(30));
        assert!(!picker.partial);

        scope.sync(Some(fixture(Source::Hosted, false)));
        let picker = scope.picker(Period::Today, local, None, Default::default(), now());
        assert_eq!(picker.total, Some(10));
        assert_eq!(picker.peers["peer-1"], None);
        assert!(picker.partial);
    }

    #[test]
    fn retained_activity_counts_and_dates_require_matching_usage() {
        let today = now().date_naive();
        let yesterday = today.pred_opt().unwrap();
        let wire = json!({"devices":[
            {"deviceId":"local-copy", "hostname":"Fixture",
                "periods":{"allTime":{"totalTokens":999}}},
            {"deviceId":"peer", "hostname":"Peer",
                "periodWindows":{"timeZone":"UTC","today":{"key":today,"endsAt":"2026-12-17T00:00:00Z"}},
                "periods":{"today":{"totalTokens":20},"allTime":{"totalTokens":40}},
                "historyAvailable":true,"history":{
                    "daily":[{"date":today,"tokens":20,"messages":3,"activeTimeMs":2000}],
                    "dailyTotals":[{"date":yesterday,"tokens":20,"messages":5,"activeTimeMs":3000},
                        {"date":today,"tokens":20}],
                    "summary":{"totalTokens":40,"activeDaysComplete":true,"messages":8,
                        "activeTimeMs":5000,"favoriteModel":"example"}}}
        ]});
        let mut scope = State::default();
        scope.sync(Some(Feed {
            source: Source::Hosted,
            local_id: Some("local-copy".into()),
            published_at: Some(now()),
            devices: DeviceSummary::read(&wire["devices"], now()).into(),
            ready: true,
        }));
        let histories = DeviceHistories::read(&wire).unwrap();
        let mut local = Usage::from_local(Some(15), None, None, None);
        local.counts = OverviewCounts {
            messages: Some(2),
            active_ms: Some(1000),
        };
        let today_usage = scope.usage_with_history(Period::Today, local, Some(&histories), now());
        assert_eq!(
            today_usage.counts,
            OverviewCounts {
                messages: Some(5),
                active_ms: Some(3000)
            }
        );
        let local_dates = [(yesterday, 15)].into();
        let (_, days) = scope
            .lifetime_days(&histories, Some(&local_dates), today, now())
            .unwrap();
        assert_eq!(days, [(yesterday, 35), (today, 20)].into());
        assert!(scope.select(2));
        let week = scope
            .retained_usage(DerivedRange::Week, &histories, local, now())
            .unwrap();
        assert_eq!(
            week.counts,
            OverviewCounts {
                messages: Some(8),
                active_ms: Some(5000),
            }
        );
        let all = scope.usage_with_history(Period::AllTime, local, Some(&histories), now());
        assert_eq!(all.tokens, Some(40));
        assert_eq!(
            all.counts,
            OverviewCounts {
                messages: Some(8),
                active_ms: Some(5000)
            }
        );
        assert_eq!(scope.lifetime_model(&histories, now()), Some("example"));

        let mut stale = wire;
        stale["devices"][1]["history"]["daily"][0]["tokens"] = 19.into();
        stale["devices"][1]["history"]["summary"]["totalTokens"] = 39.into();
        let stale = DeviceHistories::read(&stale).unwrap();
        let counts = scope
            .usage_with_history(Period::Today, local, Some(&stale), now())
            .counts;
        assert_eq!(counts, OverviewCounts::default());
        let week = scope
            .retained_usage(DerivedRange::Week, &stale, local, now())
            .unwrap();
        assert_eq!(week.counts, OverviewCounts::default());
        assert!(scope.lifetime_model(&stale, now()).is_none());
    }

    #[test]
    fn model_totals_cover_the_chosen_devices_or_are_unavailable() {
        let period = json!({
            "totalTokens":100, "models":{"opus":60,"gpt":40},
            "modelOutputs":{"opus":10,"gpt":5}, "modelCacheReads":{"opus":30},
            "modelUnclassifiedTokens":{"gpt":35},
        });
        let state = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut second = period.clone();
            change(&mut second);
            let mut feed = fixture(Source::Hosted, true);
            feed.devices = DeviceSummary::read(
                &json!([
                    {"deviceId":"local-copy", "periods":{"today":period}},
                    {"deviceId":"peer-1", "hostname":"Secret", "periods":{"today":period}},
                    {"deviceId":"peer-2", "hostname":"Secret", "periods":{"today":second}},
                ]),
                now(),
            )
            .into();
            let mut state = State::default();
            state.sync(Some(feed));
            state
        };
        let own = ModelTotal {
            name: "opus".into(),
            tokens: 7,
            output: Some(1),
            cache_read: Some(0),
            cache_write: Some(0),
            unclassified: None,
        };
        let local = || Answer::Ready([own.clone()].into());
        let none = || Err(Answer::Missing);
        let ask = |state: &State, period| state.model_totals(period, local, none(), now());
        let mut good = state(&|_| {});
        let Answer::Ready(rows) = ask(&good, Period::Today) else {
            panic!("no totals")
        };
        let found: Vec<_> = rows.iter().map(|row| (&*row.name, row.tokens)).collect();
        let expected = [
            ("gpt", 40),
            ("gpt", 40),
            ("opus", 7),
            ("opus", 60),
            ("opus", 60),
        ];
        assert_eq!(found, expected);
        assert_eq!(rows[0].output, Some(5));
        assert_eq!((rows[0].cache_read, rows[0].unclassified), (None, Some(35)));
        assert!(!format!("{rows:?}").contains("Secret"));
        for period in [Period::Month, Period::AllTime] {
            assert_eq!(ask(&good, period), Answer::Unavailable);
        }
        assert_eq!(ask(&good, Period::Week), Answer::Missing);
        let checking = good.model_totals(Period::Today, || Answer::Checking, none(), now());
        assert_eq!(checking, Answer::Checking);
        assert!(good.select(3));
        let one = good.model_totals(Period::Today, || panic!("not chosen"), none(), now());
        assert!(matches!(one, Answer::Ready(rows) if rows.len() == 2));
        assert!(good.select(1));
        assert_eq!(ask(&good, Period::Week), local());

        let wrong: [&dyn Fn(&mut serde_json::Value); 6] = [
            &|period| period["totalTokens"] = json!(99),
            &|period| period["models"] = json!(null),
            &|period| period["models"]["gpt"] = json!("40"),
            &|period| period["modelOutputs"]["gpt"] = json!(6),
            &|period| period["modelCacheWrites"] = json!({"opus":-1}),
            &|period| *period = json!(null),
        ];
        for change in wrong {
            let mut bad = state(change);
            assert_eq!(ask(&bad, Period::Today), Answer::Unavailable);
            // The device that reported everything still has its own totals.
            assert!(bad.select(2));
            assert!(matches!(ask(&bad, Period::Today), Answer::Ready(_)));
        }
        // A device without usage adds nothing.
        let idle = state(&|period| *period = json!({"totalTokens":0}));
        assert!(matches!(ask(&idle, Period::Today), Answer::Ready(rows) if rows.len() == 3));
        let mut lost = state(&|_| {});
        lost.feed.as_mut().unwrap().ready = false;
        assert_eq!(ask(&lost, Period::Today), Answer::Unavailable);
    }

    #[test]
    fn models_of_earlier_days_come_from_the_history_of_each_device() {
        let peer = |id: &str| {
            json!({
                "deviceId":id, "hostname":"Secret", "historyAvailable":true,
                "periodWindows":{"timeZone":"UTC", "today":{"key":"2026-12-16", "endsAt":"2026-12-17T00:00:00Z"}},
                "periods":{"today":{"totalTokens":9, "models":{"opus":9}, "modelOutputs":{"opus":2}}},
                "history":{"daily":[
                    {"date":"2026-11-10", "tokens":1000, "perModel":{"gpt":{"tokens":1000}}},
                    {"date":"2026-12-14", "tokens":40, "perModel":{"gpt":{"tokens":40}}},
                    {"date":"2026-12-15", "tokens":50, "perModel":{
                        "opus":{"tokens":30, "outputTokens":4, "cacheReadTokens":20},
                        "gpt":{"tokens":20, "unclassifiedTokens":20}}},
                    {"date":"2026-12-16", "tokens":5, "perModel":{"opus":{"tokens":5}}},
                ]},
            })
        };
        let ask = |second: serde_json::Value, choice, period| {
            let wire = json!({"devices":[{"deviceId":"local-copy"}, peer("peer-1"), second]});
            let histories = DeviceHistories::read(&wire).unwrap();
            let mut state = State::default();
            state.sync(Some(Feed {
                devices: DeviceSummary::read(&wire["devices"], now()).into(),
                ..fixture(Source::Hosted, true)
            }));
            state.select(choice);
            let own = ModelTotal {
                name: "opus".into(),
                tokens: 7,
                output: None,
                cache_read: None,
                cache_write: None,
                unclassified: None,
            };
            let local = || Answer::Ready([own].into());
            state.model_totals(period, local, Ok(&histories), now())
        };
        let sums = |answer| {
            let Answer::Ready(rows) = answer else {
                panic!("{answer:?}")
            };
            assert!(!format!("{rows:?}").contains("Secret"));
            let sum = |name| {
                let rows = rows.iter().filter(|row| row.name == name);
                rows.map(|row| row.tokens).sum::<u64>()
            };
            (sum("opus"), sum("gpt"))
        };
        let good = || peer("peer-2");
        assert_eq!(sums(ask(good(), 0, Period::Yesterday)), (67, 40));
        assert_eq!(sums(ask(good(), 2, Period::Yesterday)), (30, 20));
        // Today is newer in the totals than in the history.
        assert_eq!(sums(ask(good(), 0, Period::Last7)), (7 + 2 * 39, 120));
        assert_eq!(sums(ask(good(), 0, Period::Last30)), (7 + 2 * 39, 120));
        let Answer::Ready(rows) = ask(good(), 3, Period::Yesterday) else {
            panic!("no totals")
        };
        let parts = rows
            .iter()
            .map(|row| (row.output, row.cache_read, row.unclassified));
        let expected = [(None, None, Some(20)), (Some(4), Some(20), None)];
        assert_eq!(parts.collect::<Vec<_>>(), expected);

        let wrong: [&dyn Fn(&mut serde_json::Value); 4] = [
            &|peer| peer["historyAvailable"] = json!(false),
            &|peer| peer["history"]["daily"][2]["perModel"] = json!({}),
            &|peer| peer["history"]["daily"][2]["perModel"]["gpt"]["tokens"] = json!(21),
            &|peer| {
                peer["history"]["dailyTotals"] = json!([{"date":"2026-12-15", "tokens":60}]);
                peer["history"]["summary"] = json!({"activeDaysComplete":true});
            },
        ];
        for change in wrong {
            let mut bad = good();
            change(&mut bad);
            assert_eq!(ask(bad.clone(), 0, Period::Yesterday), Answer::Missing);
            assert_eq!(sums(ask(bad, 2, Period::Yesterday)), (30, 20));
        }
    }

    #[test]
    fn all_waits_for_publication_when_nonzero_usage_rolls_over() {
        let before = now();
        let boundary = before + chrono::TimeDelta::hours(1);
        let local = Usage::from_local(Some(10), None, None, None);
        for (period, key) in [(Period::Today, "today"), (Period::Month, "month")] {
            let mut feed = fixture(Source::Hosted, true);
            feed.devices = DeviceSummary::read(
                &json!([
                    {"deviceId":"local-copy", "periods":{(key):{"totalTokens":999}},
                    "periodWindows":{(key):{"endsAt":boundary}}},
                    {"deviceId":"expired", "periods":{(key):{"totalTokens":20}},
                    "periodWindows":{(key):{"endsAt":boundary}}},
                    {"deviceId":"current", "periods":{(key):{"totalTokens":30}}}
                ]),
                before,
            )
            .into();
            let mut state = State::default();
            state.sync(Some(feed.clone()));
            assert_eq!(state.usage(period, local, before).tokens, Some(60));
            assert_eq!(state.usage(period, local, boundary).tokens, None);
            assert!(state.select(2));
            assert_eq!(state.usage(period, local, boundary).tokens, None);
            assert!(state.select(0));

            feed.published_at = Some(boundary);
            state.sync(Some(feed.clone()));
            let totals = state.usage(period, local, boundary);
            assert_eq!(totals.tokens, Some(40));
            assert!(!totals.partial());

            feed.published_at = Some(before);
            feed.devices = DeviceSummary::read(
                &json!([
                    {"deviceId":"expired", "periodWindows":{(key):{"endsAt":boundary}}},
                    {"deviceId":"current", "periods":{(key):{"totalTokens":30}}}
                ]),
                boundary,
            )
            .into();
            state.sync(Some(feed));
            assert_eq!(state.usage(period, local, boundary).tokens, Some(40));
        }
    }

    #[test]
    fn cost_only_expiry_waits_for_a_publication_stamp() {
        let before = now();
        let boundary = before + chrono::TimeDelta::hours(1);
        let mut feed = fixture(Source::Hosted, true);
        feed.published_at = None;
        feed.devices = DeviceSummary::read(
            &json!([{
                "deviceId":"cost-only", "periods":{"today":{"totalTokens":0,"costUsd":0.25}},
                "periodWindows":{"today":{"endsAt":boundary}}
            }]),
            before,
        )
        .into();
        let local = Usage::from_local(Some(10), None, None, None);
        let mut state = State::default();
        state.sync(Some(feed.clone()));
        assert_eq!(state.usage(Period::Today, local, boundary).tokens, None);
        feed.published_at = Some(boundary);
        state.sync(Some(feed));
        assert_eq!(state.usage(Period::Today, local, boundary).tokens, Some(10));
    }

    #[test]
    fn reconnect_keeps_selection_until_device_or_profile_changes() {
        let source = Source::Connected(uuid::Uuid::from_u128(1));
        let mut state = State::default();
        state.sync(Some(fixture(source, true)));
        state.select(2);
        state.sync(Some(fixture(source, false)));
        assert_eq!(state.mode(), Mode::Peer);
        assert_eq!(
            state.usage(Period::Today, Usage::default(), now()).tokens,
            None
        );

        state.sync(Some(fixture(source, true)));
        assert_eq!(
            state.usage(Period::Today, Usage::default(), now()).tokens,
            Some(20)
        );
        let mut without_peer = fixture(source, true);
        without_peer.devices = Arc::from(&without_peer.devices[2..]);
        state.sync(Some(without_peer));
        assert_eq!(state.mode(), Mode::All);

        state.sync(Some(fixture(source, true)));
        state.select(2);
        state.sync(Some(fixture(
            Source::Connected(uuid::Uuid::from_u128(2)),
            true,
        )));
        assert_eq!(state.mode(), Mode::All);
        state.sync(None);
        assert!(!state.available());
    }

    #[test]
    fn impossible_breakdowns_and_overflow_do_not_replace_valid_token_totals() {
        let devices = DeviceSummary::read(
            &json!([
                {"deviceId":"a", "periods":{"today":{"totalTokens":20,"costUsd":1e308,"clients":{"codex":20,"claude":20}}}},
                {"deviceId":"b", "periods":{"today":{"totalTokens":30,"costUsd":1e308}}},
                {"deviceId":"c", "periods":{"today":{"totalTokens":40,"costUsd":1.0}}}
            ]),
            now(),
        );
        let mut total = Usage::default();
        for device in devices {
            total.add(device.accounting("today", now()));
        }
        assert_eq!(total.tokens, Some(90));
        assert_eq!(total.price, None);
        assert_eq!(total.tools, None);
    }
}
