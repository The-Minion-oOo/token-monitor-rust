//! The page that the Model Intelligence plugin adds to the Dashboard window.

mod chart;
mod estimate;
mod explorer;
mod ranking;
mod words;

use super::appearance::Palette;
use super::usage_query::{Answer, Reply};
use super::{Period, theme};
use crate::desktop_locale::{self, Language, phrase};
use crate::desktop_look::{self, Look, bold_font, font, icons, marks, paint, rows};
use crate::desktop_plugins::model_intelligence::{
    Metric, Model, Places, Profile, Ranked, Reading, Scores, Status, pair, rank,
};
use crate::usage::ModelTotal;
use chrono::{DateTime, Datelike, Local, NaiveDate, Timelike, Utc};
use eframe::egui::{
    self, Align, Color32, CornerRadius, Galley, Layout, Pos2, Rect, Response, RichText, Role,
    Sense, Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use ranking::Column;
use std::sync::Arc;
use words::Words;

/// The page is one column up to this width.
const NARROW: f32 = 860.0;

pub(super) struct Frame {
    pub(super) reading: Reading,
    /// What the user's models used, while the page shows them.
    pub(super) usage: Option<Reply>,
}

impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        let same = match (&self.reading, &other.reading) {
            (Reading::Ready(status), Reading::Ready(other)) => Arc::ptr_eq(status, other),
            (Reading::Unreadable, Reading::Unreadable) => true,
            _ => false,
        };
        same && self.usage == other.usage
    }
}

/// What the page keeps while the Dashboard window is open.
pub(super) struct View {
    metric: Metric,
    /// The models A and B, once they were chosen.
    selected: Option<String>,
    comparison: Option<String>,
    sort: Column,
    descending: bool,
    search: String,
    provider: Option<String>,
    efficient: bool,
    /// Only the models that the user used.
    mine: bool,
    heatmap: bool,
    explorer: explorer::View,
    /// How much shorter each card at the top is than the other.
    spare: [f32; 2],
    kept: Kept,
    list: Option<ranking::List>,
}

/// What only changes with the scores, the category or the user's usage, so that a page nobody
/// touches doesn't sort and count again.
#[derive(Default)]
struct Kept {
    scores: Option<(Arc<Scores>, Metric)>,
    /// The ranking, with where each model is in the scores.
    order: Vec<(usize, f64, f64, usize, bool)>,
    places: Arc<[Places]>,
    providers: Arc<[String]>,
    usage: Option<Arc<[ModelTotal]>>,
    profile: Option<Arc<Profile>>,
}

impl Kept {
    /// Returns whether something changed.
    fn update(
        &mut self,
        scores: &Arc<Scores>,
        metric: Metric,
        usage: Option<&Arc<[ModelTotal]>>,
    ) -> bool {
        let held = self.scores.as_ref();
        let same_scores = held.is_some_and(|(held, _)| Arc::ptr_eq(held, scores));
        let same_rows = same_scores && held.is_some_and(|(_, held)| *held == metric);
        if !same_rows {
            let rows = rank(&scores.models, metric);
            let places = Metric::ALL.map(|metric| Places::new(&rows, metric));
            self.places = places.into();
            let vendors = rows.iter().map(|row| row.model.vendor());
            let vendors: std::collections::BTreeSet<_> = vendors.collect();
            self.providers = vendors.into_iter().map(str::to_owned).collect();
            let row =
                |row: &Ranked<'_>| (row.index, row.score, row.price, row.position, row.efficient);
            self.order = rows.iter().map(row).collect();
            self.scores = Some((scores.clone(), metric));
        }
        let same_usage = match (&self.usage, usage) {
            (Some(held), Some(usage)) => Arc::ptr_eq(held, usage),
            (held, usage) => held.is_none() && usage.is_none(),
        };
        if !same_scores || !same_usage {
            let profile = usage.map(|usage| Profile::new(&scores.models, usage));
            self.profile = profile.filter(|profile| !profile.is_empty()).map(Arc::new);
            self.usage = usage.cloned();
        }
        !same_rows || !same_usage
    }

    fn rows<'a>(&self, models: &'a [Model]) -> Vec<Ranked<'a>> {
        let row = |&(index, score, price, position, efficient): &_| Ranked {
            model: &models[index],
            index,
            score,
            price,
            position,
            efficient,
        };
        self.order.iter().map(row).collect()
    }
}

impl Default for View {
    fn default() -> Self {
        Self {
            metric: Metric::Intelligence,
            selected: None,
            comparison: None,
            sort: Column::Score(Metric::Intelligence),
            descending: true,
            search: String::new(),
            provider: None,
            efficient: false,
            mine: false,
            heatmap: false,
            explorer: explorer::View::default(),
            spare: [0.0; 2],
            kept: Kept::default(),
            list: None,
        }
    }
}

/// What was pressed on the page.
enum Press {
    /// Makes the model A.
    Pick(String),
    /// Makes the model B.
    Compare(String),
    Metric(Metric),
    /// Goes to a category with the same two models.
    Both(Metric),
    Reset,
}

impl View {
    pub(super) fn mine(&self) -> bool {
        self.mine
    }

    /// Drops what the page worked out from the user's usage.
    pub(super) fn forget_usage(&mut self) {
        self.kept.usage = None;
        self.kept.profile = None;
        self.list = None;
    }

    #[cfg(test)]
    pub(super) fn show_mine(&mut self) {
        self.mine = true;
    }

    /// A new category keeps the choice of the user's models.
    fn reset_filters(&mut self) {
        self.search.clear();
        self.efficient = false;
        self.provider = None;
        self.sort = Column::Score(self.metric);
        self.descending = true;
    }

    fn press(&mut self, press: Press, page: &Page<'_>) {
        let [active, reference] = [page.active, page.reference].map(|row| page.id(row));
        match press {
            Press::Pick(id) => {
                if reference == Some(&*id) {
                    self.comparison = active.map(str::to_owned);
                }
                self.selected = Some(id);
            }
            Press::Compare(id) => self.comparison = Some(id),
            Press::Metric(metric) => {
                self.metric = metric;
                self.reset_filters();
            }
            Press::Both(metric) => {
                self.selected = active.map(str::to_owned);
                self.comparison = reference.map(str::to_owned);
                self.press(Press::Metric(metric), page);
            }
            Press::Reset => {
                self.explorer = explorer::View::default();
                self.selected = None;
                self.comparison = None;
                self.mine = false;
                self.reset_filters();
            }
        }
    }
}

/// Everything the parts of the page draw from.
struct Page<'a> {
    words: Words,
    language: Language,
    look: Look,
    palette: Palette,
    status: &'a Status,
    metric: Metric,
    rows: Vec<Ranked<'a>>,
    /// The places of the scores of each category.
    places: Arc<[Places]>,
    providers: Arc<[String]>,
    /// Where the models A and B are in `rows`.
    active: Option<usize>,
    reference: Option<usize>,
    /// The answer about the user's models, while the page shows them.
    usage: Option<&'a Answer>,
    /// The user's models among those with scores, unless there are none.
    profile: Option<Arc<Profile>>,
}

impl<'a> Page<'a> {
    /// Whether the table has room for this model: any, or only those the user used.
    fn listed(&self, model: &Model) -> bool {
        self.usage.is_none() || self.used(model).is_some()
    }

    fn used(&self, model: &Model) -> Option<u64> {
        self.profile.as_ref()?.tokens(model)
    }

    /// The tokens of a model beside its name.
    fn usage_text(&self, model: &Model) -> Option<String> {
        let tokens = self.used(model)?;
        Some(format!(
            "{} {}",
            self.language.count(tokens),
            self.words.tokens
        ))
    }

