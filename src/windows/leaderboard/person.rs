//! The page of one person: the rank in a period, the days of half a year, and the tools and
//! models behind them.

use super::super::activity_home::{chart_tooltip, day_tooltip, tile_level};
use super::service::{Ask, Day, Failure, Mix, Person, Row, Share, Span, Standing, Totals};
use super::wide::Choices;
use super::{
    GAP, Leaderboard, MOST_FOLLOWED, RISE, Words, empty, face, link, moved, quiet, ring, standing,
    tool, unreachable,
};
use crate::desktop_locale::{self, Text, fill, phrase};
use crate::desktop_look::{Look, display, font, icons, marks::Mark, scaled};
use crate::windows::{appearance::Palette, dashboard_drawer::text, theme};
use chrono::{Datelike, Days, NaiveDate};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};
use std::collections::BTreeSet;
use std::time::Duration;

const DAYS: u64 = 182;
const SHARES: usize = 5;

pub(super) struct Open {
    pub(super) row: Row,
    /// The day that was picked in the calendar.
    pub(super) day: Option<NaiveDate>,
    /// The period of the window in the Dashboard. The page in the main window has the list's.
    pub(super) span: Span,
    pub(super) choices: Choices,
}

impl Open {
    pub(super) fn new(row: Row, span: Span) -> Self {
        Self {
            row,
            day: None,
            span,
            choices: Choices::default(),
        }
    }

    /// What the list knows already, before the person's own answer is there.
    pub(super) fn known(&self, listed: Span, span: Span) -> Option<Standing> {
        let row = &self.row;
        (listed == span && row.rank > 0).then_some(Standing {
            rank: row.rank,
            people: 0,
            tokens: row.tokens,
            cost: row.cost,
            moved: row.moved,
        })
    }
}

/// What somebody chose about a person.
pub(super) enum Change {
    Follow(bool),
    /// Whether this is their own account.
    Mine(bool),
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum FollowState {
    Own,
    Yes,
    No,
    /// Too many people are followed already.
    Full,
}

impl FollowState {
    fn name(self, ui: &Ui) -> String {
        match self {
            Self::Own => String::new(),
            Self::Yes => phrase(ui, "Following").to_owned(),
            Self::No => phrase(ui, "Follow").to_owned(),
            Self::Full => fill(ui, "Limit: {count} follows", &[("count", &MOST_FOLLOWED)]),
        }
    }
}

/// Whether to follow somebody and whether it is their own account, beside the name in the
/// Dashboard.
pub(super) fn pill(ui: &mut Ui, state: FollowState) -> Option<Change> {
    let look = Look::of(ui);
    let mut change = None;
    if state != FollowState::Own {
        let name = state.name(ui);
        let on = state == FollowState::Yes;
        let color = if on { look.accent } else { look.text };
        let label = RichText::new(&name).font(font(ui, 12.0)).color(color);
        let label = egui::WidgetText::from(label).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
        let mark = if state == FollowState::Full {
            0.0
        } else {
            16.0
        };
        let size = vec2(label.size().x + mark + 24.0, 26.0);
        let sense = match state {
            FollowState::Full => Sense::hover(),
            _ => Sense::click(),
        };
        let (rect, button) = ui.allocate_exact_size(size, sense);
        button.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, sense.senses_click(), on, &name)
        });
        let painter = ui.painter();
        if on {
            painter.rect_filled(rect, 13, look.tint(look.accent, 0.13));
        } else {
            let fill = if button.hovered() { 0.07 } else { 0.0 };
            painter.rect_filled(rect, 13, look.overlay(fill));
            let line = Stroke::new(1.0, look.line(0.24));
            painter.rect_stroke(rect, 13, line, StrokeKind::Inside);
        }
        if mark > 0.0 {
            let icon = if on { icons::CHECK } else { icons::PLUS };
            let center = rect.left_center() + vec2(17.0, 0.0);
            let place = Rect::from_center_size(center, vec2(11.0, 11.0));
            icons::paint(painter, icon, place, color);
        }
        let at = pos2(
            rect.left() + 12.0 + mark,
            rect.center().y - label.size().y / 2.0,
        );
        painter.galley(at, label, color);
        ring(ui, rect, 13.0, &button);
        if button.clicked() {
            change = Some(Change::Follow(!on));
        }
    }
    let own = state == FollowState::Own;
    let name = if own { "Not me" } else { "This is me" };
    if link(ui, phrase(ui, name), true).clicked() {
        change = Some(Change::Mine(!own));
    }
    change
}

