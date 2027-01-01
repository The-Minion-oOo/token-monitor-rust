//! The reset forecast for Codex from codex-resets.com, which has nothing to do with OpenAI.
//! It is off until somebody turns it on, and asks only while a view shows it.

use super::http;
use super::limit_settings;
use super::limits_view::countdown;
use crate::desktop_locale::{Language, language, language_of};
use crate::desktop_look::Look;
use chrono::{DateTime, Local, NaiveDate, TimeDelta, Utc};
use eframe::egui::{self, Context, FontId, RichText, Sense, Ui, vec2};
use serde_json::Value;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::Duration;

const HOST: &str = "codex-resets.com";
const ROUTE: &str = "/api/v1/status";
const PAGE: &str = "https://codex-resets.com/";
const CURRENT: TimeDelta = TimeDelta::minutes(15);
const RETRY: TimeDelta = TimeDelta::seconds(30);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Status {
    Scheduled,
    Active,
    Inactive,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Regular,
    Banked,
}

#[derive(Clone, Debug, PartialEq)]
struct Forecast {
    status: Status,
    /// In percent.
    chance: Option<f64>,
    predicted: Option<DateTime<Utc>>,
    expires: Option<DateTime<Utc>>,
    observed: Option<DateTime<Utc>>,
    author: String,
    scheduled: Option<DateTime<Utc>>,
    announced: Option<DateTime<Utc>>,
    scheduled_kind: Option<Kind>,
    latest: Option<DateTime<Utc>>,
    latest_kind: Option<Kind>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failure {
    Connection,
    Answer,
}

/// What the views show, with the last good answer after a failure.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Shown {
    forecast: Option<Forecast>,
    failure: Option<Failure>,
    checked: Option<DateTime<Utc>>,
}

#[derive(Default)]
pub(super) struct Client {
    pending: Option<Receiver<Result<Vec<u8>, http::Error>>>,
    shown: Shown,
    /// Nothing is asked before this.
    due: Option<DateTime<Utc>>,
    failures: u32,
}

impl Client {
    /// Keeps the forecast current while a view shows it.
    pub(super) fn follow(&mut self, ctx: &Context) {
        self.step(ctx, limit_settings::reset_forecast(ctx), Utc::now(), || {
            http::get_public(HOST, ROUTE)
        });
    }

    fn step(
        &mut self,
        ctx: &Context,
        on: bool,
        now: DateTime<Utc>,
        ask: impl FnOnce() -> Result<Vec<u8>, http::Error> + Send + 'static,
    ) {
        if !on {
            if self.due.is_some() || self.pending.is_some() {
                *self = Self::default();
                share(ctx, &self.shown);
            }
            return;
        }
        let answer = self.pending.as_ref().map(Receiver::try_recv);
        match answer {
            Some(Err(TryRecvError::Empty)) => return,
            Some(answer) => {
                self.pending = None;
                self.take(answer.unwrap_or(Err(http::Error::Transport)), now);
                share(ctx, &self.shown);
            }
            None => (),
        }
        let left = self.due.map_or(TimeDelta::zero(), |due| due - now);
        if let Ok(left) = left.to_std()
            && !left.is_zero()
        {
            ctx.request_repaint_after(left.min(Duration::from_secs(60)));
            return;
        }
        let (sender, receiver) = channel();
        let window = ctx.clone();
        let started = thread::Builder::new()
            .name("reset-forecast".into())
            .spawn(move || {
                if sender.send(ask()).is_ok() {
                    window.request_repaint();
                }
            });
        if started.is_ok() {
            self.pending = Some(receiver);
        }
        self.due = Some(now + RETRY);
    }