    /// Why the table is empty.
    fn empty_text(&self, ui: &Ui) -> &'static str {
        match self.usage {
            None => self.words.empty,
            Some(Answer::Checking) => self.words.checking,
            Some(Answer::Unavailable) => self.words.unavailable,
            Some(Answer::Missing) => phrase(
                ui,
                "Another device has not shared its models for all of these days",
            ),
            Some(Answer::Ready(_)) => self.words.unused,
            Some(Answer::Denied) => phrase(
                ui,
                "Allow the plugin to use your totals by model in Settings → Plugins",
            ),
        }
    }

    /// What a model costs: the user's own usage with it, or a million tokens.
    fn cost(&self, row: &Ranked<'_>) -> f64 {
        let profile = self.profile.as_ref();
        profile.map_or(row.price, |profile| profile.cost(row.model))
    }

    fn cost_text(&self, row: &Ranked<'_>) -> String {
        let cost = self.cost(row);
        if self.profile.is_none() {
            return self.money(cost);
        }
        // Five digits are enough for an estimate.
        self.money(format!("{cost:.4e}").parse().unwrap_or(cost))
    }

    fn cost_unit(&self) -> &'static str {
        if self.profile.is_some() {
            self.words.estimate
        } else {
            self.words.unit
        }
    }

    fn id(&self, row: Option<usize>) -> Option<&'a str> {
        row.map(|row| self.rows[row].model.id.as_str())
    }

    fn slot(&self, index: usize) -> Option<&'static str> {
        if self.active == Some(index) {
            Some("A")
        } else {
            (self.reference == Some(index)).then_some("B")
        }
    }

    fn metric_name(&self, metric: Metric) -> &'static str {
        match metric {
            Metric::Intelligence => self.words.intelligence,
            Metric::Engineering => self.words.engineering,
            Metric::Design => self.words.ui,
        }
    }

    fn index_name(&self) -> &'static str {
        match self.metric {
            Metric::Intelligence => self.words.index,
            Metric::Engineering => self.words.engineering_index,
            Metric::Design => self.words.design_index,
        }
    }

    /// A price with at most six decimals and no others than it needs.
    fn money(&self, amount: f64) -> String {
        format!("${}", self.language.decimal(trimmed(amount, 6)))
    }

    fn color(&self, model: &Model) -> Color32 {
        vendor_color(self.palette, model.vendor())
    }

    fn mark(&self, ui: &Ui, model: &Model, center: Pos2, size: f32, color: Color32) {
        let vendor = theme::model_vendor(&model.id).or_else(|| known(vendor_key(model.vendor())));
        match vendor {
            Some(vendor) => {
                marks::paint(ui, marks::Mark::Vendor(Some(vendor)), center, size, color)
            }
            None => {
                ui.painter().circle_filled(center, size / 4.0, color);
            }
        }
    }
}

/// `value` rounded to `digits` decimals without zeros at the end.
fn trimmed(value: f64, digits: usize) -> String {
    let text = format!("{value:.digits$}");
    let text = match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.'),
        false => &text,
    };
    if text == "-0" { "0" } else { text }.to_owned()
}

/// A difference with its sign and at most two decimals.
fn signed(language: Language, value: f64) -> String {
    let text = trimmed(value, 2);
    let sign = if value > 0.0 && text != "0" { "+" } else { "" };
    language.decimal(format!("{sign}{text}"))
}

/// A share as a percentage with its sign and at most one decimal.
fn percentage(language: Language, share: f64) -> String {
    let text = trimmed(share * 100.0, 1);
    let sign = if share > 0.0 && text != "0" { "+" } else { "" };
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole, format!(".{fraction}")),
        None => (&*text, String::new()),
    };
    let space = match language {
        Language::Spanish => "\u{a0}",
        _ => "",
    };
    let fraction = language.decimal(fraction);
    format!("{sign}{}{fraction}{space}%", language.count(whole))
}

/// A date with a short month, as in "Dec 5, 2026".
fn medium_date(language: Language, date: NaiveDate) -> String {
    let (day, month, year) = (date.day(), language.short_month(date), date.year());
    match language {
        Language::TraditionalChinese | Language::SimplifiedChinese => language.date(date),
        Language::Korean => format!("{year}. {}. {day}.", date.month()),
        Language::Japanese => date.format("%Y/%m/%d").to_string(),
        Language::Portuguese => format!("{day} de {month}. de {year}"),
        Language::Spanish => format!("{day} {month} {year}"),
        _ => date.format("%b %-d, %Y").to_string(),
    }
}

/// A date in figures and the time in this time zone.
fn timestamp(language: Language, at: DateTime<Utc>) -> String {
    let at = at.with_timezone(&Local).naive_local();
    let date = language.numeric_date(at.date());
    let (afternoon, hour) = at.hour12();
    let minute = at.minute();
    match language {
        Language::TraditionalChinese => {
            let part = match at.hour() {
                0..5 => "凌晨",
                5..8 => "清晨",
                8..11 => "上午",
                11..13 => "中午",
                13..19 => "下午",
                _ => "晚上",
            };
            format!("{date} {part}{hour}:{minute:02}")
        }
        Language::Korean => {
            let part = if afternoon { "오후" } else { "오전" };
            format!("{date} {part} {hour}:{minute:02}")
        }
        Language::SimplifiedChinese => format!("{date} {}", at.format("%H:%M")),
        Language::Japanese => format!("{date} {}", at.format("%-H:%M")),
        Language::Portuguese => format!("{date}, {}", at.format("%H:%M")),
        Language::Spanish => format!("{date}, {}", at.format("%-H:%M")),
        _ => format!("{date}, {}", at.format("%-I:%M %p")),
    }
}

/// The app's own ID of a provider in the scores.
fn vendor_key(vendor: &str) -> &str {
    match vendor {
        "openai" => "codex",
        "anthropic" => "claude",
        "google" => "gemini",
        "x-ai" => "xai",
        "z-ai" => "zai",
        "moonshotai" => "kimi",
        "mistralai" => "mistral",
        other => other,
    }
}

/// The ID of a provider that the app has a color and a logo for.
fn known(key: &str) -> Option<&'static str> {
    let mut vendors = theme::VENDORS.iter().map(|(id, ..)| *id);
    vendors.find(|id| *id == key && key != "default")
}

fn vendor_name(vendor: &str) -> &str {
    match vendor {
        "openai" => "OpenAI",
        "anthropic" => "Anthropic",
        "google" => "Google",
        "x-ai" => "xAI",
        "z-ai" => "Z.ai",
        "moonshotai" => "Moonshot AI",
        "mistralai" => "Mistral AI",
        "amazon" => "Amazon",
        "baidu" => "Baidu",
        "inclusionai" => "inclusionAI",
        "kt" => "KT",
        "liquid" => "Liquid AI",
        "reflection" => "Reflection",
        "tencent" => "Tencent",
        "upstage" => "Upstage",
        other => {
            let mut vendors = theme::VENDORS.iter();
            let known = vendors.find(|(id, name, _)| *id == other && !name.is_empty());
            known.map_or(other, |(_, name, _)| name)
        }
    }
}

/// Logos in one ink need a color of their own on a chart.
const INKS: [u32; 3] = [0x000000, 0xffffff, 0x16191e];

fn vendor_color(palette: Palette, vendor: &str) -> Color32 {
    let key = vendor_key(vendor);
    let mut vendors = theme::VENDORS.iter();
    if vendors.any(|(id, _, rgb)| *id == key && key != "default" && !INKS.contains(rgb)) {
        return palette.vendor(key);
    }
    theme::hex(match vendor {
        "google" => 0x428cf4,
        "anthropic" => 0xe08154,
        "openai" => 0x13ad94,
        "minimax" => 0xae79e9,
        "qwen" => 0x8675ed,
        "z-ai" => 0xe2a22f,
        "deepseek" => 0x5174d8,
        "moonshotai" => 0xdf76a8,
        "x-ai" => 0x89a5c5,
        "mistralai" => 0xe49538,
        "stepfun" => 0x3da4be,
        "meta" => 0x6699f0,
        "xiaomi" => 0xf09454,
        "nvidia" => 0x77ab4d,
        "amazon" => 0xd99452,
        "cohere" => 0xcd7295,
        _ => 0x8999ae,
    })
}

