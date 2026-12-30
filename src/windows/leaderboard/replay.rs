//! Plays how the ranks of the people in the list went over the last days.

use super::person::drawer_width as wide;
use super::service::{Failure, Past};
use super::wide::{mix_bar, tool_color};
use super::{Ask, Leaderboard, Press, Row, Sort, Span, Words, face, rank_color, unreachable};
use crate::desktop_locale::phrase;
use crate::desktop_look::{Look, bold_font, font, icons, rows, scaled};
use crate::windows::dashboard_drawer::text;
use crate::windows::motion;
use chrono::NaiveDate;
use eframe::egui::epaint::{PathShape, PathStroke};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Rect, Response, Sense, Shape, Stroke, Ui, UiBuilder, pos2,
    vec2,
};
use std::collections::BTreeSet;
use std::f64::consts::PI;
use std::time::Duration;

/// The people of one page, and how long all days take.
const PEOPLE: usize = 50;
const SECONDS: f64 = 5.2;
/// For an account without a tool.
const COLORS: [u32; 10] = [
    0x73caff, 0xf4ac81, 0xa59aff, 0x6ed7cd, 0xf18caf, 0xf1cc70, 0x82a4ff, 0xb3da84, 0xcf93ef,
    0x91b6cc,
];
const OWN: u32 = 0x7fb0ff;