fn period_name(span: Span) -> &'static str {
    match span {
        Span::Day => "Today",
        Span::Week => "This week",
        Span::Month => "This month",
        Span::All => "All time",
    }
}

impl Leaderboard {
    pub(super) fn person_ui(&mut self, ui: &mut Ui, words: &Words, age: Duration) {
        let Some(open) = self.view.open.take() else {
            return;
        };
        let (row, mut day) = (open.row.clone(), open.day);
        let ask = Ask::Person(row.id);
        self.client.want(ui.ctx(), ask.clone(), age);
        if let Some(ask) = self.near_ask() {
            self.client.want(ui.ctx(), ask, age);
        }
        self.want_faces(ui, [row.id]);
        let person = self.client.person(row.id);
        let person = person.as_deref();
        let failure = self.client.failure(&ask);
        let mut back = ui.input(|input| input.key_pressed(egui::Key::Escape));
        let me = self.saved.me == Some(row.id);
        let mut change = None;
        ui.horizontal(|ui| {
            back |= back_button(ui).clicked();
            if me {
                return;
            }
            let state = self.follow_state(row.id);
            let (name, full) = (state.name(ui), state == FollowState::Full);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if link(ui, &name, !full).clicked() {
                    change = Some(Change::Follow(state != FollowState::Yes));
                }
            });
        });
        let mut retry = false;
        if failure == Some(Failure::Missing) {
            let reason = "This account is not shown on the leaderboard.";
            empty(ui, phrase(ui, reason));
        } else {
            super::super::page_scroll()
                .id_salt(("leaderboard-person", row.id))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if let Some(own) = claim(ui, &row, person, me) {
                        change = Some(Change::Mine(own));
                    }
                    self.place_ui(ui, words, &open, person, me);
                    if failure.is_some() && person.is_none() {
                        ui.add_space(16.0);
                        retry = unreachable(ui);
                        return;
                    }
                    self.usage_ui(ui, words, person, &mut day);
                    ui.add_space(12.0);
                });
        }
        if let Some(change) = change {
            self.keep(row.id, change);
        }
        if retry {
            self.client.retry(&ask);
            self.view.fresh = true;
        }
        if back {
            self.view.fresh = true;
            ui.ctx().request_repaint();
        } else {
            self.view.open = Some(Open { day, ..open });
        }
    }

    pub(super) fn follow_state(&self, id: u64) -> FollowState {
        let following = &self.saved.following;
        match () {
            () if self.saved.me == Some(id) => FollowState::Own,
            () if following.contains(&id) => FollowState::Yes,
            () if following.len() >= MOST_FOLLOWED => FollowState::Full,
            () => FollowState::No,
        }
    }

    pub(super) fn keep(&mut self, id: u64, change: Change) {
        self.save(|saved| match change {
            Change::Follow(true) => saved.following.push(id),
            Change::Follow(false) => saved.following.retain(|own| *own != id),
            Change::Mine(own) => saved.me = own.then_some(id),
        });
    }

    /// The rank in the chosen period and what it is made of.
    fn place_ui(&self, ui: &mut Ui, words: &Words, open: &Open, person: Option<&Person>, me: bool) {
        let look = Look::of(ui);
        let place = match person {
            Some(person) => person.standing(self.view.span, self.view.sort),
            None => open.known(self.view.span, self.view.span),
        };
        let ranks = person.map_or_else(Vec::new, |person| {
            person.ranks(self.view.span, self.view.sort)
        });
        let best = best(ui, self.view.span, &ranks);
        heading(
            ui,
            phrase(ui, period_name(self.view.span)),
            &best.unwrap_or_default(),
            16.0,
        );
        let number = place.map(|place| {
            let people = (place.people > 0).then_some(place.people);
            (place.rank, people)
        });
        standing(ui, words.language, number, &ranks, RISE);
        if let Some(place) = place.filter(|place| place.moved != 0) {
            ui.add_space(2.0);
            moved(ui, place.moved, scaled(ui, 12.0));
        }
        ui.add_space(10.0);
        facts(ui, words, place);
        ui.add_space(11.0);
        rule(ui);
        let mine = self.mine().filter(|_| !me);
        if let Some((mine, place)) = mine.zip(place) {
            let value = |tokens: u64, cost: f64| match self.view.sort {
                super::Sort::Tokens => tokens as f64,
                super::Sort::Cost => cost,
            };
            let gap = value(place.tokens, place.cost) - mine.value(self.view.sort);
            let text = match gap >= 0.0 {
                true => "{value} more than you",
                false => "{value} less than you",
            };
            let value = words.short(gap.abs(), self.view.sort);
            ui.add_space(6.0);
            let line = fill(ui, text, &[("value", &value)]);
            ui.label(
                RichText::new(line)
                    .font(font(ui, 12.0))
                    .color(look.readable()),
            );
        }
    }

    /// The days of half a year, then the tools and models of the period or of one day.
    fn usage_ui(
        &self,
        ui: &mut Ui,
        words: &Words,
        person: Option<&Person>,
        day: &mut Option<NaiveDate>,
    ) {
        let streak = person.map(|person| person.streak());
        let streak = streak.map(|days| fill(ui, "{days}-day streak", &[("days", &days)]));
        heading(
            ui,
            phrase(ui, "Past six months"),
            &streak.unwrap_or_default(),
            16.0,
        );
        let shown = Calendar {
            days: DAYS,
            picked: *day,
            lit: None,
        };
        if let Some(date) = calendar(ui, person, shown) {
            // A second press brings the period back.
            *day = (*day != Some(date)).then_some(date);
        }
        let Some(person) = person else {
            return;
        };
        if let Some(date) = *day {
            ui.add_space(14.0);
            if back_to_period(ui, words, date, person.day(date), self.view.span) {
                *day = None;
            }
        }
        let (mix, _, title) = person.during(ui, self.view.span, *day);
        for models in [false, true] {
            let shares = if models { &mix.models } else { &mix.tools };
            if !shares.is_empty() {
                ui.add_space(16.0);
                shares_of(ui, words, &mix, models, &title, SHARES);
            }
        }
    }
}

