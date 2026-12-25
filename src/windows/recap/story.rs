//! What each chapter says. A sentence only appears when its figures exist.

use crate::desktop_locale::{Language, Text};
use crate::desktop_ui::Compact;
use crate::recap::formations::{Field, Mark};
use crate::recap::{AxisKind, Chapter, LEAST_MONEY, Range, Session, Share, Snapshot};
use crate::scanner_report::Tool;
use crate::windows::currency;
use crate::windows::dashboard::duration_label;
use chrono::NaiveDate;
use std::fmt::Display;

const STREAK_MIN: usize = 3;
/// Said where the figures of other computers are missing.
const LOCAL_SESSIONS: &str = "Sessions and projects here come from this computer.";
const MONTH_SESSIONS: &str = "Other devices only share the sessions of this month.";

pub(super) const fn chapter_name(chapter: Chapter) -> Name {
    match chapter {
        Chapter::Open => Name::Phrase("Opening"),
        Chapter::Year => Name::Phrase("The year"),
        Chapter::Agent => Name::Text(Text::RecapActiveTime),
        Chapter::Tools => Name::Phrase("Tools"),
        Chapter::Models => Name::Phrase("Models"),
        Chapter::Clock => Name::Phrase("Clock"),
        Chapter::Peak => Name::Text(Text::RecapPeakDay),
        Chapter::Projects => Name::Phrase("Projects"),
        Chapter::Output => Name::Phrase("Written"),
        Chapter::Value => Name::Phrase("Value"),
        Chapter::Finale => Name::Phrase("Summary"),
    }
}

/// A name in the catalog. Some words are translated in their own way for the recap.
#[derive(Clone, Copy)]
pub(super) enum Name {
    Phrase(&'static str),
    Text(Text),
}

impl Name {
    pub(super) fn say(self, language: Language) -> &'static str {
        match self {
            Self::Phrase(text) => language.phrase(text),
            Self::Text(text) => language.text(text),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Label {
    pub name: String,
    pub value: String,
    pub cost: String,
    pub strong: bool,
}

/// A session of the busiest day.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub tool: String,
    pub name: String,
    pub value: String,
    pub cost: String,
}

/// Where the year lies between two poles.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Axis {
    pub poles: [&'static str; 2],
    pub position: f64,
    pub basis: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Told {
    pub headline: String,
    /// What it cost, under the figure it belongs to.
    pub cost: String,
    pub notes: Vec<String>,
    pub labels: Vec<(Mark, Label)>,
    pub list: Option<(String, Vec<Row>)>,
}

/// Some names are sentences.
fn clip(name: &str, most: usize) -> String {
    if name.chars().count() <= most {
        return name.to_owned();
    }
    let cut: String = name.chars().take(most - 1).collect();
    format!("{}…", cut.trim_end())
}

/// A short name stays on one line, hyphens and all.
fn whole(name: &str) -> String {
    if name.encode_utf16().count() <= 24 {
        name.replace('-', "\u{2011}")
    } else {
        name.to_owned()
    }
}

/// Some languages end a short date in a full stop of its own.
fn end_once(line: &str) -> String {
    let mut line = line.replace(".. ", ". ").replace("..\n", ".\n");
    if line.ends_with("..") {
        line.pop();
    }
    line
}

pub(super) fn known_tool(id: &str) -> Option<Tool> {
    Tool::ALL.into_iter().find(|tool| tool.id() == id)
}

fn tool_label(id: &str) -> &str {
    known_tool(id).map_or(id, |tool| tool.name())
}

pub(super) fn hour(hour: usize) -> String {
    format!("{hour:02}:00")
}

#[derive(Clone, Copy)]
pub(super) struct Story<'a> {
    pub snap: &'a Snapshot,
    pub field: &'a Field,
    pub compact: Compact,
    pub currency: currency::Display,
    pub hide_names: bool,
    /// Whether another device shares its sessions.
    pub shared: bool,
}

impl Story<'_> {
    fn say(&self, text: &str) -> String {
        self.compact.language.phrase(text).to_owned()
    }