fn color(hex: u32) -> Color32 {
    let [_, red, green, blue] = hex.to_be_bytes();
    Color32::from_rgb(red, green, blue)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Point {
    rank: u64,
    /// The place among the people of the replay.
    slot: usize,
    tokens: Option<f64>,
    cost: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
struct Frame {
    day: NaiveDate,
    /// One for each person who was ranked that day.
    points: Vec<Option<Point>>,
}

impl Frame {
    fn follows(&self, before: &Self) -> bool {
        before.day.succ_opt() == Some(self.day)
    }
}

/// The days that somebody was ranked on, in order.
fn timeline(people: &[&Past]) -> Vec<Frame> {
    let days = people.iter().flat_map(|own| &own.history);
    let days: BTreeSet<_> = days.map(|own| own.day).collect();
    let frame = |day| {
        let own = |own: &&Past| own.history.iter().find(|own| own.day == day).copied();
        let entries: Vec<_> = people.iter().map(own).collect();
        let mut order: Vec<_> = entries.iter().flatten().map(|own| own.rank).collect();
        order.sort_unstable();
        let point = |entry: &super::service::Ranked| Point {
            rank: entry.rank,
            slot: order
                .iter()
                .position(|rank| *rank == entry.rank)
                .unwrap_or(0),
            tokens: entry.tokens,
            cost: entry.cost,
        };
        let points = entries.iter().map(|own| own.as_ref().map(point)).collect();
        Frame { day, points }
    };
    days.into_iter().map(frame).collect()
}

/// The days between which a line goes straight on. Few of them fit a narrow chart. The day where
/// it stands and both sides of every break are always among them.
fn stops(frames: &[Frame], width: f32, anchor: usize) -> Vec<usize> {
    let last = frames.len() - 1;
    let least = if width < 200.0 { 30.0 } else { 44.0 };
    let stride = (last as f32 * least / width.max(1.0)).ceil().max(1.0) as usize;
    let mut stops = BTreeSet::from([0, anchor]);
    for at in 1..=last {
        if (last - at).is_multiple_of(stride) {
            stops.insert(at);
        }
        let known = |point: &Option<Point>| point.map(|own| own.tokens.is_some());
        let (now, before) = (&frames[at], &frames[at - 1]);
        let same = now
            .points
            .iter()
            .map(known)
            .eq(before.points.iter().map(known));
        if !now.follows(before) || !same {
            stops.extend([at - 1, at]);
        }
    }
    stops.into_iter().collect()
}

fn ease(at: f64) -> f64 {
    0.5 - 0.5 * (PI * at.clamp(0.0, 1.0)).cos()
}

/// A figure goes on only between two days that are known.
fn amount(from: Option<f64>, to: Option<f64>, progress: f64) -> Option<f64> {
    let from = from?;
    Some(to.map_or(from, |to| from + (to - from) * progress))
}

/// Where somebody is between two stops.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Track {
    from: Point,
    to: Option<Point>,
    slot: f64,
    shift: f64,
    opacity: f64,
    /// Comes in at the next stop.
    enters: bool,
}

/// The two stops around a time, and how far it is between them.
fn around(frames: &[Frame], stops: &[usize], time: f64) -> (usize, usize, f64) {
    let Some(next) = stops.iter().position(|&stop| stop as f64 > time) else {
        return (frames.len() - 1, frames.len() - 1, 0.0);
    };
    let (from, to) = (stops[next - 1], stops[next]);
    let follows = frames[to].follows(&frames[to - 1]);
    let progress = (time - from as f64) / (to - from) as f64;
    (from, to, if follows { progress } else { 0.0 })
}

fn track(
    frames: &[Frame],
    person: usize,
    (from, to, progress): (usize, usize, f64),
) -> Option<Track> {
    let point = |at: usize| frames[at].points[person];
    // One who leaves and one who comes each have a half of the way.
    let leaves = ease(1.0 - progress * 2.0);
    let comes = ease(progress * 2.0 - 1.0);
    let next = point(to);
    let enters = point(from).is_none() && next.is_some() && comes > 0.0;
    let start = if enters { next } else { point(from) }?;
    let opacity = match (enters, next) {
        (true, _) => comes,
        (false, None) => leaves,
        _ => 1.0,
    };
    let shift = next.map_or(0.0, |next| next.slot as f64 - start.slot as f64);
    (opacity > 0.0).then_some(Track {
        from: start,
        to: next,
        slot: start.slot as f64 + shift * ease(progress),
        shift,
        opacity,
        enters,
    })
}

/// Lets the row that rises pass in front instead of two names on top of each other.
fn covered(own: usize, tracks: &[Option<Track>]) -> f64 {
    let Some(track) = tracks[own] else { return 0.0 };
    let others = tracks.iter().flatten().filter(|other| other.opacity >= 1.0);
    let others = others.filter(|other| track.opacity < 1.0 || other.shift < track.shift);
    let clear = others.map(|other| (((other.slot - track.slot).abs() - 0.32) * 1.8).max(0.0));
    clear.fold(track.opacity, f64::min)
}

pub(super) struct Replay {
    rows: Vec<Row>,
    span: Span,
    sort: Sort,
    frames: Vec<Frame>,
    /// The person of each line among the rows.
    people: Vec<usize>,
    /// What the frames were made of.
    made: Option<Sort>,
    position: f64,
    /// When it would have been at the first day.
    started: Option<f64>,
    /// It has played by itself, or somebody stopped it.
    begun: bool,
    focus: Option<usize>,
    stops: Vec<usize>,
    width: f32,
}

impl Replay {
    pub(super) fn new(rows: Vec<Row>, span: Span, sort: Sort) -> Self {
        Self {
            rows,
            span,
            sort,
            frames: Vec::new(),
            people: Vec::new(),
            made: None,
            position: 0.0,
            started: None,
            begun: false,
            focus: None,
            stops: Vec::new(),
            width: 0.0,
        }
    }

    pub(super) fn sort(&self) -> Sort {
        self.sort
    }

    pub(super) fn switch_sort(&mut self) {
        self.sort = self.sort.other();
    }

    fn ask(&self) -> Ask {
        let ids = self.rows.iter().map(|row| row.id).collect();
        Ask::Replay(self.span, self.sort, ids)
    }

    fn last(&self) -> usize {
        self.frames.len().saturating_sub(1)
    }

    fn take(&mut self, past: &[Past]) {
        if self.made == Some(self.sort) {
            return;
        }
        let find = |row: &Row| past.iter().find(|own| own.id == row.id);
        let known = |row: &Row| find(row).filter(|own| !own.history.is_empty());
        let rows = self.rows.iter().enumerate();
        let found = rows.filter_map(|(at, row)| Some((at, known(row)?)));
        let (people, past): (Vec<_>, Vec<_>) = found.unzip();
        self.frames = timeline(&past);
        for (&at, own) in people.iter().zip(past) {
            self.rows[at].live = own.live;
        }
        self.people = people;
        self.made = Some(self.sort);
        self.position = self.last() as f64;
        self.started = None;
    }

    fn find_stops(&mut self, anchor: usize) {
        self.stops = if motion::allowed() {
            stops(&self.frames, self.width, anchor)
        } else {
            (0..self.frames.len()).collect()
        };
    }

    fn pause(&mut self) {
        self.begun = true;
        self.started = None;
        self.position = self.position.floor();
        self.find_stops(self.position as usize);
    }

    fn play(&mut self, now: f64) {
        self.begun = true;
        if self.position >= self.last() as f64 {
            self.position = 0.0;
        }
        self.find_stops(self.position as usize);
        self.started = Some(now - self.position * SECONDS / self.last().max(1) as f64);
    }

    /// Moves it on. It stops at the end and while nobody can see it.
    fn follow(&mut self, ui: &Ui) {
        let now = ui.input(|input| input.time);
        if !self.begun && motion::visible(ui) {
            self.play(now);
        }
        let Some(started) = self.started else { return };
        self.position = ((now - started) * self.last() as f64 / SECONDS).max(0.0);
        if self.position >= self.last() as f64 || !motion::visible(ui) {
            self.position = self.position.min(self.last() as f64);
            self.pause();
        } else {
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn seek(&mut self, day: f64) {
        self.position = day.round().clamp(0.0, self.last() as f64);
        self.pause();
    }

    fn date(&self) -> String {
        let day = self.frames[self.position as usize].day;
        day.format("%m/%d").to_string()
    }
}

/// The sizes for the room that there is.
struct Sizes {
    plot: f32,
    pitch: f32,
    rank: f32,
    face: f32,
    figure: f32,
    /// The share of the row that the tools take.
    mix: f32,
    gap: f32,
    side: f32,
    size: f32,
    stacked: bool,
    small: bool,
}

impl Sizes {
    fn new(ui: &Ui, width: f32) -> Self {
        let small = width <= 480.0;
        let stacked = width <= 680.0;
        let roomy = width > 1080.0;
        Self {
            plot: (width * if roomy { 0.34 } else { 0.3 }).round(),
            pitch: scaled(ui, if small { 44.0 } else { 54.0 }),
            rank: if roomy {
                40.0
            } else if small {
                30.0
            } else {
                32.0
            },
            face: if small { 24.0 } else { 32.0 },
            figure: scaled(
                ui,
                match (roomy, stacked, small) {
                    (true, ..) => 105.0,
                    (_, false, _) => 96.0,
                    (_, _, false) => 90.0,
                    _ => 72.0,
                },
            ),
            mix: if roomy { 0.16 } else { 0.0 },
            gap: if small { 5.0 } else { 10.0 },
            side: if small { 0.0 } else { 8.0 },
            size: if small { 12.0 } else { 14.0 },
            stacked,
            small,
        }
    }
}

impl Leaderboard {
    /// The button that opens the replay of the ranks on screen, or closes it.
    pub(super) fn replay_button(&mut self, ui: &mut Ui, name: &'static str, framed: bool) {
        let rows = self.replay_rows();
        if rows.is_empty() {
            self.view.replay = None;
            return;
        }
        let open = self.view.replay.is_some();
        let (text, label) = (phrase(ui, name), phrase(ui, "Rank trends"));
        if toggle(ui, text, label, open, framed).clicked() {
            let (span, sort) = (self.view.span, self.view.sort);
            self.view.replay = (!open).then(|| Replay::new(rows, span, sort));
            ui.ctx().request_repaint();
        }
    }

    /// The first people of the list. Only the longer periods have a rank for each day.
    pub(super) fn replay_rows(&self) -> Vec<Row> {
        let (span, sort) = (self.view.span, self.view.sort);
        if !span.has_trend() {
            return Vec::new();
        }
        if let Some(replay) = &self.view.replay {
            return replay.rows.clone();
        }
        let listed: Vec<_> = match self.view.scope {
            super::Scope::All => {
                let board = self.client.board(span, sort);
                let rows = |board| (0..PEOPLE).filter_map(move |at| super::Board::row(board, at));
                board.into_iter().flat_map(rows).cloned().collect()
            }
            super::Scope::Near => self.client.near(span, sort).unwrap_or_default().to_vec(),
            super::Scope::Following => self
                .client
                .followed(span, sort)
                .unwrap_or_default()
                .to_vec(),
        };
        listed.into_iter().take(PEOPLE).collect()
    }

    /// Draws the open replay in place of the list.
    pub(super) fn replay_ui(&mut self, ui: &mut Ui, words: &Words, compact: bool) -> Option<Press> {
        let mut replay = self.view.replay.take()?;
        let ask = replay.ask();
        let past = self.client.replay(&ask);
        if past.is_none() {
            // A day is over only once, so one answer is enough.
            let age = Duration::from_secs(60);
            self.client.want(ui.ctx(), ask.clone(), age);
        }
        let mut press = None;
        ui.push_id("rank-replay", |ui| match past {
            Some(past) => {
                replay.take(&past);
                if replay.frames.len() < 2 {
                    header(ui, &mut replay, compact, false);
                    super::centered(ui, phrase(ui, "Not enough daily rankings yet."));
                } else {
                    let me = self.saved.me;
                    press = replay.show(ui, words, me, compact).map(Press::Person);
                }
            }
            None => {
                header(ui, &mut replay, compact, false);
                if self.client.failure(&ask) == Some(Failure::Connection) {
                    press = unreachable(ui).then_some(Press::Retry(ask));
                } else {
                    super::centered(ui, "…");
                }
            }
        });
        let faces: Vec<_> = replay.rows.iter().map(|row| row.id).collect();
        self.want_faces(ui, faces);
        self.view.replay = Some(replay);
        press
    }
}

/// A button with the sign of two crossing lines. In the Dashboard it has the frame of the
/// periods beside it.
fn toggle(ui: &mut Ui, text: &str, name: &str, open: bool, framed: bool) -> Response {
    let look = Look::of(ui);
    let own = font(ui, 11.0);
    let width = wide(ui, text, 11.0) + 14.0 + 5.0 + 16.0;
    let (rect, button) = ui.allocate_exact_size(
        vec2(width, if framed { 29.0 } else { 28.0 }),
        Sense::click(),
    );
    button.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, name));
    let lit = button.hovered() || button.has_focus();
    if framed {
        rows::segment_strip(ui, rect);
    }
    if open {
        let corner = if framed { 9 } else { 7 };
        ui.painter()
            .rect_filled(rect, corner, look.tint(look.accent, 0.1));
    }
    let color = match (open, lit) {
        (true, _) => look.accent,
        (_, true) => look.text,
        _ => look.muted,
    };
    let sign = Rect::from_center_size(rect.left_center() + vec2(15.0, 0.0), vec2(14.0, 14.0));
    icons::paint(ui.painter(), icons::RANKS, sign, color);
    let at = rect.left_center() + vec2(27.0, 0.0);
    self::text(ui, at, Align2::LEFT_CENTER, text, own, color, width);
    super::ring(ui, rect, 7.0, &button);
    button.on_hover_cursor(CursorIcon::PointingHand)
}

/// The controls above the lines. Returns the place of each day on the plot, in the Dashboard.
fn header(ui: &mut Ui, replay: &mut Replay, compact: bool, ready: bool) {
    let look = Look::of(ui);
    let width = ui.available_width();
    let shape = Sizes::new(ui, width);
    let (rect, _) = ui.allocate_exact_size(vec2(width, scaled(ui, 42.0)), Sense::hover());
    let line = Stroke::new(1.0, look.line(0.13));
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, line);
    let middle = rect.center().y;
    let playing = replay.started.is_some();
    let now = ui.input(|input| input.time);
    let sign = if playing {
        icons::TREND_PAUSE
    } else {
        icons::TREND_PLAY
    };
    let action = phrase(ui, if playing { "Pause" } else { "Play" });
    let soft = look.tint(Color32::from_rgb(189, 205, 234), 0.1);
    let press = |ui: &Ui, place: Rect, name: &str, corner: f32, id: &str| {
        let button = ui.interact(place, ui.scope_id().with(id), Sense::click());
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        super::ring(ui, place, corner, &button);
        button.on_hover_cursor(CursorIcon::PointingHand).clicked()
    };
    let toggled;
    if compact {
        let mut right = rect.right();
        let small = font(ui, 10.0);
        right -= wide(ui, "UTC", 10.0);
        text(
            ui,
            pos2(right, middle),
            Align2::LEFT_CENTER,
            "UTC",
            small,
            look.muted,
            40.0,
        );
        if !ready {
            return;
        }
        let place = Rect::from_center_size(pos2(rect.left() + 13.0, middle), vec2(26.0, 26.0));
        ui.painter().circle_filled(place.center(), 13.0, soft);
        icons::paint(ui.painter(), sign, place.shrink(6.0), look.text);
        toggled = press(ui, place, action, 13.0, "play");
        let date = replay.date();
        right -= 5.0 + wide(ui, "00/00", 12.0);
        let at = pos2(right, middle);
        text(
            ui,
            at,
            Align2::LEFT_CENTER,
            &date,
            bold_font(ui, 12.0),
            look.text,
            60.0,
        );
        let bar = Rect::from_x_y_ranges(
            place.right() + 11.0..=right - 11.0,
            middle - 13.0..=middle + 13.0,
        );
        seek_bar(ui, bar, replay);
    } else {
        let group = phrase(ui, "Users · UTC");
        let at = pos2(rect.left() + shape.plot + 10.0, middle);
        text(
            ui,
            at,
            Align2::LEFT_CENTER,
            group,
            font(ui, 12.0),
            look.muted,
            200.0,
        );
        let name = phrase(ui, super::sort_name(replay.sort));
        let long = wide(ui, name, 12.0) + 4.0 + 12.0;
        let place = Rect::from_min_max(
            pos2(rect.right() - long - 14.0, middle - 13.0),
            pos2(rect.right(), middle + 13.0),
        );
        let at = pos2(place.left() + 7.0, middle);
        text(
            ui,
            at,
            Align2::LEFT_CENTER,
            name,
            font(ui, 12.0),
            look.text,
            120.0,
        );
        let mark = Rect::from_center_size(pos2(place.right() - 13.0, middle), vec2(12.0, 12.0));
        icons::paint(ui.painter(), icons::EXCHANGE, mark, look.muted);
        let label = format!("{}: {name}", phrase(ui, "Sort by"));
        if press(ui, place, &label, 7.0, "sort") {
            replay.switch_sort();
        }
        if !ready {
            return;
        }
        let long = 14.0 + 5.0 + wide(ui, action, 12.0) + 14.0;
        let place = Rect::from_min_size(pos2(rect.left(), middle - 13.0), vec2(long, 26.0));
        ui.painter().rect_filled(place, 7, soft);
        let mark = Rect::from_center_size(pos2(place.left() + 14.0, middle), vec2(14.0, 14.0));
        icons::paint(ui.painter(), sign, mark, look.text);
        let at = pos2(place.left() + 26.0, middle);
        text(
            ui,
            at,
            Align2::LEFT_CENTER,
            action,
            font(ui, 12.0),
            look.text,
            120.0,
        );
        toggled = press(ui, place, action, 7.0, "play");
        days(
            ui,
            rect.with_max_x(rect.left() + shape.plot),
            long + 38.0,
            replay,
        );
    }
    if toggled && playing {
        replay.pause();
    } else if toggled {
        replay.play(now);
    }
}