    fn take(&mut self, answer: Result<Vec<u8>, http::Error>, now: DateTime<Utc>) {
        let answer = answer.map_err(|_| Failure::Connection).and_then(|bytes| {
            let answer = serde_json::from_slice(&bytes).ok();
            answer
                .and_then(|answer| read(&answer, now))
                .ok_or(Failure::Answer)
        });
        let wait = match answer {
            Ok(forecast) => {
                self.failures = 0;
                // A forecast that ends sooner is asked for again then.
                let left = forecast.expires.map(|expires| expires - now);
                let left = left.filter(|_| forecast.status == Status::Active);
                self.shown = Shown {
                    forecast: Some(forecast),
                    failure: None,
                    checked: None,
                };
                left.unwrap_or(CURRENT).clamp(RETRY, CURRENT)
            }
            Err(failure) => {
                let wait = RETRY * 2_i32.pow(self.failures.min(5));
                self.failures += 1;
                self.shown.failure = Some(failure);
                self.shown.checked = Some(now);
                wait.min(CURRENT)
            }
        };
        self.due = Some(now + wait);
    }
}

fn shared_id() -> egui::Id {
    egui::Id::unique("codex-reset-forecast")
}

fn share(ctx: &Context, shown: &Shown) {
    ctx.data_mut(|data| data.insert_temp(shared_id(), shown.clone()));
}

/// The names in the answer without their spelling, so that `resetAt` is `reset_at` too.
fn plain(value: &Value) -> Value {
    match value {
        Value::Object(entries) => {
            let mut plain = serde_json::Map::new();
            for (name, value) in entries {
                let name = name.replace('_', "").to_lowercase();
                let known = plain.get(&name).is_some_and(|known| !empty(known));
                if !known {
                    plain.insert(name, self::plain(value));
                }
            }
            plain.into()
        }
        other => other.clone(),
    }
}

fn empty(value: &Value) -> bool {
    value.is_null() || *value == ""
}

/// The first of these fields with something in it.
fn first<'a>(places: &[(&'a Value, &[&str])]) -> &'a Value {
    let mut fields = places
        .iter()
        .flat_map(|(value, names)| names.iter().filter_map(|name| value.get(name)));
    fields.find(|value| !empty(value)).unwrap_or(&Value::Null)
}

/// The first of these fields that has fields of its own.
fn object<'a>(places: &[(&'a Value, &[&str])]) -> Option<&'a Value> {
    let mut fields = places
        .iter()
        .flat_map(|(value, names)| names.iter().filter_map(|name| value.get(name)));
    fields.find(|value| value.is_object())
}

fn number(value: &Value) -> Option<f64> {
    if let Some(text) = value.as_str() {
        let text = text.trim();
        let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
        let whole = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        return text
            .parse()
            .ok()
            .filter(|_| whole && !digits.ends_with('.'));
    }
    value.as_f64()
}

fn within(value: &Value, most: f64) -> Option<f64> {
    number(value).filter(|number| (0.0..=most).contains(number))
}

fn time(value: &Value) -> Option<DateTime<Utc>> {
    if let Some(text) = value.as_str() {
        let day = || text.parse::<NaiveDate>().ok()?.and_hms_opt(0, 0, 0);
        return match DateTime::parse_from_rfc3339(text) {
            Ok(time) => Some(time.to_utc()),
            Err(_) => day().map(|time| time.and_utc()),
        };
    }
    DateTime::from_timestamp_millis(value.as_f64()? as i64)
}

fn kind(value: &Value) -> Option<Kind> {
    match value.as_str()?.trim().to_lowercase().as_str() {
        "regular" => Some(Kind::Regular),
        "banked" => Some(Kind::Banked),
        _ => None,
    }
}

fn active(value: &Value) -> Option<bool> {
    let text = match value {
        Value::Bool(on) => return Some(*on),
        Value::Number(number) => number.to_string(),
        value => value.as_str()?.trim().to_lowercase(),
    };
    match text.as_str() {
        "true" | "active" | "open" | "yes" => Some(true),
        "1" if value.is_number() => Some(true),
        "false" | "inactive" | "closed" | "no" => Some(false),
        "0" if value.is_number() => Some(false),
        _ => None,
    }
}