fn galley(
    ui: &Ui,
    text: impl Into<String>,
    size: f32,
    strong: bool,
    color: Color32,
    width: f32,
) -> Arc<Galley> {
    let font = if strong {
        bold_font(ui, size)
    } else {
        font(ui, size)
    };
    ui.painter().layout(text.into(), font, color, width)
}

fn text(ui: &mut Ui, text: impl Into<String>, size: f32, strong: bool, color: Color32) -> Response {
    let font = if strong {
        bold_font(ui, size)
    } else {
        font(ui, size)
    };
    ui.label(RichText::new(text).font(font).color(color))
}

/// The badge that marks model A or B.
fn slot_badge(ui: &Ui, look: Look, center: Pos2, slot: &str, color: Color32) {
    let place = Rect::from_center_size(center, vec2(17.0, 17.0));
    ui.painter().rect_filled(place, 5, look.tint(color, 0.18));
    let ink = look.text.lerp_to_gamma(color, 0.65);
    let letter = galley(ui, slot, 10.0, true, ink, f32::INFINITY);
    let at = center - letter.size() / 2.0;
    ui.painter().galley(at, letter, ink);
}

/// A button in the style of the plugin controls. `on` is set for one that stays pressed.
fn button(ui: &mut Ui, label: &str, name: &str, on: Option<bool>) -> Response {
    let text = galley(ui, label, 12.0, false, Color32::WHITE, f32::INFINITY);
    let response = button_frame(ui, text.size().x + 20.0, name, on);
    let look = Look::of(ui);
    let color = if on == Some(true) {
        look.accent
    } else {
        look.text
    };
    let at = response.rect.center() - text.size() / 2.0;
    ui.painter()
        .galley_with_override_text_color(at, text, color);
    response
}

/// A button without its label.
fn button_frame(ui: &mut Ui, width: f32, name: &str, on: Option<bool>) -> Response {
    let look = Look::of(ui);
    let size = vec2(width, 28.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| match on {
        Some(on) => WidgetInfo::selected(Role::Button, enabled, on, name),
        None => WidgetInfo::labeled(Role::Button, enabled, name),
    });
    let on = on == Some(true);
    let fill = match (on, response.hovered()) {
        (true, _) => 0.11,
        (_, true) => 0.09,
        _ => 0.05,
    };
    let line = Stroke::new(1.0, look.line(if on { 0.22 } else { 0.13 }));
    let painter = ui.painter();
    crate::desktop_look::bordered(painter, rect, 8, look.overlay(fill), line);
    focus_ring(ui, &response, rect, 8);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: u8) {
    if desktop_look::outlined(response) {
        let look = Look::of(ui);
        let line = Stroke::new(1.5, look.tint(look.accent, 0.78));
        let radius = CornerRadius::same(radius + 2);
        ui.painter()
            .rect_stroke(rect.expand(2.0), radius, line, StrokeKind::Inside);
    }
}

/// A switch of the ranking in the shape of a button.
fn toggle(ui: &mut Ui, label: &str, on: &mut bool) {
    let look = Look::of(ui);
    let muted = look.readable();
    let text = galley(ui, label, 12.0, false, muted, f32::INFINITY);
    let size = vec2(text.size().x + 22.0, 28.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, *on, label));
    let (fill, line, color) = match (*on, response.hovered()) {
        (true, _) => (0.12, look.tint(look.accent, 0.55), look.text),
        (_, true) => (0.08, look.line(0.13), look.text),
        _ => (0.04, look.line(0.13), muted),
    };
    let line = Stroke::new(1.0, line);
    let painter = ui.painter();
    crate::desktop_look::bordered(painter, rect, 8, look.overlay(fill), line);
    focus_ring(ui, &response, rect, 8);
    let at = rect.center() - text.size() / 2.0;
    ui.painter()
        .galley_with_override_text_color(at, text, color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand);
}

/// The line, the corners and the fill that the menu and the search field share.
fn field_look(ui: &mut Ui) {
    let look = Look::of(ui);
    let visuals = ui.visuals_mut();
    visuals.text_edit_bg_color = Some(look.overlay(0.05));
    let widgets = &mut visuals.widgets;
    for state in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        state.weak_bg_fill = look.overlay(0.05);
        state.bg_stroke = Stroke::new(1.0, look.line(0.13));
        state.corner_radius = CornerRadius::same(8);
        state.expansion = 0.0;
    }
}

/// A menu of models or providers. Returns the option that was chosen.
fn select(
    ui: &mut Ui,
    name: &str,
    selected: &str,
    width: f32,
    options: impl Iterator<Item = (Option<String>, String)>,
) -> Option<Option<String>> {
    let mut chosen = None;
    field_look(ui);
    ui.spacing_mut().interact_size.y = 28.0;
    let selected_text = RichText::new(selected).font(font(ui, 12.0));
    let menu = rows::combo(("model-intelligence", name), selected_text);
    let menu = menu.width(width).truncate().show_ui(ui, |ui| {
        for (value, label) in options {
            if ui.selectable_label(label == selected, &label).clicked() {
                chosen = Some(value);
            }
        }
    });
    let id = menu.response.id;
    ui.ctx()
        .accesskit_node_builder(id, |node| node.set_label(name));
    chosen
}

/// The background of a card, which is drawn once the height of the card is known.
struct Card {
    background: egui::layers::ShapeIdx,
    corner: Pos2,
    width: f32,
    bottom: f32,
}

impl Card {
    fn begin(ui: &mut Ui, corner: Pos2, width: f32, id: &str, add: impl FnOnce(&mut Ui)) -> Self {
        let background = ui.painter().add(egui::Shape::Noop);
        let inside = Rect::from_min_size(corner, vec2(width, 1e5)).shrink2(vec2(18.0, 15.0));
        let builder = UiBuilder::new().id_salt(id).max_rect(inside);
        let mut child = ui.new_child(builder.layout(Layout::top_down(Align::Min)));
        child.spacing_mut().item_spacing = vec2(8.0, 0.0);
        add(&mut child);
        Self {
            background,
            corner,
            width,
            bottom: child.min_rect().bottom() + 15.0,
        }
    }

    fn end(self, ui: &mut Ui, page: &Page<'_>, bottom: f32) -> Rect {
        let size = vec2(self.width, bottom - self.corner.y);
        let rect = Rect::from_min_size(self.corner, size);
        let (fill, line) = if page.palette.dark {
            (0.0117, 0.068)
        } else {
            (0.0208, 0.085)
        };
        let look = page.look;
        let line = Stroke::new(1.0, look.line(line));
        let shape =
            egui::epaint::RectShape::new(rect, 14, look.overlay(fill), line, StrokeKind::Inside);
        ui.painter().set(self.background, shape);
        rect
    }
}

fn card_title(ui: &mut Ui, title: &str) -> Response {
    let color = Look::of(ui).text.gamma_multiply(0.92);
    text(ui, title, 12.0, true, color)
}

/// `asked` is the period and the generation of the devices in the Dashboard.
pub(super) fn draw(ui: &mut Ui, frame: Option<&Frame>, view: &mut View, asked: (Period, u64)) {
    let Some(frame) = frame else {
        // The main window hands over the next one.
        ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        return;
    };
    let Reading::Ready(status) = &frame.reading else {
        let message = "Could not read the model scores.";
        ui.label(phrase(ui, message));
        return;
    };
    egui::ScrollArea::vertical()
        .id_salt("model-intelligence")
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            // An answer for another period or other devices is not shown.
            let reply = frame.usage.as_ref();
            let reply = reply.filter(|reply| (reply.period, reply.scope) == asked);
            let answer = reply.map_or(&Answer::Checking, |reply| &reply.answer);
            let mine = view.mine;
            draw_page(ui, status, answer, view);
            if view.mine != mine {
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
        });
}

