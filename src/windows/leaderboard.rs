//! The community leaderboard of Token Monitor, only to look at: the ranking, a person's page, a
//! search and the people somebody follows. It is off until its view is turned on, asks only while
//! it is on screen, and sends nothing about the usage on this computer.

mod person;
mod replay;
mod service;
mod wide;

use super::date_control::TabBar;
use super::search_field::SearchField;
use super::{appearance::Palette, currency, dashboard_drawer::text, detail_tokens, motion};
use crate::desktop_locale::{self, Language, Text, fill, phrase};
use crate::desktop_look::{Look, bold_font, display, font, icons, rows, scaled};
use crate::profile_json;
use crate::scanner_report::Tool;
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Mesh, Pos2, Rect, Response, RichText, Sense, Stroke,
    StrokeKind, Ui, pos2, vec2,
};
use person::Open;
use serde::{Deserialize, Serialize};
use service::{Ask, BLOCK, Board, Client, FRESH, Failure, REFRESH, Row, Sort, Span};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What the page is and whom it asks.
pub(super) const NOTE: &str = "Reads the community leaderboard of Token Monitor from leaderboard.javis-ai.com, with pictures from GitHub. Nothing about your usage is sent.";
const MOST_FOLLOWED: usize = 200;
const ROW: f32 = 44.0;
const FACE: f32 = 24.0;
const GAP: f32 = 9.0;
const TREND: egui::Vec2 = vec2(44.0, 16.0);
/// The highlight of a row reaches past its text on both sides.
const REACH: f32 = 8.0;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Scope {
    #[default]
    All,
    Near,
    Following,
}

const SCOPES: [(Scope, &str); 3] = [
    (Scope::All, "Everyone"),
    (Scope::Near, "Near you"),
    (Scope::Following, "Following"),
];

impl Scope {
    /// Why its list has no rows.
    fn nobody(self) -> &'static str {
        match self {
            Self::All => "Nobody is ranked here yet.",
            Self::Near => "This account is not ranked here.",
            Self::Following => "People you follow appear here.",
        }
    }
}

/// What stays between two starts. It never leaves this computer.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct Saved {
    /// The GitHub account that somebody said is theirs.
    me: Option<u64>,
    following: Vec<u64>,
}

fn load(path: &Path) -> std::io::Result<Saved> {
    let mut saved: Saved = profile_json::read(path)?;
    saved.following.retain(|id| *id > 0);
    saved.following.dedup();
    saved.following.truncate(MOST_FOLLOWED);
    Ok(saved)
}

pub(super) struct Leaderboard {
    client: Client,
    path: PathBuf,
    saved: Saved,
    unreadable: bool,
    error: Option<&'static str>,
    view: View,
    /// What the Dashboard shows. It takes the place of `view` while that one is drawn.
    other: View,
}

/// What one window shows.
struct View {
    span: Span,
    sort: Sort,
    scope: Scope,
    search: SearchField,
    open: Option<Open>,
    replay: Option<replay::Replay>,
    /// The places on screen in the last frame.
    places: Range<usize>,
    /// The last frame that drew the page.
    frame: u64,
    /// Whether something else is on screen than in the frame before.
    fresh: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            span: Span::default(),
            sort: Sort::default(),
            scope: Scope::default(),
            search: SearchField::default(),
            open: None,
            replay: None,
            places: 0..0,
            frame: 0,
            fresh: true,
        }
    }
}

/// What a press in the list did.
enum Press {
    Person(Row),
    Retry(Ask),
}

impl Leaderboard {
    pub(super) fn open(root: &Path) -> Self {
        let path = root.join("leaderboard.json");
        let (saved, unreadable) = match load(&path) {
            Ok(saved) => (saved, false),
            Err(_) => (Saved::default(), true),
        };
        Self {
            client: Client::default(),
            path,
            saved,
            unreadable,
            error: None,
            view: View::default(),
            other: View::default(),
        }
    }

    /// Whether a person is on screen instead of the ranking.
    pub(super) fn shows_person(&self) -> bool {
        self.view.open.is_some()
    }

    /// Asks for what is on screen again.
    pub(super) fn refresh(&mut self) {
        self.view.fresh = true;
        self.other.fresh = true;
    }

    pub(super) fn tabs(language: Language) -> TabBar<Span> {
        TabBar::new(
            Span::EVERY
                .into_iter()
                .zip(span_names(language))
                .map(|(span, (label, title))| (span, label.to_uppercase(), title.to_owned())),
        )
    }

    pub(super) fn choose_span(&mut self, ui: &mut Ui, tabs: &TabBar<Span>) {
        let before = self.view.span;
        tabs.show(ui, &mut self.view.span, |_, _| ());
        self.changed(self.view.span != before);
    }

    /// Another list takes the place of the replay.
    fn changed(&mut self, changed: bool) {
        if changed {
            self.view.fresh = true;
            self.view.replay = None;
        }
    }

    fn save(&mut self, change: impl FnOnce(&mut Saved)) {
        let mut next = self.saved.clone();
        change(&mut next);
        match profile_json::save(&self.path, &next, &mut self.unreadable, load) {
            Ok(saved) => {
                let (loaded, message) = saved.outcome();
                self.saved = loaded.unwrap_or(next);
                self.error = message;
            }
            Err(_) => self.error = Some("Could not save this choice."),
        }
        self.client.forget_followed();
        for view in [&mut self.view, &mut self.other] {
            if self.saved.me.is_none() && view.scope == Scope::Near {
                view.scope = Scope::All;
            }
            view.fresh = true;
        }
    }

    /// Takes the answers that came and says how old those may be that this frame shows.
    fn begin(&mut self, ui: &Ui) -> Duration {
        let frame = ui.ctx().cumulative_frame_nr();
        let back = frame > self.view.frame + 1;
        self.view.frame = frame;
        self.client.poll(ui.ctx());
        if std::mem::take(&mut self.view.fresh) || back {
            FRESH
        } else {
            REFRESH
        }
    }

    fn near_ask(&self) -> Option<Ask> {
        Some(Ask::Near(self.view.span, self.view.sort, self.saved.me?))
    }

    fn mine(&self) -> Option<&Row> {
        let me = self.saved.me?;
        let near = self.client.near(self.view.span, self.view.sort)?;
        near.iter().find(|row| row.id == me)
    }