impl Person {
    /// What was used in a period or on one day, and what to call that beside a title.
    pub(super) fn during(
        &self,
        ui: &Ui,
        span: Span,
        day: Option<NaiveDate>,
    ) -> (Mix, Totals, String) {
        let (mix, title) = match day {
            Some(date) => (self.day(date).map(|day| &day.mix), String::new()),
            None => (self.mix(span), phrase(ui, period_name(span)).to_owned()),
        };
        let mix = mix.cloned().unwrap_or_default();
        let totals = mix.totals;
        (mix, totals, title)
    }
}

/// The best rank of a line, when it moved at all.
pub(super) fn best(ui: &Ui, span: Span, ranks: &[u64]) -> Option<String> {
    let best = ranks.iter().min()?;
    let moved = span.has_trend() && ranks.iter().any(|rank| rank != best);
    moved.then(|| fill(ui, "Best #{rank}", &[("rank", best)]))
}

/// The tokens and the cost of a period.
pub(super) fn facts(ui: &mut Ui, words: &Words, place: Option<Standing>) {
    let look = Look::of(ui);
    let figures = [
        (place.map(|place| words.tokens(place.tokens)), "Tokens"),
        (place.map(|place| words.cost(place.cost)), "Cost"),
    ];
    let height = scaled(ui, 38.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let half = rect.width() / 2.0;
    for (index, (figure, name)) in figures.into_iter().enumerate() {
        let left = rect.left() + index as f32 * half;
        let figure = figure.unwrap_or_else(|| "—".into());
        let mut size = scaled(ui, 17.0);
        let layout = |size: f32| {
            let text = display(ui, &figure).size(size).color(look.text);
            egui::WidgetText::from(text).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            )
        };
        // A long number gets smaller instead of losing its end.
        let wide = layout(size).size().x;
        if wide > half - 8.0 {
            size *= (half - 8.0) / wide;
        }
        let figure = layout(size);
        ui.painter()
            .galley(pos2(left, rect.top()), figure, look.text);
        let at = pos2(left, rect.bottom());
        let small = font(ui, 11.5);
        let name = phrase(ui, name);
        text(ui, at, Align2::LEFT_BOTTOM, name, small, look.muted, half);
    }
}