fn draw_page(ui: &mut Ui, status: &Status, answer: &Answer, view: &mut View) {
    let language = desktop_locale::language(ui);
    let usage = view.mine.then_some(answer);
    let totals = match usage {
        Some(Answer::Ready(rows)) => Some(rows),
        _ => None,
    };
    if view.kept.update(&status.scores, view.metric, totals) {
        view.list = None;
    }
    let rows = view.kept.rows(&status.scores.models);
    let (active, reference) = pair(&rows, view.selected.as_deref(), view.comparison.as_deref());
    let page = Page {
        usage,
        profile: view.kept.profile.clone(),
        places: view.kept.places.clone(),
        providers: view.kept.providers.clone(),
        words: words::words(language),
        language,
        look: Look::of(ui),
        palette: Palette::workspace(ui),
        status,
        metric: view.metric,
        rows,
        active,
        reference,
    };
    let mut press = None;
    ui.add_space(4.0);
    metric_tabs(ui, &page, &mut press);
    ui.add_space(14.0);
    let hero = hero(ui, &page, view, &mut press);
    ui.add_space(14.0);
    let (corner, width) = (ui.cursor().min, ui.available_width());
    let mut from_table = false;
    let card = Card::begin(ui, corner, width, "ranking", |ui| {
        let before = press.is_some();
        ranking::draw(ui, &page, view, &mut press);
        from_table = press.is_some() && !before;
    });
    let bottom = card.bottom + 3.0;
    let rect = card.end(ui, &page, bottom);
    ui.allocate_rect(rect, Sense::hover());
    ui.add_space(14.0);
    notes(ui, &page);
    ui.add_space(14.0);
    if let Some(press) = press {
        if from_table
            && matches!(press, Press::Pick(_))
            && hero.bottom() < ui.clip_rect().top() + 80.0
        {
            ui.scroll_to_rect(hero, None);
        }
        view.press(press, &page);
        ui.ctx().request_repaint();
    }
}

fn metric_tabs(ui: &mut Ui, page: &Page<'_>, press: &mut Option<Press>) {
    let look = page.look;
    let labels = Metric::ALL.map(|metric| {
        let name = page.metric_name(metric);
        (
            metric,
            name,
            galley(ui, name, 11.0, false, look.text, f32::INFINITY),
        )
    });
    let width = labels
        .iter()
        .map(|(.., text)| text.size().x + 24.0)
        .sum::<f32>()
        + 8.0;
    let size = vec2(width.min(ui.available_width()), 32.0);
    let (strip, group) = ui.allocate_exact_size(size, Sense::hover());
    group.widget_info(|| WidgetInfo::labeled(Role::RadioGroup, true, page.words.title));
    rows::segment_strip(ui, strip);
    let mut left = strip.left() + 3.0;
    for (metric, name, text) in labels {
        let place = Rect::from_min_size(
            pos2(left, strip.top() + 3.0),
            vec2(text.size().x + 22.0, 26.0),
        );
        left = place.right() + 2.0;
        let id = ui.make_persistent_id(("model-intelligence-metric", metric as u8));
        let tab = ui.interact(place, id, Sense::click());
        let selected = metric == page.metric;
        tab.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, selected, name));
        if selected {
            let line = Stroke::new(1.0, look.line(0.13));
            crate::desktop_look::bordered(ui.painter(), place, 6, look.overlay(0.11), line);
        }
        focus_ring(ui, &tab, place.shrink(2.0), 4);
        let color = match (selected, tab.hovered()) {
            (true, _) => look.accent,
            (_, true) => look.text.gamma_multiply(0.92),
            _ => look.text.gamma_multiply(0.62),
        };
        let at = place.center() - text.size() / 2.0;
        ui.painter()
            .galley_with_override_text_color(at, text, color);
        if tab
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
            && !selected
        {
            *press = Some(Press::Metric(metric));
        }
    }
}

/// The chart and the comparison, side by side when there is room. Returns where the comparison is.
fn hero(ui: &mut Ui, page: &Page<'_>, view: &mut View, press: &mut Option<Press>) -> Rect {
    let width = ui.available_width();
    let corner = ui.cursor().min;
    let wide = width > NARROW;
    let spare = if wide { view.spare } else { [0.0; 2] };
    let figure = if wide {
        ((width - 14.0) * 1.95 / 2.95).min(width - 14.0 - 305.0)
    } else {
        width
    };
    let left = Card::begin(ui, corner, figure, "figure", |ui| {
        draw_figure(ui, page, view, spare[0], press);
    });
    let (at, compare) = if wide {
        (corner + vec2(figure + 14.0, 0.0), width - figure - 14.0)
    } else {
        (pos2(corner.x, left.bottom + 14.0), width)
    };
    let right = Card::begin(ui, at, compare, "compare", |ui| {
        draw_comparison(ui, page, width, spare[1], press);
    });
    let mut bottoms = [left.bottom, right.bottom];
    if wide {
        let own = [bottoms[0] - spare[0], bottoms[1] - spare[1]];
        let bottom = own[0].max(own[1]);
        let next = own.map(|own| bottom - own);
        if next
            .iter()
            .zip(spare)
            .any(|(next, old)| (next - old).abs() > 0.5)
        {
            view.spare = next;
            ui.ctx()
                .request_discard("the cards at the top get the same height");
        }
        bottoms = [bottom; 2];
    }
    let left = left.end(ui, page, bottoms[0]);
    let right = right.end(ui, page, bottoms[1]);
    ui.allocate_rect(left.union(right), Sense::hover());
    right
}

fn hairline(ui: &mut Ui, look: Look) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0, look.line(0.06));
}

fn draw_figure(
    ui: &mut Ui,
    page: &Page<'_>,
    view: &mut View,
    spare: f32,
    press: &mut Option<Press>,
) {
    let look = page.look;
    let muted = look.readable();
    let gap = 12.0 + spare / 3.0;
    ui.horizontal(|ui| {
        card_title(ui, page.index_name());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            text(ui, page.words.frontier, 11.0, false, muted);
            let (line, _) = ui.allocate_exact_size(vec2(18.0, 2.0), Sense::hover());
            ui.painter().rect_filled(line, 0, page.palette.chart);
        });
    });
    ui.add_space(gap + 10.0);
    chart::draw(ui, page, view.provider.as_deref(), press);
    ui.add_space(gap + 10.0);
    // The providers of the best models and of those on the frontier.
    let mut popular: Vec<&str> = Vec::new();
    let best = page.rows.iter().take(6);
    for row in best.chain(page.rows.iter().filter(|row| row.efficient)) {
        let vendor = row.model.vendor();
        if popular.len() < 6 && !popular.contains(&vendor) {
            popular.push(vendor);
        }
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(7.0, 3.0);
        for vendor in popular {
            let on = view.provider.as_deref() == Some(vendor);
            if legend(ui, page, vendor, on).clicked() {
                view.provider = (!on).then(|| vendor.to_owned());
            }
        }
    });
    ui.add_space(gap + 10.0);
    hairline(ui, look);
    ui.add_space(11.0);
    let date = medium_date(page.language, page.status.scores.date(page.metric));
    let caption = format!("{date} · {} {}", page.rows.len(), page.words.models);
    ui.horizontal_wrapped(|ui| {
        text(ui, caption, 11.0, false, muted);
        let axis = galley(ui, page.words.axis, 11.0, false, muted, f32::INFINITY);
        // Without room beside the date it starts a line of its own.
        if ui.available_size_before_wrap().x >= axis.size().x {
            rows::push_right(ui, axis.size().x);
        }
        text(ui, page.words.axis, 11.0, false, muted);
    });
}