/// Reads an answer with the names the original app knows. `None` says nothing about resets.
fn read(answer: &Value, now: DateTime<Utc>) -> Option<Forecast> {
    let answer = &plain(answer);
    let none = &Value::Null;
    let data = answer.get("data").filter(|data| data.is_object());
    let data = data.unwrap_or(answer);
    let set = object(&[(data, &["scheduledreset"]), (answer, &["scheduledreset"])]);
    let set = set.unwrap_or(none);
    let text = |value: &Value| value.as_str().unwrap_or_default().trim().to_owned();
    let scheduled = text(&set["status"]).eq_ignore_ascii_case("scheduled");
    let quiet = [data, answer].iter().any(|value| {
        let watch = value.get("activewatch");
        watch.is_some_and(Value::is_null)
    });
    let watches = &[
        "activewatch",
        "watch",
        "resetwatch",
        "forecast",
        "prediction",
    ];
    let later = &["activewatch", "forecast", "prediction"];
    let watch = object(&[(data, watches), (answer, later)]).unwrap_or(none);
    let forecast = object(&[(watch, &["forecast", "prediction"])]).unwrap_or(watch);
    let source = if scheduled {
        object(&[(set, &["source"])])
    } else {
        let posts = &["source", "signal", "sourcepost", "sourcetweet"];
        object(&[(watch, posts), (forecast, &["source"]), (data, &["source"])])
    };
    let source = source.unwrap_or(none);
    let on = active(first(&[
        (watch, &["active", "isactive", "status"]),
        (forecast, &["active"]),
    ]));
    let percent = first(&[(
        forecast,
        &[
            "resetchancepercent",
            "chancepercent",
            "probabilitypercent",
            "percentage",
        ],
    )]);
    let share = first(&[
        (
            forecast,
            &[
                "probability",
                "probability48h",
                "chance",
                "confidence",
                "score",
            ],
        ),
        (data, &["forecastprobability"]),
    ]);
    let chance = within(percent, 100.0).or_else(|| within(share, 1.0).map(|share| share * 100.0));
    let predicted = time(first(&[(
        forecast,
        &[
            "predictedat",
            "expectedat",
            "targetat",
            "predictedfor",
            "expectedresetat",
            "deadline",
            "until",
            "by",
        ],
    )]));
    let ends = &["validuntil", "expiresat"];
    let expires = time(first(&[(forecast, ends), (watch, ends)]));
    let posted = &[
        "observedat",
        "createdat",
        "publishedat",
        "postedat",
        "timestamp",
    ];
    let observed = time(first(&[
        (source, posted),
        (watch, &["observedat"]),
        (forecast, &["observedat"]),
    ]));
    let latest = first(&[
        (
            data,
            &["latestreset", "latestresetat", "lastreset", "lastresetat"],
        ),
        (answer, &["latestreset", "lastreset"]),
    ]);
    let latest_at = if latest.is_object() {
        let names = &[
            "resetat",
            "occurredat",
            "announcedat",
            "createdat",
            "timestamp",
            "date",
            "at",
        ];
        time(first(&[(latest, names)]))
    } else {
        time(latest)
    };
    let author = ["authorhandle", "author", "handle", "username"]
        .into_iter()
        .map(|name| text(&source[name]))
        .find(|author| !author.is_empty());
    let predicts = chance.is_some() || predicted.is_some();
    let strong = text(&watch["level"]).eq_ignore_ascii_case("strong");
    if !(scheduled || quiet || on.is_some() || predicts || strong) {
        return None;
    }
    let status = if scheduled {
        Status::Scheduled
    } else if !quiet
        && on.unwrap_or(predicts || strong)
        && expires.is_none_or(|expires| expires > now)
    {
        Status::Active
    } else {
        Status::Inactive
    };
    let set = if scheduled { set } else { none };
    Some(Forecast {
        status,
        chance,
        predicted,
        expires,
        observed,
        author: author.unwrap_or_default().chars().take(80).collect(),
        scheduled: time(&set["scheduledfor"]),
        announced: time(&set["announcedat"]),
        scheduled_kind: kind(&set["resettype"]),
        latest: latest_at,
        latest_kind: kind(&latest["resettype"]),
    })
}

