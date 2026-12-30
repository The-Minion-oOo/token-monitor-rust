//! Asks the public leaderboard and GitHub's pictures, and keeps the answers while the page needs
//! them. Nothing about this computer is part of a question.

use super::super::{background_image, http};
use crate::profile_json::read_known;
use chrono::NaiveDate;
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

pub(super) const HOST: &str = "leaderboard.javis-ai.com";
const PICTURES: &str = "avatars.githubusercontent.com";
/// The people of one answer.
pub(super) const BLOCK: usize = 50;
/// A person with a year of days is the largest answer.
const LIMIT: usize = 2 * 1024 * 1024;
const PICTURE_LIMIT: usize = 256 * 1024;
const PICTURE_EDGE: u32 = 1024;
const TIMEOUT_MS: u32 = 15_000;
/// How long an answer counts as new when somebody opens it again.
pub(super) const FRESH: Duration = Duration::from_secs(60);
/// How often a page that stays open asks again.
pub(super) const REFRESH: Duration = Duration::from_secs(5 * 60);
/// How soon it asks for something that is still missing.
const SOON: Duration = Duration::from_secs(5);
const AT_ONCE: usize = 6;
const MOST_FACES: usize = 400;
const MOST_PEOPLE: usize = 20;
const MOST_REPLAYS: usize = 12;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub(in crate::windows) enum Span {
    Day,
    Week,
    #[default]
    Month,
    All,
}

impl Span {
    pub(super) const EVERY: [Self; 4] = [Self::Day, Self::Week, Self::Month, Self::All];

    fn id(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::All => "all",
        }
    }

    /// Ranks are kept once a day, which is too few to draw today or this week.
    pub(super) fn has_trend(self) -> bool {
        matches!(self, Self::Month | Self::All)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub(super) enum Sort {
    #[default]
    Tokens,
    Cost,
}

impl Sort {
    pub(super) const ALL: [Self; 2] = [Self::Tokens, Self::Cost];

    pub(super) fn other(self) -> Self {
        match self {
            Self::Tokens => Self::Cost,
            Self::Cost => Self::Tokens,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Tokens => "tokens",
            Self::Cost => "cost",
        }
    }
}

/// A question to the service.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) enum Ask {
    /// The people from this place on.
    Block(Span, Sort, usize),
    /// One person and who is just above and below.
    Near(Span, Sort, u64),
    People(Span, Sort, Vec<u64>),
    Person(u64),
    /// How the ranks of these people went over the last days.
    Replay(Span, Sort, Vec<u64>),
    Search(String),
    Face(u64),
}

