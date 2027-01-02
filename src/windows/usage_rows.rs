//! The rows of the Tools and Models views. A row opens to show where its tokens came from.

use super::appearance::Palette;
use super::display_options::list_mark;
use super::number_roll::{self, Reading};
use super::{cost_size, currency, detail_tokens::Mode, motion, overflow_text, surface};
use crate::desktop_locale::{self, Language, Text, phrase};
use crate::desktop_look::icons;
use crate::desktop_look::{Look, marks::Mark};
use crate::scanner_report::Tokens;
use eframe::egui::{
    self, Align, Color32, CursorIcon, FontId, Layout, Rect, Response, RichText, Sense, TextStyle,
    Ui, UiBuilder, collapsing_header::CollapsingState, pos2, vec2,
};
use std::time::Duration;

const BAR: f32 = 6.0;
const GAP: f32 = 10.0;

pub(super) struct Row<'a> {
    /// Tells the rows of one view apart.
    pub(super) key: &'a str,
    /// The logo and the color of the bar. Only rows in view ask for them.
    pub(super) style: &'a dyn Fn() -> (Mark<'a>, Color32),
    pub(super) name: &'a str,
    /// The full name when `name` is an alias.
    pub(super) hint: Option<&'a str>,
    pub(super) tokens: u128,
    /// The estimate in USD and the tokens without a price.
    pub(super) cost: Option<(f64, u128)>,
    /// The length of the bar, from [`length`].
    pub(super) length: f32,
}

/// A total split into the categories that Token Monitor shows. Cache writes count as input and
/// reasoning as output.
#[derive(Debug, PartialEq)]
struct Parts {
    cache_hit: u128,
    cache_miss: u128,
    output: u128,
    unclassified: u128,
}

impl Parts {
    fn new(total: u128, tokens: Tokens) -> Self {
        let cache_hit = u128::from(tokens.cache_read);
        let cache_miss = u128::from(tokens.input) + u128::from(tokens.cache_write);
        let output = u128::from(tokens.output) + u128::from(tokens.reasoning);
        Self {
            cache_hit,
            cache_miss,
            output,
            unclassified: total.saturating_sub(cache_hit + cache_miss + output),
        }
    }
}

/// The length of a bar, from 0 to 1. Any usage is long enough to see.
pub(super) fn length(value: f64, peak: f64) -> f32 {
    if value > 0.0 && peak > 0.0 {
        (value / peak).clamp(0.02, 1.0) as f32
    } else {
        0.0
    }
}

pub(super) fn percent(value: u128, total: u128) -> String {
    let percent = 100.0 * value as f64 / total.max(1) as f64;
    if percent > 0.0 && percent < 1.0 {
        "<1%".into()
    } else {
        format!("{}%", percent.min(100.0).round())
    }
}

/// The price in a list. Part of it is unknown when some tokens have no price.
pub(super) fn price(
    currency: currency::Display,
    language: Language,
    cost: Option<(f64, u128)>,
) -> String {
    match cost {
        Some((usd, 0)) => currency.dashboard_cost(language, usd),
        Some((usd, _)) if usd > 0.0 => {
            format!("{} + ?", currency.dashboard_cost(language, usd))
        }
        _ => "—".into(),
    }
}

/// The height of a row above its bar, and the fonts of its name and price.
fn head(ui: &Ui) -> (f32, [FontId; 2]) {
    let size = cost_size(ui);
    let fonts = [size, size / 1.2].map(FontId::proportional);
    let heights = fonts
        .each_ref()
        .map(|font| ui.fonts_mut(|fonts| fonts.row_height(font)));
    ((heights[0] + 2.0 + heights[1]).ceil(), fonts)
}