fn legend(ui: &mut Ui, page: &Page<'_>, vendor: &str, on: bool) -> Response {
    let look = page.look;
    let name = vendor_name(vendor);
    let muted = look.readable();
    let label = galley(ui, name, 11.5, false, muted, f32::INFINITY);
    let size = vec2(label.size().x + 28.0, label.size().y + 8.0);
    let (rect, place) = ui.allocate_exact_size(size, Sense::hover());
    // The dot of the first one is below the title.
    let rect = rect.translate(vec2(-5.0, 0.0));
    let button = ui.interact(rect, place.id.with("button"), Sense::click());
    button.widget_info(|| WidgetInfo::selected(Role::Button, true, on, name));
    let color = vendor_color(page.palette, vendor);
    let lit = on || button.hovered();
    if lit {
        ui.painter().rect_filled(rect, 7, look.overlay(0.045));
    }
    if on {
        let line = Stroke::new(1.0, color);
        ui.painter().rect_stroke(rect, 7, line, StrokeKind::Inside);
    }
    focus_ring(ui, &button, rect, 7);
    let dot = pos2(rect.left() + 11.0, rect.center().y);
    ui.painter().circle_filled(dot, 4.0, color);
    let at = rect.min + vec2(21.0, 4.0);
    let color = if lit { look.text } else { muted };
    ui.painter()
        .galley_with_override_text_color(at, label, color);
    button.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// `width` is that of the page, which decides whether the models are side by side.
fn draw_comparison(
    ui: &mut Ui,
    page: &Page<'_>,
    width: f32,
    spare: f32,
    press: &mut Option<Press>,
) {
    let words = &page.words;
    let look = page.look;
    ui.horizontal(|ui| {
        ui.set_min_height(28.0);
        card_title(ui, words.compare);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if button(ui, words.reset, words.reset, None).clicked() {
                *press = Some(Press::Reset);
            }
            ui.add_enabled_ui(page.reference.is_some(), |ui| {
                let swap = button_frame(ui, 31.0, words.swap, None).on_hover_text(words.swap);
                let icon = Rect::from_center_size(swap.rect.center(), vec2(15.0, 15.0));
                let color = Look::of(ui).text;
                paint(ui.painter(), icons::SORT, icon, color);
                if swap.clicked()
                    && let Some(id) = page.id(page.reference)
                {
                    *press = Some(Press::Pick(id.to_owned()));
                }
            });
        });
    });
    ui.add_space(12.0);
    let (Some(active), Some(reference)) = (page.active, page.reference) else {
        match page.active {
            Some(active) => model_block(ui, page, active, ui.available_width()),
            None => {
                text(ui, words.empty, 12.0, false, look.readable());
            }
        }
        return;
    };
    let gap = 10.0 + spare / 4.0;
    if (480.0..=NARROW).contains(&width) {
        let each = (ui.available_width() - gap) / 2.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for row in [active, reference] {
                ui.vertical(|ui| model_block(ui, page, row, each));
            }
        });
    } else {
        model_block(ui, page, active, ui.available_width());
        ui.add_space(gap);
        model_block(ui, page, reference, ui.available_width());
    }
    ui.add_space(gap);
    difference(ui, page, &page.rows[active], &page.rows[reference]);
    ui.add_space(gap);
    matrix(ui, page, active, reference, press);
    ui.add_space(gap);
    rates(ui, page, active, reference);
    ui.add_space(12.0);
    let current = &page.rows[reference].model.name;
    ui.horizontal(|ui| {
        ui.set_min_height(28.0);
        ui.spacing_mut().item_spacing.x = 6.0;
        text(ui, words.versus, 12.0, false, look.readable());
        let others = page.rows.iter().enumerate();
        let others = others.filter(|(index, _)| *index != active);
        let others = others.map(|(_, row)| (Some(row.model.id.clone()), row.model.name.clone()));
        let room = ui.available_width();
        if let Some(Some(id)) = select(ui, words.versus, current, room, others) {
            *press = Some(Press::Compare(id));
        }
    });
}

fn model_block(ui: &mut Ui, page: &Page<'_>, index: usize, width: f32) {
    let look = page.look;
    let muted = look.readable();
    let row = &page.rows[index];
    let color = page.color(row.model);
    let slot = page.slot(index).unwrap_or_default();
    let score = galley(
        ui,
        row.score.to_string(),
        18.0,
        true,
        look.text,
        f32::INFINITY,
    );
    let room = (width - 14.0 - 17.0 - score.size().x - 21.0).max(40.0);
    let name = galley(ui, &row.model.name, 13.0, true, look.text, room);
    let height = name.size().y.max(score.size().y);
    let price = page.money(row.price);
    let place = if row.position == 1 {
        page.words.top
    } else if row.efficient {
        page.words.frontier
    } else {
        page.words.selected
    };
    let place = format!("#{} · {place}", row.position);
    let place = galley(ui, place, 11.0, false, muted, f32::INFINITY);
    let variant = row.model.ui_variant.as_ref();
    let variant = variant.filter(|name| page.metric == Metric::Design && **name != row.model.name);
    let variant = variant.map(|name| galley(ui, name, 11.0, false, muted, width));
    let extra = variant.as_ref().map_or(0.0, |text| text.size().y);
    let size = vec2(width, height + 13.0 + place.size().y + extra);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let summary = format!("{slot} · {} · {} · {price}", row.model.name, row.score);
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &summary));
    let middle = rect.top() + height / 2.0;
    page.mark(ui, row.model, pos2(rect.left() + 7.0, middle), 14.0, color);
    let name_width = name.size().x;
    let at = pos2(rect.left() + 21.0, middle - name.size().y / 2.0);
    let badge = pos2(at.x + name_width + 7.0 + 8.5, middle);
    let painter = ui.painter();
    painter.galley(at, name, look.text);
    let at = pos2(rect.right() - score.size().x, middle - score.size().y / 2.0);
    painter.galley(at, score, look.text);
    slot_badge(ui, look, badge, slot, color);
    let meter = Rect::from_min_size(
        pos2(rect.left(), rect.top() + height + 5.0),
        vec2(width, 3.0),
    );
    painter.rect_filled(meter, 3, look.overlay(0.045));
    let best = page.rows[0].score.max(1.0);
    let filled = meter.with_max_x(meter.left() + width * (row.score / best) as f32);
    painter.rect_filled(filled, 3, color);
    let line = meter.bottom() + 5.0;
    let price = galley(ui, price, 11.0, true, look.text, f32::INFINITY);
    let at = pos2(rect.right() - price.size().x, line);
    let below = line + place.size().y;
    painter.galley(at, price, look.text);
    painter.galley(pos2(rect.left(), line), place, muted);
    if let Some(variant) = variant {
        painter.galley(pos2(rect.left(), below), variant, muted);
    }
}

/// How much better and cheaper model A is than model B.
fn difference(ui: &mut Ui, page: &Page<'_>, active: &Ranked<'_>, reference: &Ranked<'_>) {
    let look = page.look;
    let muted = look.readable();
    let words = &page.words;
    let score = active.score - reference.score;
    let price = active.price / reference.price - 1.0;
    let unit = if page.metric == Metric::Design {
        "Elo"
    } else {
        words.score
    };
    hairline(ui, look);
    ui.add_space(8.0);
    ui.vertical_centered(|ui| text(ui, words.relative, 11.0, false, muted));
    ui.add_space(4.0);
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 20.0), Sense::hover());
    let halves = [
        (unit, signed(page.language, score), score > 0.0),
        (words.price, percentage(page.language, price), price < 0.0),
    ];
    for (half, (label, value, gain)) in halves.into_iter().enumerate() {
        let room = Rect::from_min_size(
            rect.min + vec2(width / 2.0 * half as f32, 0.0),
            vec2(width / 2.0, rect.height()),
        );
        let color = if gain { look.success } else { look.text };
        let name = galley(ui, label, 11.0, false, muted, f32::INFINITY);
        let amount = galley(ui, &value, 13.5, true, color, f32::INFINITY);
        let id = ui.make_persistent_id(("model-intelligence-difference", half));
        let response = ui.interact(room, id, Sense::hover());
        let summary = format!("{} · {label} {value}", words.relative);
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &summary));
        let start = room.center().x - (name.size().x + 6.0 + amount.size().x) / 2.0;
        let middle = room.center().y;
        let after = start + name.size().x + 6.0;
        let painter = ui.painter();
        painter.galley(pos2(start, middle - name.size().y / 2.0), name, muted);
        painter.galley(pos2(after, middle - amount.size().y / 2.0), amount, color);
    }
    let line = Stroke::new(1.0, look.line(0.06));
    ui.painter().vline(rect.center().x, rect.y_range(), line);
    ui.add_space(8.0);
    hairline(ui, look);
}