    fn fill(&self, text: &str, gaps: &[(&str, &dyn Display)]) -> String {
        self.compact.language.fill(text, gaps)
    }

    pub(super) fn tokens(&self, tokens: f64) -> String {
        self.compact.count(tokens.max(0.0).round() as u128)
    }

    pub(super) fn count(&self, count: f64) -> String {
        self.compact.language.count(count.max(0.0).round() as u128)
    }

    /// With exactly one decimal.
    fn one(&self, value: f64) -> String {
        self.compact.language.money(value, 1)
    }

    fn times(&self, value: f64) -> String {
        if value >= 20.0 {
            self.count(value)
        } else {
            self.one(value)
        }
    }

    /// Shares keep enough digits that a small one never reads as nothing.
    fn percent(&self, value: f64) -> String {
        let digits = match value {
            10.0.. => 0,
            1.0.. => 1,
            _ => 2,
        };
        let text = Language::English.money(value, digits);
        let text = if digits == 0 {
            &text
        } else {
            text.trim_end_matches('0').trim_end_matches('.')
        };
        self.compact.language.decimal(text.to_owned())
    }

    pub(super) fn day(&self, date: NaiveDate) -> String {
        self.compact.language.named_date(date, date)
    }

    fn month(&self, date: NaiveDate) -> String {
        self.compact.language.month_name(date)
    }

    pub(super) fn money(&self, usd: f64) -> String {
        self.currency.recap_cost(usd, self.compact)
    }

    fn priced(&self, usd: f64) -> bool {
        self.snap.cost.is_some() && usd >= LEAST_MONEY
    }

    /// What some usage cost, when that is known.
    pub(super) fn cost(&self, usd: f64) -> String {
        if self.priced(usd) {
            self.money(usd)
        } else {
            String::new()
        }
    }

    fn letter(&self, text: &str, index: usize) -> String {
        self.fill(text, &[("letter", &char::from(b'A' + index as u8))])
    }

    fn project(&self, share: &Share, index: usize) -> String {
        if self.hide_names {
            self.letter("Project {letter}", index)
        } else {
            share.name.clone()
        }
    }

    fn session(&self, session: &Session, index: usize) -> String {
        if self.hide_names {
            self.letter("Session {letter}", index)
        } else if session.title.is_empty() {
            self.say("Untitled session")
        } else {
            session.title.clone()
        }
    }

    pub(super) fn total(&self) -> String {
        self.tokens(self.snap.tokens)
    }

    pub(super) fn tell(&self, chapter: Chapter, revealed: bool, guess: Option<usize>) -> Told {
        let mut told = match chapter {
            Chapter::Open => self.open(),
            Chapter::Year => self.year(),
            Chapter::Agent => self.agent(),
            Chapter::Tools => self.tools(),
            Chapter::Models => self.models(),
            Chapter::Clock => self.clock(revealed, guess),
            Chapter::Peak => self.peak(),
            Chapter::Projects => self.projects(),
            Chapter::Output => self.output(revealed),
            Chapter::Value => self.value(),
            Chapter::Finale => Told {
                headline: match self.snap.range {
                    Range::Year(year) => self.fill("That was your {year}", &[("year", &year)]),
                    Range::Rolling => self.say("Those were your 365 days"),
                },
                ..Told::default()
            },
        };
        let local = match chapter {
            Chapter::Clock => revealed,
            Chapter::Peak => told.list.is_some(),
            Chapter::Projects => true,
            Chapter::Finale => self.snap.session_count > 0,
            _ => false,
        };
        if local && self.shared {
            told.notes.push(self.say(MONTH_SESSIONS));
        } else if local && self.snap.devices.len() > 1 {
            told.notes.push(self.say(LOCAL_SESSIONS));
        }
        told.headline = end_once(&told.headline);
        told.notes = told.notes.iter().map(|line| end_once(line)).collect();
        told
    }