/// Shows a row and, when it is the open one, `detail` below it. A press opens the row and closes
/// the last one. A row without details, such as while prices are missing, can't be opened but
/// keeps its place and the keyboard focus.
pub(super) fn show(
    ui: &mut Ui,
    row: &Row<'_>,
    currency: currency::Display,
    open: &mut Option<String>,
    detail: Option<impl FnOnce(&mut Ui)>,
) {
    let look = Look::of(ui);
    let id = ui.scope_id().with(("usage-row", row.key));
    let (head, [name_font, cost_font]) = head(ui);
    let size = vec2(ui.available_width(), head + 6.0 + BAR);
    ui.spacing_mut().item_spacing.y = 0.0;
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let mut expanded = detail.is_some() && open.as_deref() == Some(row.key);
    let language = desktop_locale::language(ui);
    let mode = Mode::read(ui);
    let press = ui.interact(rect, id, Sense::click());
    press.widget_info(|| {
        let value = mode.localized_count(row.tokens, language);
        let cost = price(currency, language, row.cost);
        let name = format!("{} · {value} · {cost}", row.name);
        egui::WidgetInfo::labeled(egui::Role::DisclosureTriangle, detail.is_some(), name)
    });
    if press.gained_focus() {
        press.scroll_to_me(None);
    }
    if press.has_focus() {
        let ring = egui::Stroke::new(1.0, look.accent);
        let around = rect.expand2(vec2(0.0, 3.0));
        ui.painter()
            .rect_stroke(around, 5, ring, egui::StrokeKind::Inside);
    }
    if detail.is_some() {
        if press.clicked() {
            expanded = !expanded;
            *open = expanded.then(|| row.key.to_owned());
        }
        ui.ctx()
            .accesskit_node_builder(press.id, |node| node.set_expanded(expanded));
        press.on_hover_cursor(CursorIcon::PointingHand);
    }
    if ui.is_rect_visible(rect) {
        let value = mode.localized_count(row.tokens, language);
        let cost = price(currency, language, row.cost);
        let middle = rect.top() + head / 2.0;
        let (logo, color) = (row.style)();
        let mark = pos2(rect.left() + 5.0, middle);
        list_mark(ui, logo, mark, 10.0, [look.text, color]);

        let metrics = Rect::from_min_size(rect.min, vec2(rect.width(), head));
        let metrics = UiBuilder::new()
            .scope_id(id.with("metrics"))
            .max_rect(metrics)
            .layout(Layout::top_down(Align::Max));
        let metrics = ui.new_child(metrics);
        let left = values(
            metrics,
            row,
            [value, cost],
            [&name_font, &cost_font],
            currency,
        );

        let start = rect.left() + 18.0;
        let place = Rect::from_min_max(
            pos2(start, rect.top()),
            pos2((left - 10.0).max(start), rect.top() + head),
        );
        let name = RichText::new(row.name).font(name_font).color(look.text);
        let name = overflow_text::inside(ui, place, name);
        if let Some(hint) = row.hint {
            name.on_hover_text(hint);
        }
        let track = Rect::from_min_max(pos2(rect.left(), rect.bottom() - BAR), rect.max);
        ui.painter()
            .rect_filled(track, 3, look.tint(look.sunken, 0.46));
        let length = motion::bar(ui, row.key, row.length, motion::watched(ui));
        let bar = track.with_max_x(track.left() + track.width() * length);
        ui.painter().rect_filled(bar, 3, color);
    }
    // Only a row that was opened has a state to keep.
    let body = id.with("detail");
    if let Some(detail) = detail
        && (expanded || CollapsingState::load(ui.ctx(), body).is_some())
    {
        let mut state = CollapsingState::load_with_default_open(ui.ctx(), body, false);
        state.set_open(expanded);
        state.show_body_unindented(ui, |ui| {
            let margin = egui::Margin {
                left: 17,
                top: 5,
                bottom: 2,
                right: 0,
            };
            let body = egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                detail(ui);
            });
            let side = body.response.rect;
            ui.painter().vline(
                side.left() + 4.5,
                side.y_range(),
                egui::Stroke::new(1.0, look.overlay(0.08)),
            );
        });
    }
    ui.add_space(GAP);
    let line = egui::Stroke::new(1.0, look.line(0.06));
    ui.painter()
        .hline(rect.x_range(), ui.cursor().top() + 0.5, line);
    ui.add_space(1.0 + GAP);
}