/// How far a day is from the next one. The last lines lead to the names.
fn step(width: f32, last: usize) -> f32 {
    (width - (width * 0.18).min(46.0)) / last.max(1) as f32
}

/// The dates above the lines, and a flag with the day it stands at.
fn days(ui: &Ui, area: Rect, from: f32, replay: &Replay) {
    let look = Look::of(ui);
    let last = replay.last();
    let step = step(area.width(), last);
    let x = replay.position as f32 * step;
    let past = replay.position < last as f64;
    let tip = x.max(from);
    let every = (66.0 / step).ceil().max(1.0) as usize;
    let middle = area.center().y;
    for at in (1..=last).rev().step_by(every) {
        let place = at as f32 * step;
        if place <= from {
            break;
        }
        if past && (place - tip).abs() < 52.0 {
            continue;
        }
        let date = replay.frames[at].day.format("%m/%d").to_string();
        let at = pos2(area.left() + place, middle);
        text(
            ui,
            at,
            Align2::CENTER_CENTER,
            &date,
            font(ui, 12.0),
            look.muted,
            60.0,
        );
    }
    if past {
        let date = replay.date();
        let size = vec2(wide(ui, &date, 12.0) + 18.0, scaled(ui, 21.0));
        let at = pos2(area.left() + tip, middle);
        let flag = Align2::CENTER_CENTER.anchor_size(at, size);
        ui.painter().rect_filled(flag, 7, color(0xf6f9ff));
        let own = bold_font(ui, 12.0);
        let ink = color(0x101722);
        text(
            ui,
            flag.center(),
            Align2::CENTER_CENTER,
            &date,
            own,
            ink,
            60.0,
        );
    }
}