    fn open(&self) -> Told {
        let count = self.count(self.field.len() as f64);
        let headline = match self.snap.range {
            Range::Year(year) => self.fill(
                "Your {year}, in {count} particles",
                &[("year", &year), ("count", &count)],
            ),
            Range::Rolling => self.fill(
                "Your last 365 days, in {count} particles",
                &[("count", &count)],
            ),
        };
        let note =
            "Each one is {unit} tokens.\nEvery scene from here is the same particles, rearranged.";
        Told {
            headline,
            notes: vec![self.fill(note, &[("unit", &self.tokens(self.field.unit))])],
            ..Told::default()
        }
    }

    fn year(&self) -> Told {
        let snap = self.snap;
        let total = self.total();
        let single = snap.days.len() == 1;
        let headline = if single {
            "{tokens} tokens in a single day"
        } else {
            "{tokens} tokens"
        };
        let days = self.count(snap.days.len() as f64);
        let first = snap.days[0].date;
        let date = self.day(first);
        let mut notes = vec![if single {
            self.fill("It began on {date}.", &[("date", &date)])
        } else if snap.streak >= STREAK_MIN {
            self.fill(
                "{days} active days, up to {streak} in a row.",
                &[("days", &days), ("streak", &self.count(snap.streak as f64))],
            )
        } else {
            self.fill(
                "{days} active days since {date}.",
                &[("days", &days), ("date", &date)],
            )
        }];
        if let [(name, percent), _, ..] = snap.devices.as_slice() {
            let hidden = self.hide_names.then(|| self.letter("Device {letter}", 0));
            notes.push(self.fill(
                "Gathered from {count} devices. {name} accounts for {pct}%.",
                &[
                    ("count", &snap.devices.len()),
                    ("name", hidden.as_ref().unwrap_or(name)),
                    ("pct", &self.percent(*percent)),
                ],
            ));
        }
        let peak = &snap.peak;
        let mut labels = Vec::new();
        if peak.date != first {
            let label = Label {
                name: self.say("First day"),
                value: date,
                ..Label::default()
            };
            labels.push((Mark::First, label));
        }
        let dearest = snap.cost.map(|cost| cost.dearest);
        let peak_cost = if dearest.is_some_and(|(date, _)| date == peak.date) {
            self.cost(peak.cost)
        } else {
            String::new()
        };
        labels.push((
            Mark::Peak,
            Label {
                name: self.day(peak.date),
                value: self.tokens(peak.tokens),
                cost: peak_cost,
                strong: true,
            },
        ));
        if let Some(cost) = snap.cost {
            if self.priced(cost.per_million) {
                notes.push(self.fill(
                    "At API prices, 1M tokens averaged {cost}.",
                    &[("cost", &self.money(cost.per_million))],
                ));
            }
            if cost.unpriced_pct >= 1.0 {
                let text =
                    "The cost leaves out another {pct}% of your usage, which has no listed price.";
                notes.push(self.fill(text, &[("pct", &self.percent(cost.unpriced_pct))]));
            }
            let (date, spent) = cost.dearest;
            let label = Label {
                name: self.fill("Costliest, {date}", &[("date", &self.day(date))]),
                value: self.money(spent),
                strong: true,
                ..Label::default()
            };
            labels.push((Mark::Dearest, label));
        }
        Told {
            headline: self.fill(headline, &[("tokens", &total)]),
            cost: snap
                .cost
                .map_or_else(String::new, |cost| self.cost(cost.total)),
            notes,
            labels,
            list: None,
        }
    }