/// The day that was picked, and the way back to the period. Returns whether that was pressed.
pub(super) fn back_to_period(
    ui: &mut Ui,
    words: &Words,
    date: NaiveDate,
    day: Option<&Day>,
    span: Span,
) -> bool {
    let look = Look::of(ui);
    let (tokens, cost) = day.map_or((0, 0.0), |day| (day.tokens, day.cost));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let small = |text: String, color| {
            let text = RichText::new(text).font(font(ui, 12.0));
            egui::Label::new(text.color(color))
        };
        let labels = [
            small(words.language.short_date(date), look.text),
            small(words.tokens(tokens), look.muted),
            small(words.cost(cost), look.muted),
        ];
        for label in labels {
            ui.add(label);
        }
        let right = egui::Layout::right_to_left(egui::Align::Center);
        ui.with_layout(right, |ui| {
            link(ui, phrase(ui, period_name(span)), true).clicked()
        })
        .inner
    })
    .inner
}

/// The tools or the models of a period, the largest first.
pub(super) fn shares_of(
    ui: &mut Ui,
    words: &Words,
    mix: &Mix,
    models: bool,
    title: &str,
    most: usize,
) {
    let look = Look::of(ui);
    let palette = Palette::workspace(ui);
    let language = words.language;
    if models {
        heading(ui, language.text(Text::Models), title, 0.0);
        shares(ui, words, &mix.models, most, |share| {
            if share.name == OTHER {
                return (language.phrase("Other models"), look.muted, None);
            }
            let vendor = theme::model_vendor(&share.name);
            let mark = vendor.map(|vendor| Mark::Vendor(Some(vendor)));
            (&share.name, palette.model_color(&share.name), mark)
        });
    } else {
        heading(ui, language.text(Text::Tools), title, 0.0);
        shares(ui, words, &mix.tools, most, |share| {
            match tool(&share.name) {
                Some(tool) => (
                    tool.name(),
                    palette.tool_color(tool),
                    Some(Mark::Tool(tool)),
                ),
                None => (&share.name, palette.vendor("default"), None),
            }
        });
    }
}

/// What has no public name is many things at once.
const OTHER: &str = "other";

fn back_button(ui: &mut Ui) -> egui::Response {
    let look = Look::of(ui);
    let name = phrase(ui, "Leaderboard");
    let label = RichText::new(name).font(font(ui, 12.0));
    let label = egui::WidgetText::from(label).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let size = vec2(24.0 + label.size().x, 28.0);
    let (rect, back) = ui.allocate_exact_size(size, Sense::click());
    back.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let lit = back.hovered() || back.has_focus();
    let color = if lit { look.text } else { look.muted };
    let mark = Rect::from_center_size(rect.left_center() + vec2(6.0, 0.0), vec2(12.0, 12.0));
    icons::paint(ui.painter(), icons::ARROW_LEFT, mark, color);
    let at = rect.left_center() + vec2(18.0, -label.size().y / 2.0);
    ui.painter()
        .galley_with_override_text_color(at, label, color);
    ring(ui, rect, 6.0, &back);
    back
}