impl Ask {
    fn place(&self) -> (&'static str, String) {
        let list = |route: &str, span: &Span, sort: &Sort, rest: String| {
            format!("/v1/{route}?period={}&sort={}{rest}", span.id(), sort.id())
        };
        let route = match self {
            Self::Block(span, sort, offset) => {
                list("board", span, sort, format!("&offset={offset}"))
            }
            Self::Near(span, sort, id) => list("board", span, sort, format!("&near={id}")),
            Self::People(span, sort, ids) => {
                let ids: Vec<_> = ids.iter().map(u64::to_string).collect();
                list("people", span, sort, format!("&ids={}", ids.join(",")))
            }
            Self::Replay(span, sort, ids) => {
                let ids: Vec<_> = ids.iter().map(u64::to_string).collect();
                let rest = format!("&ids={}&replay=1", ids.join(","));
                list("people", span, sort, rest)
            }
            Self::Person(id) => format!("/v1/profiles/{id}"),
            Self::Search(text) => {
                let text = reqwest::Url::parse_with_params("https://local/", [("q", text)]);
                let text = text.ok();
                let text = text.as_ref().and_then(|url| url.query()).unwrap_or("q=");
                format!("/v1/search?{text}")
            }
            Self::Face(id) => return (PICTURES, format!("/u/{id}?s=80&v=4")),
        };
        (HOST, route)
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub(super) struct Share {
    pub(super) name: String,
    pub(super) tokens: u64,
    pub(super) cost: f64,
}

/// The service names the tool that somebody uses right now, or leaves it out.
fn is_said<'de, D: serde::Deserializer<'de>>(input: D) -> Result<bool, D::Error> {
    let value = Value::deserialize(input)?;
    Ok(value.as_bool().unwrap_or(false) || value.as_str().is_some_and(|tool| !tool.is_empty()))
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub(super) struct Row {
    pub(super) id: u64,
    pub(super) login: String,
    #[serde(deserialize_with = "read_known")]
    pub(super) name: String,
    #[serde(deserialize_with = "is_said")]
    pub(super) live: bool,
    pub(super) rank: u64,
    pub(super) tokens: u64,
    pub(super) cost: f64,
    /// How many places somebody went up, or down below zero.
    #[serde(rename = "move", deserialize_with = "read_known")]
    pub(super) moved: i64,
    #[serde(deserialize_with = "read_known")]
    pub(super) tools: Vec<Share>,
    #[serde(deserialize_with = "read_known")]
    pub(super) trend: Vec<u64>,
}

impl Row {
    pub(super) fn title(&self) -> &str {
        if self.name.is_empty() {
            &self.login
        } else {
            &self.name
        }
    }

    pub(super) fn value(&self, sort: Sort) -> f64 {
        match sort {
            Sort::Tokens => self.tokens as f64,
            Sort::Cost => self.cost,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Page {
    version: u64,
    people: u64,
    tokens: u64,
    cost: f64,
    rows: Vec<Value>,
}

impl Page {
    /// A row that this version can't read is left out.
    fn rows(&self) -> Vec<Row> {
        let read = |row: &Value| Row::deserialize(row).ok();
        let rows = self.rows.iter().filter_map(read);
        rows.filter(|row| row.id > 0).collect()
    }
}

/// A ranking, as far as it was read.
#[derive(Default)]
pub(super) struct Board {
    version: u64,
    pub(super) people: usize,
    pub(super) tokens: u64,
    pub(super) cost: f64,
    /// The first place of each part, with the version of the ranking it is from.
    blocks: HashMap<usize, (u64, Vec<Row>)>,
}

impl Board {
    pub(super) fn row(&self, place: usize) -> Option<&Row> {
        let (_, rows) = self.blocks.get(&(place / BLOCK * BLOCK))?;
        rows.get(place % BLOCK)
    }

    fn take(&mut self, offset: usize, page: Page) {
        if page.version < self.version {
            return;
        }
        let rows = page.rows();
        *self = Self {
            version: page.version,
            people: page.people as usize,
            tokens: page.tokens,
            cost: page.cost,
            blocks: std::mem::take(&mut self.blocks),
        };
        self.blocks.insert(offset, (page.version, rows));
        let people = self.people;
        self.blocks
            .retain(|&offset, _| offset == 0 || offset < people);
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub(super) struct Standing {
    pub(super) rank: u64,
    pub(super) people: u64,
    pub(super) tokens: u64,
    pub(super) cost: f64,
    #[serde(rename = "move", deserialize_with = "read_known")]
    pub(super) moved: i64,
}

/// Tokens by type, with what they cost.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Totals {
    pub(super) tokens: u64,
    pub(super) cost: f64,
    pub(super) messages: u64,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    unclassified: u64,
}

impl Totals {
    /// In the order of the Dashboard's ribbon.
    pub(super) fn parts(self) -> [u128; 5] {
        let parts = [self.input, self.cache_read, self.cache_write, self.output];
        let [input, read, write, output] = parts.map(u128::from);
        [input, read, write, output, u128::from(self.unclassified)]
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub(super) struct Mix {
    #[serde(deserialize_with = "read_known")]
    pub(super) totals: Totals,
    #[serde(deserialize_with = "read_known")]
    pub(super) tools: Vec<Share>,
    #[serde(deserialize_with = "read_known")]
    pub(super) models: Vec<Share>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
struct Streak {
    current: u64,
    longest: u64,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
struct Peak {
    date: Option<NaiveDate>,
    tokens: u64,
}

/// A figure below the calendar, with the days it is about.
#[derive(Debug, PartialEq)]
pub(super) struct Figure {
    pub(super) value: u64,
    pub(super) days: BTreeSet<NaiveDate>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Day {
    pub(super) date: NaiveDate,
    pub(super) tokens: u64,
    pub(super) cost: f64,
    pub(super) mix: Mix,
}

impl Day {
    /// A date, tokens, a cost, messages, tools, models and the tokens by type. Later versions can
    /// add more.
    fn read(value: &Value) -> Option<Self> {
        let shares = |value: Option<&Value>| -> Vec<Share> {
            let rows = value.and_then(Value::as_array);
            let share = |row: &Value| {
                Some(Share {
                    name: row.get(0)?.as_str()?.to_owned(),
                    tokens: row.get(1)?.as_u64()?,
                    cost: row.get(2)?.as_f64()?,
                })
            };
            rows.into_iter().flatten().filter_map(share).collect()
        };
        let count = |value: Option<&Value>| value.and_then(Value::as_u64).unwrap_or(0);
        let kind = |at: usize| count(value.get(6).and_then(|kinds| kinds.get(at)));
        Some(Self {
            date: value.get(0)?.as_str()?.parse().ok()?,
            tokens: value.get(1)?.as_u64()?,
            cost: value.get(2)?.as_f64()?,
            mix: Mix {
                totals: Totals {
                    tokens: value.get(1)?.as_u64()?,
                    cost: value.get(2)?.as_f64()?,
                    messages: count(value.get(3)),
                    input: kind(0),
                    output: kind(1),
                    cache_read: kind(2),
                    cache_write: kind(3),
                    unclassified: kind(4),
                },
                tools: shares(value.get(4)),
                models: shares(value.get(5)),
            },
        })
    }
}

type Tables<T> = HashMap<String, HashMap<String, T>>;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct Person {
    pub(super) id: u64,
    pub(super) login: String,
    #[serde(deserialize_with = "read_known")]
    pub(super) name: String,
    pub(super) today: NaiveDate,
    #[serde(deserialize_with = "read_known")]
    periods: Tables<Standing>,
    #[serde(flatten)]
    always: Mix,
    #[serde(deserialize_with = "read_known")]
    mixes: HashMap<String, Mix>,
    #[serde(deserialize_with = "read_known")]
    streak: Streak,
    #[serde(rename = "activeDays", deserialize_with = "read_known")]
    active_days: u64,
    #[serde(deserialize_with = "read_known")]
    peak: Peak,
    #[serde(deserialize_with = "read_known")]
    trend: Tables<Vec<(String, u64)>>,
    #[serde(rename = "days", deserialize_with = "read_known")]
    raw_days: Vec<Value>,
    /// The days with usage, the oldest first.
    #[serde(skip)]
    pub(super) days: Vec<Day>,
}

impl Person {
    pub(super) fn standing(&self, span: Span, sort: Sort) -> Option<Standing> {
        self.periods.get(sort.id())?.get(span.id()).copied()
    }

    pub(super) fn ranks(&self, span: Span, sort: Sort) -> Vec<u64> {
        let table = self.trend.get(sort.id());
        let ranks = table.and_then(|table| table.get(span.id()));
        ranks.into_iter().flatten().map(|(_, rank)| *rank).collect()
    }

    /// What was used in a period, or `None` without any usage.
    pub(super) fn mix(&self, span: Span) -> Option<&Mix> {
        match span {
            Span::All => Some(&self.always),
            _ => self.mixes.get(span.id()),
        }
    }

    pub(super) fn day(&self, date: NaiveDate) -> Option<&Day> {
        let at = self.days.binary_search_by_key(&date, |day| day.date);
        at.ok().map(|at| &self.days[at])
    }

    pub(super) fn streak(&self) -> u64 {
        self.streak.current
    }

    pub(super) fn totals(&self, span: Span) -> Totals {
        self.mix(span).map(|mix| mix.totals).unwrap_or_default()
    }

    /// The active days, the current run, the longest run and the highest day.
    pub(super) fn figures(&self) -> [Figure; 4] {
        let all: BTreeSet<_> = self.days.iter().map(|day| day.date).collect();
        let mut runs: Vec<Vec<NaiveDate>> = Vec::new();
        for date in &all {
            match runs.last_mut() {
                Some(run) if run.last().and_then(NaiveDate::succ_opt) == Some(*date) => {
                    run.push(*date);
                }
                _ => runs.push(vec![*date]),
            }
        }
        let set = |run: Option<&Vec<NaiveDate>>| run.into_iter().flatten().copied().collect();
        let current = runs.last().filter(|_| self.streak.current > 0);
        // Only a run that the calendar has as a whole can be shown.
        let longest = runs
            .iter()
            .rfind(|run| run.len() as u64 == self.streak.longest);
        let peak = self.peak.date.filter(|date| all.contains(date));
        let [current, longest] = [set(current), set(longest)];
        [
            (self.active_days, all),
            (self.streak.current, current),
            (self.streak.longest, longest),
            (self.peak.tokens, peak.into_iter().collect()),
        ]
        .map(|(value, days)| Figure { value, days })
    }
}

pub(super) fn person(bytes: &[u8], id: u64) -> Option<Person> {
    let mut person: Person = serde_json::from_slice(bytes).ok()?;
    if person.id != id {
        return None;
    }
    let days = std::mem::take(&mut person.raw_days);
    person.days = days.iter().filter_map(Day::read).collect();
    person.days.sort_by_key(|day| day.date);
    Some(person)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Failure {
    /// The service doesn't show this account.
    Missing,
    Connection,
}

#[derive(Default)]
struct State {
    asked: Option<Instant>,
    waiting: bool,
    failure: Option<Failure>,
}

enum Found {
    Page(Page),
    Past(Vec<Past>),
    Person(Box<Person>),
    Face(ColorImage),
}

type Reply = (Ask, Result<Found, Failure>);

/// How a question is sent. Tests answer it themselves.
type Send = fn(&Ask) -> Result<Vec<u8>, http::Error>;

pub(super) struct Client {
    send: Send,
    states: HashMap<Ask, State>,
    boards: HashMap<(Span, Sort), Board>,
    near: HashMap<(Span, Sort), Vec<Row>>,
    followed: HashMap<(Span, Sort), Vec<Row>>,
    replays: HashMap<Ask, Arc<[Past]>>,
    people: HashMap<u64, Arc<Person>>,
    pub(super) found: Option<(String, Vec<Row>)>,
    faces: HashMap<u64, TextureHandle>,
    replies: (Sender<Reply>, Receiver<Reply>),
    running: usize,
}

impl Default for Client {
    fn default() -> Self {
        Self::new(|ask| {
            let (host, route) = ask.place();
            let limit = match ask {
                Ask::Face(_) => PICTURE_LIMIT,
                _ => LIMIT,
            };
            http::request_bounded(host, 443, &route, http::Method::Get, &[], limit, TIMEOUT_MS)
        })
    }
}

impl Client {
    pub(super) fn new(send: Send) -> Self {
        Self {
            send,
            states: HashMap::new(),
            boards: HashMap::new(),
            near: HashMap::new(),
            followed: HashMap::new(),
            replays: HashMap::new(),
            people: HashMap::new(),
            found: None,
            faces: HashMap::new(),
            replies: channel(),
            running: 0,
        }
    }

    pub(super) fn board(&self, span: Span, sort: Sort) -> Option<&Board> {
        self.boards.get(&(span, sort))
    }

    pub(super) fn near(&self, span: Span, sort: Sort) -> Option<&[Row]> {
        self.near.get(&(span, sort)).map(Vec::as_slice)
    }

    pub(super) fn followed(&self, span: Span, sort: Sort) -> Option<&[Row]> {
        self.followed.get(&(span, sort)).map(Vec::as_slice)
    }

    pub(super) fn replay(&self, ask: &Ask) -> Option<Arc<[Past]>> {
        self.replays.get(ask).cloned()
    }

    pub(super) fn person(&self, id: u64) -> Option<Arc<Person>> {
        self.people.get(&id).cloned()
    }

    pub(super) fn face(&self, id: u64) -> Option<&TextureHandle> {
        self.faces.get(&id)
    }

    pub(super) fn failure(&self, ask: &Ask) -> Option<Failure> {
        self.states.get(ask)?.failure
    }

    #[cfg(test)]
    pub(super) fn is_waiting(&self) -> bool {
        self.running > 0
    }

    /// The next look at this asks again at once.
    pub(super) fn retry(&mut self, ask: &Ask) {
        self.states.remove(ask);
    }

    /// Somebody else is followed now.
    pub(super) fn forget_followed(&mut self) {
        self.followed.clear();
        self.states
            .retain(|ask, state| state.waiting || !matches!(ask, Ask::People(..)));
    }

    /// Keeps an answer that the page shows no older than `age`.
    pub(super) fn want(&mut self, ctx: &Context, ask: Ask, age: Duration) {
        let age = match &ask {
            Ask::Face(_) if self.failure(&ask).is_some() => REFRESH,
            _ if self.failure(&ask).is_some() => age.max(FRESH),
            Ask::Block(span, sort, offset) => {
                let board = self.boards.get(&(*span, *sort));
                let block =
                    board.and_then(|board| Some((board.version, board.blocks.get(offset)?)));
                match block {
                    Some((version, (own, _))) if *own == version => age,
                    _ => SOON,
                }
            }
            _ => age,
        };
        let known = self.states.get(&ask);
        if known.is_some_and(|state| state.waiting) {
            return;
        }
        let since = known.and_then(|state| state.asked).map(|at| at.elapsed());
        if let Some(left) = since.and_then(|since| age.checked_sub(since))
            && !left.is_zero()
        {
            ctx.request_repaint_after(left);
            return;
        }
        // The next answer draws the page again, which comes back to this.
        if self.running >= AT_ONCE {
            return;
        }
        let state = self.states.entry(ask.clone()).or_default();
        state.asked = Some(Instant::now());
        let (reply, window, send) = (self.replies.0.clone(), ctx.clone(), self.send);
        // The main window or the Dashboard.
        let viewport = ctx.viewport_id();
        let started = thread::Builder::new()
            .name("leaderboard".into())
            .spawn(move || {
                let found = answer(&ask, send(&ask));
                if reply.send((ask, found)).is_ok() {
                    window.request_repaint_of(viewport);
                }
            });
        if started.is_ok() {
            state.waiting = true;
            self.running += 1;
        }
    }

    /// Takes the answers that arrived.
    pub(super) fn poll(&mut self, ctx: &Context) {
        while let Ok((ask, found)) = self.replies.1.try_recv() {
            self.running -= 1;
            let state = self.states.entry(ask.clone()).or_default();
            state.waiting = false;
            state.failure = found.as_ref().err().copied();
            match found {
                Ok(found) => self.take(ctx, ask, found),
                // What somebody withdrew isn't shown any longer.
                Err(Failure::Missing) => match ask {
                    Ask::Person(id) => drop(self.people.remove(&id)),
                    Ask::Near(span, sort, _) => drop(self.near.insert((span, sort), Vec::new())),
                    _ => (),
                },
                Err(Failure::Connection) => (),
            }
        }
    }

    fn take(&mut self, ctx: &Context, ask: Ask, found: Found) {
        match (ask, found) {
            (Ask::Block(span, sort, offset), Found::Page(page)) => {
                self.boards
                    .entry((span, sort))
                    .or_default()
                    .take(offset, page);
            }
            (Ask::Near(span, sort, _), Found::Page(page)) => {
                self.near.insert((span, sort), page.rows());
            }
            (Ask::People(span, sort, _), Found::Page(page)) => {
                self.followed.insert((span, sort), page.rows());
            }
            (ask, Found::Past(past)) => {
                if self.replays.len() >= MOST_REPLAYS {
                    self.replays.clear();
                }
                self.replays.insert(ask, past.into());
            }
            (Ask::Search(text), Found::Page(page)) => self.found = Some((text, page.rows())),
            (Ask::Person(id), Found::Person(person)) => {
                if self.people.len() >= MOST_PEOPLE {
                    self.people.clear();
                }
                self.people.insert(id, Arc::from(person));
            }
            (Ask::Face(id), Found::Face(image)) => {
                if self.faces.len() >= MOST_FACES {
                    self.faces.clear();
                    self.states
                        .retain(|ask, state| state.waiting || !matches!(ask, Ask::Face(_)));
                }
                let face = ctx.load_texture("leaderboard-face", image, TextureOptions::LINEAR);
                self.faces.insert(id, face);
            }
            _ => (),
        }
    }
}

fn answer(ask: &Ask, answer: Result<Vec<u8>, http::Error>) -> Result<Found, Failure> {
    let bytes = answer.map_err(|error| match error {
        http::Error::Status(404) => Failure::Missing,
        _ => Failure::Connection,
    })?;
    let found = match ask {
        Ask::Person(id) => person(&bytes, *id).map(|person| Found::Person(Box::new(person))),
        Ask::Face(_) => face(&bytes).map(Found::Face),
        Ask::Replay(..) => past(&bytes).map(Found::Past),
        _ => serde_json::from_slice(&bytes).ok().map(Found::Page),
    };
    found.ok_or(Failure::Connection)
}

/// Somebody's rank on one day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Ranked {
    pub(super) day: NaiveDate,
    pub(super) rank: u64,
    pub(super) tokens: Option<f64>,
    pub(super) cost: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Past {
    pub(super) id: u64,
    pub(super) live: bool,
    pub(super) history: Vec<Ranked>,
}

/// Leaves out what this version doesn't know.
fn past(bytes: &[u8]) -> Option<Vec<Past>> {
    let answer: Value = serde_json::from_slice(bytes).ok()?;
    let ranked = |day: &Value| {
        let rank = day.get(1)?.as_u64().filter(|rank| *rank > 0)?;
        let figure = |at: usize| day.get(at)?.as_f64().filter(|own| *own >= 0.0);
        Some(Ranked {
            day: day.get(0)?.as_str()?.parse().ok()?,
            rank,
            tokens: figure(2),
            cost: figure(3),
        })
    };
    let person = |row: &Value| {
        let history = row["history"].as_array()?.iter().filter_map(ranked);
        Some(Past {
            id: row["id"].as_u64()?,
            live: !matches!(row["live"], Value::Null | Value::Bool(false)),
            history: history.collect(),
        })
    };
    Some(
        answer["rows"]
            .as_array()?
            .iter()
            .filter_map(person)
            .collect(),
    )
}

fn face(bytes: &[u8]) -> Option<ColorImage> {
    let image = background_image::decode(bytes, PICTURE_EDGE).ok()?;
    Some(background_image::color_image(image.thumbnail(80, 80)))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use serde_json::json;

    fn row(id: u64, rank: u64) -> Value {
        json!({"id": id, "login": format!("user-{id}"), "name": format!("Person {id}"),
            "rank": rank, "tokens": 1_000_000 - rank * 1000, "cost": 500.0 - rank as f64,
            "unpricedTokens": 0, "move": 2, "trend": [9, 4, rank], "live": "codex",
            "tools": [{"name": "codex", "tokens": 10}], "model": "gpt-9", "later": {}})
    }

    /// Answers like the service, about people who don't exist.
    pub(in super::super) fn service(ask: &Ask) -> Result<Vec<u8>, http::Error> {
        let page = |rows: Vec<Value>| {
            json!({"version": 7, "builtAt": 1, "people": 120, "tokens": 5_000_000_000_u64,
                "cost": 12_345.5, "rows": rows})
        };
        let answer = match ask {
            Ask::Block(_, _, offset) => {
                let last = (offset + BLOCK).min(120) as u64;
                page(
                    (*offset as u64 + 1..=last)
                        .map(|rank| row(rank, rank))
                        .collect(),
                )
            }
            Ask::Near(_, _, 500) => return Err(http::Error::Status(404)),
            Ask::Near(_, _, id) => page((id - 1..=id + 1).map(|id| row(id, id)).collect()),
            Ask::People(_, _, ids) => page(ids.iter().map(|id| row(*id, *id)).collect()),
            Ask::Replay(_, _, ids) => {
                // Everybody changes places each day, and the last one came later.
                let past = |(place, id): (usize, &u64)| {
                    let days = if place + 1 == ids.len() { 12 } else { 1 };
                    let history = (days..=14_u64).map(|day| {
                        let rank = (id + day) % ids.len() as u64 + 1;
                        json!([format!("2026-12-{day:02}"), rank, day * 1000, null])
                    });
                    json!({"id": id, "login": format!("user-{id}"), "live": "codex",
                        "history": history.collect::<Vec<_>>()})
                };
                json!({"rows": ids.iter().enumerate().map(past).collect::<Vec<_>>()})
            }
            Ask::Search(text) if text == "person 3" => page(vec![
                json!({"id": 3, "login": "user-3", "name": "Person 3"}),
            ]),
            Ask::Search(_) => page(Vec::new()),
            Ask::Person(500) => return Err(http::Error::Status(404)),
            Ask::Person(id) => {
                let place = json!({"rank": id, "people": 120, "tokens": 700_000, "cost": 70.0});
                let places = json!({"day": place, "week": place, "month": place, "all": place});
                let shares = |names: [&str; 2]| {
                    names.map(|name| json!({"name": name, "tokens": 400_000, "cost": 40.0}))
                };
                let (tools, models) = (shares(["claude", "newtool"]), shares(["other", "gpt-9"]));
                let totals = json!({"tokens": 800_000, "cost": 80.0, "messages": 60,
                    "input": 100_000, "output": 50_000, "cacheRead": 650_000});
                let mix = json!({"tools": tools, "models": models, "totals": totals});
                json!({"id": id, "login": format!("user-{id}"), "name": null,
                    "today": "2026-12-30", "periods": {"tokens": places, "cost": places},
                    "tools": tools, "models": models, "mixes": {"month": mix},
                    "totals": totals, "activeDays": 90,
                    "peak": {"date": "2026-12-30", "tokens": 900},
                    "streak": {"current": 1, "longest": 40},
                    "trend": {"tokens": {"month": [["2026-12-29", 9], ["2026-12-30", 3]]}},
                    "days": [["2026-12-30", 900, 0.5, 3, [["codex", 900, 0.5]], [], [700, 200], "later"],
                        ["2026-12-28", 100, 0.1, 1, [], [], []], "unreadable"]})
            }
            Ask::Face(_) => return Err(http::Error::Transport),
        };
        Ok(serde_json::to_vec(&answer).unwrap())
    }

    #[test]
    fn a_question_names_only_what_is_public() {
        let route = |ask: Ask| ask.place();
        let board = "/v1/board?period=month&sort=tokens&offset=50";
        let (span, sort) = (Span::Month, Sort::Tokens);
        assert_eq!(route(Ask::Block(span, sort, 50)), (HOST, board.into()));
        let near = "/v1/board?period=day&sort=cost&near=4";
        assert_eq!(route(Ask::Near(Span::Day, Sort::Cost, 4)).1, near);
        let people = "/v1/people?period=all&sort=tokens&ids=4,9";
        assert_eq!(route(Ask::People(Span::All, sort, vec![4, 9])).1, people);
        let replay = "/v1/people?period=all&sort=cost&ids=4,9&replay=1";
        assert_eq!(
            route(Ask::Replay(Span::All, Sort::Cost, vec![4, 9])).1,
            replay
        );
        assert_eq!(route(Ask::Person(4)).1, "/v1/profiles/4");
        assert_eq!(
            route(Ask::Search("a b&c=ü".into())).1,
            "/v1/search?q=a+b%26c%3D%C3%BC"
        );
        assert_eq!(route(Ask::Face(4)), (PICTURES, "/u/4?s=80&v=4".into()));
    }

    fn read(ask: Ask) -> Result<Found, Failure> {
        let bytes = service(&ask);
        answer(&ask, bytes)
    }

    #[test]
    fn rows_and_people_survive_what_this_version_does_not_know() {
        let Ok(Found::Page(mut page)) = read(Ask::Block(Span::Month, Sort::Tokens, 100)) else {
            panic!("no page");
        };
        page.rows.push(json!({"id": "text"}));
        let bare = json!({"id": 9, "login": "bare", "name": null, "move": null, "trend": null});
        page.rows.push(bare);
        let rows = page.rows();
        assert_eq!((rows.len(), rows[0].rank, rows[0].moved), (21, 101, 2));
        assert_eq!((rows[20].title(), rows[20].moved), ("bare", 0));
        assert!(rows[0].live && !rows[20].live);

        let Ok(Found::Person(person)) = read(Ask::Person(3)) else {
            panic!("no person");
        };
        assert_eq!((person.days.len(), person.streak()), (2, 1));
        let figures = person.figures().map(|own| (own.value, own.days.len()));
        assert_eq!(figures, [(90, 2), (1, 1), (40, 0), (900, 1)]);
        let month = person.totals(Span::Month);
        assert_eq!(month.parts(), [100_000, 650_000, 0, 50_000, 0]);
        assert_eq!(person.days[0].tokens, 100);
        let today = person.day(person.today).unwrap();
        assert_eq!(today.mix.tools[0].name, "codex");
        assert_eq!(today.mix.totals.parts(), [700, 0, 0, 200, 0]);
        assert_eq!(person.ranks(Span::Month, Sort::Tokens), [9, 3]);
        assert!(person.ranks(Span::All, Sort::Cost).is_empty());
        assert_eq!(person.standing(Span::Day, Sort::Cost).unwrap().rank, 3);
        assert!(person.mix(Span::Day).is_none());
        assert_eq!(person.mix(Span::Month).unwrap().models.len(), 2);

        assert_eq!(read(Ask::Person(500)).err(), Some(Failure::Missing));
        let face = answer(&Ask::Face(1), Ok(b"no picture".to_vec()));
        assert_eq!(face.err(), Some(Failure::Connection));
        // An answer about somebody else is not shown.
        let other = service(&Ask::Person(4));
        assert!(answer(&Ask::Person(3), other).is_err());
    }

    #[test]
    fn an_older_ranking_never_replaces_a_newer_one() {
        let page = |version, people, ids: &[u64]| Page {
            version,
            people,
            rows: ids.iter().map(|id| row(*id, *id)).collect(),
            ..Page::default()
        };
        let mut board = Board::default();
        board.take(0, page(2, 120, &[1]));
        board.take(50, page(2, 120, &[51]));
        board.take(0, page(1, 90, &[8]));
        assert_eq!((board.people, board.row(0).unwrap().id), (120, 1));
        assert_eq!(board.row(50).unwrap().id, 51);
        assert!(board.row(1).is_none() && board.row(100).is_none());
        // Fewer people leave no places behind the last one.
        board.take(0, page(3, 40, &[2]));
        assert_eq!(board.row(0).unwrap().id, 2);
        assert!(board.row(50).is_none());
    }
}
