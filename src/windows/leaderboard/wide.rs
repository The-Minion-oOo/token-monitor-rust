//! The leaderboard in the Dashboard: the ranking as a table, and a person above it.

use super::person::{Calendar, back_to_period, calendar, heading, identity, pill, shares_of};
use super::service::{Ask, BLOCK, Failure, Person, Share};
use super::{
    Leaderboard, Row, Scope, Sort, Span, Words, empty, face, moved, quiet, rank_color, rank_line,
    ring, scope_tab, sort_name, standing, tool, unreachable,
};
use crate::desktop_locale::{Text, phrase};
use crate::desktop_look::{Look, bold_font, display, font, icons, marks, rows, scaled};
use crate::windows::dashboard_ribbon::{Ribbon, RibbonGrouping};
use crate::windows::{appearance::Palette, currency, dashboard_drawer::text, data_card};
use chrono::{Days, NaiveDate};
use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, Layout, Rect, Response, RichText, Sense, Stroke, Ui,
    UiBuilder, pos2, vec2,
};
use std::collections::BTreeMap;
use std::ops::Range;
use std::time::Duration;

const GAP: f32 = 14.0;
const ROW: f32 = 52.0;
const HEAD: f32 = 32.0;
const FACE: f32 = 32.0;
const COLUMN_GAP: f32 = 12.0;
const RISE: [f32; 2] = [2000.0, 62.0];
/// How many days the bars of a person show.
const NEWEST: u64 = 30;
/// These many names have a color of their own in the bars, the rest share one.
const NAMED: usize = 4;
/// As far back as the service lists single days.
const YEAR: u64 = 369;
const OTHER: &str = "other";

/// Where each column of the table is, from the left edge of a row.
#[derive(Clone, Debug, PartialEq)]
struct Table {
    rank: Range<f32>,
    moved: Range<f32>,
    face: f32,
    name: Range<f32>,
    trend: Option<Range<f32>>,
    tools: Option<Range<f32>>,
    figures: [Range<f32>; 2],
}

impl Table {
    fn new(width: f32, trend: bool, window: f32) -> Self {
        let narrow = window <= 960.0;
        // The least room of each column that grows, and its part of what is left.
        let name = if narrow { (130.0, 1.3) } else { (150.0, 1.3) };
        let line = if narrow { (90.0, 0.0) } else { (90.0, 0.8) };
        let tools = if narrow { (0.0, 0.0) } else { (150.0, 1.7) };
        let mut sizes = [name, line, tools, (126.0, 0.5), (126.0, 0.5)];
        let gaps = if narrow { 6.0 } else { 7.0 };
        let mut room = (width - 20.0 - 30.0 - 24.0 - FACE - gaps * COLUMN_GAP).max(0.0);
        let mut widths = [0.0; 5];
        // A column that would get less than its least takes that, and the others share the rest.
        let mut open: Vec<usize> = (0..sizes.len()).collect();
        loop {
            let parts: f32 = open.iter().map(|&at| sizes[at].1).sum();
            let short = open.iter().position(|&at| {
                let (least, part) = sizes[at];
                parts <= 0.0 || room * part / parts < least
            });
            let Some(short) = short else {
                for at in open {
                    widths[at] = room * sizes[at].1 / parts;
                }
                break;
            };
            let at = open.remove(short);
            widths[at] = sizes[at].0;
            room = (room - widths[at]).max(0.0);
            sizes[at].1 = 0.0;
            if open.is_empty() {
                break;
            }
        }
        let mut left = 10.0;
        let mut next = |width: f32| {
            let column = left..left + width;
            left += width + COLUMN_GAP;
            column
        };
        let rank = next(30.0);
        let moved = next(24.0);
        let face = next(FACE).start + FACE / 2.0;
        let mut name = next(widths[0]);
        let line = next(widths[1]);
        if !trend {
            name.end = line.end;
        }
        let tools = (!narrow).then(|| next(widths[2]));
        Self {
            rank,
            moved,
            face,
            name,
            trend: trend.then_some(line),
            tools,
            figures: [next(widths[3]), next(widths[4])],
        }
    }
}

/// What the page of a person shows besides the period.
#[derive(Clone, Copy, Default)]
pub(super) struct Choices {
    models: bool,
    /// The figure below the calendar whose days stay bright.
    lit: Option<usize>,
}

impl Leaderboard {
    /// The page of the Dashboard. It has its own period, order and person.
    pub(in crate::windows) fn dashboard(&mut self, ui: &mut Ui, currency: currency::Display) {
        std::mem::swap(&mut self.view, &mut self.other);
        self.dashboard_ui(ui, currency);
        std::mem::swap(&mut self.view, &mut self.other);
    }

    fn dashboard_ui(&mut self, ui: &mut Ui, currency: currency::Display) {
        let age = self.begin(ui);
        let words = Words::new(ui, currency, self.view.sort);
        if let Some(ask) = self.near_ask() {
            self.client.want(ui.ctx(), ask, age);
        }
        let mine = self
            .mine()
            .filter(|_| self.view.scope != Scope::Near)
            .cloned();
        let away = mine.filter(|mine| !self.sees(mine));
        let area = ui.available_rect_before_wrap();
        let height = scaled(ui, ROW).max(ROW);
        let pin = if away.is_some() { height + GAP } else { 0.0 };
        let mut faces = Vec::new();
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .id_salt("dashboard-leaderboard")
            .auto_shrink([false, false])
            .max_height(area.height() - pin)
            .show(ui, |ui| {
                data_card(ui, |ui| self.hero(ui, &words));
                ui.add_space(GAP);
                self.wide_tools(ui);
                ui.add_space(GAP);
                self.table(
                    ui,
                    &words,
                    age,
                    [height, area.bottom() - height - GAP],
                    &mut faces,
                );
                ui.add_space(GAP);
            });
        if let Some(mine) = &away {
            let top = area.bottom() - height - GAP;
            let rect = Rect::from_min_size(pos2(area.left(), top), vec2(area.width(), height));
            let table = self.columns(ui, rect.width());
            if wide_row(ui, rect, &words, mine, &table, true, self.view.sort).clicked() {
                self.show(ui, mine.clone());
            }
            faces.push(mine.id);
        }
        faces.extend(self.view.open.as_ref().map(|open| open.row.id));
        self.want_faces(ui, faces);
        self.float(ui, &words, age);
    }