fn joined(parts: impl IntoIterator<Item = Option<String>>) -> String {
    let parts: Vec<_> = parts.into_iter().flatten().collect();
    parts.join(" · ")
}

/// A day near today by its name, another one by its date.
fn moment(language: Language, at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let [at, now] = [at, now].map(|time| time.with_timezone(&Local));
    let day = match (at.date_naive() - now.date_naive()).num_days() {
        -1 => "Yesterday",
        0 => "Today",
        1 => "Tomorrow",
        _ => return language.weekday_date(at.date_naive()),
    };
    let clock = match language {
        Language::TraditionalChinese => at.format("%H:%M").to_string(),
        _ => language.clock(at, false, false),
    };
    format!("{} {clock}", language.phrase(day))
}

fn until(language: Language, at: DateTime<Utc>, now: DateTime<Utc>) -> Option<String> {
    let left = Some(at - now).filter(|left| *left > TimeDelta::zero())?;
    Some(language.fill("About {duration}", &[("duration", &countdown(left))]))
}

impl Kind {
    fn label(self, language: Language) -> String {
        let label = match self {
            Self::Regular => "Regular reset",
            Self::Banked => "Banked reset",
        };
        language.phrase(label).into()
    }
}

impl Shown {
    fn status(&self, now: DateTime<Utc>) -> Option<(Status, &Forecast)> {
        let forecast = self.forecast.as_ref()?;
        let ended = forecast.expires.is_some_and(|expires| expires <= now);
        let status = match forecast.status {
            Status::Active if ended => Status::Inactive,
            status => status,
        };
        Some((status, forecast))
    }

    /// The value beside the title and the line under it.
    fn lines(&self, language: Language, now: DateTime<Utc>) -> [String; 2] {
        let phrase = |text| language.phrase(text).to_owned();
        let expected = |date: String| language.fill("Expected {date}", &[("date", &date)]);
        let Some((status, forecast)) = self.status(now) else {
            let text = match self.failure {
                None => "Loading…",
                Some(Failure::Connection) => "Connection failed",
                Some(Failure::Answer) => "Temporarily unavailable",
            };
            return [phrase(text), String::new()];
        };
        let old = self.failure.map(|_| phrase("Last known result"));
        let moment = |at| moment(language, at, now);
        let (value, detail) = match status {
            Status::Scheduled => {
                let date = forecast
                    .scheduled
                    .map(|at| joined([Some(moment(at)), until(language, at, now)]));
                let date = date.map_or_else(|| phrase("Time not announced"), expected);
                (phrase("Reset scheduled"), Some(date))
            }
            Status::Active => {
                let value = match forecast.chance {
                    Some(chance) => {
                        let percent = (chance * 100.0).round() / 100.0;
                        language.fill("{percent}% chance", &[("percent", &percent)])
                    }
                    None => phrase("Signal detected"),
                };
                let date = match forecast.predicted {
                    Some(at) => Some(expected(moment(at))),
                    None => forecast.expires.map(moment),
                };
                (value, date)
            }
            Status::Inactive => (phrase("No reset signal"), None),
        };
        [value, joined([detail, old])]
    }