    /// What stands above the list: how many people there are, or somebody's own rank.
    fn headline_title(&self) -> Title {
        let board = self.client.board(self.view.span, self.view.sort);
        let totals = board.map(|board| (board.people as u64, board.tokens, board.cost));
        let mine = self.mine().cloned();
        Title {
            own: self.saved.me.is_some(),
            totals,
            distance: mine.as_ref().and_then(|mine| self.distance(mine)),
            mine,
        }
    }

    pub(super) fn headline(&mut self, ui: &mut Ui, currency: currency::Display) {
        if self.view.open.is_some() {
            return;
        }
        let words = Words::new(ui, currency, self.view.sort);
        let title = self.headline_title();
        let frame = egui::Frame::new().inner_margin(egui::Margin::symmetric(2, 0));
        frame.show(ui, |ui| {
            let rect = title.show(ui, &words, RISE);
            let button = rect.with_min_x(rect.right() - 28.0);
            let button = egui::UiBuilder::new().max_rect(button.expand2(vec2(0.0, 4.5)));
            ui.scope_builder(button, |ui| {
                self.view.search.button(ui, phrase(ui, "Find a person"));
            });
            ui.add_space(12.0);
        });
    }

    /// How far it is to the place above, or for first place to the one below.
    fn distance(&self, mine: &Row) -> Option<(f64, &'static str, u64)> {
        let near = self.client.near(self.view.span, self.view.sort)?;
        let place = if mine.rank > 1 { mine.rank - 1 } else { 2 };
        let rival = near.iter().find(|row| row.rank == place)?;
        let value = (rival.value(self.view.sort) - mine.value(self.view.sort)).abs();
        let words = match mine.rank {
            1 => "{value} ahead of #{rank}",
            _ => "{value} to #{rank}",
        };
        Some((value, words, rival.rank))
    }

    pub(super) fn page(&mut self, ui: &mut Ui, currency: currency::Display) {
        let age = self.begin(ui);
        let words = Words::new(ui, currency, self.view.sort);
        if self.view.open.is_some() {
            self.person_ui(ui, &words, age);
            return;
        }
        if self.view.search.open {
            let hint = phrase(ui, "GitHub name");
            if self.view.search.input(ui, hint, "leaderboard-search") {
                self.client.found = None;
            }
        }
        if let Some(error) = self.error {
            rows::note(ui, error);
        }
        let query = self.view.search.query.trim().to_lowercase();
        let press = if self.view.search.open && !query.is_empty() {
            self.found(ui, &words, query)
        } else {
            self.tools(ui);
            if self.view.replay.is_some() {
                let scroll = super::page_scroll().id_salt("rank-replay");
                let scroll = scroll.auto_shrink([false, false]);
                scroll.show(ui, |ui| self.replay_ui(ui, &words, true)).inner
            } else {
                self.ranking(ui, &words, age)
            }
        };
        match press {
            Some(Press::Person(row)) => self.show(ui, row),
            Some(Press::Retry(ask)) => {
                self.client.retry(&ask);
                self.view.fresh = true;
                ui.ctx().request_repaint();
            }
            None => (),
        }
    }

    fn show(&mut self, ui: &Ui, row: Row) {
        self.view.open = Some(Open::new(row, self.view.span));
        self.view.fresh = true;
        ui.ctx().request_repaint();
    }

    /// Whose places the list shows, and what they are ranked by.
    fn tools(&mut self, ui: &mut Ui) {
        let look = Look::of(ui);
        let before = (self.view.scope, self.view.sort);
        let near = self.saved.me.is_some();
        let scopes = SCOPES
            .into_iter()
            .filter(|(scope, _)| near || *scope != Scope::Near);
        let wide = |ui: &Ui, name| {
            let name = phrase(ui, name).to_owned();
            let text = ui.painter().layout_no_wrap(name, font(ui, 12.0), look.text);
            text.size().x
        };
        // The buttons go below the tabs where both don't fit beside each other.
        let tabs: f32 = scopes.clone().map(|(_, name)| wide(ui, name) + 16.0).sum();
        let trends = if self.replay_rows().is_empty() {
            0.0
        } else {
            wide(ui, "Trends") + 45.0
        };
        let sorts = Sort::ALL.map(|sort| wide(ui, sort_name(sort)));
        let sort = sorts.into_iter().fold(0.0, f32::max) + 24.0;
        let apart = tabs + trends + sort > ui.available_width();
        let gap = std::mem::take(&mut ui.spacing_mut().item_spacing.x);
        let mut row = ui.horizontal(|ui| {
            for (scope, name) in scopes {
                if scope_tab(ui, phrase(ui, name), self.view.scope == scope).clicked() {
                    self.view.scope = scope;
                }
            }
            if !apart {
                self.actions(ui);
            }
        });
        if apart {
            ui.add_space(4.0 - ui.spacing().item_spacing.y);
            row = ui.horizontal(|ui| self.actions(ui));
        }
        ui.spacing_mut().item_spacing.x = gap;
        self.changed(before != (self.view.scope, self.view.sort));
        let line = row.response.rect.bottom() + 5.5;
        ui.painter().hline(
            ui.max_rect().x_range(),
            line,
            Stroke::new(1.0, look.line(0.06)),
        );
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(6.0);
    }

    /// At the right end: the replay and what the list is ranked by.
    fn actions(&mut self, ui: &mut Ui) {
        let right = egui::Layout::right_to_left(egui::Align::Center);
        ui.with_layout(right, |ui| {
            let replay = self.view.replay.as_ref().map(replay::Replay::sort);
            let name = phrase(ui, sort_name(replay.unwrap_or(self.view.sort)));
            let label = format!("{}: {name}", phrase(ui, "Sort by"));
            let sort = sort_button(ui, name, &label).on_hover_text(label);
            if sort.clicked() {
                match &mut self.view.replay {
                    Some(replay) => replay.switch_sort(),
                    None => self.view.sort = self.view.sort.other(),
                }
            }
            if !self.replay_rows().is_empty() {
                let line = Stroke::new(1.0, Look::of(ui).overlay(0.14));
                let middle = sort.rect.center().y;
                let x = sort.rect.left() - 4.0;
                ui.painter().vline(x, middle - 6.0..=middle + 6.0, line);
                ui.add_space(10.0);
            }
            self.replay_button(ui, "Trends", false);
        });
    }