/// Who it is, with whether somebody said that this is their account, or that it isn't.
fn claim(ui: &mut Ui, row: &Row, person: Option<&Person>, me: bool) -> Option<bool> {
    ui.add_space(10.0);
    let name = phrase(ui, if me { "Not me" } else { "This is me" });
    let width = drawer_width(ui, name, 12.0);
    let line = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 40.0));
    ui.scope(|ui| {
        ui.set_max_width(line.width() - width - GAP);
        identity(ui, row, person);
    });
    let place = line.with_min_x(line.right() - width);
    let place = egui::UiBuilder::new()
        .max_rect(place)
        .layout(egui::Layout::right_to_left(egui::Align::Center));
    let pressed = ui
        .scope_builder(place, |ui| link(ui, name, true).clicked())
        .inner;
    ui.add_space(13.0);
    rule(ui);
    pressed.then_some(!me)
}

/// The picture, the name and the way to GitHub, as wide as there is room.
pub(super) fn identity(ui: &mut Ui, row: &Row, person: Option<&Person>) {
    let look = Look::of(ui);
    let (login, title) = match person {
        Some(person) if !person.name.is_empty() => (&person.login, person.name.as_str()),
        Some(person) => (&person.login, person.login.as_str()),
        None => (&row.login, row.title()),
    };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
    face(ui, row, pos2(rect.left() + 18.0, rect.center().y), 36.0);
    let left = rect.left() + 47.0;
    let room = rect.right() - left;
    let middle = rect.center().y;
    let name = font(ui, 14.0);
    let at = pos2(left, middle - 1.0);
    text(ui, at, Align2::LEFT_BOTTOM, title, name, look.text, room);
    let id = ui.scope_id().with("leaderboard-github");
    let line = Rect::from_min_size(pos2(left, middle + 2.0), vec2(room, 16.0));
    let github = ui.interact(line, id, Sense::click());
    let label = format!("GitHub @{login}");
    github.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, &label));
    let lit = github.hovered() || github.has_focus();
    let color = if lit { look.text } else { look.muted };
    let mark = line.left_center() + vec2(6.0, 0.0);
    crate::desktop_look::marks::paint(ui, Mark::Provider("github"), mark, 12.0, color);
    let at = line.left_center() + vec2(17.0, 0.0);
    let small = font(ui, 12.0);
    let login = format!("@{login}");
    text(
        ui,
        at,
        Align2::LEFT_CENTER,
        &login,
        small,
        color,
        room - 17.0,
    );
    ring(ui, line.expand(2.0), 5.0, &github);
    if github.on_hover_cursor(CursorIcon::PointingHand).clicked()
        && let Some(page) = github_page(login.trim_start_matches('@'))
    {
        ui.ctx().open_url(egui::OpenUrl::new_tab(page));
    }
}

/// The page of a GitHub account. The name comes from the service, so nothing else gets through.
fn github_page(login: &str) -> Option<String> {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
    let valid = !login.is_empty() && login.len() <= 39 && login.bytes().all(plain);
    valid.then(|| format!("https://github.com/{login}"))
}

pub(super) fn drawer_width(ui: &Ui, text: &str, size: f32) -> f32 {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font(ui, size), Color32::PLACEHOLDER);
    galley.size().x.ceil() + 1.0
}

fn rule(ui: &mut Ui) {
    let line = Stroke::new(1.0, Look::of(ui).line(0.06));
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, line);
}

/// The name of a part of the page, with something about it at the right.
pub(super) fn heading(ui: &mut Ui, title: &str, detail: &str, above: f32) {
    let look = Look::of(ui);
    ui.add_space(above);
    let height = scaled(ui, 15.0);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, title));
    let small = || font(ui, 12.0);
    let own = text(
        ui,
        rect.right_center(),
        Align2::RIGHT_CENTER,
        detail,
        small(),
        look.muted,
        rect.width() * 0.6,
    );
    let room = own.left() - GAP - rect.left();
    let at = rect.left_center();
    text(
        ui,
        at,
        Align2::LEFT_CENTER,
        title,
        small(),
        look.muted,
        room,
    );
    ui.add_space(7.0);
}