    /// What pointing at it adds.
    fn details(&self, language: Language, now: DateTime<Utc>) -> Vec<String> {
        let phrase = |text| language.phrase(text).to_owned();
        let moment = |at| moment(language, at, now);
        let mut lines = Vec::new();
        if let Some((status, forecast)) = self.status(now) {
            let seen = match status {
                Status::Scheduled => {
                    let kind = forecast.scheduled_kind.map(|kind| kind.label(language));
                    lines.push(joined([Some(phrase("Reset scheduled")), kind]));
                    let at = forecast.scheduled;
                    lines.extend(at.map(|at| joined([Some(moment(at)), until(language, at, now)])));
                    Some(forecast.announced)
                }
                Status::Active => {
                    lines.push(phrase("Signal detected"));
                    lines.extend(forecast.expires.map(|at| {
                        let at = joined([Some(moment(at)), until(language, at, now)]);
                        format!("{} {at}", phrase("Valid until"))
                    }));
                    Some(forecast.observed)
                }
                Status::Inactive => None,
            };
            if let Some(seen) = seen {
                let author = forecast.author.trim_start_matches('@');
                let author = (!author.is_empty()).then(|| format!("@{author}"));
                let source = joined([author, seen.map(|at| language.age(at, now))]);
                lines.extend((!source.is_empty()).then_some(source));
            }
            if forecast.latest.is_some() || forecast.latest_kind.is_some() {
                let age = forecast.latest.map(|at| language.age(at, now));
                lines.push(joined([Some(phrase("Last reset")), age]));
                let kind = forecast.latest_kind.map(|kind| kind.label(language));
                lines.push(joined([kind, forecast.latest.map(moment)]));
            }
        }
        if self.failure == Some(Failure::Connection) {
            let help = phrase("Check network or DNS settings");
            lines.push(format!("{}: {help}", phrase("Connection failed")));
        }
        if let Some(at) = self.checked {
            let age = language.age(at, now);
            lines.push(format!("{}: {age}", phrase("Last attempt")));
        }
        lines.push(phrase(
            "Data from codex-resets.com; not official OpenAI information.",
        ));
        lines
    }
}

/// The forecast in one line, for a surface without room for more.
pub(super) fn line(ctx: &Context) -> Option<String> {
    if !limit_settings::reset_forecast(ctx) {
        return None;
    }
    let shown: Shown = ctx.data(|data| data.get_temp(shared_id()))?;
    let language = language_of(ctx);
    let [state, detail] = shown.lines(language, Utc::now());
    let name = language.phrase("Reset forecast").to_owned();
    let detail = (!detail.is_empty()).then_some(detail);
    Some(joined([Some(name), Some(state), detail]))
}

/// The forecast under the limits of Codex, when it is turned on. A click opens its page.
pub(super) fn ui(ui: &mut Ui, [title, value]: [&FontId; 2]) {
    if !limit_settings::reset_forecast(ui.ctx()) {
        return;
    }
    let shown: Shown = ui
        .data(|data| data.get_temp(shared_id()))
        .unwrap_or_default();
    let (language, now) = (language(ui), Utc::now());
    let [state, detail] = shown.lines(language, now);
    let name = language.phrase("Reset forecast");
    let look = Look::of(ui);
    let width = ui.available_width();
    let text = |ui: &Ui, text: &str, font: &FontId, color, width| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font.clone(), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        ui.painter().layout_job(job)
    };
    let right = text(ui, &state, title, look.text, width * 0.6);
    let left = text(ui, name, title, look.muted, width - right.size().x - 8.0);
    let below = (!detail.is_empty()).then(|| text(ui, &detail, value, look.muted, width));
    let first = left.size().y.max(right.size().y);
    let height = first + below.as_ref().map_or(0.0, |below| below.size().y + 2.0);
    ui.add_space(8.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let open = language.phrase("Open codex-resets.com · third-party reference");
    let label = [name, &state, &detail, open];
    let label = label.into_iter().filter(|part| !part.is_empty());
    let label = label.collect::<Vec<_>>().join(", ");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, &label));
    if response.hovered() || response.has_focus() {
        let color = look.overlay(0.05);
        ui.painter()
            .rect_filled(rect.expand2(vec2(4.0, 3.0)), 5, color);
    }
    let end = egui::pos2(rect.right() - right.size().x, rect.top());
    ui.painter().galley(rect.min, left, look.muted);
    ui.painter().galley(end, right, look.text);
    if let Some(below) = below {
        let at = rect.min + vec2(0.0, first + 2.0);
        ui.painter().galley(at, below, look.muted);
    }
    let clicked = response.clicked();
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_ui(|ui| {
            for line in shown.details(language, now) {
                ui.label(RichText::new(line).small());
            }
        });
    if clicked {
        ui.ctx().open_url(egui::OpenUrl::new_tab(PAGE));
    }
}