    fn ranking(&mut self, ui: &mut Ui, words: &Words, age: Duration) -> Option<Press> {
        let (span, sort, ctx) = (self.view.span, self.view.sort, ui.ctx().clone());
        if let Some(ask) = self.near_ask() {
            self.client.want(&ctx, ask, age);
        }
        let height = scaled(ui, ROW).max(ROW);
        let mine = self
            .mine()
            .filter(|_| self.view.scope != Scope::Near)
            .cloned();
        let ask = match self.view.scope {
            Scope::All => {
                let first = self.view.places.start / BLOCK * BLOCK;
                for offset in (first..self.view.places.end.max(first + 1)).step_by(BLOCK) {
                    self.client.want(&ctx, Ask::Block(span, sort, offset), age);
                }
                Ask::Block(span, sort, first)
            }
            Scope::Near => self.near_ask()?,
            Scope::Following => {
                let ask = Ask::People(span, sort, self.saved.following.clone());
                if !self.saved.following.is_empty() {
                    self.client.want(&ctx, ask.clone(), age);
                }
                ask
            }
        };
        let failed = self.client.failure(&ask) == Some(Failure::Connection);
        let list = match self.view.scope {
            Scope::All => self.client.board(span, sort).map(|board| board.people),
            Scope::Near => self.client.near(span, sort).map(<[Row]>::len),
            Scope::Following if self.saved.following.is_empty() => Some(0),
            Scope::Following => self.client.followed(span, sort).map(<[Row]>::len),
        };
        let mut press = None;
        if failed && list.is_none() {
            ui.add_space(28.0);
            return unreachable(ui).then_some(Press::Retry(ask));
        }
        if list == Some(0) {
            empty(ui, phrase(ui, self.view.scope.nobody()));
            return None;
        }
        let row = |place: usize| match self.view.scope {
            Scope::All => self.client.board(span, sort)?.row(place),
            Scope::Near => self.client.near(span, sort)?.get(place),
            Scope::Following => self.client.followed(span, sort)?.get(place),
        };
        let count = list.unwrap_or(9);
        let area = ui.available_rect_before_wrap();
        let foot = if failed { scaled(ui, 52.0) } else { 0.0 };
        let pin = height + 6.0;
        let on_screen = |places: &Range<usize>, mine: &Row| match self.view.scope {
            Scope::All => places.contains(&(mine.rank.saturating_sub(1) as usize)),
            _ => places
                .clone()
                .any(|place| row(place).is_some_and(|row| row.id == mine.id)),
        };
        // The places that fit above the pinned row, so that it doesn't jump in and out.
        let pinned = mine
            .as_ref()
            .filter(|mine| !on_screen(&self.view.places, mine));
        let room = area.height() - foot - if pinned.is_some() { pin } else { 0.0 };
        let mut places = 0..0;
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut columns = Columns::new(ui, span.has_trend());
        super::page_scroll()
            .id_salt(("leaderboard", self.view.scope as u8))
            .max_height(room.max(height))
            .min_scrolled_height(room.max(height))
            .auto_shrink([false, false])
            .show_rows(ui, height, count, |ui, range| {
                let top = ui.max_rect().top();
                let clip = ui.clip_rect();
                let bottom = area.bottom() - foot - pin;
                let seen = |place: &usize| {
                    let y = top + (place - range.start) as f32 * height;
                    y + height * 0.5 > clip.top() && y + height * 0.5 < bottom
                };
                let first = range.clone().find(seen).unwrap_or(range.start);
                let last = range.clone().rfind(seen).unwrap_or(first);
                places = first..last + 1;
                for place in range.clone() {
                    columns.fit(ui, words, row(place), place);
                }
                for place in range {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
                    match row(place) {
                        Some(row) => {
                            let me = Some(row.id) == self.saved.me;
                            if person_row(ui, rect, words, row, &columns, me).clicked() {
                                press = Some(Press::Person(row.clone()));
                            }
                        }
                        None => ghost_row(ui, rect, place, &columns),
                    }
                }
            });
        if let Some(mine) = pinned {
            ui.add_space(6.0);
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
            columns.fit(ui, words, Some(mine), 0);
            if person_row(ui, rect, words, mine, &columns, true).clicked() {
                press = Some(Press::Person(mine.clone()));
            }
        }
        if failed && unreachable(ui) {
            press = Some(Press::Retry(ask));
        }
        let faces: Vec<_> = places
            .clone()
            .filter_map(row)
            .chain(mine.as_ref())
            .map(|row| row.id)
            .collect();
        if places != self.view.places {
            self.view.places = places;
            ctx.request_repaint();
        }
        self.want_faces(ui, faces);
        press
    }

    fn want_faces(&mut self, ui: &Ui, faces: impl IntoIterator<Item = u64>) {
        for id in faces {
            match self.client.face(id) {
                // The rows are drawn without the client.
                Some(face) => {
                    let face = face.id();
                    ui.data_mut(|data| data.insert_temp(face_id(id), face));
                }
                None => {
                    ui.data_mut(|data| data.remove::<egui::TextureId>(face_id(id)));
                    self.client.want(ui.ctx(), Ask::Face(id), REFRESH);
                }
            }
        }
    }

    /// Asks for the people whose name begins like this, unless they are known.
    fn look_for(&mut self, ui: &Ui, query: &str) {
        let shown = self.client.found.as_ref();
        if shown.is_some_and(|(text, _)| text == query) {
            return;
        }
        // Not for each letter, but once somebody stops typing.
        let id = egui::Id::unique("leaderboard-typed");
        let now = ui.input(|input| input.time);
        let typed: Option<(String, f64)> = ui.data(|data| data.get_temp(id));
        let since = typed.filter(|(text, _)| text == query).map(|(_, at)| at);
        if since.is_none() {
            ui.data_mut(|data| data.insert_temp(id, (query.to_owned(), now)));
        }
        let left = 0.35 - (now - since.unwrap_or(now));
        if left > 0.0 {
            let left = Duration::from_secs_f64(left);
            ui.ctx().request_repaint_after(left);
        } else {
            let ask = Ask::Search(query.to_owned());
            self.client.want(ui.ctx(), ask, Duration::ZERO);
        }
    }