    fn agent(&self) -> Told {
        let Some(agent) = self.snap.agent else {
            return Told::default();
        };
        let hours = if agent.hours >= 10.0 {
            self.count(agent.hours)
        } else {
            self.one(agent.hours)
        };
        let mut notes = Vec::new();
        if agent.hours >= 48.0 {
            let days = self.count(agent.hours / 24.0);
            notes.push(self.fill("That is {days} days without a pause.", &[("days", &days)]));
        }
        if agent.max_concurrent > 1.0 {
            let text = match (self.snap.devices.len() > 1, agent.max_concurrent < 8.0) {
                (true, true) => "Up to {count} ran at once on one device.",
                (true, false) => {
                    "Up to {count} ran at once on one device. Each lane here is one of them."
                }
                (false, true) => "Up to {count} ran at once.",
                (false, false) => "Up to {count} ran at once. Each lane here is one of them.",
            };
            notes.push(self.fill(text, &[("count", &self.count(agent.max_concurrent))]));
        }
        if agent.longest_ms > 0.0 {
            let duration = duration_label(agent.longest_ms as u64);
            let text = "The longest single run lasted {duration}.";
            notes.push(self.fill(text, &[("duration", &duration)]));
        }
        let hourly = self.snap.cost.map(|cost| cost.total / agent.hours);
        if let Some(hourly) = hourly.filter(|&cost| self.priced(cost)) {
            let text = "Each active hour came to {cost}.";
            notes.push(self.fill(text, &[("cost", &self.money(hourly))]));
        }
        Told {
            headline: self.fill(
                "Your sessions were active for {hours} hours",
                &[("hours", &hours)],
            ),
            notes,
            ..Told::default()
        }
    }

    fn tools(&self) -> Told {
        let tools = &self.snap.tools;
        let name = tool_label(&tools[0].name);
        let percent = self.percent(tools[0].pct);
        // The only tool with a name is not always the only one there was.
        let headline = if tools.len() > 1 || percent != "100" {
            self.fill(
                "{tool} carried {pct}% of it",
                &[("tool", &name), ("pct", &percent)],
            )
        } else {
            self.fill("All of it ran through {tool}", &[("tool", &name)])
        };
        let mut told = Told {
            headline,
            ..Told::default()
        };
        if let Some(second) = tools.get(1) {
            told.notes.push(self.fill(
                "You used {count} tools. {second} came second with {pct}%.",
                &[
                    ("count", &self.count(tools.len() as f64)),
                    ("second", &tool_label(&second.name)),
                    ("pct", &self.percent(second.pct)),
                ],
            ));
        }
        let labels = tools.iter().enumerate().map(|(index, tool)| {
            let label = Label {
                name: tool_label(&tool.name).to_owned(),
                value: format!("{}%", self.percent(tool.pct)),
                cost: self.cost(tool.cost),
                strong: index == 0,
            };
            (Mark::Tool(index), label)
        });
        told.labels = labels.collect();
        told
    }

    fn models(&self) -> Told {
        let snap = self.snap;
        let leaders = &snap.relay.leaders;
        let mut notes = Vec::new();
        let leader =
            |at: Option<&(NaiveDate, String)>| at.map_or_else(String::new, |(_, id)| whole(id));
        let last = leader(leaders.last());
        let headline = match (leaders.len(), snap.relay.switches) {
            (0 | 1, _) => {
                let top = &snap.models[0];
                self.fill(
                    "{model} did {pct}% of it",
                    &[
                        ("model", &whole(&top.name)),
                        ("pct", &self.percent(top.pct)),
                    ],
                )
            }
            (_, 0) => self.fill("{model} led every month", &[("model", &last)]),
            (_, 1) => self.say("The leading model changed once"),
            (_, count) => self.fill(
                "The leading model changed {count} times",
                &[("count", &self.count(count as f64))],
            ),
        };
        if snap.relay.switches > 0 {
            notes.push(self.fill(
                "From {first} to {last}.",
                &[("first", &leader(leaders.first())), ("last", &last)],
            ));
        }
        notes.push(self.say(if leaders.len() < 2 {
            "Each ridge is one model."
        } else {
            "Each ridge is one model, lit in the months it led."
        }));
        if let Some([high, low]) = snap.cost.and_then(|cost| cost.months) {
            notes.push(self.fill(
                "1M tokens averaged {highCost} in {high} and {lowCost} in {low}.",
                &[
                    ("highCost", &self.money(high.1)),
                    ("high", &self.month(high.0)),
                    ("lowCost", &self.money(low.1)),
                    ("low", &self.month(low.0)),
                ],
            ));
        }
        let ridges = self.field.models.iter().take(self.field.ridges).enumerate();
        let labels = ridges.filter_map(|(row, id)| {
            let used = snap.models.iter().find(|model| model.name == *id)?;
            let label = Label {
                name: id.clone(),
                value: self.tokens(used.tokens),
                cost: self.cost(used.cost),
                strong: leaders.iter().any(|(_, leader)| leader == id),
            };
            Some((Mark::Model(row), label))
        });
        Told {
            headline,
            notes,
            labels: labels.collect(),
            ..Told::default()
        }
    }