#[cfg(test)]
mod tests {
    use super::super::limit_settings::tests::set_forecast;
    use super::*;
    use serde_json::json;

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    #[test]
    fn answers_are_read_as_in_the_original_app() {
        let fixture = include_str!("../../benchmarks/codex_reset_forecast_fixtures.json");
        let fixture: Value = serde_json::from_str(fixture).unwrap();
        let now = at(fixture["now"].as_str().unwrap());
        for case in fixture["cases"].as_array().unwrap() {
            let (name, expected) = (&case["name"], &case["expected"]);
            let Some(read) = read(&case["answer"], now) else {
                assert_eq!(expected["status"], "unavailable", "{name}");
                continue;
            };
            let time = |name: &str| expected[name].as_str().map(at);
            let kind = |name: &str| kind(&expected[name]);
            let status = match read.status {
                Status::Scheduled => "scheduled",
                Status::Active => "active",
                Status::Inactive => "inactive",
            };
            assert_eq!(expected["status"], status, "{name}");
            assert_eq!(read.chance, expected["chancePercent"].as_f64(), "{name}");
            assert_eq!(read.predicted, time("predictedAt"), "{name}");
            assert_eq!(read.expires, time("expiresAt"), "{name}");
            assert_eq!(read.observed, time("observedAt"), "{name}");
            assert_eq!(read.scheduled, time("scheduledFor"), "{name}");
            assert_eq!(read.announced, time("scheduledAnnouncedAt"), "{name}");
            assert_eq!(read.scheduled_kind, kind("scheduledResetType"), "{name}");
            assert_eq!(read.latest, time("latestResetAt"), "{name}");
            assert_eq!(read.latest_kind, kind("latestResetType"), "{name}");
            let author = expected["sourceAuthor"].as_str().unwrap_or_default();
            assert_eq!(read.author, author, "{name}");
        }
    }

    /// One step whose question, if it asks one, has been answered when this returns.
    fn step(client: &mut Client, ctx: &Context, on: bool, now: DateTime<Utc>, answer: Value) {
        let answer = match answer {
            Value::Null => Err(http::Error::Transport),
            answer => Ok(answer.to_string().into_bytes()),
        };
        client.step(ctx, on, now, move || answer);
        if let Some(receiver) = client.pending.take() {
            let answer = receiver.recv().unwrap();
            let (sender, again) = channel();
            sender.send(answer).unwrap();
            client.pending = Some(again);
            client.step(ctx, on, now, || panic!("asked twice"));
        }
    }

    #[test]
    fn it_asks_only_while_it_is_on_and_not_again_before_it_is_due() {
        let ctx = Context::default();
        let mut client = Client::default();
        let now = at("2026-12-25T12:00:00Z");
        client.step(&ctx, false, now, || panic!("off asks nothing"));
        assert!(client.pending.is_none() && client.due.is_none());

        let active = |ends: &str| {
            let forecast = json!({"chancePercent": 62.5, "expiresAt": ends});
            json!({"data": {"activeWatch": {"forecast": forecast}}})
        };
        step(&mut client, &ctx, true, now, active("2026-12-25T12:05:00Z"));
        assert_eq!(client.due, Some(now + TimeDelta::minutes(5)));
        let soon = now + TimeDelta::minutes(4);
        client.step(&ctx, true, soon, || panic!("not due"));

        // A failure keeps the last answer and waits longer each time.
        let later = now + TimeDelta::minutes(5);
        step(&mut client, &ctx, true, later, Value::Null);
        assert_eq!(client.shown.failure, Some(Failure::Connection));
        assert!(client.shown.forecast.is_some());
        assert_eq!(client.due, Some(later + RETRY));
        step(&mut client, &ctx, true, later + RETRY, json!([]));
        assert_eq!(client.shown.failure, Some(Failure::Answer));
        assert_eq!(client.due, Some(later + RETRY * 3));
        for _ in 0..8 {
            let due = client.due.unwrap();
            step(&mut client, &ctx, true, due, Value::Null);
            assert!(client.due.unwrap() <= due + CURRENT);
        }

        client.step(&ctx, false, later, || panic!("off asks nothing"));
        assert_eq!(client.shown, Shown::default());
    }