    /// The people whose name begins like this.
    fn found(&mut self, ui: &mut Ui, words: &Words, query: String) -> Option<Press> {
        self.look_for(ui, &query);
        let ask = Ask::Search(query);
        if self.client.failure(&ask) == Some(Failure::Connection) {
            ui.add_space(28.0);
            return unreachable(ui).then_some(Press::Retry(ask));
        }
        let (_, people) = self.client.found.as_ref()?;
        if people.is_empty() {
            empty(ui, phrase(ui, "Nobody was found."));
            return None;
        }
        let height = scaled(ui, ROW).max(ROW);
        let faces: Vec<_> = people.iter().map(|row| row.id).collect();
        let mut press = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        super::page_scroll()
            .id_salt("leaderboard-found")
            .show(ui, |ui| {
                let columns = Columns::default();
                for row in people {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
                    let me = Some(row.id) == self.saved.me;
                    let press_row = person_row(ui, rect, words, row, &columns, me);
                    if press_row.clicked() {
                        press = Some(Press::Person(row.clone()));
                    }
                }
            });
        self.want_faces(ui, faces);
        press
    }
}

/// The largest line beside a rank.
const RISE: [f32; 2] = [200.0, 48.0];

struct Title {
    /// Whether somebody said which account is theirs.
    own: bool,
    /// The people of the ranking, their tokens and their cost.
    totals: Option<(u64, u64, f64)>,
    mine: Option<Row>,
    /// How far it is to somebody, in words for that, and their rank.
    distance: Option<(f64, &'static str, u64)>,
}

impl Title {
    /// Returns where the line below the number is.
    fn show(&self, ui: &mut Ui, words: &Words, rise: [f32; 2]) -> Rect {
        let look = Look::of(ui);
        ui.style_mut().interaction.selectable_labels = false;
        ui.spacing_mut().item_spacing.y = 0.0;
        let people = self.totals.map(|(people, ..)| people);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let title = if self.own { "My rank" } else { "Users" };
            let title = phrase(ui, title).to_uppercase();
            ui.label(RichText::new(title).color(look.muted));
            if let Some(mine) = &self.mine {
                let size = egui::TextStyle::Body.resolve(ui.style()).size;
                moved(ui, mine.moved, size);
            }
        });
        ui.add_space(6.5);
        let line = if self.own {
            let place = self.mine.as_ref().map(|row| (row.rank, people));
            let ranks = self.mine.as_ref().map_or(&[][..], |row| &row.trend);
            standing(ui, words.language, place, ranks, rise);
            self.distance.map(|(value, text, rank)| {
                let value = words.short(value, words.sort);
                fill(ui, text, &[("value", &value), ("rank", &rank)])
            })
        } else {
            let place = people.map(|people| (people, None));
            standing(ui, words.language, place, &[], rise);
            self.totals.map(|(people, tokens, cost)| match people {
                0 => phrase(ui, "Nobody is ranked here yet.").to_owned(),
                _ => {
                    let tokens = words.short(tokens as f64, Sort::Tokens);
                    let cost = words.short(cost, Sort::Cost);
                    let gaps: [(&str, &dyn std::fmt::Display); 2] =
                        [("tokens", &tokens), ("cost", &cost)];
                    fill(ui, "{tokens} tokens · {cost}", &gaps)
                }
            })
        };
        ui.add_space(6.0);
        let size = vec2(ui.available_width(), 19.0);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        if let Some(line) = line {
            let (at, width) = (rect.left_center(), rect.width() - 34.0);
            let color = look.readable();
            text(
                ui,
                at,
                Align2::LEFT_CENTER,
                &line,
                font(ui, 12.0),
                color,
                width,
            );
        }
        rect
    }
}

/// What each period is called, short and in full.
fn span_names(language: Language) -> [(String, &'static str); 4] {
    [
        (language.text(Text::Day), "Today"),
        (language.phrase("Week"), "This week"),
        (language.text(Text::Month), "This month"),
        (language.text(Text::Total), "All time"),
    ]
    .map(|(short, name)| (short.to_owned(), language.phrase(name)))
}

fn sort_name(sort: Sort) -> &'static str {
    match sort {
        Sort::Tokens => "Tokens",
        Sort::Cost => "Cost",
    }
}

/// How the page writes its numbers.
struct Words {
    language: Language,
    currency: currency::Display,
    compact: crate::desktop_ui::Compact,
    sort: Sort,
}

impl Words {
    fn new(ui: &Ui, currency: currency::Display, sort: Sort) -> Self {
        Self {
            language: desktop_locale::language(ui),
            currency,
            compact: detail_tokens::compact(ui.ctx()),
            sort,
        }
    }

    fn tokens(&self, tokens: u64) -> String {
        self.language.count(tokens)
    }

    /// Whole from a hundred on, so that close amounts differ and small ones keep their cents.
    fn cost(&self, usd: f64) -> String {
        self.currency.ranked_cost(self.language, usd)
    }

    fn short(&self, value: f64, sort: Sort) -> String {
        match sort {
            Sort::Tokens => self.compact.count(value as u64),
            Sort::Cost => self.currency.short_total(value, self.compact),
        }
    }

    /// What people are ranked by, then the other one.
    fn figures(&self, row: &Row) -> [String; 2] {
        let figures = [self.tokens(row.tokens), self.cost(row.cost)];
        match self.sort {
            Sort::Tokens => figures,
            Sort::Cost => {
                let [tokens, cost] = figures;
                [cost, tokens]
            }
        }
    }
}

fn scope_tab(ui: &mut Ui, name: &str, chosen: bool) -> Response {
    let look = Look::of(ui);
    let label = egui::WidgetText::from(RichText::new(name).font(font(ui, 12.0)));
    let extend = Some(egui::TextWrapMode::Extend);
    let label = label.into_galley(ui, extend, f32::INFINITY, egui::TextStyle::Body);
    let size = vec2(label.size().x + 16.0, 28.0);
    let (rect, tab) = ui.allocate_exact_size(size, Sense::click());
    tab.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), chosen, name)
    });
    if chosen {
        ui.painter().rect_filled(rect, 7, look.overlay(0.08));
    }
    ring(ui, rect, 7.0, &tab);
    let lit = chosen || tab.hovered() || tab.has_focus();
    let color = if lit { look.text } else { look.muted };
    let at = rect.center() - label.size() / 2.0;
    ui.painter()
        .galley_with_override_text_color(at, label, color);
    tab
}