    fn clock(&self, revealed: bool, guess: Option<usize>) -> Told {
        let mut told = Told::default();
        let Some(clock) = self.snap.clock.as_ref().filter(|_| revealed) else {
            told.headline = self.say("When do you start sessions most often?");
            told.notes.push(self.say("Drag the hand to your guess."));
            return told;
        };
        let begun = |hour: usize| self.count(f64::from(clock.hours[hour]));
        let (peak, quiet) = (clock.peak_hour, clock.quiet_hour);
        told.headline = self.fill(
            "{hour}, when {count} sessions began",
            &[("hour", &hour(peak)), ("count", &begun(peak))],
        );
        if let Some(guess) = guess {
            let off = guess.abs_diff(peak);
            let off = off.min(24 - off);
            let text = match off {
                0 => "You guessed it.",
                1 => "You said {hour}, just {count} hour off.",
                _ => "You said {hour}, {count} hours off.",
            };
            told.notes
                .push(self.fill(text, &[("hour", &hour(guess)), ("count", &off)]));
        }
        if self.priced(clock.peak_cost) {
            let cost = self.money(clock.peak_cost);
            told.notes
                .push(self.fill("Together those sessions cost {cost}.", &[("cost", &cost)]));
        }
        if clock.hours[quiet] > 0 {
            told.notes.push(self.fill(
                "The quietest hour was {hour}, with {count}.",
                &[("hour", &hour(quiet)), ("count", &begun(quiet))],
            ));
        }
        told
    }

    fn peak(&self) -> Told {
        let peak = &self.snap.peak;
        let date = self.day(peak.date);
        let tokens = self.tokens(peak.tokens);
        let note = match peak.beaten_month {
            Some(month) => self.fill(
                "You used {tokens} tokens that day, more than in all of {month}.",
                &[("tokens", &tokens), ("month", &self.month(month))],
            ),
            None => self.fill("You used {tokens} tokens that day.", &[("tokens", &tokens)]),
        };
        let usual = self.snap.cost.map_or(0.0, |cost| cost.usual);
        let day = Label {
            name: date.clone(),
            value: tokens,
            cost: self.cost(peak.cost),
            strong: true,
        };
        let typical = Label {
            name: self.say("A typical day"),
            value: self.tokens(peak.median),
            cost: self.cost(usual),
            strong: false,
        };
        let rows = peak
            .sessions
            .iter()
            .enumerate()
            .map(|(index, session)| Row {
                tool: session.tool.clone(),
                name: self.session(session, index),
                value: self.tokens(session.tokens),
                cost: self.cost(session.cost),
            });
        let title = if peak.session_count == 1 {
            self.say("One session began that day")
        } else {
            let count = self.count(peak.session_count as f64);
            self.fill("{count} sessions began that day", &[("count", &count)])
        };
        Told {
            headline: self.fill(
                "{date} was worth {ratio} ordinary days",
                &[("date", &date), ("ratio", &self.times(peak.ratio))],
            ),
            cost: String::new(),
            notes: vec![note],
            labels: vec![(Mark::PeakDay, day), (Mark::UsualDay, typical)],
            list: (!peak.sessions.is_empty()).then(|| (title, rows.collect())),
        }
    }

    fn projects(&self) -> Told {
        let Some(projects) = &self.snap.projects else {
            return Told::default();
        };
        let first = &projects.top[0];
        let count = self.count(projects.count as f64);
        let labels = projects.top.iter().enumerate().map(|(index, share)| {
            let label = Label {
                name: clip(&self.project(share, index), 36),
                value: self.tokens(share.tokens),
                cost: self.cost(share.cost),
                strong: index == 0,
            };
            (Mark::Project(index), label)
        });
        let text = "Out of {count} projects. Volume is usage.";
        Told {
            headline: self.fill(
                "{project} took {pct}% of it",
                &[
                    ("project", &whole(&clip(&self.project(first, 0), 32))),
                    ("pct", &self.percent(first.pct)),
                ],
            ),
            notes: vec![self.fill(text, &[("count", &count)])],
            labels: labels.collect(),
            ..Told::default()
        }
    }