/// The bar of the main window. The arrow keys go one day on or back.
fn seek_bar(ui: &Ui, area: Rect, replay: &mut Replay) {
    let look = Look::of(ui);
    let last = replay.last() as f64;
    let bar = ui.interact(area, ui.scope_id().with("seek"), Sense::click_and_drag());
    let name = phrase(ui, "Rank trends");
    bar.widget_info(|| egui::WidgetInfo::slider(true, replay.position, name));
    if let Some(at) = bar.interact_pointer_pos() {
        replay.seek(f64::from((at.x - area.left()) / area.width()) * last);
    }
    keys(ui, &bar, replay);
    let part = (replay.position / last) as f32;
    let track = Rect::from_center_size(area.center(), vec2(area.width(), 3.0));
    ui.painter().rect_filled(track, 2, look.overlay(0.12));
    let at = track.left() + 4.5 + part * (track.width() - 9.0);
    ui.painter()
        .rect_filled(track.with_max_x(at), 2, look.accent);
    ui.painter()
        .circle_filled(pos2(at, area.center().y), 4.5, look.accent);
    super::ring(ui, area, 5.0, &bar);
}

fn keys(ui: &Ui, own: &Response, replay: &mut Replay) {
    if !own.has_focus() {
        return;
    }
    let filter = egui::EventFilter {
        horizontal_arrows: true,
        ..Default::default()
    };
    ui.memory_mut(|memory| memory.set_focus_lock_filter(own.id, filter));
    let pressed = |key| ui.input(|input| input.key_pressed(key));
    if pressed(egui::Key::ArrowLeft) {
        replay.seek(replay.position.ceil() - 1.0);
    }
    if pressed(egui::Key::ArrowRight) {
        replay.seek(replay.position.floor() + 1.0);
    }
}