/// Names what the list is ranked by, with two arrows at the end.
fn sort_button(ui: &mut Ui, name: &str, label: &str) -> Response {
    let look = Look::of(ui);
    let text = ui
        .painter()
        .layout_no_wrap(name.to_owned(), font(ui, 12.0), look.text);
    let size = vec2((text.size().x + 24.0).max(66.0), 28.0);
    let (rect, button) = ui.allocate_exact_size(size, Sense::click());
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    ring(ui, rect, 7.0, &button);
    let lit = button.hovered() || button.has_focus();
    let color = if lit { look.text } else { look.muted };
    let icon = Rect::from_center_size(rect.right_center() - vec2(6.0, 0.0), vec2(12.0, 12.0));
    icons::paint(ui.painter(), icons::BOTH_WAYS, icon, color);
    let at = icon.left_center() - vec2(5.0 + text.size().x, text.size().y / 2.0);
    ui.painter()
        .galley_with_override_text_color(at, text, color);
    button
}

fn ring(ui: &Ui, rect: Rect, corner: f32, response: &Response) {
    if response.has_focus() {
        let line = Stroke::new(1.5, Look::of(ui).accent);
        ui.painter()
            .rect_stroke(rect, corner, line, StrokeKind::Inside);
    }
}

fn link(ui: &mut Ui, name: &str, enabled: bool) -> Response {
    let look = Look::of(ui);
    let label = egui::WidgetText::from(RichText::new(name).font(font(ui, 12.0)));
    let extend = Some(egui::TextWrapMode::Extend);
    let label = label.into_galley(ui, extend, f32::INFINITY, egui::TextStyle::Body);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, link) = ui.allocate_exact_size(label.size() + vec2(0.0, 8.0), sense);
    link.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    ring(ui, rect.expand2(vec2(3.0, 0.0)), 5.0, &link);
    let lit = enabled && (link.hovered() || link.has_focus());
    let color = if lit { look.text } else { look.readable() };
    let at = rect.left_top() + vec2(0.0, 4.0);
    ui.painter()
        .galley_with_override_text_color(at, label, color);
    link
}

fn empty(ui: &mut Ui, reason: &str) {
    ui.add_space(28.0);
    centered(ui, reason);
}

fn centered(ui: &mut Ui, reason: &str) {
    let color = Look::of(ui).muted;
    let reason = RichText::new(reason).font(font(ui, 12.0)).color(color);
    ui.vertical_centered(|ui| ui.add(egui::Label::new(reason).wrap()));
}

/// Says that there is no answer. Returns whether to try again.
fn unreachable(ui: &mut Ui) -> bool {
    centered(
        ui,
        phrase(ui, "Cannot reach the leaderboard. It will try again."),
    );
    ui.add_space(4.0);
    ui.vertical_centered(|ui| ui.button(phrase(ui, "Try again")).clicked())
        .inner
}

/// How many places somebody went up or down.
fn moved(ui: &mut Ui, places: i64, size: f32) {
    if places == 0 {
        return;
    }
    let (sign, color) = if places > 0 {
        ("▲", Look::of(ui).success)
    } else {
        ("▼", Palette::workspace(ui).error)
    };
    let family = egui::TextStyle::Body.resolve(ui.style()).family;
    let text = format!("{sign}{}", places.unsigned_abs());
    ui.label(
        RichText::new(text)
            .font(FontId::new(size, family))
            .color(color),
    );
}

/// A large number, of how many, and how the rank went.
fn standing(
    ui: &mut Ui,
    language: Language,
    place: Option<(u64, Option<u64>)>,
    ranks: &[u64],
    line: [f32; 2],
) {
    let look = Look::of(ui);
    // As large as the totals of the other views.
    let size = 11.0 * ((ui.available_width() + 28.0) / 100.0).clamp(30.0 / 11.0, 46.0 / 11.0);
    let id = ui.scope_id().with("standing");
    let number = place.map_or("—".to_owned(), |(number, _)| {
        let shown = motion::count(ui, id, u128::from(number), (), motion::watched(ui));
        language.count(shown)
    });
    let galley = |ui: &Ui, text: RichText| {
        let extend = Some(egui::TextWrapMode::Extend);
        egui::WidgetText::from(text).into_galley(ui, extend, f32::INFINITY, egui::TextStyle::Body)
    };
    let number = display(ui, number)
        .size(size)
        .line_height(Some(size * 1.05));
    let number = galley(ui, number.color(look.text));
    let height = number.size().y;
    let height = if ranks.is_empty() {
        height
    } else {
        height.max(line[1])
    };
    let (rect, spoken_at) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let mut right = rect.left() + number.size().x;
    let mut spoken = number.text().to_owned();
    let bottom = rect.bottom();
    let at = pos2(rect.left(), bottom - number.size().y);
    ui.painter().galley(at, number, look.text);
    if let Some((_, Some(people))) = place {
        let text = format!("/ {}", language.count(people));
        spoken = format!("{spoken} {text}");
        let text = display(ui, text).size(scaled(ui, 17.0)).color(look.muted);
        let text = galley(ui, text);
        // On the baseline of the number.
        let drop = size * 0.2 - scaled(ui, 17.0) * 0.2;
        let at = pos2(right + 6.0, rect.bottom() - drop - text.size().y);
        right = at.x + text.size().x;
        ui.painter().galley(at, text, look.muted);
    }
    spoken_at.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &spoken));
    rise(ui, rect.with_min_x(right + 10.0), ranks, line);
}

/// The smooth line through ranks, with the best one on top.
fn rank_line(ranks: &[u64], area: Rect) -> Vec<Pos2> {
    if ranks.len() < 2 {
        return Vec::new();
    }
    let best = *ranks.iter().min().expect("two ranks");
    let most = *ranks.iter().max().expect("two ranks") - best;
    let points: Vec<_> = (ranks.iter().enumerate())
        .map(|(index, rank)| {
            let along = index as f32 / (ranks.len() - 1) as f32;
            let down = match most {
                0 => area.center().y,
                _ => {
                    let down = (rank - best) as f32 / most as f32;
                    area.top() + 2.5 + down * (area.height() - 5.0)
                }
            };
            pos2(area.left() + 2.0 + along * (area.width() - 5.0), down)
        })
        .collect();
    let mut line = vec![points[0]];
    for pair in points.windows(2) {
        let [from, to] = [pair[0], pair[1]];
        for step in 1..=8 {
            let along = step as f32 / 8.0;
            // Each part is level at both ends.
            let down = along * along * (3.0 - 2.0 * along);
            // The CSS curve moves along evenly only near its middle.
            let along = 1.5 * along * (1.0 - along) + along.powi(3);
            line.push(pos2(
                egui::lerp(from.x..=to.x, along),
                egui::lerp(from.y..=to.y, down),
            ));
        }
    }
    line
}