    fn output(&self, revealed: bool) -> Told {
        let mut told = Told::default();
        let Some(parts) = self.snap.anatomy.filter(|_| revealed) else {
            let text = "Of {tokens} tokens, how many did the AI write?";
            told.headline = self.fill(text, &[("tokens", &self.total())]);
            return told;
        };
        let wrote = self.percent(parts.output_pct);
        told.headline = self.fill("The AI wrote {pct}% of it", &[("pct", &wrote)]);
        told.notes.push(self.fill(
            "It wrote {output} and read {input}, {pct}% of that from cache.",
            &[
                ("output", &self.tokens(parts.output)),
                ("input", &self.tokens(parts.classified - parts.output)),
                ("pct", &self.percent(parts.cache_pct)),
            ],
        ));
        let language = self.compact.language;
        let word = |text| language.text(text).to_owned();
        let label = |mark, name, tokens, strong| {
            let label = Label {
                name,
                value: self.tokens(tokens),
                cost: String::new(),
                strong,
            };
            (mark, label)
        };
        told.labels = vec![
            label(
                Mark::CacheRead,
                word(Text::RibbonCacheRead),
                parts.read,
                false,
            ),
            label(
                Mark::CacheWrite,
                word(Text::RibbonCacheWrite),
                parts.write,
                false,
            ),
            label(Mark::Fresh, self.say("Fresh input"), parts.fresh, false),
            label(Mark::Written, word(Text::RecapWritten), parts.output, true),
        ];
        told
    }

    fn value(&self) -> Told {
        let Some(value) = self.snap.value else {
            return Told::default();
        };
        let label = |name, usd, strong| Label {
            name,
            value: self.money(usd),
            cost: String::new(),
            strong,
        };
        let paid = self.compact.language.text(Text::RecapPaid).to_owned();
        let bought = self.say("Covered usage");
        let note = "The bottom plate is what you paid. Everything above it is the same usage at API prices.";
        Told {
            headline: self.fill(
                "Your subscriptions returned {multiple}× what they cost",
                &[("multiple", &self.times(value.multiple))],
            ),
            notes: vec![self.say(note)],
            labels: vec![
                (Mark::Paid, label(paid, value.paid, false)),
                (Mark::Bought, label(bought, value.usage, true)),
            ],
            ..Told::default()
        }
    }

    /// A shared card speaks for its owner, not to them.
    pub(super) fn card_title(&self) -> String {
        match self.snap.range {
            Range::Year(year) => self.fill("My {year}", &[("year", &year)]),
            Range::Rolling => self.say("My last 365 days"),
        }
    }

    pub(super) fn axes(&self) -> Vec<Axis> {
        let language = self.compact.language;
        let axes = self.snap.axes.iter().map(|axis| {
            let (first, second, basis) = match axis.kind {
                AxisKind::Time => (
                    "Night",
                    "Day",
                    "{pct}% of sessions start between 22:00 and 06:00",
                ),
                AxisKind::Focus => ("Broad", "Focused", "{pct}% of usage is in one tool"),
                AxisKind::Pace => (
                    "Bursts",
                    "Steady",
                    "The busiest tenth of days holds {pct}% of usage",
                ),
                AxisKind::Crew => (
                    "Solo",
                    "Delegated",
                    "{pct}% of usage is in sessions with subagents",
                ),
            };
            Axis {
                poles: [first, second].map(|pole| language.phrase(pole)),
                position: axis.position,
                basis: self.fill(basis, &[("pct", &self.percent(axis.value))]),
            }
        });
        axes.collect()
    }