/// One line of the table under the models.
fn cross(ui: &mut Ui, page: &Page<'_>, label: &str, values: [&str; 2], sense: Sense) -> Response {
    let look = page.look;
    let muted = look.readable();
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 17.5), sense);
    let button = sense.senses_click();
    let name = format!("{label} · A {} / B {}", values[0], values[1]);
    let role = if button { Role::Button } else { Role::Label };
    response.widget_info(|| WidgetInfo::labeled(role, true, &name));
    focus_ring(ui, &response, rect, 2);
    let lit = button && response.hovered();
    let (label, color) = if lit {
        (format!("{label} ↗"), look.accent)
    } else {
        (label.to_owned(), muted)
    };
    let label = galley(ui, label, 12.0, false, color, f32::INFINITY);
    let middle = |text: &Galley| rect.center().y - text.size().y / 2.0;
    let at = pos2(rect.left(), middle(&label));
    ui.painter().galley(at, label, color);
    for (column, value) in values.into_iter().enumerate() {
        let value = galley(ui, value, 12.0, true, look.text, f32::INFINITY);
        let right = rect.right() - 64.0 * (1 - column) as f32;
        let at = pos2(right - value.size().x, middle(&value));
        ui.painter().galley(at, value, look.text);
    }
    response
}

/// The scores of both models in the other two categories, which lead there.
fn matrix(
    ui: &mut Ui,
    page: &Page<'_>,
    active: usize,
    reference: usize,
    press: &mut Option<Press>,
) {
    let pair = [active, reference].map(|index| page.rows[index].model);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    for (column, slot) in ["A", "B"].into_iter().enumerate() {
        let right = rect.right() - 64.0 * (1 - column) as f32;
        let at = pos2(right - 8.5, rect.center().y);
        slot_badge(ui, page.look, at, slot, page.color(pair[column]));
    }
    for metric in Metric::ALL {
        if metric == page.metric {
            continue;
        }
        ui.add_space(5.0);
        let scores = pair.map(|model| model.score(metric));
        let values = scores.map(|score| score.map_or("—".to_owned(), |score| score.to_string()));
        let label = page.metric_name(metric);
        let label = match metric {
            Metric::Design => format!("{label} · Elo"),
            _ => label.to_owned(),
        };
        let sense = if scores.iter().all(Option::is_some) {
            Sense::click()
        } else {
            Sense::hover()
        };
        let line = cross(ui, page, &label, [&values[0], &values[1]], sense);
        if line.clicked() {
            *press = Some(Press::Both(metric));
        }
    }
}

fn rates(ui: &mut Ui, page: &Page<'_>, active: usize, reference: usize) {
    let words = &page.words;
    let pair = [active, reference].map(|index| page.rows[index].model);
    hairline(ui, page.look);
    ui.add_space(3.0);
    let lines = [
        (words.input, pair.map(|model| Some(model.input))),
        (words.output, pair.map(|model| Some(model.output))),
        (words.read, pair.map(|model| model.cache_read)),
    ];
    for (label, values) in lines {
        if values == [None, None] {
            continue;
        }
        ui.add_space(5.0);
        let values = values.map(|rate| rate.map_or("—".to_owned(), |rate| page.money(rate)));
        cross(ui, page, label, [&values[0], &values[1]], Sense::hover());
    }
}

/// When the scores are from, how they are ranked and who made them.
fn notes(ui: &mut Ui, page: &Page<'_>) {
    let words = &page.words;
    let muted = page.look.readable();
    let status = page.status;
    let font = font(ui, 11.0);
    // The title depends on it, so the header is told whether it is open.
    let id = ui.make_persistent_id("model-intelligence-notes");
    let open = ui.data(|data| data.get_temp(id)).unwrap_or(false);
    let mut title = egui::text::LayoutJob::default();
    let summary = format!(
        "{} · Artificial Analysis / Design Arena · Models.dev",
        words.sources
    );
    let plain = egui::TextFormat::simple(font.clone(), muted);
    title.append(&summary, 0.0, plain);
    if status.failed && !status.checking && !open {
        let warning = egui::TextFormat::simple(font, page.palette.warning);
        title.append(&format!(" · {}", words.offline), 0.0, warning);
    }
    let shown = egui::CollapsingHeader::new(title)
        .id_salt(id)
        .open(Some(open))
        .show_unindented(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            sync_line(ui, page);
            let scores = &status.scores;
            let date = |date| medium_date(page.language, date);
            let via = format!("{} OpenRouter (openrouter.ai/rankings)", words.via);
            for line in [
                format!("{} {}", words.method, words.elo),
                [
                    format!(
                        "{} · Artificial Analysis (artificialanalysis.ai) {via} · {}",
                        words.source,
                        date(scores.date(Metric::Intelligence))
                    ),
                    format!(
                        "{} · Design Arena (www.designarena.ai) {via} · {}",
                        words.source,
                        date(scores.date(Metric::Design))
                    ),
                    format!(
                        "{} · https://creativecommons.org/licenses/by/4.0/",
                        words.license
                    ),
                    format!(
                        "{} · models.dev/api.json · OpenRouter · {} · MIT",
                        words.rates,
                        date(scores.price_date)
                    ),
                ]
                .join("\n"),
            ] {
                text(ui, line, 11.0, false, muted);
            }
        });
    if shown.header_response.clicked() {
        ui.data_mut(|data| data.insert_temp(id, !open));
        ui.ctx().request_repaint();
    }
}