/// The area line beside a rank. It fades in from the left and ends in today's dot.
fn rise(ui: &Ui, room: Rect, ranks: &[u64], most: [f32; 2]) {
    if ranks.iter().all(|rank| Some(rank) == ranks.first()) || room.width() < 40.0 {
        return;
    }
    let size = vec2(room.width().min(most[0]), most[1].min(room.height()));
    let area = Align2::RIGHT_CENTER.anchor_size(room.right_center() - vec2(4.0, 0.0), size);
    let line = rank_line(ranks, area);
    let color = Palette::workspace(ui).accent;
    let shown = |x: f32| ((x - area.left()) / (area.width() * 0.45)).clamp(0.0, 1.0);
    let mut below = Mesh::default();
    for (index, point) in line.iter().enumerate() {
        let height = (area.bottom() - point.y) / area.height();
        let strength = 0.22 * height * shown(point.x);
        below.colored_vertex(*point, color.gamma_multiply(strength));
        below.colored_vertex(pos2(point.x, area.bottom()), Color32::TRANSPARENT);
        if index > 0 {
            let at = index as u32 * 2;
            below.add_triangle(at - 2, at - 1, at);
            below.add_triangle(at - 1, at, at + 1);
        }
    }
    let painter = ui.painter();
    painter.add(below);
    for pair in line.windows(2) {
        let color = color.gamma_multiply(shown(pair[1].x));
        painter.line_segment([pair[0], pair[1]], Stroke::new(1.6, color));
    }
    if let Some(end) = line.last() {
        painter.circle_filled(*end, 7.5, color.gamma_multiply(0.2));
        painter.circle_filled(*end, 3.5, color);
    }
}

/// The columns that every row of the list shares.
#[derive(Default)]
struct Columns {
    trend: bool,
    rank: f32,
    figures: f32,
}

impl Columns {
    fn new(ui: &Ui, trend: bool) -> Self {
        Self {
            // A narrow window has no room for it.
            trend: trend && ui.ctx().viewport_rect().width() > 300.0,
            rank: 20.0,
            figures: 58.0,
        }
    }

    fn fit(&mut self, ui: &Ui, words: &Words, row: Option<&Row>, place: usize) {
        let width = |text: String, size: f32| {
            let job = egui::text::LayoutJob::simple_singleline(
                text,
                font(ui, size),
                Color32::PLACEHOLDER,
            );
            ui.fonts_mut(|fonts| fonts.layout_job(job)).size().x.ceil()
        };
        let rank = row.map_or(place as u64 + 1, |row| row.rank);
        self.rank = self.rank.max(width(rank.to_string(), 12.5));
        if let Some(row) = row {
            let [main, other] = words.figures(row);
            let widest = width(main, 12.5).max(width(other, 11.5));
            self.figures = self.figures.max(widest);
        }
    }
}

/// The color of one of the first three places.
fn rank_color(rank: u64, look: Look) -> Color32 {
    let metal = match rank {
        1 => Color32::from_rgb(0xe9, 0xc7, 0x67),
        2 => Color32::from_rgb(0xb9, 0xc6, 0xd6),
        3 => Color32::from_rgb(0xd3, 0x9a, 0x72),
        _ => return look.text,
    };
    look.text.lerp_to_gamma(metal, 0.72)
}

/// The color of a line or a bar for something: calmer than the color of its logo.
fn quiet(ui: &Ui, color: Color32) -> Color32 {
    let look = Look::of(ui);
    let rest = match super::theme::is_light(look.panel) {
        true => Color32::from_gray(160),
        false => look.text,
    };
    rest.lerp_to_gamma(color, 0.58)
}

fn tool(id: &str) -> Option<Tool> {
    Tool::ALL.into_iter().find(|tool| tool.id() == id)
}

fn person_row(
    ui: &Ui,
    rect: Rect,
    words: &Words,
    row: &Row,
    columns: &Columns,
    me: bool,
) -> Response {
    let look = Look::of(ui);
    let id = ui
        .scope_id()
        .with(("leaderboard-row", row.id, columns.rank > 0.0));
    let press = ui.interact(rect, id, Sense::click());
    let ranked = columns.rank > 0.0;
    let figures = words.figures(row);
    press.widget_info(|| {
        let name = match ranked {
            true => format!("#{} {}, {}", row.rank, row.title(), figures.join(", ")),
            false => format!("{} @{}", row.title(), row.login),
        };
        egui::WidgetInfo::labeled(egui::Role::Button, true, name)
    });
    if press.gained_focus() {
        press.scroll_to_me(None);
    }
    let around = rect.expand2(vec2(REACH, 0.0));
    let painter = ui
        .painter()
        .with_clip_rect(ui.clip_rect().expand2(vec2(REACH, 0.0)));
    if me || press.hovered() {
        let strength = if me { 0.075 } else { 0.03 };
        painter.rect_filled(around, 9, look.overlay(strength));
    }
    if press.has_focus() {
        let line = Stroke::new(1.5, look.accent);
        painter.rect_stroke(around, 9, line, StrokeKind::Inside);
    }
    let line = Stroke::new(1.0, look.line(0.06));
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, line);
    let (middle, name) = (rect.center().y, font(ui, 12.5));
    let mut left = rect.left();
    if ranked {
        let at = pos2(left + columns.rank / 2.0, middle);
        let color = rank_color(row.rank, look);
        text(
            ui,
            at,
            Align2::CENTER_CENTER,
            &row.rank.to_string(),
            name.clone(),
            color,
            columns.rank + 2.0,
        );
        left += columns.rank + GAP;
    }
    face(ui, row, pos2(left + FACE / 2.0, middle), FACE);
    left += FACE + GAP;
    let mut right = rect.right();
    if ranked {
        let [main, other] = figures;
        let line = scaled(ui, 8.4);
        let main = (main, bold_font(ui, 12.5), look.text, -line);
        let other = (other, font(ui, 11.5), look.muted, line);
        for (figure, font, color, down) in [main, other] {
            let at = pos2(right, middle + down);
            let width = columns.figures + 2.0;
            text(ui, at, Align2::RIGHT_CENTER, &figure, font, color, width);
        }
        right -= columns.figures + GAP;
        if columns.trend {
            let area = Align2::RIGHT_CENTER.anchor_size(pos2(right, middle), TREND);
            let used = row.tools.first().and_then(|share| tool(&share.name));
            let palette = Palette::workspace(ui);
            let color = used.map_or(palette.vendor("default"), |tool| palette.tool_color(tool));
            let color = quiet(ui, color);
            let line = rank_line(&row.trend, area);
            if let Some(end) = line.last() {
                ui.painter().circle_filled(*end, 2.2, color);
                ui.painter().line(line, Stroke::new(1.6, color));
            }
            right -= TREND.x + GAP;
        }
    } else {
        let width = (right - left) * 0.45;
        let login = format!("@{}", row.login);
        let at = pos2(right, middle);
        let small = font(ui, 11.5);
        let own = text(
            ui,
            at,
            Align2::RIGHT_CENTER,
            &login,
            small,
            look.muted,
            width,
        );
        right = own.left() - GAP;
    }
    let at = pos2(left, middle);
    let width = right - left;
    text(
        ui,
        at,
        Align2::LEFT_CENTER,
        row.title(),
        name,
        look.text,
        width,
    );
    press.on_hover_cursor(CursorIcon::PointingHand)
}