/// Which days a calendar shows.
#[derive(Clone, Copy)]
pub(super) struct Calendar<'a> {
    /// How many before today.
    pub(super) days: u64,
    pub(super) picked: Option<NaiveDate>,
    /// The days that stay bright, when a figure lights up its own.
    pub(super) lit: Option<&'a BTreeSet<NaiveDate>>,
}

/// The days up to today, as wide as the page. Returns the day that was pressed.
pub(super) fn calendar(
    ui: &mut Ui,
    person: Option<&Person>,
    shown: Calendar<'_>,
) -> Option<NaiveDate> {
    let (count, picked) = (shown.days, shown.picked);
    const GAPS: f32 = 0.25;
    let today = person.map_or_else(|| chrono::Utc::now().date_naive(), |person| person.today);
    let first = today.checked_sub_days(Days::new(count))?;
    let lead = first.weekday().num_days_from_sunday() as usize;
    let weeks = (count as usize + 1 + lead).div_ceil(7);
    let pitch = ui.available_width() / (weeks as f32 - GAPS);
    let cell = pitch * (1.0 - GAPS);
    let height = pitch * 7.0 + scaled(ui, 12.0);
    let (rect, area) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let look = Look::of(ui);
    let language = desktop_locale::language(ui);
    let palette = Palette::workspace(ui);
    let id = area.id.with("day");
    let date_at = |index: usize| first + Days::new(index as u64);
    let index_of = |date: NaiveDate| (date - first).num_days().clamp(0, count as i64) as usize;
    let mut focus = ui
        .data(|data| data.get_temp::<NaiveDate>(id))
        .unwrap_or(today);
    let mut chosen = None;
    if area.has_focus() && person.is_some() {
        let moves = [
            (egui::Key::ArrowLeft, -7),
            (egui::Key::ArrowRight, 7),
            (egui::Key::ArrowUp, -1),
            (egui::Key::ArrowDown, 1),
            (egui::Key::Home, -(count as i64)),
            (egui::Key::End, count as i64),
        ];
        ui.memory_mut(|memory| {
            let filter = egui::EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                ..Default::default()
            };
            memory.set_focus_lock_filter(area.id, filter);
        });
        for (key, step) in moves {
            if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key)) {
                let next = (index_of(focus) as i64 + step).clamp(0, count as i64);
                focus = date_at(next as usize);
            }
        }
        ui.data_mut(|data| data.insert_temp(id, focus));
    }
    let tokens = |date| {
        person
            .and_then(|person| person.day(date))
            .map_or(0, |day| day.tokens)
    };
    let spoken = format!(
        "{} · {}",
        language.short_date(focus),
        language.count(tokens(focus))
    );
    area.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &spoken));
    let peak = (person.iter().flat_map(|person| &person.days))
        .filter(|day| day.date >= first)
        .map(|day| day.tokens)
        .max()
        .unwrap_or(0);
    let pointer = area.hover_pos();
    let pressed = area.clicked();
    for index in 0..=count as usize {
        let date = date_at(index);
        let place = index + lead;
        let at = rect.min + vec2((place / 7) as f32, (place % 7) as f32) * pitch;
        let tile = Rect::from_min_size(at, vec2(cell, cell));
        let level = tile_level(u128::from(tokens(date)), u128::from(peak));
        let color = match level {
            0 => look.overlay(0.03),
            _ => palette.activity(level),
        };
        let lit = shown
            .lit
            .is_none_or(|lit| lit.is_empty() || lit.contains(&date));
        let color = if lit {
            color
        } else {
            color.gamma_multiply(0.22)
        };
        let painter = ui.painter();
        painter.rect_filled(tile, cell / 5.0, color);
        // A month that has just begun at the edge would be cut off.
        if date.day() == 1 && rect.right() - at.x > scaled(ui, 18.0) {
            painter.text(
                pos2(at.x, rect.bottom()),
                Align2::LEFT_BOTTOM,
                language.short_month(date),
                font(ui, 9.0),
                look.line(0.5),
            );
        }
        if person.is_none() {
            continue;
        }
        let line = if picked == Some(date) {
            Some(Stroke::new(1.2, look.text))
        } else if area.has_focus() && focus == date {
            Some(Stroke::new(1.5, look.accent))
        } else {
            None
        };
        if let Some(line) = line {
            painter.rect_stroke(tile, cell / 5.0, line, StrokeKind::Outside);
        }
        if pointer.is_some_and(|pointer| tile.expand(pitch * GAPS / 2.0).contains(pointer)) {
            let hover = ui.interact(tile, id.with(date), Sense::hover());
            chart_tooltip(&hover, tile.center_top(), |ui| {
                day_tooltip(ui, date, u128::from(tokens(date)), None, false);
            });
            if pressed {
                chosen = Some(date);
            }
        }
    }
    if pressed && pointer.is_none() && person.is_some() {
        chosen = Some(focus);
    }
    chosen
}