/// The tokens and the price at the right. Returns where they start.
fn values(
    mut ui: Ui,
    row: &Row<'_>,
    [value, cost]: [String; 2],
    [value_font, cost_font]: [&FontId; 2],
    currency: currency::Display,
) -> f32 {
    let look = Look::of(&ui);
    ui.spacing_mut().item_spacing.y = 2.0;
    let corner = ui.max_rect().right_top();
    let font = |text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), value_font.clone(), look.text)
    };
    let size = font(&value).size();
    let reading = Reading {
        id: ui.scope_id().with("roll"),
        value: row.tokens,
        text: &value,
    };
    let place = |text: &egui::Galley| corner - vec2(text.size().x, 0.0);
    let rolls = number_roll::rolls(&ui);
    if number_roll::show(&ui, &reading, (), look.text, rolls, font, place) {
        ui.allocate_exact_size(size, Sense::hover());
    } else {
        let text = RichText::new(&value)
            .font(value_font.clone())
            .color(look.text);
        Mode::read(&ui).label(&mut ui, text, |language| language.count(row.tokens));
    }
    let label = egui::Label::new(
        RichText::new(cost)
            .font(cost_font.clone())
            .color(look.muted),
    );
    let label = ui.add(label.selectable(false));
    if let Some((usd, unpriced)) = row.cost {
        label.on_hover_ui(|ui| {
            let language = desktop_locale::language(ui);
            ui.label(currency.source_label(language));
            if let Some(amount) = currency.hidden_amount(language, usd) {
                ui.label(amount);
            }
            if unpriced > 0 {
                let text = language.text(Text::UnpricedTokens);
                ui.label(format!("{} {text}", language.count(unpriced)));
            }
        });
    }
    ui.min_rect().left()
}

/// One line of an open row. A long name is cut off, unless the style lets it wrap.
pub(super) fn metric(ui: &mut Ui, name: &str, share: Option<String>, value: Value) {
    let look = Look::of(ui);
    let body = TextStyle::Body.resolve(ui.style()).size;
    let height = body * 1.35;
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), height),
        Layout::right_to_left(Align::Center),
        |ui| {
            let strong = |text| {
                RichText::new(text)
                    .font(FontId::monospace(body))
                    .color(look.text.gamma_multiply(0.85))
            };
            match value {
                Value::Tokens(tokens) => {
                    let mode = Mode::read(ui);
                    let text = mode.localized_count(tokens, desktop_locale::language(ui));
                    mode.label(ui, strong(text), |language| language.count(tokens));
                }
                Value::Cost(cost) => {
                    ui.label(strong(cost));
                }
            }
            // The value keeps its place, and the name gets what the share leaves.
            let area = ui.available_rect_before_wrap();
            let muted = look.muted;
            let wrap = ui.style().wrap_mode;
            let wrap = wrap.unwrap_or(egui::TextWrapMode::Truncate);
            let text = |text: String, font, width, color| {
                let text = RichText::new(text).font(font).color(color);
                egui::WidgetText::from(text).into_galley(ui, Some(wrap), width, TextStyle::Body)
            };
            let small = FontId::monospace(body / 1.1);
            let share = share.map(|share| {
                let color = muted.gamma_multiply(0.6);
                text(share, small, f32::INFINITY, color)
            });
            let taken = share.as_ref().map_or(0.0, |share| share.size().x + 6.0);
            let width = (area.width() - 6.0 - taken).max(0.0);
            let name = text(name.to_owned(), FontId::proportional(body), width, muted);
            let mut at = area.left();
            // The other lines of a long name go below the first.
            let line = |text: &egui::Galley| text.rows[0].height();
            let bottom = area.center().y + line(&name) / 2.0;
            for text in [Some(name), share].into_iter().flatten() {
                let place = pos2(at, bottom - line(&text));
                let place = Rect::from_min_size(place, text.size());
                at = place.right() + 6.0;
                ui.put(place, egui::Label::new(text).selectable(false));
            }
        },
    );
}

pub(super) enum Value {
    Tokens(u128),
    Cost(String),
}