    /// The figures along the foot of the card.
    pub(super) fn stats(&self) -> Vec<(&'static str, String)> {
        let snap = self.snap;
        let mut stats = vec![
            (
                Name::Text(Text::RecapActiveDays),
                self.count(snap.days.len() as f64),
            ),
            (
                Name::Text(Text::RecapLongestStreak),
                self.count(snap.streak as f64),
            ),
        ];
        if let Some(tool) = snap.tools.first() {
            let name = tool_label(&tool.name).to_owned();
            stats.push((Name::Text(Text::RecapTopTool), name));
        }
        if let Some(model) = snap.models.first() {
            stats.push((Name::Text(Text::RecapTopModel), model.name.clone()));
        }
        if let Some(clock) = &snap.clock {
            stats.push((
                Name::Phrase("Sessions"),
                self.count(snap.session_count as f64),
            ));
            stats.push((Name::Phrase("Busiest hour"), hour(clock.peak_hour)));
        }
        if snap.days.len() > 1 {
            stats.push((Name::Phrase("Busiest day"), self.day(snap.peak.date)));
            stats.push((
                Name::Phrase("Tokens that day"),
                self.tokens(snap.peak.tokens),
            ));
        }
        let say = |(name, value): (Name, _)| (name.say(self.compact.language), value);
        stats.into_iter().map(say).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recap::tests::{cases, same};
    use serde_json::{Value, json};

    /// Every chapter in the words of the original, in turn in each language.
    #[test]
    fn every_chapter_says_what_the_original_says() {
        cases(|name, _, range, snapshot| {
            let (Some(snap), Some(told)) = (&snapshot, range["told"].as_array()) else {
                return;
            };
            let field = Field::new(snap);
            assert_eq!(told.len(), snap.chapters.len());
            for (&chapter, told) in snap.chapters.iter().zip(told) {
                let language = match told["locale"].as_str().unwrap() {
                    "zh-TW" => Language::TraditionalChinese,
                    "zh-CN" => Language::SimplifiedChinese,
                    "ko" => Language::Korean,
                    "ja" => Language::Japanese,
                    "pt-BR" => Language::Portuguese,
                    "es" => Language::Spanish,
                    _ => Language::English,
                };
                let story = Story {
                    snap,
                    field: &field,
                    compact: Compact {
                        units: serde_json::from_value(told["units"].clone()).unwrap(),
                        language,
                    },
                    currency: currency::Display::usd(),
                    hide_names: told["hide"] == true,
                    shared: false,
                };
                let labels = |labels: Vec<(Mark, Label)>| {
                    let labels = labels.into_iter().map(|(mark, label)| {
                        json!([
                            format!("{mark:?}"),
                            label.name,
                            label.value,
                            label.cost,
                            label.strong
                        ])
                    });
                    labels.collect::<Value>()
                };
                let guess = told["guess"].as_u64().map(|hour| hour as usize);
                let ours = [false, true].map(|revealed| {
                    let mut told = story.tell(chapter, revealed, guess);
                    // The original has the sessions of every computer.
                    let local = end_once(&story.say(LOCAL_SESSIONS));
                    told.notes.retain(|note| *note != local);
                    let rows = |(title, rows): (String, Vec<Row>)| {
                        let rows = rows
                            .into_iter()
                            .map(|row| json!([row.tool, row.name, row.value, row.cost]));
                        json!([title, rows.collect::<Value>()])
                    };
                    json!([
                        told.headline,
                        told.cost,
                        told.notes,
                        labels(told.labels),
                        told.list.map(rows)
                    ])
                });
                let what = format!("{name} {chapter:?} {language:?}");
                same(&json!(ours), &told["texts"], &what, 0.0);
                let chapter = chapter_name(chapter).say(language);
                assert_eq!(told["name"], chapter, "{what}");
                if told["title"].is_string() {
                    let axes = story.axes().into_iter();
                    let axes = axes.map(|axis| json!([axis.poles, axis.position, axis.basis]));
                    let ours = json!([story.card_title(), axes.collect::<Value>(), story.stats()]);
                    let theirs = json!([told["title"], told["axes"], told["stats"]]);
                    same(&ours, &theirs, &what, 1e-9);
                }
            }
        });
    }
}