/// The largest shares with their logo, a bar, tokens and what they cost.
fn shares<'a>(
    ui: &mut Ui,
    words: &Words,
    all: &'a [Share],
    most: usize,
    describe: impl Fn(&'a Share) -> (&'a str, Color32, Option<Mark<'a>>),
) {
    let look = Look::of(ui);
    let mut top: Vec<_> = all.iter().take(most).collect();
    top.sort_by_key(|share| share.name == OTHER);
    let largest = top
        .iter()
        .map(|share| share.tokens)
        .max()
        .unwrap_or(0)
        .max(1);
    let rows: Vec<_> = top
        .into_iter()
        .map(|share| {
            let figures = [
                words.short(share.tokens as f64, super::Sort::Tokens),
                words.cost(share.cost),
            ];
            (share, describe(share), figures)
        })
        .collect();
    let widest = |text: &dyn Fn(usize) -> String| {
        let widths = (0..rows.len()).map(|index| drawer_width(ui, &text(index), 12.0));
        widths.fold(0.0, f32::max)
    };
    let names = widest(&|index| rows[index].1.0.to_owned());
    let tokens = widest(&|index| rows[index].2[0].clone());
    let costs = widest(&|index| rows[index].2[1].clone());
    let height = scaled(ui, 15.0) + 8.0;
    for (share, (name, color, mark), [count, cost]) in &rows {
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let spoken = format!("{name} · {count} · {cost}");
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &spoken));
        let middle = rect.center().y;
        let center = pos2(rect.left() + 6.5, middle);
        match mark {
            Some(mark) => {
                super::super::display_options::list_mark(
                    ui,
                    *mark,
                    center,
                    13.0,
                    [look.text, *color],
                );
            }
            None => drop(ui.painter().circle_filled(center, 4.0, *color)),
        }
        let left = rect.left() + 21.0;
        let names = names.min(rect.width() * 0.46);
        let small = || font(ui, 12.0);
        let cell = |right: f32, figure: &str, color: Color32| {
            let at = pos2(right, middle);
            text(
                ui,
                at,
                Align2::RIGHT_CENTER,
                figure,
                small(),
                color,
                tokens.max(costs),
            );
        };
        cell(rect.right(), cost, look.muted);
        let end = rect.right() - costs - 8.0;
        cell(end, count, look.text);
        let at = pos2(left, middle);
        text(ui, at, Align2::LEFT_CENTER, name, small(), look.text, names);
        let track = Rect::from_min_max(
            pos2(left + names + 8.0, middle - 2.5),
            pos2(end - tokens - 8.0, middle + 2.5),
        );
        if track.width() > 8.0 {
            let painter = ui.painter();
            painter.rect_filled(track, 3.0, look.overlay(0.08));
            let length = track.width() * (share.tokens as f64 / largest as f64) as f32;
            let bar = track.with_max_x(track.left() + length);
            painter.rect_filled(bar, 3.0, quiet(ui, *color));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_github_name_becomes_a_link() {
        let page = github_page("some-one1");
        assert_eq!(page.as_deref(), Some("https://github.com/some-one1"));
        for wrong in ["", "a/b", "a?b", "a b", "ü", &"a".repeat(40)] {
            assert_eq!(github_page(wrong), None, "{wrong}");
        }
    }
}