/// Where the scores come from and whether the last check worked.
fn sync_line(ui: &mut Ui, page: &Page<'_>) {
    let words = &page.words;
    let status = page.status;
    let time = |at| timestamp(page.language, at);
    let mut parts = vec![match status.scores.published() {
        Some(at) => format!("{} {}", words.published, time(at)),
        None => words.built_in.to_owned(),
    }];
    if let Some(at) = status.checked {
        parts.push(format!("{} {}", words.checked, time(at)));
    }
    let color = if status.checking {
        parts.push(words.checking.to_owned());
        page.look.readable()
    } else if status.failed {
        parts.push(words.offline.to_owned());
        page.palette.warning
    } else {
        page.look.success
    };
    if !status.online {
        parts.push(phrase(ui, "Online updates are off in Settings → Plugins").to_owned());
    }
    ui.horizontal_wrapped(|ui| {
        let (dot, _) = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover());
        ui.painter().circle_filled(dot.center(), 3.0, color);
        text(ui, parts.join(" · "), 11.0, false, page.look.readable());
        if status.online && !status.checking && ui.small_button(phrase(ui, "Refresh")).clicked() {
            status.check.notify_one();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_plugins::model_intelligence::tests::scores;
    use crate::usage::ModelTotal;
    use crate::windows::appearance;
    use eframe::egui::{Context, Event, Modifiers, PointerButton, RawInput};
    use serde_json::json;

    /// The page in a window without a screen.
    pub(super) struct Window {
        pub ctx: Context,
        pub view: View,
        pub status: Status,
        pub width: f32,
        pub answer: Answer,
        language: desktop_locale::Settings,
        time: f64,
        profile: tempfile::TempDir,
    }

    impl Window {
        pub(super) fn new(width: f32) -> Self {
            let profile = tempfile::tempdir().unwrap();
            let ctx = Context::default();
            ctx.enable_accesskit();
            let language = desktop_locale::Settings::open(profile.path(), &ctx, true);
            appearance::Settings::open(profile.path(), &ctx);
            desktop_look::install_sans(&ctx);
            Self {
                ctx,
                view: View::default(),
                status: Status {
                    scores: Arc::new(scores("2026-12-10")),
                    history: Vec::new(),
                    checked: None,
                    checking: false,
                    failed: false,
                    online: true,
                    check: Arc::default(),
                },
                width,
                answer: Answer::Checking,
                language,
                time: 0.0,
                profile,
            }
        }

        pub(super) fn set(&mut self, language: Language, theme: &str) {
            assert!(self.language.choose(language, &self.ctx));
            desktop_look::install_sans(&self.ctx);
            let palette = json!({"theme": theme});
            let file = self.profile.path().join("appearance.json");
            std::fs::write(file, palette.to_string()).unwrap();
            appearance::Settings::open(self.profile.path(), &self.ctx);
        }

        pub(super) fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
            self.time += 0.05;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.width, 2400.0))),
                time: Some(self.time),
                focused: true,
                events,
                ..Default::default()
            };
            let ctx = self.ctx.clone();
            let mut output = ctx.run_ui(input, |ui| {
                let palette = Palette::workspace(ui);
                let shared = ctx.global_style();
                ui.set_style(desktop_look::sans_style(&ctx, &shared));
                egui::Frame::new()
                    .fill(palette.panel)
                    .inner_margin(egui::Margin::symmetric(22, 9))
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        palette.workspace_style(ui, false);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        draw_page(ui, &self.status, &self.answer, &mut self.view);
                    });
            });
            output.textures_delta.clear();
            output
        }

        /// The names of what is on the page and where it is, from top to bottom.
        pub(super) fn read(&mut self, events: Vec<Event>) -> Names {
            let output = self.frame(events);
            let tree = output.platform_output.accesskit_update.unwrap();
            let named = tree.nodes.iter().filter_map(|(_, node)| {
                let name = node.label().or(node.value())?.to_owned();
                let at = node.bounds()?;
                let [left, top, right, bottom] = [at.x0, at.y0, at.x1, at.y1].map(|x| x as f32);
                let place = Rect::from_min_max(pos2(left, top), pos2(right, bottom));
                Some((name, place))
            });
            let mut names: Vec<_> = named.collect();
            names.sort_by(|(_, a), (_, b)| a.top().total_cmp(&b.top()));
            Names(names)
        }

        /// Clicks the first of what has this name.
        pub(super) fn click(&mut self, name: &str) -> Names {
            let place = self.read(Vec::new()).place(name);
            self.press(place)
        }

        fn press(&mut self, place: Rect) -> Names {
            let pos = place.center();
            self.read(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.read(vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
            self.read(vec![Event::PointerGone])
        }
    }

    #[derive(Debug)]
    pub(super) struct Names(pub Vec<(String, Rect)>);

    impl Names {
        fn has(&self, name: &str) -> bool {
            self.0.iter().any(|(other, _)| other == name)
        }

        fn place(&self, name: &str) -> Rect {
            let mut names = self.0.iter();
            let found = names.find(|(other, _)| other == name);
            found.unwrap_or_else(|| panic!("{name} in {self:#?}")).1
        }

        /// The row of a model in the table.
        fn row(&self, model: &str) -> Option<Rect> {
            let table = self.place("Model rankings").bottom();
            let start = format!("{model} · ");
            let mut names = self.0.iter();
            let found = names.find(|(name, at)| name.starts_with(&start) && at.top() > table);
            found.map(|(_, at)| *at)
        }
    }

    /// Javis shows it in the same cases: until a check works again, except during one.
    #[test]
    fn a_failed_check_is_told_beside_the_sources() {
        let mut window = Window::new(1180.0);
        let sources = "Sources & method · Artificial Analysis / Design Arena · Models.dev";
        let failed = format!("{sources} · Update unavailable · showing saved data");
        for (last, checking) in [(false, false), (true, false), (true, true)] {
            (window.status.failed, window.status.checking) = (last, checking);
            let names = window.read(Vec::new());
            let told = last && !checking;
            assert_eq!((names.has(&failed), names.has(sources)), (told, !told));
        }
        // Opened, the line below tells it.
        window.status.checking = false;
        let names = window.click(&failed);
        assert!(!names.has(&failed) && names.has(sources));
    }

    #[test]
    fn the_page_draws_in_every_language_and_width() {
        let status = |window: &mut Window| {
            window.status.history = vec![Arc::new(scores("2026-12-01"))];
            window.status.checked = DateTime::from_timestamp(1_796_000_000, 0);
        };
        for (index, language) in Language::CHOICES.into_iter().enumerate() {
            let mut window = Window::new([1180.0, 700.0, 420.0][index % 3]);
            status(&mut window);
            window.set(language, ["light", "dark"][index % 2]);
            let words = words::words(language);
            for metric in Metric::ALL {
                let names = window.click(match metric {
                    Metric::Intelligence => words.intelligence,
                    Metric::Engineering => words.engineering,
                    Metric::Design => words.ui,
                });
                assert_eq!(window.view.metric, metric);
                for word in [words.compare, words.ranking, words.versus, words.search] {
                    assert!(names.has(word), "{word} in {names:#?}");
                }
            }
            for mode in [words.alternatives, words.history] {
                window.click(mode);
            }
            // A page that nobody touches is not drawn again.
            let output = (0..40).map(|_| window.frame(Vec::new())).last().unwrap();
            let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            assert!(delay.as_secs() > 3600, "{delay:?}");
        }
    }

    #[test]
    fn models_are_chosen_in_the_table_and_the_comparison() {
        let mut window = Window::new(1180.0);
        window.set(Language::English, "dark");
        let names = window.read(Vec::new());
        assert!(names.has("A · Gemini 4 Pro · 57.5 · $4.5"), "{names:#?}");
        assert!(names.has("B · GPT-6.2 · 60 · $8.75"));

        let haiku = names.row("Claude Haiku 7").unwrap();
        let names = window.press(haiku);
        assert!(names.has("A · Claude Haiku 7 · 45 · $1.6"));
        assert!(names.has("B · GPT-6.2 mini · 48 · $0.7"));
        // Model B becomes A, and the old A becomes B.
        let names = window.click("Swap models");
        assert!(names.has("A · GPT-6.2 mini · 48 · $0.7"), "{names:#?}");
        assert!(names.has("B · Claude Haiku 7 · 45 · $1.6"));
        // The scores of the other categories keep both models.
        let names = window.click("Engineering · A 52 / B 50");
        assert!(names.has("A · GPT-6.2 mini · 52 · $0.7"));
        let names = window.click("Reset");
        assert!(window.view.selected.is_none() && window.view.comparison.is_none());
        assert!(names.has("A · GPT-6.2 · 70 · $8.75"), "{names:#?}");
    }

    #[test]
    fn filters_leave_only_what_was_asked_for() {
        let mut window = Window::new(1180.0);
        window.set(Language::English, "dark");
        let rows = |names: Names| {
            let models = ["GPT-6.2", "GPT-6.2 mini", "Claude Opus 7", "Open 1"];
            models.map(|model| names.row(model).is_some())
        };
        assert_eq!(rows(window.read(Vec::new())), [true; 4]);
        assert_eq!(
            rows(window.click("Frontier only")),
            [true, true, false, true]
        );
        window.view.search = "openai/".into();
        assert_eq!(rows(window.read(Vec::new())), [true, true, false, false]);
        window.view.search = "nothing".into();
        let names = window.read(Vec::new());
        assert!(names.has("No matching models"));
        window.view.reset_filters();
        assert_eq!(rows(window.click("Anthropic")), [false, false, true, false]);
        // A new category starts without filters.
        window.click("UI Design");
        assert!(window.view.provider.is_none());
    }

    #[test]
    fn my_models_show_their_tokens_and_an_estimate() {
        let mut window = Window::new(1180.0);
        window.set(Language::English, "dark");
        let models = ["GPT-6.2", "Claude Opus 7", "Open 1"];
        let rows = |names: &Names| models.map(|model| names.row(model).is_some());
        let names = window.click("My models");
        assert_eq!(rows(&names), [false; 3]);
        assert!(names.has("Checking…"));
        for (answer, text) in [
            (Answer::Unavailable, "Model usage unavailable"),
            (
                Answer::Missing,
                "Another device has not shared its models for all of these days",
            ),
            (
                Answer::Ready(Arc::default()),
                "No matching models with recorded usage",
            ),
            (
                Answer::Denied,
                "Allow the plugin to use your totals by model in Settings → Plugins",
            ),
        ] {
            window.answer = answer;
            let names = window.read(Vec::new());
            assert!(names.has(text), "{text}");
            assert!(!names.has("Estimated API cost · 3,000,000 tokens"));
        }

        let row = |name: &str, tokens, output| ModelTotal {
            name: name.into(),
            tokens,
            output: Some(output),
            cache_read: None,
            cache_write: None,
            unclassified: None,
        };
        let used = [
            row("gpt-6.2", 2_000_000, 1_000_000),
            row("claude-opus-7", 1_000_000, 0),
            row("unknown", 5, 0),
        ];
        window.answer = Answer::Ready(used.into());
        let names = window.read(Vec::new());
        assert_eq!(rows(&names), [true, true, false]);
        assert!(
            names.has("Estimated API cost · 3,000,000 tokens"),
            "{names:#?}"
        );
        assert!(names.has("Input 2,000,000") && names.has("Output 1,000,000"));
        let priced = |name: &str| {
            let mut models = window.status.scores.models.iter();
            let model = models.find(|model| model.name == name).unwrap();
            2.0 * model.input + model.output
        };
        let (a, b) = (priced("Gemini 4 Pro"), priced("GPT-6.2"));
        assert!(
            names.has(&format!("A · Gemini 4 Pro · ${a:.2}")),
            "{names:#?}"
        );
        assert!(names.has(&format!("B · GPT-6.2 · ${b:.2}")));
        let less = format!("-${:.2}", b - a);
        assert!(names.0.iter().any(|(name, _)| name.ends_with(&less)));

        // A category keeps the choice, and Reset ends it.
        window.click("Engineering");
        assert!(window.view.mine);
        let names = window.click("Reset");
        assert!(!window.view.mine && rows(&names) == [true; 3]);
        assert!(!names.has("Estimated API cost · 3,000,000 tokens"));
    }

    #[test]
    fn a_page_nobody_touches_ranks_and_measures_nothing_again() {
        let mut window = Window::new(1180.0);
        window.set(Language::English, "dark");
        let used = ModelTotal {
            name: "gpt-6.2".into(),
            tokens: 2_000_000,
            output: Some(1),
            cache_read: None,
            cache_write: None,
            unclassified: None,
        };
        window.answer = Answer::Ready([used].into());
        window.click("My models");
        window.view.search = "gpt".into();
        for _ in 0..3 {
            window.frame(Vec::new());
        }
        let kept = |window: &Window| {
            let kept = &window.view.kept;
            let list = window.view.list.as_ref().unwrap();
            let [order, profile] = [
                Arc::as_ptr(&kept.places).cast::<()>(),
                Arc::as_ptr(kept.profile.as_ref().unwrap()).cast(),
            ];
            let [rows, widths] = list.pointers();
            [order, profile, rows, widths]
        };
        let mut before = kept(&window);
        for _ in 0..5 {
            window.frame(Vec::new());
            assert_eq!(kept(&window), before);
        }
        let mut changed = |window: &mut Window, expected: [bool; 4]| {
            window.frame(Vec::new());
            window.frame(Vec::new());
            let now = kept(window);
            let changes = std::array::from_fn(|part| now[part] != before[part]);
            assert_eq!(changes, expected);
            before = now;
        };
        // Pointers that are still held can't be used again for something new.
        let mut held = Vec::new();
        let mut hold = |window: &Window| {
            let kept = &window.view.kept;
            held.push((kept.places.clone(), kept.profile.clone()));
            window.view.list.as_ref().unwrap().clone()
        };
        let _first = hold(&window);
        window.view.search.clear();
        changed(&mut window, [false, false, true, true]);
        let _second = hold(&window);
        window.width = 1100.0;
        changed(&mut window, [false, false, false, true]);
        let _third = hold(&window);
        window.view.metric = Metric::Engineering;
        changed(&mut window, [true, false, true, true]);
        let _fourth = hold(&window);
        window.status.scores = Arc::new(scores("2026-12-11"));
        changed(&mut window, [true; 4]);

        window.view.forget_usage();
        assert!(window.view.kept.usage.is_none() && window.view.kept.profile.is_none());
    }

    #[test]
    fn an_answer_for_another_period_is_not_shown() {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let status = Arc::new(Window::new(900.0).status);
        let frame = Frame {
            reading: Reading::Ready(status),
            usage: Some(Reply {
                period: Period::Today,
                scope: 3,
                answer: Answer::Unavailable,
            }),
        };
        let mut view = View {
            mine: true,
            ..View::default()
        };
        let mut shows = |asked| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1180.0, 2400.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| draw(ui, Some(&frame), &mut view, asked));
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update.unwrap();
            let mut nodes = tree.nodes.iter();
            nodes.any(|(_, node)| {
                let name = node.label().or(node.value());
                name == Some("Model usage unavailable")
            })
        };
        assert!(shows((Period::Today, 3)));
        assert!(!shows((Period::Month, 3)));
        assert!(!shows((Period::Today, 4)));
    }

    #[test]
    fn the_shortlist_takes_five_models() {
        let mut window = Window::new(1180.0);
        window.set(Language::English, "dark");
        window.click("Compare 2/5");
        for (count, model) in [(3, "Open 1"), (4, "GPT-6.2 mini"), (5, "Claude Opus 7")] {
            window.click("Add a model");
            window.click(model);
            let names = window.read(Vec::new());
            assert!(names.has(&format!("Compare {count}/5")), "{names:#?}");
        }
        let names = window.click("Remove · GPT-6.2 mini");
        assert!(names.has("Compare 4/5") && !names.has("Remove · GPT-6.2 mini"));
    }

    #[test]
    fn dates_and_numbers_follow_the_language() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        let dates = Language::CHOICES.map(|language| medium_date(language, day));
        for (language, expected) in [
            (Language::English, "Dec 5, 2026"),
            (Language::TraditionalChinese, "2026年12月5日"),
            (Language::SimplifiedChinese, "2026年12月5日"),
            (Language::Korean, "2026. 12. 5."),
            (Language::Japanese, "2026/12/05"),
            (Language::Portuguese, "5 de dez. de 2026"),
            (Language::Spanish, "5 dic 2026"),
        ] {
            assert_eq!(medium_date(language, day), expected);
            assert!(dates.contains(&expected.to_owned()));
        }
        let share = |language, share| percentage(language, share);
        assert_eq!(share(Language::English, 0.1234), "+12.3%");
        assert_eq!(share(Language::Portuguese, -0.1234), "-12,3%");
        assert_eq!(share(Language::Spanish, 0.1234), "+12,3\u{a0}%");
        assert_eq!(
            [
                share(Language::English, 0.0),
                share(Language::English, -0.0001)
            ],
            ["0%", "0%"]
        );
        assert_eq!(signed(Language::English, 2.5), "+2.5");
        assert_eq!(trimmed(0.0000001, 6), "0");
        assert_eq!(trimmed(1.375, 6), "1.375");
    }
}