/// The token categories of an open row.
pub(super) fn categories(ui: &mut Ui, total: u128, tokens: Tokens) {
    let parts = Parts::new(total, tokens);
    let input = parts.cache_hit + parts.cache_miss;
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
    for (name, value) in [
        ("Input (Cache Hit)", parts.cache_hit),
        ("Input (Cache Miss)", parts.cache_miss),
    ] {
        let share = Some(percent(value, input));
        metric(ui, phrase(ui, name), share, Value::Tokens(value));
    }
    metric(ui, phrase(ui, "Output"), None, Value::Tokens(parts.output));
    if parts.unclassified > 0 {
        let name = desktop_locale::text(ui, Text::RibbonUnclassified);
        metric(ui, name, None, Value::Tokens(parts.unclassified));
    }
}

/// Says how much of a total has no price.
pub(super) fn excluded(language: Language, unpriced: u128) -> String {
    let tokens = language.count(unpriced);
    let text = "{tokens} tokens excluded from the cost estimate";
    language.fill(text, &[("tokens", &tokens)])
}

/// The mark beside a cost that is incomplete. It opens with the pointer, a click and the keyboard.
pub(super) fn excluded_mark(ui: &mut Ui, area: egui::Rect, missing: &str) {
    let info = ui.interact(area, ui.scope_id().with("cost-info"), egui::Sense::click());
    let palette = Palette::workspace(ui);
    let color = if info.hovered() || info.has_focus() {
        palette.text
    } else {
        palette.secondary
    };
    let mark = egui::Rect::from_center_size(area.center(), egui::Vec2::splat(12.0));
    icons::paint(ui.painter(), icons::INFO, mark, color);
    info.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, missing));
    if info.clicked() {
        info.request_focus();
    }
    if info.has_focus() {
        egui::Tooltip::for_widget(&info).show(|ui| {
            ui.label(missing);
        });
    } else {
        info.on_hover_text(missing);
    }
}

/// How many seconds the outline of rows may fade in and out.
const FADES_FOR: f64 = 30.0;

/// Whether the [`outline`] still fades. It starts again after a frame without it.
fn fading(ui: &Ui) -> bool {
    if !surface::in_front(ui) {
        return false;
    }
    let now = ui.input(|input| input.time);
    let pass = ui.ctx().cumulative_pass_nr();
    let start = ui.data_mut(|data| {
        let shown = data.get_temp_mut_or(ui.scope_id().with("ghosts"), (now, pass));
        if shown.1 + 1 < pass {
            shown.0 = now;
        }
        shown.1 = pass;
        shown.0
    });
    now - start < FADES_FOR
}

/// The outline of four rows under the reason that there are none. It fades in and out for a
/// while when the first numbers are on their way.
pub(super) fn ghosts(ui: &mut Ui, reason: Option<&str>, pending: bool) {
    outline(ui, reason, pending && surface::client_animations_enabled());
}

fn outline(ui: &mut Ui, reason: Option<&str>, animated: bool) {
    let look = Look::of(ui);
    ui.spacing_mut().item_spacing.y = 0.0;
    if let Some(reason) = reason {
        let size = TextStyle::Body.resolve(ui.style()).size / 1.1;
        ui.add(
            egui::Label::new(
                RichText::new(phrase(ui, reason))
                    .size(size)
                    .color(look.muted),
            )
            .wrap(),
        );
        ui.add_space(GAP + 3.0);
    }
    let mut strength = 1.0;
    if animated && fading(ui) {
        let turn = ui.input(|input| input.time) / 1.4 % 2.0;
        let ease = (1.0 - (std::f64::consts::PI * turn).cos()) / 2.0;
        strength = 1.0 - 0.55 * ease as f32;
        ui.ctx().request_repaint_after(Duration::from_millis(100));
    }
    let (head, _) = head(ui);
    for index in 0..4 {
        let size = vec2(ui.available_width(), head + 6.0 + BAR);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        // The list fades out from about a third of its height.
        let fade = 1.0 - 0.7 * ((index as f32 / 3.0 - 0.35) / 0.65).max(0.0);
        let fill = |alpha: f32| look.line(alpha * fade * strength);
        let painter = ui.painter();
        let middle = rect.top() + head / 2.0;
        painter.circle_filled(pos2(rect.left() + 4.0, middle), 4.0, fill(0.09));
        let bar = |left: f32, y: f32, size: [f32; 2]| {
            let rect = Rect::from_min_size(pos2(left, y - size[1] / 2.0), size.into());
            painter.rect_filled(rect, 4, fill(0.09));
        };
        let name = if index % 2 == 0 { 92.0 } else { 68.0 };
        bar(rect.left() + 16.0, middle, [name, 7.0]);
        bar(rect.right() - 34.0, rect.top() + head * 0.27, [34.0, 7.0]);
        bar(rect.right() - 24.0, rect.top() + head * 0.77, [24.0, 6.0]);
        let track = Rect::from_min_max(pos2(rect.left(), rect.bottom() - BAR), rect.max);
        painter.rect_filled(track, 3, fill(0.06));
        ui.add_space(GAP);
        let line = egui::Stroke::new(1.0, fill(0.06));
        ui.painter()
            .hline(rect.x_range(), ui.cursor().top() + 0.5, line);
        ui.add_space(1.0 + GAP);
    }
}