    fn columns(&self, ui: &Ui, width: f32) -> Table {
        let window = ui.ctx().viewport_rect().width();
        Table::new(width, self.view.span.has_trend(), window)
    }

    /// Whether the last frame had this person's own row.
    fn sees(&self, mine: &Row) -> bool {
        let (span, sort) = (self.view.span, self.view.sort);
        self.view.places.clone().any(|place| {
            let row = match self.view.scope {
                Scope::All => self.client.board(span, sort).and_then(|own| own.row(place)),
                Scope::Near => self.client.near(span, sort).and_then(|own| own.get(place)),
                Scope::Following => {
                    let rows = self.client.followed(span, sort);
                    rows.and_then(|own| own.get(place))
                }
            };
            row.is_some_and(|row| row.id == mine.id)
        })
    }

    /// The number above the table, with how the own rank went across the card.
    fn hero(&mut self, ui: &mut Ui, words: &Words) {
        let title = self.headline_title();
        title.show(ui, words, RISE);
    }

    fn wide_tools(&mut self, ui: &mut Ui) {
        let before = (self.view.scope, self.view.span);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (scope, name) in super::SCOPES {
                if scope == Scope::Near && self.saved.me.is_none() {
                    continue;
                }
                let chosen = self.view.scope == scope;
                if scope_tab(ui, phrase(ui, name), chosen).clicked() {
                    self.view.scope = scope;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                span_segments(ui, &mut self.view.span);
                ui.add_space(8.0);
                self.replay_button(ui, "Rank trends", true);
                ui.add_space(8.0);
                if self.view.search.open {
                    let room = ui.available_width().min(260.0);
                    let field = vec2(room, 30.0);
                    ui.allocate_ui_with_layout(field, Layout::top_down(Align::Min), |ui| {
                        // The field stands closer to a button above it, and here there is none.
                        ui.add_space(8.0);
                        let hint = phrase(ui, "GitHub name");
                        if self.view.search.input(ui, hint, "leaderboard-search-wide") {
                            self.client.found = None;
                        }
                    });
                }
                let name = phrase(ui, "Find a person");
                self.view.search.button(ui, name);
            });
        });
        self.changed(before != (self.view.scope, self.view.span));
    }

    fn table(
        &mut self,
        ui: &mut Ui,
        words: &Words,
        age: Duration,
        [height, last]: [f32; 2],
        faces: &mut Vec<u64>,
    ) {
        let (span, sort, ctx) = (self.view.span, self.view.sort, ui.ctx().clone());
        let table = self.columns(ui, ui.available_width());
        let query = self.view.search.query.trim().to_lowercase();
        if self.view.search.open && !query.is_empty() {
            self.wide_found(ui, words, query, &table, height, faces);
            return;
        }
        if self.view.replay.is_some() {
            match self.replay_ui(ui, words, false) {
                Some(super::Press::Person(row)) => self.show(ui, row),
                Some(super::Press::Retry(ask)) => self.client.retry(&ask),
                None => {}
            }
            return;
        }
        self.table_head(ui, &table);
        let ask = match self.view.scope {
            Scope::All => {
                let first = self.view.places.start / BLOCK * BLOCK;
                for offset in (first..self.view.places.end.max(first + 1)).step_by(BLOCK) {
                    self.client.want(&ctx, Ask::Block(span, sort, offset), age);
                }
                Some(Ask::Block(span, sort, first))
            }
            Scope::Near => self.near_ask(),
            Scope::Following => {
                let ask = Ask::People(span, sort, self.saved.following.clone());
                if !self.saved.following.is_empty() {
                    self.client.want(&ctx, ask.clone(), age);
                }
                Some(ask)
            }
        };
        let list = match self.view.scope {
            Scope::All => self.client.board(span, sort).map(|board| board.people),
            Scope::Near => self.client.near(span, sort).map(<[Row]>::len),
            Scope::Following if self.saved.following.is_empty() => Some(0),
            Scope::Following => self.client.followed(span, sort).map(<[Row]>::len),
        };
        let failed = ask.filter(|ask| self.client.failure(ask) == Some(Failure::Connection));
        if let Some(ask) = failed {
            ui.add_space(20.0);
            if unreachable(ui) {
                self.client.retry(&ask);
                self.view.fresh = true;
            }
            if list.is_none() {
                return;
            }
        }
        if list == Some(0) {
            empty(ui, phrase(ui, self.view.scope.nobody()));
            return;
        }
        let count = list.unwrap_or(9);
        let size = vec2(ui.available_width(), count as f32 * height);
        let (all, _) = ui.allocate_exact_size(size, Sense::hover());
        let clip = ui.clip_rect();
        let at = |y: f32| ((y - all.top()) / height).max(0.0) as usize;
        let shown = at(clip.top())..(at(clip.bottom()) + 1).min(count);
        let row = |place: usize| match self.view.scope {
            Scope::All => self.client.board(span, sort)?.row(place),
            Scope::Near => self.client.near(span, sort)?.get(place),
            Scope::Following => self.client.followed(span, sort)?.get(place),
        };
        let mut pressed = None;
        for place in shown.clone() {
            let top = all.top() + place as f32 * height;
            let rect = Rect::from_min_size(pos2(all.left(), top), vec2(all.width(), height));
            if let Some(row) = row(place) {
                let me = Some(row.id) == self.saved.me;
                if wide_row(ui, rect, words, row, &table, me, sort).clicked() {
                    pressed = Some(row.clone());
                }
                faces.push(row.id);
            } else {
                ghost(ui, rect, place, &table);
            }
        }
        // The rows that stay in sight when the pinned one covers the end.
        let end = at(last - height * 0.5).min(count);
        let places = shown.start..end.max(shown.start + 1);
        if places != self.view.places {
            self.view.places = places;
            ctx.request_repaint();
        }
        if let Some(row) = pressed {
            self.show(ui, row);
        }
    }

    fn table_head(&mut self, ui: &mut Ui, table: &Table) {
        let look = Look::of(ui);
        let size = vec2(ui.available_width(), scaled(ui, HEAD));
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let middle = rect.center().y;
        let small = || font(ui, 11.0);
        let names = [
            (table.trend.clone(), phrase(ui, "Rank")),
            (
                table.tools.clone(),
                crate::desktop_locale::text(ui, Text::Tools),
            ),
        ];
        for (column, name) in names {
            if let Some(column) = column {
                let at = pos2(rect.left() + column.start, middle);
                let width = column.end - column.start;
                text(
                    ui,
                    at,
                    Align2::LEFT_CENTER,
                    name,
                    small(),
                    look.muted,
                    width,
                );
            }
        }
        for (sort, column) in [Sort::Tokens, Sort::Cost].into_iter().zip(&table.figures) {
            let name = phrase(ui, sort_name(sort));
            let label = format!("{}: {name}", phrase(ui, "Sort by"));
            let right = rect.left() + column.end;
            let place = Rect::from_min_max(
                pos2(rect.left() + column.start, rect.top()),
                pos2(right, rect.bottom()),
            );
            let id = ui.scope_id().with(("leaderboard-sort", name));
            let button = ui.interact(place, id, Sense::click());
            let chosen = self.view.sort == sort;
            button.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, true, chosen, &label)
            });
            let lit = chosen || button.hovered() || button.has_focus();
            let color = if lit { look.text } else { look.muted };
            let at = pos2(right, middle);
            text(ui, at, Align2::RIGHT_CENTER, name, small(), color, 200.0);
            ring(ui, place, 5.0, &button);
            if button.on_hover_cursor(CursorIcon::PointingHand).clicked() && !chosen {
                self.view.sort = sort;
                self.view.fresh = true;
                ui.ctx().request_repaint();
            }
        }
        let line = Stroke::new(1.0, look.line(0.06));
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 0.5, line);
    }

    fn wide_found(
        &mut self,
        ui: &mut Ui,
        words: &Words,
        query: String,
        table: &Table,
        height: f32,
        faces: &mut Vec<u64>,
    ) {
        self.look_for(ui, &query);
        let ask = Ask::Search(query);
        if self.client.failure(&ask) == Some(Failure::Connection) {
            ui.add_space(20.0);
            if unreachable(ui) {
                self.client.retry(&ask);
            }
            return;
        }
        let Some((_, people)) = &self.client.found else {
            return;
        };
        if people.is_empty() {
            empty(ui, phrase(ui, "Nobody was found."));
            return;
        }
        let mut pressed = None;
        for row in people {
            let size = vec2(ui.available_width(), height);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let me = Some(row.id) == self.saved.me;
            if wide_row(ui, rect, words, row, table, me, self.view.sort).clicked() {
                pressed = Some(row.clone());
            }
            faces.push(row.id);
        }
        if let Some(row) = pressed {
            self.show(ui, row);
        }
    }

    /// A person over the ranking, until Escape or a press beside the window closes it.
    fn float(&mut self, ui: &mut Ui, words: &Words, age: Duration) {
        let Some(mut open) = self.view.open.take() else {
            return;
        };
        let ask = Ask::Person(open.row.id);
        self.client.want(ui.ctx(), ask.clone(), age);
        let person = self.client.person(open.row.id);
        let failure = self.client.failure(&ask);
        let view = ui.ctx().content_rect();
        let width = (view.width() - 72.0).min(960.0);
        let tallest = view.height() - 56.0;
        let look = Look::of(ui);
        let shadow = egui::Shadow {
            offset: [0, 20],
            blur: 50,
            spread: 0,
            color: Color32::from_black_alpha(110),
        };
        let frame = egui::Frame::new()
            .fill(look.panel)
            .stroke(Stroke::new(1.0, look.line(0.18)))
            .corner_radius(18)
            .shadow(shadow)
            .inner_margin(egui::Margin {
                left: 22,
                right: 22,
                top: 16,
                bottom: 22,
            });
        let mut change = None;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("leaderboard-person"))
            .frame(frame)
            .backdrop_color(Color32::from_black_alpha(41))
            .show(ui.ctx(), |ui| {
                ui.set_width(width - 44.0);
                // The area offers only its last height, which would keep the rest cut off.
                ui.set_max_height(tallest - 38.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                close = close_button(ui);
                if failure == Some(Failure::Missing) {
                    let reason = "This account is not shown on the leaderboard.";
                    empty(ui, phrase(ui, reason));
                    ui.add_space(20.0);
                    return;
                }
                egui::ScrollArea::vertical()
                    .id_salt(("leaderboard-float", open.row.id))
                    .max_height(tallest - 38.0)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        change = self.person_head(ui, words, &open.row, person.as_deref());
                        ui.add_space(GAP);
                        if failure.is_some() && person.is_none() {
                            if unreachable(ui) {
                                self.client.retry(&ask);
                            }
                            return;
                        }
                        self.profile(ui, words, &mut open, person.as_deref());
                    });
            });
        if let Some(change) = change {
            self.keep(open.row.id, change);
        }
        if close || modal.should_close() {
            self.view.fresh = true;
            ui.ctx().request_repaint();
        } else {
            self.view.open = Some(open);
        }
    }

    /// Who it is, whether to follow them, and what they used in all.
    fn person_head(
        &self,
        ui: &mut Ui,
        words: &Words,
        row: &Row,
        person: Option<&Person>,
    ) -> Option<super::person::Change> {
        let look = Look::of(ui);
        let mut change = None;
        let line = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 40.0));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let room = (ui.available_width() - 42.0) * 0.3;
            let size = vec2(room, 40.0);
            ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
                identity(ui, row, person);
            });
            change = pill(ui, self.follow_state(row.id));
        });
        let figures = person.map(|person| person.totals(Span::All)).map(|totals| {
            [
                words.short(totals.tokens as f64, Sort::Tokens),
                words.short(totals.cost, Sort::Cost),
                words.short(totals.messages as f64, Sort::Tokens),
            ]
        });
        let messages = crate::desktop_locale::text(ui, Text::DashboardHistoryMessages);
        let names = [
            phrase(ui, "Total tokens"),
            phrase(ui, "Total cost"),
            messages,
        ];
        // From the close button to the left.
        let mut right = line.right() - 42.0;
        for (index, name) in names.into_iter().enumerate().rev() {
            let figure = figures.as_ref().map_or("—", |own| own[index].as_str());
            let figure = display(ui, figure).size(scaled(ui, 17.0)).color(look.text);
            let figure = egui::WidgetText::from(figure).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            );
            let wide = super::person::drawer_width(ui, name, 11.0).max(figure.size().x);
            let left = right - wide;
            let middle = line.top() + 20.0;
            let at = pos2(left, middle - figure.size().y + 3.0);
            ui.painter().galley(at, figure, look.text);
            let at = pos2(left, middle + 4.0);
            text(
                ui,
                at,
                Align2::LEFT_TOP,
                name,
                font(ui, 11.0),
                look.muted,
                wide + 2.0,
            );
            right = left - 16.0;
            if index > 0 {
                let edge = Stroke::new(1.0, look.line(0.14));
                ui.painter()
                    .vline(right, middle - 15.0..=middle + 17.0, edge);
            }
            right -= 16.0;
        }
        change
    }

    fn profile(
        &mut self,
        ui: &mut Ui,
        words: &Words,
        open: &mut super::person::Open,
        person: Option<&Person>,
    ) {
        let whole = ui.available_width();
        let left = ((whole - GAP) / 2.7).floor();
        let height = scaled(ui, 226.0);
        side_by_side(ui, [left, whole - GAP - left], height, |ui, second| {
            if second {
                newest(ui, words, person, &mut open.choices);
            } else {
                self.place_card(ui, words, open, person);
            }
        });
        ui.add_space(GAP);
        data_card(ui, |ui| year(ui, words, open, person));
        if let Some(date) = open.day {
            ui.add_space(GAP - 4.0);
            let own = person.and_then(|person| person.day(date));
            if back_to_period(ui, words, date, own, open.span) {
                open.day = None;
            }
        }
        let Some(person) = person else {
            return;
        };
        let (mix, totals, during) = person.during(ui, open.span, open.day);
        if totals.tokens > 0 {
            ui.add_space(GAP);
            data_card(ui, |ui| {
                let anatomy = crate::desktop_locale::text(ui, Text::RibbonAnatomy);
                heading(ui, anatomy, &during, 0.0);
                let grouping = Some(RibbonGrouping::Tokens);
                let ribbon = Ribbon::new(grouping, Some(totals.parts()), None);
                ribbon.draw(ui, Palette::workspace(ui));
            });
        }
        let half = ((whole - GAP) / 2.0).floor();
        let lines = mix.tools.len().max(mix.models.len()).min(6) as f32;
        if lines > 0.0 {
            ui.add_space(GAP);
            let height = scaled(ui, 24.0) + lines * (scaled(ui, 15.0) + 8.0) + 30.0;
            side_by_side(ui, [half, whole - GAP - half], height, |ui, second| {
                shares_of(ui, words, &mix, second, &during, 6);
            });
        }
        ui.add_space(4.0);
    }

    fn place_card(
        &self,
        ui: &mut Ui,
        words: &Words,
        open: &mut super::person::Open,
        person: Option<&Person>,
    ) {
        let look = Look::of(ui);
        if span_segments(ui, &mut open.span) {
            open.day = None;
        }
        ui.add_space(12.0);
        let (sort, span) = (self.view.sort, open.span);
        let place = match person {
            Some(person) => person.standing(span, sort),
            None => open.known(self.view.span, span),
        };
        let ranks = person.map_or_else(Vec::new, |person| person.ranks(span, sort));
        let number = place.map(|place| (place.rank, (place.people > 0).then_some(place.people)));
        standing(ui, words.language, number, &ranks, [2000.0, 62.0]);
        let best = super::person::best(ui, span, &ranks).unwrap_or_default();
        let line = vec2(ui.available_width(), scaled(ui, 16.0));
        let (rect, _) = ui.allocate_exact_size(line, Sense::hover());
        if let Some(place) = place.filter(|place| place.moved != 0) {
            let inside = UiBuilder::new().max_rect(rect);
            ui.scope_builder(inside, |ui| moved(ui, place.moved, scaled(ui, 11.5)));
        }
        let small = font(ui, 11.5);
        let at = rect.right_center();
        text(
            ui,
            at,
            Align2::RIGHT_CENTER,
            &best,
            small,
            look.muted,
            rect.width(),
        );
        let left = ui.available_height() - scaled(ui, 38.0);
        ui.add_space(left.max(6.0));
        super::person::facts(ui, words, place);
    }
}