/// The place of somebody who is still on the way.
fn ghost_row(ui: &Ui, rect: Rect, place: usize, columns: &Columns) {
    let look = Look::of(ui);
    let middle = rect.center().y;
    let mut left = rect.left();
    let color = rank_color(place as u64 + 1, look).gamma_multiply(0.55);
    let rank = (place + 1).to_string();
    let at = pos2(left + columns.rank / 2.0, middle);
    let width = columns.rank + 2.0;
    text(
        ui,
        at,
        Align2::CENTER_CENTER,
        &rank,
        font(ui, 12.5),
        color,
        width,
    );
    left += columns.rank + GAP;
    let painter = ui.painter();
    let ghost = look.line(0.09);
    painter.circle_filled(pos2(left + FACE / 2.0, middle), FACE / 2.0, ghost);
    left += FACE + GAP;
    let bar = |at: Pos2, align: Align2, size: [f32; 2]| {
        painter.rect_filled(align.anchor_size(at, size.into()), 4, ghost);
    };
    let name = if place.is_multiple_of(2) { 92.0 } else { 68.0 };
    bar(pos2(left, middle), Align2::LEFT_CENTER, [name, 7.0]);
    let right = rect.right();
    bar(pos2(right, middle - 7.5), Align2::RIGHT_CENTER, [44.0, 7.0]);
    bar(pos2(right, middle + 7.5), Align2::RIGHT_CENTER, [30.0, 6.0]);
    let line = Stroke::new(1.0, look.line(0.06));
    painter.hline(rect.x_range(), rect.bottom() - 0.5, line);
}

fn face_id(person: u64) -> egui::Id {
    egui::Id::unique(("leaderboard-face", person))
}