    fn drawn(ctx: &Context, events: Vec<egui::Event>) -> (String, bool) {
        let input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(320.0, 200.0),
            )),
            ..Default::default()
        };
        let fonts = [FontId::proportional(11.0), FontId::proportional(9.0)];
        let mut output = ctx.run_ui(input, |ui| super::ui(ui, [&fonts[0], &fonts[1]]));
        output.textures_delta.clear();
        let texts = output.shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        });
        let commands = &output.platform_output.commands;
        let opened = commands.iter().any(
            |command| matches!(command, egui::OutputCommand::OpenUrl(open) if open.url == PAGE),
        );
        (texts.collect::<Vec<_>>().join("|"), opened)
    }

    #[test]
    fn the_view_draws_nothing_while_it_is_off_and_opens_the_page_on_a_click() {
        let ctx = Context::default();
        let shown = Shown {
            forecast: read(&json!({"forecast": {"probability": 0.625}}), Utc::now()),
            ..Default::default()
        };
        share(&ctx, &shown);
        assert_eq!(drawn(&ctx, vec![]).0, "");
        assert_eq!(line(&ctx), None);
        set_forecast(&ctx, true);
        let (text, _) = drawn(&ctx, vec![]);
        assert_eq!(text, "Reset forecast|62.5% chance");
        assert_eq!(line(&ctx).unwrap(), "Reset forecast · 62.5% chance");
        let pos = egui::pos2(40.0, 14.0);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        drawn(&ctx, vec![egui::Event::PointerMoved(pos)]);
        drawn(&ctx, vec![button(true)]);
        assert!(drawn(&ctx, vec![button(false)]).1);
    }

    #[test]
    fn an_old_answer_says_so_and_an_ended_one_is_no_signal() {
        let now = at("2026-12-25T12:00:00Z");
        let answer = json!({"data": {
            "activeWatch": {"active": true, "expiresAt": "2026-12-25T13:00:00Z",
                "source": {"handle": "@fixture", "postedAt": "2026-12-25T10:00:00Z"}},
            "latestReset": {"resetAt": "2026-12-24T12:00:00Z", "resetType": "banked"}
        }});
        let mut shown = Shown {
            forecast: read(&answer, now),
            failure: Some(Failure::Connection),
            checked: Some(now),
        };
        let english = Language::English;
        let [value, detail] = shown.lines(english, now);
        assert_eq!(value, "Signal detected");
        assert!(detail.ends_with("Last known result"), "{detail}");
        let details = shown.details(english, now).join("\n");
        for part in [
            "About 1h 0m",
            "@fixture · 2h ago",
            "Last reset · 1d ago",
            "Banked reset · ",
            "Connection failed: Check network",
            "Last attempt: just now",
            "not official OpenAI information",
        ] {
            assert!(details.contains(part), "{part} in {details}");
        }
        let ended = now + TimeDelta::hours(1);
        assert_eq!(shown.lines(english, ended)[0], "No reset signal");
        shown.forecast = None;
        assert_eq!(shown.lines(english, now)[0], "Connection failed");
        assert_eq!(Shown::default().lines(english, now)[0], "Loading…");
    }
}