/// The switch for what an open tool shows. Returns the option that was pressed.
pub(super) fn switch(
    ui: &mut Ui,
    names: [&'static str; 2],
    second: bool,
    room: f32,
) -> Option<bool> {
    let look = Look::of(ui);
    let size = TextStyle::Body.resolve(ui.style()).size / 1.1;
    let fit = |width: f32| {
        names.map(|name| {
            let text = egui::WidgetText::from(RichText::new(name).size(size));
            let wrap = Some(egui::TextWrapMode::Truncate);
            (name, text.into_galley(ui, wrap, width, TextStyle::Body))
        })
    };
    let mut names = fit(f32::INFINITY);
    let mut widths = names
        .each_ref()
        .map(|(_, text)| (text.size().x + 16.0).ceil().max(52.0));
    if widths[0] + widths[1] > room {
        let half = (room / 2.0).floor().max(16.0);
        names = fit(half - 12.0);
        widths = [half; 2];
    }
    let size = vec2(widths[0] + widths[1], 30.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let middle = rect.left() + widths[0];
    let (left, right) = rect.split_left_right_at_x(middle);
    let border = egui::Stroke::new(1.0, look.line(0.18));
    let painter = ui.painter();
    crate::desktop_look::bordered(painter, rect, 7, look.overlay(0.04), border);
    let mut pressed = None;
    for (option, (name, text)) in [false, true].into_iter().zip(names) {
        let area = if option { right } else { left };
        let id = ui.scope_id().with(("tool-detail", option));
        let response: Response = ui.interact(area, id, Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), second == option, name)
        });
        let selected = second == option;
        let painter = ui.painter();
        let corners = egui::CornerRadius {
            nw: if option { 0 } else { 6 },
            sw: if option { 0 } else { 6 },
            ne: if option { 6 } else { 0 },
            se: if option { 6 } else { 0 },
        };
        let inside = area.shrink(1.0);
        if selected {
            painter.rect_filled(inside, corners, look.tint(look.accent, 0.11));
        } else if response.hovered() {
            painter.rect_filled(inside, corners, look.overlay(0.04));
        }
        if response.has_focus() {
            let ring = egui::Stroke::new(2.0, look.tint(look.accent, 0.32));
            painter.rect_stroke(inside, corners, ring, egui::StrokeKind::Inside);
        }
        let color = if selected || response.hovered() {
            look.text
        } else {
            look.muted
        };
        let place = egui::Align2::CENTER_CENTER.anchor_size(area.center(), text.size());
        painter.galley_with_override_text_color(place.min, text, color);
        if response.clicked() && !selected {
            pressed = Some(option);
        }
    }
    ui.painter().vline(
        middle,
        rect.top() + 1.0..=rect.bottom() - 1.0,
        egui::Stroke::new(1.0, look.line(0.14)),
    );
    pressed
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn the_switch_of_a_view_stays_one_line_high_and_inside_its_room() {
        let ctx = egui::Context::default();
        for (room, width) in [
            (f32::INFINITY, None),
            (110.0, Some(110.0)),
            (84.0, Some(84.0)),
        ] {
            let mut rect = egui::Rect::NOTHING;
            let mut output = ctx.run_ui(RawInput::default(), |ui| {
                let place = ui.scope(|ui| switch(ui, ["Herramientas", "Modelos"], false, room));
                rect = place.response.rect;
            });
            output.textures_delta.clear();
            assert_eq!(rect.height(), 30.0);
            match width {
                Some(width) => assert_eq!(rect.width(), width),
                None => assert!(rect.width() > 110.0),
            }
        }
    }
    use crate::usage::Tool;
    use eframe::egui::{Context, Event, Modifiers, PointerButton, RawInput, epaint::Shape};
    use std::sync::Arc;

    const TOKENS: Tokens = Tokens {
        input: 30,
        output: 20,
        cache_read: 199,
        cache_write: 1,
        reasoning: 5,
    };

    /// Draws a frame and returns the texts with their places, and when the next frame is due.
    pub(in crate::windows) fn frame(
        ctx: &Context,
        events: Vec<Event>,
        content: impl FnMut(&mut Ui),
    ) -> (Vec<(String, Rect)>, Duration) {
        let input = RawInput {
            events,
            ..RawInput::default()
        };
        let (texts, next) = galleys(ctx, input, content);
        let texts = texts.into_iter();
        let texts = texts.map(|(galley, place)| (galley.text().to_owned(), place));
        (texts.collect(), next)
    }

    /// The same with the laid out texts, for a window of the smallest width.
    pub(in crate::windows) fn galleys(
        ctx: &Context,
        mut input: RawInput,
        content: impl FnMut(&mut Ui),
    ) -> (Vec<(Arc<egui::Galley>, Rect)>, Duration) {
        input.screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(340.0, 550.0)));
        let mut output = ctx.run_ui(input, content);
        output.textures_delta.clear();
        let texts = output.shapes.iter().filter_map(|item| match &item.shape {
            Shape::Text(text) => Some((Arc::clone(&text.galley), text.visual_bounding_rect())),
            _ => None,
        });
        let next = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        (texts.collect(), next)
    }

    /// A press on the shown text.
    pub(in crate::windows) fn press(texts: &[(String, Rect)], text: &str) -> Vec<Event> {
        let (_, rect) = texts.iter().find(|(shown, _)| shown == text).expect(text);
        let button = |pressed| Event::PointerButton {
            pos: rect.center(),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        vec![
            Event::PointerMoved(rect.center()),
            button(true),
            button(false),
        ]
    }

    #[test]
    fn categories_cover_the_whole_total() {
        let parts = Parts::new(300, TOKENS);
        let expected = Parts {
            cache_hit: 199,
            cache_miss: 31,
            output: 25,
            unclassified: 45,
        };
        assert_eq!(parts, expected);
        assert_eq!(Parts::new(255, TOKENS).unclassified, 0);
        let shares = [(0, 9), (1, 500), (5, 200), (199, 230), (3, 2), (0, 0)];
        let shares = shares.map(|(part, total)| percent(part, total));
        assert_eq!(shares, ["0%", "<1%", "3%", "87%", "100%", "0%"]);
        assert_eq!(
            [(0.0, 5.0), (1.0, 500.0), (5.0, 5.0)].map(|(a, b)| length(a, b)),
            [0.0, 0.02, 1.0]
        );
    }

    #[test]
    fn one_row_is_open_at_a_time() {
        let root = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(root.path()).display();
        let ctx = Context::default();
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let mut open = None;
        let mut draw = |events| {
            let texts = frame(&ctx, events, |ui| {
                for (key, tool, tokens) in [("a", Tool::Codex, 300), ("b", Tool::Claude, 255)] {
                    let row = Row {
                        key,
                        style: &|| (Mark::Tool(tool), Color32::RED),
                        name: tool.name(),
                        hint: None,
                        tokens,
                        cost: Some((0.0, tokens)),
                        length: 1.0,
                    };
                    let detail = |ui: &mut Ui| categories(ui, tokens, TOKENS);
                    show(ui, &row, currency, &mut open, Some(detail));
                }
            });
            (texts.0, open.clone())
        };
        let count = |texts: &[(String, Rect)], text: &str| {
            texts.iter().filter(|(shown, _)| shown == text).count()
        };
        draw(Vec::new());
        let (texts, _) = draw(Vec::new());
        assert_eq!(count(&texts, "Output"), 0);
        // No tokens have a price.
        assert_eq!(count(&texts, "—"), 2);
        draw(press(&texts, "Codex"));
        let (texts, open) = draw(Vec::new());
        assert_eq!(open.as_deref(), Some("a"));
        for text in [
            "Input (Cache Hit)",
            "87%",
            "199",
            "Output",
            "25",
            "Unclassified",
            "45",
        ] {
            assert_eq!(count(&texts, text), 1, "{text} {texts:?}");
        }
        draw(press(&texts, "Claude"));
        let (texts, open) = draw(Vec::new());
        assert_eq!(open.as_deref(), Some("b"));
        assert_eq!(count(&texts, "Output"), 1);
        assert_eq!(count(&texts, "Unclassified"), 0);
        draw(press(&texts, "Claude"));
        let (texts, open) = draw(Vec::new());
        assert_eq!(open, None);
        assert_eq!(count(&texts, "Output"), 0);
    }

    #[test]
    fn a_row_keeps_its_focus_while_its_details_are_missing() {
        let root = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(root.path()).display();
        let ctx = Context::default();
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let mut open = None;
        let mut draw = |events, priced: bool| {
            let (texts, _) = frame(&ctx, events, |ui| {
                let row = Row {
                    key: "a",
                    style: &|| (Mark::Tool(Tool::Codex), Color32::RED),
                    name: "Codex",
                    hint: None,
                    tokens: 300,
                    cost: None,
                    length: 1.0,
                };
                let detail = |ui: &mut Ui| categories(ui, 300, TOKENS);
                show(ui, &row, currency, &mut open, priced.then_some(detail));
            });
            let shown = texts.iter().any(|(text, _)| text == "Output");
            (texts, shown, ctx.memory(|memory| memory.focused()))
        };
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        draw(vec![key(egui::Key::Tab)], true);
        draw(vec![key(egui::Key::Enter)], true);
        let (_, shown, focused) = draw(Vec::new(), true);
        assert!(shown && focused.is_some());
        // Neither the keyboard nor a press changes a row that can't open.
        for _ in 0..3 {
            let (texts, shown, still) = draw(vec![key(egui::Key::Enter)], false);
            assert_eq!((shown, still), (false, focused));
            draw(press(&texts, "Codex"), false);
        }
        draw(Vec::new(), true);
        let (_, shown, still) = draw(Vec::new(), true);
        assert_eq!((shown, still), (true, focused));
    }

    #[test]
    fn only_rows_on_their_way_ask_for_more_frames() {
        let ctx = Context::default();
        let mut time = 0.0;
        // Draws ten frames a second and returns when the one after them is due.
        let mut next = |animated, focused, seconds: u32| {
            let mut last = Duration::ZERO;
            for _ in 0..seconds * 10 {
                time += 0.1;
                let input = RawInput {
                    focused,
                    time: Some(time),
                    ..RawInput::default()
                };
                last = galleys(&ctx, input, |ui| outline(ui, Some("Why"), animated)).1;
            }
            last
        };
        assert_eq!(next(false, true, 1), Duration::MAX);
        assert_eq!(next(true, false, 1), Duration::MAX);
        let steps = Duration::from_millis(60)..=Duration::from_millis(100);
        assert!(steps.contains(&next(true, true, 1)));
        // Numbers that never come don't keep the window busy.
        assert_eq!(next(true, true, 30), Duration::MAX);
        assert_eq!(next(true, true, 5), Duration::MAX);
        assert_eq!(next(false, true, 1), Duration::MAX);
        assert!(steps.contains(&next(true, true, 1)));
    }
}