/// The four periods as one strip. Returns whether another one was chosen.
fn span_segments(ui: &mut Ui, span: &mut Span) -> bool {
    let names = super::span_names(crate::desktop_locale::language(ui));
    let options: Vec<_> = Span::EVERY
        .into_iter()
        .zip(names)
        .map(|(span, name)| (span, name.0.to_uppercase()))
        .collect();
    let options = options.iter().map(|(span, name)| (*span, name.as_str()));
    let options: Vec<_> = options.collect();
    rows::segments(ui, 11.0, span, &options)
}

/// Two cards of the same height. `add` draws the first one, then the second.
fn side_by_side(ui: &mut Ui, widths: [f32; 2], height: f32, mut add: impl FnMut(&mut Ui, bool)) {
    let size = vec2(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let mut left = rect.left();
    for (width, second) in widths.into_iter().zip([false, true]) {
        let place = Rect::from_min_size(pos2(left, rect.top()), vec2(width, height));
        let inside = UiBuilder::new()
            .max_rect(place)
            .layout(Layout::top_down(Align::Min));
        ui.scope_builder(inside.id_salt(second), |ui| {
            data_card(ui, |ui| {
                ui.set_min_height(height - 32.0);
                ui.set_max_height(height - 32.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                add(ui, second);
            });
        });
        left += width + GAP;
    }
}

fn close_button(ui: &mut Ui) -> bool {
    let right = ui.max_rect().right_top() + vec2(8.0, -2.0);
    let place = Align2::RIGHT_TOP.anchor_size(right, vec2(30.0, 30.0));
    let button = ui.interact(place, ui.scope_id().with("close"), Sense::click());
    let name = phrase(ui, "Close");
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let look = Look::of(ui);
    let lit = button.hovered() || button.has_focus();
    let painter = ui.painter();
    painter.circle_filled(place.center(), 15.0, look.overlay(0.1));
    let color = if lit { look.text } else { look.muted };
    let mark = Rect::from_center_size(place.center(), vec2(12.0, 12.0));
    icons::paint(painter, icons::CLOSE, mark, color);
    ring(ui, place, 15.0, &button);
    button.clicked()
}

pub(super) fn tool_color(ui: &Ui, share: &Share) -> Color32 {
    let palette = Palette::workspace(ui);
    let used = tool(&share.name);
    used.map_or(palette.vendor("default"), |tool| palette.tool_color(tool))
}

fn wide_row(
    ui: &Ui,
    rect: Rect,
    words: &Words,
    row: &Row,
    table: &Table,
    me: bool,
    sort: Sort,
) -> Response {
    let look = Look::of(ui);
    let press = ui.interact(
        rect,
        ui.scope_id().with(("wide-row", row.id)),
        Sense::click(),
    );
    let figures = [words.tokens(row.tokens), words.cost(row.cost)];
    // A search says who somebody is, but no rank.
    let ranked = row.rank > 0;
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
    let painter = ui.painter();
    if me || press.hovered() {
        let strength = if me { 0.075 } else { 0.03 };
        painter.rect_filled(rect, if me { 10.0 } else { 0.0 }, look.overlay(strength));
    }
    ring(ui, rect, 10.0, &press);
    let line = Stroke::new(1.0, look.line(0.06));
    painter.hline(rect.x_range(), rect.bottom() - 0.5, line);
    let middle = rect.center().y;
    let x = |at: f32| rect.left() + at;
    if ranked {
        let center = pos2(x((table.rank.start + table.rank.end) / 2.0), middle);
        let color = rank_color(row.rank, look);
        let number = row.rank.to_string();
        text(
            ui,
            center,
            Align2::CENTER_CENTER,
            &number,
            font(ui, 12.5),
            color,
            40.0,
        );
    }
    if table.trend.is_some() && row.moved != 0 {
        let up = row.moved > 0;
        let color = if up {
            look.success
        } else {
            Palette::workspace(ui).error
        };
        let tip = pos2(x(table.moved.start - 4.0), middle);
        let down = if up { -3.0 } else { 3.0 };
        let corners = vec![
            tip + vec2(-4.0, -down),
            tip + vec2(4.0, -down),
            tip + vec2(0.0, down),
        ];
        painter.add(egui::Shape::convex_polygon(corners, color, Stroke::NONE));
        let places = row.moved.unsigned_abs().to_string();
        let at = tip + vec2(7.0, 0.0);
        text(
            ui,
            at,
            Align2::LEFT_CENTER,
            &places,
            font(ui, 11.0),
            color,
            30.0,
        );
    }
    face(ui, row, pos2(x(table.face), middle), FACE);
    let (left, room) = (x(table.name.start), table.name.end - table.name.start);
    let name = bold_font(ui, 13.0);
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
        font(ui, 11.0),
        look.muted,
        room,
    );
    if !ranked {
        return press.on_hover_cursor(CursorIcon::PointingHand);
    }
    let palette = Palette::workspace(ui);
    let color_of = |share: &Share| tool_color(ui, share);
    if let Some(column) = &table.trend {
        let width = (column.end - column.start).min(130.0);
        let area =
            Align2::LEFT_CENTER.anchor_size(pos2(x(column.start), middle), vec2(width, 22.0));
        let color = row
            .tools
            .first()
            .map_or(palette.vendor("default"), color_of);
        let color = quiet(ui, color);
        let line = rank_line(&row.trend, area);
        if let Some(end) = line.last() {
            painter.circle_filled(*end, 2.2, color);
            painter.line(line, Stroke::new(1.6, color));
        }
    }
    if let Some(column) = &table.tools {
        mix_bar(
            ui,
            row,
            pos2(x(column.start), middle),
            column.end - column.start,
            color_of,
        );
    }
    for ((figure, column), own) in figures
        .iter()
        .zip(&table.figures)
        .zip([Sort::Tokens, Sort::Cost])
    {
        let at = pos2(x(column.end), middle);
        let (font, color) = match own == sort {
            true => (bold_font(ui, 13.0), look.text),
            false => (font(ui, 13.0), look.muted),
        };
        text(ui, at, Align2::RIGHT_CENTER, figure, font, color, 220.0);
    }
    press.on_hover_cursor(CursorIcon::PointingHand)
}

/// The logos of the three largest tools, and what each tool makes up.
pub(super) fn mix_bar(
    ui: &Ui,
    row: &Row,
    at: egui::Pos2,
    width: f32,
    color_of: impl Fn(&Share) -> Color32,
) {
    let look = Look::of(ui);
    let mut left = at.x;
    for share in row.tools.iter().take(3) {
        let center = pos2(left + 6.5, at.y);
        match tool(&share.name) {
            Some(tool) => marks::paint(ui, marks::Mark::Tool(tool), center, 13.0, look.text),
            None => drop(ui.painter().circle_filled(center, 4.0, color_of(share))),
        }
        left += 19.0;
    }
    let bar = (at.x + 61.0)..(at.x + width - 12.0);
    let gaps = row.tools.len().saturating_sub(1) as f32 * 2.0;
    let total: u64 = row.tools.iter().map(|share| share.tokens).sum();
    let room = bar.end - bar.start - gaps;
    if total == 0 || room < 20.0 {
        return;
    }
    let mut left = bar.start;
    for share in &row.tools {
        let part = ((share.tokens as f64 / total as f64) as f32 * room).max(2.0);
        let right = (left + part).min(bar.end);
        let piece = Rect::from_min_max(pos2(left, at.y - 2.5), pos2(right, at.y + 2.5));
        ui.painter()
            .rect_filled(piece, 3.0, quiet(ui, color_of(share)));
        left = right + 2.0;
    }
}

fn ghost(ui: &Ui, rect: Rect, place: usize, table: &Table) {
    let look = Look::of(ui);
    let middle = rect.center().y;
    let x = |at: f32| rect.left() + at;
    let color = rank_color(place as u64 + 1, look).gamma_multiply(0.55);
    let center = pos2(x((table.rank.start + table.rank.end) / 2.0), middle);
    let number = (place + 1).to_string();
    text(
        ui,
        center,
        Align2::CENTER_CENTER,
        &number,
        font(ui, 12.5),
        color,
        40.0,
    );
    let (painter, fill) = (ui.painter(), look.line(0.09));
    painter.circle_filled(pos2(x(table.face), middle), FACE / 2.0, fill);
    let bar = |at: f32, align: Align2, y: f32, size: [f32; 2]| {
        let rect = align.anchor_size(pos2(x(at), middle + y), size.into());
        painter.rect_filled(rect, 4, fill);
    };
    let name = if place.is_multiple_of(2) { 110.0 } else { 84.0 };
    bar(table.name.start, Align2::LEFT_CENTER, -7.0, [name, 7.0]);
    bar(table.name.start, Align2::LEFT_CENTER, 8.0, [56.0, 6.0]);
    if let Some(tools) = &table.tools {
        let size = [(tools.end - tools.start) * 0.7, 5.0];
        bar(tools.start, Align2::LEFT_CENTER, 0.0, size);
    }
    for column in &table.figures {
        bar(column.end, Align2::RIGHT_CENTER, 0.0, [64.0, 7.0]);
    }
    let line = Stroke::new(1.0, look.line(0.06));
    painter.hline(rect.x_range(), rect.bottom() - 0.5, line);
}

/// One bar of the newest days: what was used, from the largest name on.
#[derive(Debug, PartialEq)]
struct Bar {
    date: NaiveDate,
    parts: Vec<(usize, f64)>,
    total: f64,
}

/// The newest days in parts, the names of those parts, and the highest day.
fn bars(person: &Person, models: bool, sort: Sort) -> (Vec<Bar>, Vec<String>, f64) {
    let value = |share: &Share| match sort {
        Sort::Tokens => share.tokens as f64,
        Sort::Cost => share.cost,
    };
    let dates = (0..NEWEST)
        .rev()
        .filter_map(|back| person.today.checked_sub_days(Days::new(back)));
    let days: Vec<_> = dates.map(|date| (date, person.day(date))).collect();
    let shares = |day: Option<&super::service::Day>| -> Vec<Share> {
        day.map_or_else(Vec::new, |day| match models {
            true => day.mix.models.clone(),
            false => day.mix.tools.clone(),
        })
    };
    let mut sums = BTreeMap::<String, f64>::new();
    for share in days.iter().flat_map(|(_, day)| shares(*day)) {
        *sums.entry(share.name.clone()).or_default() += value(&share);
    }
    let rest = sums.remove(OTHER).is_some();
    let mut names: Vec<_> = sums.into_iter().collect();
    names.sort_by(|a, b| b.1.total_cmp(&a.1));
    // One name left over takes no more room than the rest does.
    let own = match names.len() == NAMED + 1 && !rest {
        true => NAMED + 1,
        false => NAMED,
    };
    let more = rest || names.len() > own;
    let mut names: Vec<_> = names.into_iter().take(own).map(|(name, _)| name).collect();
    let own = names.len();
    if more {
        names.push(OTHER.to_owned());
    }
    let mut most = 0.0_f64;
    let bars = days
        .into_iter()
        .map(|(date, day)| {
            let mut parts = vec![0.0; names.len()];
            for share in shares(day) {
                let at = names[..own].iter().position(|name| *name == share.name);
                parts[at.unwrap_or(own)] += value(&share);
            }
            let total = day.map_or(0.0, |day| match sort {
                Sort::Tokens => day.tokens as f64,
                Sort::Cost => day.cost,
            });
            most = most.max(total);
            let parts = parts.into_iter().enumerate().filter(|part| part.1 > 0.0);
            Bar {
                date,
                parts: parts.collect(),
                total,
            }
        })
        .collect();
    (bars, names, most)
}

/// The newest thirty days, one bar each, by tools or by models.
fn newest(ui: &mut Ui, words: &Words, person: Option<&Person>, choices: &mut Choices) {
    let look = Look::of(ui);
    let title = format!(
        "{} · {}",
        phrase(ui, "Last 30 days"),
        phrase(ui, sort_name(words.sort))
    );
    let head = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 24.0));
    let mut right = 0.0;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .font(bold_font(ui, 12.0))
                .color(look.text),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let names = [Text::Tools, Text::Models].map(|name| words.language.text(name));
            let options = [(false, names[0]), (true, names[1])];
            let start = ui.available_width();
            rows::segments(ui, 10.0, &mut choices.models, &options);
            right = start - ui.available_width();
        });
    });
    ui.add_space(12.0);
    let palette = Palette::workspace(ui);
    let legend = scaled(ui, 20.0);
    let size = vec2(
        ui.available_width(),
        (ui.available_height() - legend).max(60.0),
    );
    let (area, hover) = ui.allocate_exact_size(size, Sense::hover());
    let Some(person) = person else {
        ui.painter().rect_filled(area, 6, look.line(0.04));
        return;
    };
    let (bars, names, most) = bars(person, choices.models, words.sort);
    let mut used = BTreeMap::<[u8; 4], usize>::new();
    let looks: Vec<_> = names
        .iter()
        .map(|name| {
            if name == OTHER {
                let name = if choices.models {
                    "Other models"
                } else {
                    "Other"
                };
                return (words.language.phrase(name).to_owned(), look.muted);
            }
            let (label, base) = match (choices.models, tool(name)) {
                (false, Some(tool)) => (tool.name().to_owned(), palette.tool_color(tool)),
                (false, None) => (name.clone(), palette.vendor("default")),
                (true, _) => (name.clone(), palette.model_color(name)),
            };
            // Brands share a color, so the smaller names of one are darker or lighter.
            let again = used.entry(base.to_array()).or_default();
            let dark = Color32::from_rgb(0x11, 0x15, 0x1b);
            let shades = [
                base,
                dark.lerp_to_gamma(base, 0.58),
                Color32::WHITE.lerp_to_gamma(base, 0.55),
                dark.lerp_to_gamma(base, 0.34),
            ];
            let color = shades[*again % shades.len()];
            *again += 1;
            (label, quiet(ui, color))
        })
        .collect();
    let slot = area.width() / bars.len().max(1) as f32;
    let over = hover
        .hover_pos()
        .map(|pos| ((pos.x - area.left()) / slot) as usize);
    let painter = ui.painter();
    for (index, bar) in bars.iter().enumerate() {
        let left = area.left() + index as f32 * slot;
        let column = Rect::from_x_y_ranges(left..=left + slot, area.y_range());
        if over == Some(index) {
            painter.rect_filled(column, 4, look.overlay(0.07));
        }
        let sum: f64 = bar.parts.iter().map(|part| part.1).sum();
        if most <= 0.0 || sum <= 0.0 {
            continue;
        }
        let tall = (bar.total / most) as f32 * area.height();
        let mut bottom = area.bottom();
        for (at, value) in &bar.parts {
            let part = (*value / sum) as f32 * tall;
            let x = (left + 1.5)..=(left + slot - 1.5);
            let piece = Rect::from_x_y_ranges(x, (bottom - part)..=bottom);
            painter.rect_filled(piece, 1.0, looks[*at].1);
            bottom -= part + if part > 3.0 { 1.0 } else { 0.0 };
        }
    }
    // The day under the pointer is read out beside the title.
    if let Some(bar) = over.and_then(|at| bars.get(at)) {
        let mut read = format!(
            "{} · {}",
            words.language.short_date(bar.date),
            words.short(bar.total, words.sort)
        );
        for (at, value) in bar.parts.iter().take(2) {
            let value = words.short(*value, words.sort);
            read = format!("{read}   {} {value}", looks[*at].0);
        }
        let at = pos2(head.right() - right - 8.0, head.center().y);
        let small = font(ui, 11.5);
        let room = head.width() * 0.5;
        text(ui, at, Align2::RIGHT_CENTER, &read, small, look.muted, room);
    }
    let (rect, _) = ui.allocate_exact_size(vec2(size.x, legend), Sense::hover());
    let small = || font(ui, 10.0);
    let middle = rect.center().y + 4.0;
    let ends = [bars.first(), bars.last()]
        .map(|bar| bar.map_or_else(String::new, |bar| words.language.short_date(bar.date)));
    let color = look.readable();
    let first = text(
        ui,
        pos2(rect.left(), middle),
        Align2::LEFT_CENTER,
        &ends[0],
        small(),
        color,
        80.0,
    );
    let last = text(
        ui,
        pos2(rect.right(), middle),
        Align2::RIGHT_CENTER,
        &ends[1],
        small(),
        color,
        80.0,
    );
    let widths: Vec<_> = looks
        .iter()
        .map(|(name, _)| 12.0 + super::person::drawer_width(ui, name, 10.0))
        .collect();
    let wide: f32 = widths.iter().sum::<f32>() + 14.0 * widths.len().saturating_sub(1) as f32;
    let room = (first.right() + 14.0)..(last.left() - 14.0);
    let mut left = ((room.start + room.end - wide) / 2.0).max(room.start);
    for ((name, shade), width) in looks.iter().zip(widths) {
        if left + 24.0 > room.end {
            break;
        }
        let swatch = Rect::from_center_size(pos2(left + 3.5, middle), vec2(7.0, 7.0));
        ui.painter().rect_filled(swatch, 2, *shade);
        let at = pos2(left + 12.0, middle);
        text(
            ui,
            at,
            Align2::LEFT_CENTER,
            name,
            small(),
            color,
            room.end - left - 12.0,
        );
        left += width + 14.0;
    }
}