/// The picture of somebody, or the first letter of the name until it is there.
fn face(ui: &Ui, who: &Row, center: Pos2, size: f32) {
    let look = Look::of(ui);
    let area = Rect::from_center_size(center, vec2(size, size));
    if let Some(picture) = ui.data(|data| data.get_temp::<egui::TextureId>(face_id(who.id))) {
        let all = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        let shape = egui::epaint::RectShape::filled(area, size / 2.0, Color32::WHITE);
        ui.painter().add(shape.with_texture(picture, all));
    } else {
        ui.painter()
            .circle_filled(center, size / 2.0, look.overlay(0.1));
        let letter = who.title().chars().next().unwrap_or('?').to_uppercase();
        let letter = letter.to_string();
        let letters = font(ui, size * 11.0 / 24.0);
        text(
            ui,
            center,
            Align2::CENTER_CENTER,
            &letter,
            letters,
            look.muted,
            size,
        );
    }
    if who.live {
        let spot = center + vec2(1.0, 1.0) * (size / 2.0 - 3.0);
        ui.painter().circle_filled(spot, 4.0, look.panel);
        ui.painter().circle_filled(spot, 2.0, look.success);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn page(root: &Path) -> Leaderboard {
        let mut page = Leaderboard::open(root);
        page.client = Client::new(service::tests::service);
        page
    }

    /// Draws the page until no answer is on its way, and returns the texts of the last frame.
    fn draw(ctx: &egui::Context, page: &mut Leaderboard) -> Vec<String> {
        draw_in(ctx, page, vec2(360.0, 900.0), |page, ui| {
            page.headline(ui, currency::Display::usd());
            page.page(ui, currency::Display::usd());
        })
    }

    fn draw_in(
        ctx: &egui::Context,
        page: &mut Leaderboard,
        size: egui::Vec2,
        mut show: impl FnMut(&mut Leaderboard, &mut Ui),
    ) -> Vec<String> {
        // One clock for all pictures. An animation can't go on when time runs backwards.
        static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
        let start = Instant::now();
        let mut still = 0;
        loop {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(START.elapsed().as_secs_f64()),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| show(page, ui));
            output.textures_delta.clear();
            still = if page.client.is_waiting() {
                0
            } else {
                still + 1
            };
            // A search waits a moment for the next letter.
            if still > 3 && (page.view.search.query.is_empty() || page.client.found.is_some()) {
                let mut texts = Vec::new();
                for clipped in &output.shapes {
                    if let egui::Shape::Text(text) = &clipped.shape {
                        texts.push(text.galley.text().to_owned());
                    }
                }
                return texts;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "no answer");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn has(texts: &[String], text: &str) -> bool {
        texts.iter().any(|own| own == text)
    }

    #[test]
    fn the_replay_takes_the_place_of_the_list_in_both_windows() {
        let root = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut page = page(root.path());
        // One day has no trend.
        page.view.span = Span::Day;
        assert!(!has(&draw(&ctx, &mut page), "Trends"));
        page.view.span = Span::Month;
        page.view.fresh = true;
        assert!(has(&draw(&ctx, &mut page), "Trends"));
        let rows = |page: &Leaderboard| page.replay_rows();
        assert_eq!(rows(&page).len(), 50);
        page.view.replay = Some(replay::Replay::new(rows(&page), Span::Month, Sort::Tokens));
        // It plays at once, and a slow computer may be past the first day by now.
        let first_day = |replay: &mut Option<replay::Replay>| replay.as_mut().unwrap().seek(0.0);
        draw(&ctx, &mut page);
        first_day(&mut page.view.replay);
        let texts = draw(&ctx, &mut page);
        assert!(has(&texts, "UTC") && has(&texts, "Person 1"), "{texts:?}");
        // The whole list, where every rank is there once.
        assert!(!has(&texts, "#51"));
        // Another period ends it.
        page.view.span = Span::All;
        page.changed(true);
        assert!(page.view.replay.is_none());

        let wide = |page: &mut Leaderboard| {
            draw_in(&ctx, page, vec2(1240.0, 900.0), |page, ui| {
                page.dashboard(ui, currency::Display::usd());
            })
        };
        page.other.span = Span::Month;
        assert!(has(&wide(&mut page), "Rank trends"));
        std::mem::swap(&mut page.view, &mut page.other);
        page.view.replay = Some(replay::Replay::new(rows(&page), Span::Month, Sort::Tokens));
        std::mem::swap(&mut page.view, &mut page.other);
        wide(&mut page);
        first_day(&mut page.other.replay);
        let texts = wide(&mut page);
        assert!(
            has(&texts, "Users · UTC") && has(&texts, "@user-1"),
            "{texts:?}"
        );
    }

    #[test]
    fn the_ranking_a_person_and_a_search_show_what_the_service_says() {
        let folder = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut page = page(folder.path());
        let texts = draw(&ctx, &mut page);
        for text in [
            "USERS",
            "120",
            "5B tokens · $12.35K",
            "Person 1",
            "999,000",
            "$499",
        ] {
            assert!(has(&texts, text), "{text}: {texts:?}");
        }
        assert!(!has(&texts, "Near you"));

        // Somebody's own rank is above the list, and the row stays at its end.
        page.save(|saved| saved.me = Some(90));
        let texts = draw(&ctx, &mut page);
        for text in [
            "MY RANK",
            "90",
            "/ 120",
            "1K to #89",
            "Near you",
            "Person 90",
        ] {
            assert!(has(&texts, text), "{text}: {texts:?}");
        }
        page.view.scope = Scope::Near;
        let texts = draw(&ctx, &mut page);
        assert!(has(&texts, "Person 91") && !has(&texts, "Person 1"));

        page.view.search.open = true;
        page.view.search.query = "Person 3".into();
        page.view.search.button = Some(egui::Id::unique("search"));
        let texts = draw(&ctx, &mut page);
        assert!(
            has(&texts, "@user-3") && !has(&texts, "Person 91"),
            "{texts:?}"
        );

        page.view.open = Some(Open::new(
            Row {
                id: 3,
                login: "user-3".into(),
                ..Row::default()
            },
            Span::Month,
        ));
        page.view.search = SearchField::default();
        let texts = draw(&ctx, &mut page);
        let shown = [
            "Leaderboard",
            "Follow",
            "This is me",
            "Best #3",
            "1-day streak",
            "700,000",
        ];
        for text in shown
            .into_iter()
            .chain(["Claude", "newtool", "Other models", "gpt-9"])
        {
            assert!(has(&texts, text), "{text}: {texts:?}");
        }
        assert!(!has(&texts, "MY RANK"));
        page.view.open = Some(Open::new(
            Row {
                id: 500,
                ..Row::default()
            },
            Span::Month,
        ));
        let texts = draw(&ctx, &mut page);
        assert!(has(&texts, "This account is not shown on the leaderboard."));
    }

    #[test]
    fn the_dashboard_shows_a_table_and_a_person_above_it() {
        let folder = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut page = page(folder.path());
        page.save(|saved| saved.me = Some(90));
        let dashboard = |page: &mut Leaderboard| {
            draw_in(&ctx, page, vec2(1180.0, 900.0), |page, ui| {
                page.dashboard(ui, currency::Display::usd());
            })
        };
        let texts = dashboard(&mut page);
        for text in [
            "MY RANK",
            "/ 120",
            "Rank",
            "Tools",
            "Person 1",
            "@user-1",
            "$499",
            "Person 90",
        ] {
            assert!(has(&texts, text), "{text}: {texts:?}");
        }
        // The page of the main window stays where it was.
        page.other.span = Span::All;
        page.other.open = Some(Open::new(
            Row {
                id: 3,
                login: "user-3".into(),
                ..Row::default()
            },
            Span::Month,
        ));
        let texts = dashboard(&mut page);
        assert_eq!(
            (page.view.span, page.view.open.is_some()),
            (Span::Month, false)
        );
        for text in [
            "Follow",
            "This is me",
            "Last 30 days · Tokens",
            "Longest streak",
            "newtool",
        ] {
            assert!(has(&texts, text), "{text}: {texts:?}");
        }
        assert!(
            has(&texts, "Person 1"),
            "the ranking stays behind the person"
        );
    }

    #[test]
    fn choices_stay_on_this_computer_and_survive_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let mut first = page(folder.path());
        first.save(|saved| {
            saved.me = Some(500);
            saved.following = vec![4, 9];
        });
        let mut again = page(folder.path());
        assert_eq!(again.saved, first.saved);
        again.view.scope = Scope::Following;
        let ctx = egui::Context::default();
        let texts = draw(&ctx, &mut again);
        assert!(has(&texts, "Person 9") && !has(&texts, "Person 5"));
        // Without an account there is nobody to be near to.
        again.view.scope = Scope::Near;
        let texts = draw(&ctx, &mut again);
        assert!(has(&texts, "This account is not ranked here."), "{texts:?}");
        again.save(|saved| saved.me = None);
        assert_eq!(again.view.scope, Scope::All);
    }

    #[test]
    fn a_rank_line_puts_the_best_rank_on_top() {
        let area = Rect::from_min_size(Pos2::ZERO, TREND);
        assert!(rank_line(&[3], area).is_empty());
        let line = rank_line(&[9, 1, 5], area);
        let (first, last) = (line[0], line[line.len() - 1]);
        let top = line.iter().map(|point| point.y).fold(f32::MAX, f32::min);
        assert_eq!((first.y, top), (area.bottom() - 2.5, 2.5));
        assert!(last.y > top && last.y < first.y && last.x > first.x);
        assert!(line.is_sorted_by_key(|point| point.x));
    }
}