impl Replay {
    /// Returns the person that was chosen.
    fn show(&mut self, ui: &mut Ui, words: &Words, me: Option<u64>, compact: bool) -> Option<Row> {
        let shape = Sizes::new(ui, ui.available_width());
        if self.width != shape.plot {
            self.width = shape.plot;
            let anchor = if self.started.is_some() {
                0
            } else {
                self.position as usize
            };
            self.find_stops(anchor);
        }
        self.follow(ui);
        header(ui, self, compact, true);
        let look = Look::of(ui);
        let size = vec2(ui.available_width(), self.people.len() as f32 * shape.pitch);
        let (all, _) = ui.allocate_exact_size(size, Sense::hover());
        let plot = all.with_max_x(all.left() + shape.plot);
        let last = self.last();
        let step = step(shape.plot, last);
        let scrub = ui.interact(plot, ui.scope_id().with("scrub"), Sense::click_and_drag());
        if let Some(at) = scrub.interact_pointer_pos() {
            self.seek(f64::from((at.x - plot.left()) / step));
        }
        if !compact {
            // Without a bar of its own, this is what the keyboard moves.
            let name = phrase(ui, "Rank trends");
            scrub.widget_info(|| egui::WidgetInfo::slider(true, self.position, name));
            keys(ui, &scrub, self);
            super::ring(ui, plot, 0.0, &scrub);
        }
        scrub.on_hover_cursor(CursorIcon::ResizeHorizontal);

        let time = if motion::allowed() {
            self.position
        } else {
            self.position.floor()
        };
        let place = around(&self.frames, &self.stops, time);
        let tracks: Vec<_> = (0..self.people.len())
            .map(|person| track(&self.frames, person, place))
            .collect();
        if time < last as f64 {
            let line = Stroke::new(1.0, Color32::from_rgba_unmultiplied(155, 174, 198, 128));
            let x = plot.left() + time as f32 * step;
            ui.painter().vline(x, plot.y_range(), line);
        }
        let mut order: Vec<_> = (0..self.people.len()).collect();
        // The own line stays in sight where others cross it.
        order.sort_by_key(|&person| Some(self.rows[self.people[person]].id) == me);
        for person in order {
            self.trace(
                ui,
                plot,
                person,
                tracks[person],
                (time, place),
                shape.pitch,
                me,
            );
        }

        let (mut chosen, mut focus) = (None, None);
        for (person, track) in tracks.iter().enumerate() {
            let Some(track) = track else { continue };
            let top = all.top() + track.slot as f32 * shape.pitch;
            let left = pos2(plot.right(), top);
            let rect = Rect::from_min_max(left, pos2(all.right(), top + shape.pitch));
            if !ui.clip_rect().intersects(rect) {
                continue;
            }
            let row = &self.rows[self.people[person]];
            let strength = covered(person, &tracks) as f32;
            if strength >= 0.5 {
                let id = ui.scope_id().with(("rank", row.id));
                let press = ui.interact(rect, id, Sense::click());
                let name = format!("#{} {}", track.from.rank, row.title());
                press.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                if press.hovered() || press.has_focus() {
                    focus = Some(person);
                    ui.painter().rect_filled(rect, 0, look.overlay(0.03));
                }
                super::ring(ui, rect, 5.0, &press);
                if press.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    chosen = Some(row.clone());
                }
            }
            let mut inside = ui.new_child(UiBuilder::new().max_rect(rect));
            inside.set_opacity(strength);
            let past = time < last as f64;
            self.label(&inside, rect, words, row, (track, place.2), &shape, past);
        }
        if chosen.is_some() {
            self.pause();
        }
        if self.focus != focus {
            self.focus = focus;
            ui.ctx().request_repaint();
        }
        chosen
    }

    #[allow(clippy::too_many_arguments)]
    fn label(
        &self,
        ui: &Ui,
        rect: Rect,
        words: &Words,
        row: &Row,
        (track, progress): (&Track, f64),
        shape: &Sizes,
        past: bool,
    ) {
        let look = Look::of(ui);
        let line = Stroke::new(1.0, look.line(0.13));
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 0.5, line);
        let middle = rect.center().y;
        let mut left = rect.left() + shape.side;
        let mut right = rect.right() - shape.side;
        let from = track.from.rank as f64;
        let to = track.to.map_or(from, |to| to.rank as f64);
        let rank = (from + (to - from) * ease(progress)).round() as u64;
        let size = if shape.small { 12.0 } else { 16.0 };
        text(
            ui,
            pos2(left + shape.rank / 2.0, middle),
            Align2::CENTER_CENTER,
            &rank.to_string(),
            bold_font(ui, size),
            rank_color(rank, look),
            shape.rank + 6.0,
        );
        left += shape.rank + shape.gap;
        face(ui, row, pos2(left + shape.face / 2.0, middle), shape.face);
        left += shape.face + shape.gap;
        let next = track.to;
        let tokens = amount(track.from.tokens, next.and_then(|to| to.tokens), progress);
        let cost = amount(track.from.cost, next.and_then(|to| to.cost), progress);
        let figures = [
            (
                Sort::Tokens,
                tokens.map(|own| words.short(own.round(), Sort::Tokens)),
            ),
            (Sort::Cost, cost.map(|own| words.cost(own))),
        ];
        let figure = |at, align, sort, own: &Option<String>, size| {
            let chosen = sort == self.sort;
            let (font, color) = match chosen {
                true => (bold_font(ui, size), look.text),
                false => (font(ui, size), look.muted),
            };
            let own = own.as_deref().unwrap_or("—");
            text(ui, at, align, own, font, color, shape.figure + 6.0);
        };
        if shape.stacked {
            for (sort, own) in &figures {
                let chosen = *sort == self.sort;
                let (align, size) = match chosen {
                    true => (Align2::RIGHT_BOTTOM, shape.size),
                    false => (Align2::RIGHT_TOP, 12.0),
                };
                figure(pos2(right, middle), align, *sort, own, size);
            }
            right -= shape.figure + shape.gap;
        } else {
            for (sort, own) in figures.iter().rev() {
                figure(
                    pos2(right, middle),
                    Align2::RIGHT_CENTER,
                    *sort,
                    own,
                    shape.size,
                );
                right -= shape.figure + shape.gap;
            }
        }
        if shape.mix > 0.0 {
            let width = rect.width() * shape.mix;
            if !past {
                // What the tools were on an earlier day isn't known.
                mix_bar(ui, row, pos2(right - width, middle), width, |share| {
                    tool_color(ui, share)
                });
            }
            right -= width + shape.gap;
        }
        let room = right - left;
        if shape.small {
            let name = font(ui, 14.0);
            let at = pos2(left, middle);
            text(
                ui,
                at,
                Align2::LEFT_CENTER,
                row.title(),
                name,
                look.text,
                room,
            );
            return;
        }
        let name = bold_font(ui, shape.size);
        let at = pos2(left, middle + 1.0);
        text(
            ui,
            at,
            Align2::LEFT_BOTTOM,
            row.title(),
            name,
            look.text,
            room,
        );
        let login = format!("@{}", row.login);
        let at = pos2(left, middle + 2.0);
        text(
            ui,
            at,
            Align2::LEFT_TOP,
            &login,
            font(ui, 12.0),
            look.muted,
            room,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn trace(
        &self,
        ui: &Ui,
        plot: Rect,
        person: usize,
        track: Option<Track>,
        (time, (_, next, _)): (f64, (usize, usize, f64)),
        pitch: f32,
        me: Option<u64>,
    ) {
        let row = &self.rows[self.people[person]];
        let own = Some(row.id) == me;
        let used = row.tools.first().map(|share| tool_color(ui, share));
        let color = match own {
            true => color(OWN),
            false => used.unwrap_or(color(COLORS[person % COLORS.len()])),
        };
        let hot = own || self.focus == Some(person);
        let step = step(plot.width(), self.last());
        let y = |slot: f64| plot.top() + (slot as f32 + 0.5) * pitch;
        let x = |day: f64| plot.left() + day as f32 * step;
        // It comes out of nothing at the left end.
        let fade = (plot.width() * 0.24).min(70.0);
        let paint = |points: Vec<egui::Pos2>, strength: f64| {
            if points.len() < 2 || strength <= 0.0 {
                return;
            }
            let left = plot.left();
            let line = |width: f32, strength: f64| {
                let tone = color.gamma_multiply(strength as f32);
                let stroke = PathStroke::new_uv(width, move |_, at| {
                    tone.gamma_multiply(((at.x - left) / fade).clamp(0.0, 1.0))
                });
                Shape::Path(PathShape {
                    points: points.clone(),
                    closed: false,
                    fill: Color32::TRANSPARENT,
                    stroke,
                })
            };
            if own && motion::allowed() {
                ui.painter().add(line(9.0, 0.18 * strength.min(1.0)));
            }
            ui.painter()
                .add(line(if hot { 3.0 } else { 1.8 }, strength));
        };
        let resting = match (hot, self.focus) {
            (true, _) => 1.0,
            (_, Some(_)) => 0.18,
            _ => 0.13,
        };
        let slot = track.map_or(0.0, |track| track.slot);
        let strength = match (track, hot || self.focus.is_some()) {
            (None, _) | (_, true) => resting,
            _ if slot < 3.5 => 0.8,
            _ => 0.5,
        };
        let opacity = track.map_or(1.0, |track| track.opacity);
        // Only the end fades away. The days before keep the strength they rest at.
        let fading = match track {
            Some(track) if track.enters => 0.0,
            _ => opacity,
        };
        let body = resting + (strength - resting) * fading;

        let mut points = Vec::new();
        let mut start = 0.0;
        for (at, &stop) in self.stops.iter().enumerate() {
            let point = self.frames[stop].points[person];
            let before = at.checked_sub(1).map(|at| self.stops[at]);
            let from = before.and_then(|day| Some((day, self.frames[day].points[person]?)));
            let follows = stop > 0 && self.frames[stop].follows(&self.frames[stop - 1]);
            match (point, from) {
                (Some(point), Some((day, from))) if follows => {
                    let end = time.min(stop as f64);
                    let shift = point.slot as f64 - from.slot as f64;
                    let long = (stop - day) as f64;
                    let mut along = day as f64;
                    while along < end {
                        along = (along + 0.125).min(end);
                        let slot = from.slot as f64 + shift * ease((along - day as f64) / long);
                        points.push(pos2(x(along), y(slot)));
                    }
                }
                (Some(point), _) if stop as f64 <= time => {
                    paint(std::mem::take(&mut points), body);
                    start = stop as f64;
                    points.push(pos2(x(start), y(point.slot as f64)));
                }
                _ => {}
            }
            if stop as f64 >= time {
                break;
            }
        }
        let end = pos2(plot.right() - 4.0, y(slot));
        let Some(track) = track else {
            paint(points, body);
            return;
        };
        if track.opacity < 1.0 {
            let from = points.last().copied();
            paint(points, body);
            let from = match track.enters {
                true => pos2(x(next as f64), end.y),
                false => from.unwrap_or(end),
            };
            paint(vec![from, end], strength * opacity);
        } else {
            points.push(end);
            paint(points, strength);
        }
        let bright = if hot || self.focus.is_none() {
            1.0
        } else {
            0.4
        };
        let tone = color.gamma_multiply(bright * opacity as f32);
        ui.painter().circle_filled(end, 3.0, tone);
        if row.live && self.started.is_some() && time > start {
            self.spark(ui, person, (time, start), &x, &y, bright * opacity as f32);
        }
    }

    /// A light that runs along the line of somebody who works right now.
    fn spark(
        &self,
        ui: &Ui,
        person: usize,
        (time, start): (f64, f64),
        x: &impl Fn(f64) -> f32,
        y: &impl Fn(f64) -> f32,
        strength: f32,
    ) {
        let now = ui.input(|input| input.time);
        let turn = (now / 2.6 + person as f64 * 0.618).fract();
        let day = time - (time - start) * 0.28 * (1.0 - turn);
        let Some(next) = self.stops.iter().position(|&stop| stop as f64 >= day) else {
            return;
        };
        let Some(before) = next.checked_sub(1) else {
            return;
        };
        let (from, to) = (self.stops[before], self.stops[next]);
        let point = |day: usize| self.frames[day].points[person];
        let (Some(a), Some(b)) = (point(from), point(to)) else {
            return;
        };
        let part = ease((day - from as f64) / (to - from) as f64);
        let slot = a.slot as f64 + (b.slot as f64 - a.slot as f64) * part;
        let center = pos2(x(day), y(slot));
        let light = strength * (PI * turn).sin() as f32;
        for (size, part) in [(7.0, 0.08), (5.0, 0.14), (3.2, 0.24), (1.6, 0.7)] {
            let white = Color32::WHITE.gamma_multiply(light * part);
            ui.painter().circle_filled(center, size, white);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::service::Ranked;
    use super::*;

    fn day(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, day).unwrap()
    }

    fn past(id: u64, ranks: &[(u32, u64)]) -> Past {
        let ranked = |&(own, rank): &(u32, u64)| Ranked {
            day: day(own),
            rank,
            tokens: Some(f64::from(own) * 100.0),
            cost: None,
        };
        Past {
            id,
            live: false,
            history: ranks.iter().map(ranked).collect(),
        }
    }

    #[test]
    fn places_count_only_the_people_of_the_replay() {
        let [a, b, c] = [
            past(1, &[(1, 4), (2, 9), (3, 2)]),
            past(2, &[(1, 7), (2, 3), (3, 5)]),
            past(3, &[(3, 1)]),
        ];
        let frames = timeline(&[&a, &b, &c]);
        let slots = |frame: &Frame| -> Vec<_> {
            let points = frame.points.iter();
            points
                .map(|own| own.map(|own| (own.rank, own.slot)))
                .collect()
        };
        assert_eq!(slots(&frames[0]), [Some((4, 0)), Some((7, 1)), None]);
        assert_eq!(slots(&frames[1]), [Some((9, 1)), Some((3, 0)), None]);
        assert_eq!(
            slots(&frames[2]),
            [Some((2, 1)), Some((5, 2)), Some((1, 0))]
        );
    }

    #[test]
    fn a_narrow_chart_leaves_days_out_but_keeps_breaks_and_the_own_day() {
        let whole: Vec<_> = (1..=14).map(|day| (day, 1)).collect();
        let whole = past(1, &whole);
        let frames = timeline(&[&whole]);
        assert_eq!(stops(&frames, 700.0, 0), (0..14).collect::<Vec<_>>());
        assert_eq!(stops(&frames, 100.0, 0), [0, 1, 5, 9, 13]);
        assert_eq!(stops(&frames, 100.0, 7), [0, 1, 5, 7, 9, 13]);
        // Without the 6th, both sides of the gap stay.
        let broken: Vec<_> = (1..=14)
            .filter(|day| *day != 6)
            .map(|day| (day, 1))
            .collect();
        let broken = past(1, &broken);
        let frames = timeline(&[&broken]);
        let found = stops(&frames, 100.0, 0);
        assert!(found.contains(&4) && found.contains(&5));
        assert_eq!(around(&frames, &found, 4.5), (4, 5, 0.0));
    }

    #[test]
    fn rows_glide_between_days_and_newcomers_fade_in() {
        let a = past(1, &[(1, 1), (2, 2)]);
        let b = past(2, &[(1, 2), (2, 1)]);
        let c = past(3, &[(2, 3)]);
        let frames = timeline(&[&a, &b, &c]);
        let at = |time| -> Vec<_> {
            let place = around(&frames, &[0, 1], time);
            (0..3).map(|person| track(&frames, person, place)).collect()
        };
        let slot = |own: Option<Track>| own.map(|own| own.slot);
        assert_eq!(
            at(0.0).into_iter().map(slot).collect::<Vec<_>>(),
            [Some(0.0), Some(1.0), None]
        );
        let middle = at(0.5);
        assert!((middle[0].unwrap().slot - 0.5).abs() < 1e-9);
        // The one that rises stands in front of the one that falls.
        assert_eq!((covered(0, &middle), covered(1, &middle)), (0.0, 1.0));
        assert!(middle[2].is_none());
        let late = at(0.75)[2].unwrap();
        assert!(late.enters && late.opacity > 0.4 && late.opacity < 0.6);
        assert_eq!(at(1.0)[2].unwrap().opacity, 1.0);
        assert_eq!(amount(Some(100.0), Some(200.0), 0.25), Some(125.0));
        assert_eq!(amount(Some(100.0), None, 0.25), Some(100.0));
        assert_eq!(amount(None, Some(200.0), 0.25), None);
    }

    #[test]
    fn it_plays_once_by_itself_and_a_seek_stops_it() {
        let a = past(1, &[(1, 1), (2, 2), (3, 1)]);
        let row = Row {
            id: 1,
            ..Row::default()
        };
        let mut replay = Replay::new(vec![row], Span::Month, Sort::Tokens);
        replay.take(&[a]);
        replay.width = 300.0;
        assert_eq!((replay.last(), replay.position), (2, 2.0));
        replay.play(10.0);
        assert_eq!((replay.position, replay.started), (0.0, Some(10.0)));
        replay.seek(1.4);
        assert_eq!((replay.position, replay.started), (1.0, None));
        assert_eq!(replay.date(), "12/02");
        // It goes on from the day where it stands.
        replay.play(20.0);
        assert_eq!(replay.started, Some(20.0 - SECONDS / 2.0));
        replay.seek(9.0);
        assert_eq!(replay.position, 2.0);
        // Another order asks again and starts over.
        replay.switch_sort();
        assert!(matches!(replay.ask(), Ask::Replay(Span::Month, Sort::Cost, ids) if ids == [1]));
    }
}