/// A year of days with what it adds up to. Each figure can light up its own days.
fn year(ui: &mut Ui, words: &Words, open: &mut super::person::Open, person: Option<&Person>) {
    let look = Look::of(ui);
    let figures = person.map(|person| person.figures());
    let lit = open.choices.lit.zip(figures.as_ref());
    let lit = lit.map(|(at, figures)| figures[at].days.clone());
    ui.horizontal(|ui| {
        let title = phrase(ui, "Activity");
        ui.label(
            RichText::new(title)
                .font(bold_font(ui, 12.0))
                .color(look.text),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let small = |name| RichText::new(name).font(font(ui, 10.5)).color(look.muted);
            let [less, more] = ["Less", "More"].map(|name| small(phrase(ui, name)));
            ui.label(more);
            for level in (0..5).rev() {
                let (swatch, _) = ui.allocate_exact_size(vec2(9.0, 9.0), Sense::hover());
                let color = match level {
                    0 => look.overlay(0.03),
                    _ => Palette::workspace(ui).activity(level),
                };
                ui.painter().rect_filled(swatch, 2, color);
            }
            ui.label(less);
            // From when to when the lit days go.
            let ends = lit.as_ref().filter(|_| open.choices.lit > Some(0));
            if let Some((first, last)) = ends.and_then(|days| Some((days.first()?, days.last()?))) {
                let mut dates = words.language.short_date(*first);
                if first != last {
                    dates = format!("{dates} – {}", words.language.short_date(*last));
                }
                ui.add_space(10.0);
                ui.label(RichText::new(dates).font(font(ui, 11.5)).color(look.muted));
            }
        });
    });
    ui.add_space(12.0);
    let shown = Calendar {
        days: YEAR,
        picked: open.day,
        lit: lit.as_ref(),
    };
    if let Some(date) = calendar(ui, person, shown) {
        open.day = (open.day != Some(date)).then_some(date);
    }
    ui.add_space(12.0);
    let height = scaled(ui, 44.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let line = Stroke::new(1.0, look.line(0.14));
    ui.painter().hline(rect.x_range(), rect.top(), line);
    let names = [
        "Active days",
        "Current streak",
        "Longest streak",
        "Peak day",
    ];
    let quarter = rect.width() / 4.0;
    for (index, name) in names.into_iter().enumerate() {
        let left = rect.left() + index as f32 * quarter;
        let place = Rect::from_min_size(pos2(left, rect.top() + 1.0), vec2(quarter, height - 1.0));
        let own = figures.as_ref().map(|figures| &figures[index]);
        let value = own.map_or_else(
            || "—".to_owned(),
            |own| match index {
                3 => words.short(own.value as f64, Sort::Tokens),
                _ => words.language.count(own.value),
            },
        );
        let enabled = own.is_some_and(|own| !own.days.is_empty());
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let button = ui.interact(place, ui.scope_id().with(("figure", index)), sense);
        let chosen = open.choices.lit == Some(index);
        let name = phrase(ui, name);
        button.widget_info(|| {
            let label = format!("{name}: {value}");
            egui::WidgetInfo::selected(egui::Role::Button, enabled, chosen, label)
        });
        if enabled && (chosen || button.hovered()) {
            ui.painter().rect_filled(place, 0, look.overlay(0.07));
        }
        if index > 0 {
            ui.painter().vline(left, place.y_range(), line);
        }
        ring(ui, place, 4.0, &button);
        let number = display(ui, value).size(scaled(ui, 15.0)).color(look.text);
        let number = egui::WidgetText::from(number).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
        let center = place.center();
        let at = pos2(
            center.x - number.size().x / 2.0,
            center.y - number.size().y + 3.0,
        );
        ui.painter().galley(at, number, look.text);
        let at = pos2(center.x, center.y + 4.0);
        text(
            ui,
            at,
            Align2::CENTER_TOP,
            name,
            font(ui, 11.0),
            look.muted,
            quarter - 8.0,
        );
        if button.clicked() {
            open.choices.lit = (!chosen).then_some(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_columns_of_the_table_never_overlap() {
        for window in [700.0, 960.0, 1180.0, 1600.0] {
            for trend in [true, false] {
                let table = Table::new(window - 44.0, trend, window);
                let mut columns = vec![table.rank.clone(), table.name.clone()];
                columns.extend(table.trend.clone());
                columns.extend(table.tools.clone());
                columns.extend(table.figures.clone());
                for pair in columns.windows(2) {
                    assert!(pair[0].end <= pair[1].start, "{window} {trend} {table:?}");
                }
                assert_eq!(table.tools.is_some(), window > 960.0);
                if window > 960.0 {
                    let end = table.figures[1].end;
                    assert!((end - (window - 54.0)).abs() < 1.0, "{window} {end}");
                }
            }
        }
    }

    #[test]
    fn the_newest_days_name_the_largest_parts() {
        let bytes = super::super::service::tests::service(&Ask::Person(3)).unwrap();
        let person = super::super::service::person(&bytes, 3).unwrap();
        let (bars, names, most) = bars(&person, false, Sort::Tokens);
        assert_eq!(
            (bars.len(), names.as_slice(), most),
            (30, &["codex".to_owned()][..], 900.0)
        );
        assert_eq!(bars[29].parts, [(0, 900.0)]);
        assert_eq!((bars[27].total, bars[27].parts.len()), (100.0, 0));
    }
}
