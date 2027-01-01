//! Cards, rows and controls shared by the settings pages.

use super::{Look, bold, icons, icons::Icon, paint};
use crate::desktop_locale::{Text, fill, phrase};
use eframe::egui::{
    self, Align, Color32, Id, Layout, Margin, Rect, Response, RichText, Role, Sense, Stroke,
    StrokeKind, TextStyle, TextWrapMode, Ui, WidgetInfo, WidgetText, vec2,
};

const ROW: f32 = 25.0;
/// A row with one of the larger buttons.
pub(crate) const BUTTON_ROW: f32 = 30.0;
/// A title with its control below it.
pub(crate) const TITLE: f32 = 14.0;
/// A row with a switch or with a choice between a few words.
const SWITCH_ROW: f32 = 20.0;

/// Gives egui's buttons, menus and fields the settings page style.
pub(crate) fn style(ui: &mut Ui) {
    let look = Look::of(ui);
    let style = ui.style_mut();
    style.spacing.item_spacing = vec2(6.0, 3.0);
    style.spacing.button_padding = vec2(9.0, 5.0);
    style.spacing.interact_size.y = ROW;
    style.spacing.icon_width = 14.0;
    let visuals = &mut style.visuals;
    visuals.weak_text_color = Some(look.muted);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, look.line(0.14));
    let widgets = &mut visuals.widgets;
    for (state, fill, line) in [
        (&mut widgets.inactive, 0.05, 0.18),
        (&mut widgets.hovered, 0.09, 0.28),
        (&mut widgets.active, 0.12, 0.34),
        (&mut widgets.open, 0.09, 0.28),
    ] {
        state.corner_radius = 8.into();
        state.expansion = 0.0;
        state.weak_bg_fill = look.overlay(fill);
        state.bg_stroke = Stroke::new(1.0, look.line(line));
    }
}

/// What a card has so far.
#[derive(Clone, Copy, Default)]
struct Above {
    /// The next row follows another one, so a line separates them.
    row: bool,
    /// What the last row needs below it besides the space of every row.
    extra: i8,
}

fn above(ui: &Ui) -> Above {
    ui.data(|data| data.get_temp(divider_id()))
        .unwrap_or_default()
}

fn set_above(ui: &Ui, row: bool, extra: i8) {
    ui.data_mut(|data| data.insert_temp(divider_id(), Above { row, extra }));
}

/// Puts a line above the next row after something that is no row, `extra` pixels further down.
pub(crate) fn line_follows(ui: &Ui, extra: i8) {
    set_above(ui, true, extra);
}

/// Leaves out the line above the next row.
pub(crate) fn no_line(ui: &mut Ui) {
    let extra = above(ui).extra;
    ui.add_space(1.0 + f32::from(extra));
    set_above(ui, false, 0);
}

pub(crate) fn divider_id() -> Id {
    Id::unique("settings-row-divider")
}

/// Whether the rows are in a [`sheet`].
fn sheet_id() -> Id {
    Id::unique("rows-in-a-sheet")
}

fn in_sheet(ui: &Ui) -> bool {
    ui.data(|data| data.get_temp(sheet_id()).unwrap_or(false))
}

/// Draws a hairline above every row of a card but the first.
pub(crate) fn divider(ui: &mut Ui) {
    let above = above(ui);
    set_above(ui, true, 0);
    // A row of a card has 5 pixels above and below. The spacing between widgets is 3 of them.
    let card = !in_sheet(ui);
    if above.row && ui.is_visible() {
        if card {
            ui.add_space(2.0 + f32::from(above.extra));
        }
        let (strength, wider) = if in_sheet(ui) {
            (0.14, 10.0)
        } else {
            (0.08, 0.0)
        };
        let color = Look::of(ui).line(strength);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        let rect = rect.expand2(vec2(wider, 0.0));
        ui.painter().rect_filled(rect, 0, color);
        if card {
            ui.add_space(2.0);
        }
    } else if card {
        ui.add_space(5.0);
    }
}

/// A hairline between two parts of a card.
pub(crate) fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 17.0), Sense::hover());
    let line = Stroke::new(1.0, Look::of(ui).line(0.08));
    ui.painter().hline(rect.x_range(), rect.center().y, line);
    set_above(ui, false, 0);
}

/// How far the text beside a [`node`] is indented.
pub(crate) const NODE: f32 = 40.0;

/// A round icon with text beside it. The color shows a state. Without one the ring is
/// dashed. Returns the bottom of the icon.
pub(crate) fn node(
    ui: &mut Ui,
    icon: Icon,
    color: Option<Color32>,
    add: impl FnOnce(&mut Ui),
) -> f32 {
    let look = Look::of(ui);
    ui.horizontal_top(|ui| {
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, NODE - 30.0);
        let (rect, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
        let painter = ui.painter();
        let ring = rect.shrink(0.5);
        if let Some(color) = color {
            let line = Stroke::new(1.0, look.tint(color, 0.3));
            painter.circle(ring.center(), 14.5, look.tint(color, 0.12), line);
        } else {
            let line = Stroke::new(1.0, look.line(0.4));
            dashed_ring(painter, ring.center(), 14.5, line);
        }
        let mark = Rect::from_center_size(rect.center(), vec2(15.0, 15.0));
        paint(painter, icon, mark, color.unwrap_or(look.muted));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.spacing_mut().interact_size.y = 18.0;
            add(ui);
        });
        rect.bottom()
    })
    .inner
}

pub(crate) fn dashed_ring(painter: &egui::Painter, center: egui::Pos2, radius: f32, line: Stroke) {
    let points: Vec<_> = (0..=48)
        .map(|step| step as f32 * std::f32::consts::TAU / 48.0)
        .map(|angle| center + radius * egui::Vec2::angled(angle))
        .collect();
    painter.extend(egui::Shape::dashed_line(&points, line, 3.0, 2.5));
}

/// The title of a [`node`] or of a plugin.
pub(crate) fn heading(ui: &Ui, text: impl Into<String>) -> RichText {
    bold(ui, text).size(TextStyle::Body.resolve(ui.style()).size * 1.09)
}

/// A small rounded label.
pub(crate) fn pill(ui: &mut Ui, text: &str, tint: Color32, color: Color32) {
    let look = Look::of(ui);
    let (fill, line) = if tint == look.muted {
        (look.overlay(0.05), look.line(0.18))
    } else {
        (look.tint(tint, 0.14), look.tint(tint, 0.35))
    };
    tag(ui, text, 255, fill, line, color);
}

/// Small text in a box that is no taller than the line around it.
pub(crate) fn tag(
    ui: &mut Ui,
    text: &str,
    radius: u8,
    fill: Color32,
    line: Color32,
    color: Color32,
) {
    let mut font = TextStyle::Small.resolve(ui.style());
    font.size *= 0.93;
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let size = galley.size() + vec2(12.0, 3.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, ui.is_enabled(), text));
    let line = Stroke::new(1.0, line);
    let painter = ui.painter();
    super::bordered(painter, rect, radius, fill, line);
    painter.galley(rect.min + vec2(6.0, 1.5), galley, color);
}

/// A row of buttons at the right. The first one is the rightmost.
pub(crate) fn actions<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
    let layout = Layout::right_to_left(Align::Center).with_main_wrap(true);
    ui.allocate_ui_with_layout(size, layout, add).inner
}

pub(crate) fn card(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    card_with(ui, title, "", add);
}

/// A card with a small note at the right of its title.
pub(crate) fn card_with(ui: &mut Ui, title: &str, detail: &str, add: impl FnOnce(&mut Ui)) {
    let height = if detail.is_empty() { 10.0 } else { 14.0 };
    let detail = |ui: &mut Ui| {
        if detail.is_empty() {
            return;
        }
        let size = TextStyle::Small.resolve(ui.style()).size * 0.95;
        let color = Look::of(ui).muted.gamma_multiply(0.65);
        let detail = RichText::new(phrase(ui, detail)).size(size).color(color);
        let width = |text: RichText| {
            let text = egui::WidgetText::from(text);
            let wrap = Some(egui::TextWrapMode::Extend);
            let galley = text.into_galley(ui, wrap, f32::INFINITY, TextStyle::Small);
            galley.size().x
        };
        // A long title of a narrow window has the line for itself.
        let title = caption(ui, title, color);
        if width(title) + width(detail.clone()) + 8.0 <= ui.available_width() {
            ui.label(detail);
        }
    };
    titled(ui, title, height, detail, add);
}

/// A card with a reset button at the right of its title. Returns whether it was pressed.
pub(crate) fn card_with_reset(
    ui: &mut Ui,
    title: &str,
    undo: Option<&str>,
    add: impl FnOnce(&mut Ui),
) -> bool {
    let button =
        |ui: &mut Ui| undo.is_some_and(|label| icon_button(ui, icons::RESET, label).clicked());
    titled(ui, title, 24.0, button, add).unwrap_or(false)
}

fn titled<R>(
    ui: &mut Ui,
    title: &str,
    height: f32,
    detail: impl FnOnce(&mut Ui) -> R,
    add: impl FnOnce(&mut Ui),
) -> Option<R> {
    frame(ui, |ui| {
        let detail = (!title.is_empty()).then(|| {
            let text = caption(ui, title, Look::of(ui).muted.gamma_multiply(0.9));
            let label = |ui: &mut Ui| ui.add(egui::Label::new(text).wrap());
            let detail = split(ui, height, label, detail);
            ui.add_space(1.0);
            detail
        });
        add(ui);
        detail
    })
}

fn caption(ui: &Ui, title: &str, color: Color32) -> RichText {
    let title = phrase(ui, title);
    let size = TextStyle::Small.resolve(ui.style()).size * 0.95;
    RichText::new(title.to_uppercase())
        .size(size)
        .extra_letter_spacing(size * 0.15)
        .color(color)
}

/// The rounded frame of a card without a title.
pub(crate) fn frame<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    frame_with(ui, [10, 8, 13], LINE, None, add).inner
}

/// A [`frame`] whose last part is no row.
pub(crate) fn text_frame<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    frame_with(ui, [10, 8, 8], LINE, None, add).inner
}

/// The tinted panel beside a list, with the options of what is chosen there.
pub(crate) fn panel<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let fill = Look::of(ui).overlay(0.035);
    frame_with(ui, [10, 10, 6], 0.13, Some(fill), add).inner
}

/// An outline around the [`row`]s of a form.
pub(crate) fn sheet<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    sheet_with(ui, LINE, add).inner
}

/// A [`sheet`] whose outline is as strong as `line`.
pub(crate) fn sheet_with<R>(
    ui: &mut Ui,
    line: f32,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    ui.data_mut(|data| data.insert_temp(sheet_id(), true));
    let result = frame_with(ui, [10, 3, 4], line, None, |ui| {
        // The text of a panel is a little larger than in a card.
        let body = TextStyle::Body.resolve(ui.style()).size;
        for style in [TextStyle::Body, TextStyle::Button] {
            if let Some(font) = ui.style_mut().text_styles.get_mut(&style) {
                font.size = body * 12.0 / 11.0;
            }
        }
        add(ui)
    });
    ui.data_mut(|data| data.insert_temp(sheet_id(), false));
    result
}

/// A card with more room around it.
pub(crate) fn wide_frame<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    frame_with(ui, [12, 10, 14], LINE, None, add).inner
}

/// The outline of a card.
const LINE: f32 = 0.14;

/// `margins` are the sides, the top and the bottom.
fn frame_with<R>(
    ui: &mut Ui,
    margins: [i8; 3],
    line: f32,
    fill: Option<Color32>,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let look = Look::of(ui);
    let [side, top, bottom] = margins;
    let margin = Margin {
        left: side,
        right: side,
        top,
        bottom,
    };
    let outer = above(ui);
    set_above(ui, false, 0);
    let card = fill.is_none() && !in_sheet(ui);
    let (fill, radius) = if let Some(fill) = fill {
        (fill, 10)
    } else if in_sheet(ui) {
        (look.overlay(0.02), 10)
    } else {
        (look.surface(0.22), 12)
    };
    let mut frame = egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, look.line(line)))
        .corner_radius(radius)
        .inner_margin(margin)
        .begin(ui);
    let content = &mut frame.content_ui;
    content.set_width(content.available_width());
    let inner = add(content);
    if card {
        frame.frame.inner_margin.bottom += above(ui).extra;
    }
    let response = frame.end(ui);
    set_above(ui, outer.row, outer.extra);
    ui.add_space(if card { 7.0 } else { 6.0 });
    egui::InnerResponse::new(inner, response)
}

/// The title card of an optional surface. The introduction moves to the help
/// mark while the surface is on.
pub(crate) fn hero(ui: &mut Ui, title: &str, intro: &str, summary: &str, enabled: &mut bool) {
    let [title, intro] = [title, intro].map(|text| phrase(ui, text));
    text_frame(ui, |ui| {
        let right = ui.max_rect().right();
        let text = ui.vertical(|ui| {
            ui.set_max_width(ui.available_width() - 42.0);
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.spacing_mut().interact_size.y = 0.0;
            ui.horizontal(|ui| {
                let size = TextStyle::Body.resolve(ui.style()).size * 1.14;
                ui.label(bold(ui, title).size(size));
                if *enabled {
                    let (rect, response) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                    paint(ui.painter(), icons::INFO, rect, Look::of(ui).muted);
                    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, intro));
                    response.on_hover_text(intro);
                }
            });
            note(ui, if *enabled { summary } else { intro });
        });
        // A long intro leaves the switch at its first lines.
        let text = text.response.rect;
        let middle = text.center().y.min(text.top() + 16.0);
        let place = Rect::from_center_size(egui::pos2(right - 20.0, middle), vec2(40.0, 24.0));
        let end = Layout::right_to_left(Align::Center);
        let mut end = ui.new_child(egui::UiBuilder::new().max_rect(place).layout(end));
        switch(&mut end, title, enabled);
    });
}

/// Dims the cards of a surface that is off. Its settings stay editable.
pub(crate) fn surface(ui: &mut Ui, enabled: bool, add: impl FnOnce(&mut Ui)) {
    ui.scope(|ui| {
        if !enabled {
            ui.multiply_opacity(0.55);
        }
        add(ui);
    });
}

pub(crate) fn note(ui: &mut Ui, text: impl AsRef<str>) {
    let text = phrase(ui, text.as_ref());
    let color = Look::of(ui).muted;
    let line = TextStyle::Small.resolve(ui.style()).size * 1.5;
    set_above(ui, above(ui).row, 2);
    ui.label(
        RichText::new(text)
            .small()
            .line_height(Some(line))
            .color(color),
    );
}

pub(crate) fn switch(ui: &mut Ui, name: &str, on: &mut bool) -> bool {
    switch_response(ui, name, on).changed()
}

pub(crate) fn switch_response(ui: &mut Ui, name: &str, on: &mut bool) -> Response {
    let name = phrase(ui, name);
    let (rect, mut response) = ui.allocate_exact_size(vec2(34.0, 20.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, name));
    let look = Look::of(ui);
    let (fill, line, knob) = if *on {
        (look.tint(look.accent, 0.88), look.accent, look.panel)
    } else {
        (look.tint(look.sunken, 0.55), look.line(0.24), look.muted)
    };
    let border = if response.has_focus() {
        Stroke::new(2.0, look.accent)
    } else {
        Stroke::new(1.0, line)
    };
    let painter = ui.painter();
    super::bordered(painter, rect, 10, fill, border);
    let x = if *on {
        rect.right() - 10.0
    } else {
        rect.left() + 10.0
    };
    painter.circle_filled(egui::pos2(x, rect.center().y), 7.0, knob);
    response
}

/// `control` at the right and `title` in the space left of it, wrapped when it is long.
fn split<R>(
    ui: &mut Ui,
    height: f32,
    title: impl FnOnce(&mut Ui) -> Response,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = height;
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let result = control(ui);
                ui.with_layout(Layout::left_to_right(Align::Center), title);
                result
            })
            .inner
        })
        .inner
    })
    .inner
}

/// Returns whether the switch was changed.
pub(crate) fn switch_row(ui: &mut Ui, label: &str, on: &mut bool) -> bool {
    switch_row_named(ui, label, label, on)
}

/// A switch whose accessible name says more than its label.
pub(crate) fn switch_row_named(ui: &mut Ui, label: &str, name: &str, on: &mut bool) -> bool {
    divider(ui);
    let title = |ui: &mut Ui| ui.add(egui::Label::new(phrase(ui, label)).wrap());
    set_above(ui, true, 1);
    split(ui, SWITCH_ROW, title, |ui| switch(ui, name, on))
}

/// Adds a row whose controls are `height` high.
pub(crate) fn of_height<R>(ui: &mut Ui, height: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let before = std::mem::replace(&mut ui.spacing_mut().interact_size.y, height);
    let result = add(ui);
    ui.spacing_mut().interact_size.y = before;
    result
}

/// A switch with a button that takes it back to its first value. Returns whether the button
/// was pressed.
pub(crate) fn switch_row_with_reset(
    ui: &mut Ui,
    label: &str,
    undo: Option<&str>,
    on: &mut bool,
) -> bool {
    let pressed = of_height(ui, SWITCH_ROW, |ui| {
        row(ui, label, undo, 34.0, |ui, _| {
            switch(ui, label, on);
        })
    });
    set_above(ui, true, 1);
    pressed
}

/// What the button says that takes a changed setting back to its first value.
pub(crate) fn undo(ui: &Ui, setting: &str, changed: bool) -> Option<String> {
    changed.then(|| {
        let text = crate::desktop_locale::text(ui, Text::ResetSetting);
        text.replace("{setting}", phrase(ui, setting))
    })
}

/// A [`switch_row`] that can go back to its `first` value.
pub(crate) fn undo_switch(ui: &mut Ui, label: &str, on: &mut bool, first: bool) {
    let undo = undo(ui, label, *on != first);
    if switch_row_with_reset(ui, label, undo.as_deref(), on) {
        *on = first;
    }
}

/// [`choices`] that can go back to the `first` value.
pub(crate) fn undo_choices<T: Copy + PartialEq>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    options: &[(T, &str)],
    first: T,
) -> bool {
    let undo = undo(ui, label, *value != first);
    let (chosen, reset) = choices_with_reset(ui, label, undo.as_deref(), value, options);
    if reset {
        *value = first;
    }
    chosen || reset
}

/// A menu that can go back to the `first` value. `name` says what each of the `options` is.
pub(crate) fn undo_menu<T: Copy + PartialEq, N: AsRef<str>>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    options: impl IntoIterator<Item = T>,
    name: impl Fn(T) -> N,
    first: T,
) -> bool {
    let before = *value;
    let undo = undo(ui, label, before != first);
    let named = name(before);
    let selected = phrase(ui, named.as_ref());
    let width = menu_width(ui, selected);
    let reset = row(ui, label, undo.as_deref(), width, |ui, title| {
        let menu = combo(label, selected).width(width).truncate();
        let menu = menu.show_ui(ui, |ui| {
            for option in options {
                let name = name(option);
                ui.selectable_value(value, option, phrase(ui, name.as_ref()));
            }
        });
        _ = menu.response.labelled_by(title);
    });
    if reset {
        *value = first;
    }
    *value != before
}

/// A number that can go back to its `first` value.
pub(crate) fn undo_number(
    ui: &mut Ui,
    label: &str,
    value: &mut u8,
    range: std::ops::RangeInclusive<u8>,
    first: u8,
) {
    let undo = undo(ui, label, *value != first);
    let reset = row(ui, label, undo.as_deref(), 40.0, |ui, title| {
        ui.add(egui::DragValue::new(value).range(range))
            .labelled_by(title);
    });
    if reset {
        *value = first;
    }
}

/// A setting with its control at the right, or underneath when both do not fit. Returns
/// whether its reset button was pressed. The control's contents run right to left. It also
/// gets the title's id, for [`Response::labelled_by`].
pub(crate) fn row(
    ui: &mut Ui,
    title: &str,
    undo: Option<&str>,
    width: f32,
    control: impl FnOnce(&mut Ui, Id),
) -> bool {
    row_as(ui, title, title, undo, width, control)
}

/// A [`row`] with a note right below its title, beside the control when there is room.
pub(crate) fn note_row(
    ui: &mut Ui,
    title: &str,
    text: &str,
    width: f32,
    control: impl FnOnce(&mut Ui),
) {
    let widest = text_width(ui, phrase(ui, title)).max(text_width(ui, phrase(ui, text)));
    if widest + 32.0 + width > ui.available_width() {
        row(ui, title, None, width, |ui, _| control(ui));
        note(ui, text);
        return;
    }
    divider(ui);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(phrase(ui, title));
            note(ui, text);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), control);
    });
}

/// A [`row`] whose title changes. `id` stays the same, so its control keeps the focus.
fn row_as(
    ui: &mut Ui,
    id: &str,
    title: &str,
    undo: Option<&str>,
    width: f32,
    control: impl FnOnce(&mut Ui, Id),
) -> bool {
    divider(ui);
    // The control keeps its place and its id when the reset button appears during a drag.
    let builder = egui::UiBuilder::new().scope_id(ui.scope_id().with(id));
    let control = |ui: &mut Ui, title: Id| {
        ui.scope_builder(builder.layout(*ui.layout()), |ui| control(ui, title));
    };
    let title = phrase(ui, title);
    let heading = |ui: &mut Ui| {
        let quiet = in_sheet(ui).then(|| Look::of(ui).readable());
        let color = quiet.unwrap_or_else(|| ui.visuals().text_color());
        let title = ui.colored_label(color, title).id;
        // The arrow stands close to its title.
        ui.spacing_mut().item_spacing.x = 0.0;
        let pressed = undo.is_some_and(|label| icon_button(ui, icons::UNDO, label).clicked());
        (title, pressed)
    };
    // A reset button needs its place beside the title.
    let gap = if undo.is_some() { 32.0 } else { 12.0 };
    if text_width(ui, title) + gap + width > ui.available_width() {
        let (title, pressed) = of_height(ui, TITLE, |ui| ui.horizontal_wrapped(heading).inner);
        // It starts below the title, in the order it has beside one, unless it has to wrap.
        if width <= ui.available_width() {
            let size = vec2(width, ui.spacing().interact_size.y);
            let mut place = Rect::from_min_size(ui.available_rect_before_wrap().min, size);
            // A menu cuts its text when it has only its own width.
            place.min.x -= 12.0;
            let layout = Layout::right_to_left(Align::Center);
            let left = ui.max_rect().left();
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(place).layout(layout));
            control(&mut child, title);
            // The room for the text is not part of the row, which would grow to the left by it.
            let used = child.min_rect();
            ui.allocate_rect(used.with_min_x(used.left().max(left)), Sense::hover());
        } else {
            ui.horizontal_wrapped(|ui| control(ui, title));
        }
        return pressed;
    }
    ui.horizontal(|ui| {
        let (title, pressed) = heading(ui);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            control(ui, title)
        });
        pressed
    })
    .inner
}

/// A row that ends in one button.
pub(crate) fn button_row(ui: &mut Ui, title: &str, button: &str, enabled: bool) -> Response {
    button_row_as(ui, title, title, button, enabled)
}

/// A [`button_row`] whose title changes.
pub(crate) fn button_row_as(
    ui: &mut Ui,
    id: &str,
    title: &str,
    button: &str,
    enabled: bool,
) -> Response {
    let button = phrase(ui, button);
    let width = text_width(ui, button) + 20.0;
    let mut response = None;
    row_as(ui, id, title, None, width, |ui, _| {
        response = Some(ui.add_enabled(enabled, egui::Button::new(button)));
    });
    response.expect("Button")
}

/// Ends a wrapped row with controls at its right, on a line of their own when they don't fit.
pub(crate) fn row_end<R>(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    if width > ui.available_size_before_wrap().x {
        ui.end_row();
    }
    let layout = Layout::right_to_left(Align::Center);
    ui.with_layout(layout, add).inner
}

pub(crate) fn text_width(ui: &Ui, text: &str) -> f32 {
    let font = TextStyle::Body.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER);
    galley.size().x
}

/// A small button with only an icon. `label` is its tooltip and accessible name.
pub(crate) fn icon_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    let label = phrase(ui, label);
    named_icon_button(ui, icon, label).on_hover_text(label)
}

/// An icon button without a tooltip.
pub(crate) fn named_icon_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    let label = phrase(ui, label);
    let (rect, response) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
    let look = Look::of(ui);
    let lit = response.hovered() || response.has_focus();
    if lit {
        ui.painter().rect_filled(rect, 5, look.overlay(0.09));
    }
    let color = if lit { look.text } else { look.muted };
    paint(ui.painter(), icon, rect.shrink(4.5), color);
    response
}

/// An icon button with a border, for the end of a text field. `label` is its accessible name.
pub(crate) fn field_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    let label = phrase(ui, label);
    let (rect, response) = ui.allocate_exact_size(vec2(ROW, ROW), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
    let visuals = ui.style().interact(&response);
    let border = if response.has_focus() {
        Stroke::new(2.0, Look::of(ui).accent)
    } else {
        visuals.bg_stroke
    };
    let painter = ui.painter();
    super::bordered(painter, rect, 7, visuals.weak_bg_fill, border);
    paint(painter, icon, rect.shrink(8.0), Look::of(ui).text);
    response
}

/// Which end of a [`text_button`] has the icon.
#[derive(Clone, Copy)]
pub(crate) enum Side {
    Left,
    Right,
}

/// A borderless button with an icon and text.
pub(crate) fn text_button(
    ui: &mut Ui,
    icon: Icon,
    side: Side,
    label: &str,
    color: Color32,
) -> Response {
    let font = TextStyle::Body.resolve(ui.style());
    labeled_button(ui, icon, side, label, font, color, None)
}

/// A button with an outline, an icon and text. It is filled in `accent`, if there is one.
pub(crate) fn outlined_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    font: egui::FontId,
    accent: Option<Color32>,
) -> Response {
    let look = Look::of(ui);
    let (fill, line) = match accent {
        Some(accent) => (look.tint(accent, 0.14), look.tint(accent, 0.5)),
        None => (Color32::TRANSPARENT, look.line(0.18)),
    };
    labeled_button(
        ui,
        icon,
        Side::Left,
        label,
        font,
        look.text,
        Some((fill, line)),
    )
}

fn labeled_button(
    ui: &mut Ui,
    icon: Icon,
    side: Side,
    label: &str,
    font: egui::FontId,
    color: Color32,
    frame: Option<(Color32, Color32)>,
) -> Response {
    let label = phrase(ui, label);
    let text = ui.painter().layout_no_wrap(label.to_owned(), font, color);
    // An outline needs room around what it holds.
    let inset = if frame.is_some() { 5.0 } else { 0.0 };
    let size = vec2(
        text.size().x + 28.0 + 2.0 * inset,
        ui.spacing().interact_size.y,
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
    let look = Look::of(ui);
    let painter = ui.painter();
    if let Some((fill, line)) = frame {
        let line = Stroke::new(1.0, line);
        super::bordered(painter, rect, 8, fill, line);
    }
    if response.hovered() {
        painter.rect_filled(rect, 6, look.overlay(0.07));
    }
    if response.has_focus() {
        let focus = Stroke::new(2.0, look.accent);
        painter.rect_stroke(rect, 6, focus, StrokeKind::Inside);
    }
    let color = if response.hovered() { look.text } else { color };
    let (mark, start) = match side {
        Side::Left => (rect.left() + inset + 11.0, rect.left() + inset + 22.0),
        Side::Right => (rect.right() - 11.0, rect.left() + 6.0),
    };
    let mark = Rect::from_center_size(egui::pos2(mark, rect.center().y), vec2(12.0, 12.0));
    paint(painter, icon, mark, color);
    let at = egui::pos2(start, rect.center().y - text.size().y / 2.0);
    painter.galley_with_override_text_color(at, text, color);
    response
}

/// Three dots that open a menu.
pub(crate) fn more_menu(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    let button = icon_button(ui, icons::MORE, label);
    egui::Popup::menu(&button).show(add);
}

/// One option from a short list, as a row of pills. The options move below the label when
/// they don't fit beside it. Returns whether one was chosen, even the current one.
pub(crate) fn choices<T: Copy + PartialEq>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    options: &[(T, &str)],
) -> bool {
    choices_with_reset(ui, label, None, value, options).0
}

/// Like [`choices`], and also returns whether the reset button was pressed.
pub(crate) fn choices_with_reset<T: Copy + PartialEq>(
    ui: &mut Ui,
    label: &str,
    undo: Option<&str>,
    value: &mut T,
    options: &[(T, &str)],
) -> (bool, bool) {
    divider(ui);
    let width: f32 = options
        .iter()
        .map(|(_, name)| text_width(ui, phrase(ui, name)) + 22.0)
        .sum();
    set_above(ui, true, 1);
    let row = |ui: &mut Ui| {
        ui.label(phrase(ui, label));
        ui.spacing_mut().item_spacing.x = 0.0;
        let reset = undo.is_some_and(|label| icon_button(ui, icons::UNDO, label).clicked());
        ui.spacing_mut().item_spacing.x = 2.0;
        let space = ui.available_size_before_wrap().x - width;
        if space > 0.0 {
            ui.add_space(space);
        } else {
            ui.end_row();
        }
        (pills(ui, value, options), reset)
    };
    // Above its options the label takes less room than beside them.
    let beside = text_width(ui, phrase(ui, label)) + width + 10.0 < ui.available_width();
    let height = if beside { SWITCH_ROW } else { SWITCH_ROW - 8.0 };
    of_height(ui, height, |ui| ui.horizontal_wrapped(row).inner)
}

fn pills<T: Copy + PartialEq>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let look = Look::of(ui);
    ui.spacing_mut().button_padding = vec2(10.0, 4.0);
    ui.spacing_mut().interact_size.y = 20.0;
    let visuals = ui.visuals_mut();
    visuals.selection.bg_fill = look.overlay(0.14);
    visuals.selection.stroke.color = look.text;
    let widgets = &mut visuals.widgets;
    for state in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
    ] {
        state.corner_radius = 255.into();
        state.bg_stroke.color = Color32::TRANSPARENT;
    }
    let mut chosen = false;
    for (option, name) in options {
        let selected = value == option;
        let color = if selected { look.text } else { look.muted };
        let text = RichText::new(phrase(ui, name)).color(color);
        chosen |= ui.selectable_value(value, *option, text).clicked();
    }
    chosen
}

/// The padding and height of the buttons in [`segments`] with text of `size`.
fn segment(size: f32) -> (f32, f32) {
    match size {
        ..10.0 => (7.0, 19.0),
        ..11.0 => (8.0, 22.0),
        _ => (10.0, 25.0),
    }
}

pub(crate) fn segments_width<'a>(
    ui: &Ui,
    size: f32,
    names: impl IntoIterator<Item = &'a str>,
) -> f32 {
    let buttons = names.into_iter().map(|name| segment_width(ui, size, name));
    buttons.fold(4.0, |width, button| width + button + 2.0)
}

pub(crate) fn segment_width(ui: &Ui, size: f32, name: &str) -> f32 {
    let galley = WidgetText::from(name).into_galley(
        ui,
        Some(TextWrapMode::Extend),
        f32::INFINITY,
        super::bold_font(ui, size),
    );
    galley.size().x.ceil() + 2.0 * segment(size).0 + 2.0
}

/// The strip behind [`segment_button`]s.
pub(crate) fn segment_strip(ui: &Ui, rect: Rect) {
    let look = Look::of(ui);
    let line = Stroke::new(1.0, look.line(0.085));
    let painter = ui.painter();
    super::bordered(painter, rect, 9, look.overlay(0.045), line);
}

/// One button of a strip, at most `width` wide.
pub(crate) fn segment_button(
    ui: &mut Ui,
    size: f32,
    name: &str,
    selected: bool,
    width: f32,
) -> Response {
    let look = Look::of(ui);
    let (_, height) = segment(size);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, name));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if selected {
            let line = Stroke::new(1.0, look.line(0.13));
            super::bordered(painter, rect, 6, look.overlay(0.11), line);
            painter.add(look.inset(rect, 6.0, 0.08));
        }
        if response.has_focus() {
            let line = Stroke::new(1.5, look.accent);
            painter.rect_stroke(rect, 6, line, StrokeKind::Inside);
        }
        let strength = match (selected, response.hovered()) {
            (true, _) => 1.0,
            (_, true) => 0.92,
            _ => 0.62,
        };
        let color = look.text.gamma_multiply(strength);
        let text = RichText::new(name)
            .font(super::bold_font(ui, size))
            .color(color);
        let galley = WidgetText::from(text).into_galley(
            ui,
            Some(TextWrapMode::Truncate),
            width - 4.0,
            TextStyle::Body,
        );
        let at = rect.center() - galley.size() / 2.0;
        ui.painter().galley(at, galley, color);
    }
    response
}

/// Views of a panel to pick from, in one strip. `size` is 11, 10 or 9.5.
pub(crate) fn segments<T: Copy + PartialEq>(
    ui: &mut Ui,
    size: f32,
    value: &mut T,
    options: &[(T, &str)],
) -> bool {
    placed_segments(ui, size, value, options).0
}

/// A [`row`] that ends in [`segments`].
pub(crate) fn segments_row<T: Copy + PartialEq>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    options: &[(T, &str)],
) -> bool {
    let options: Vec<_> = options
        .iter()
        .map(|(value, name)| (*value, phrase(ui, name)))
        .collect();
    let width = segments_width(ui, 10.0, options.iter().map(|(_, name)| *name));
    let mut chosen = false;
    row(ui, label, None, width, |ui, _| {
        chosen = segments(ui, 10.0, value, &options);
    });
    chosen
}

/// Like [`segments`], and also returns where the strip is.
pub(crate) fn placed_segments<T: Copy + PartialEq>(
    ui: &mut Ui,
    size: f32,
    value: &mut T,
    options: &[(T, &str)],
) -> (bool, Rect) {
    let width = segments_width(ui, size, options.iter().map(|(_, name)| *name));
    let (_, strip) = ui.allocate_space(vec2(width, segment(size).1 + 6.0));
    segment_strip(ui, strip);
    let builder = egui::UiBuilder::new().max_rect(strip.shrink(3.0));
    let mut ui = ui.new_child(builder.layout(Layout::left_to_right(Align::Center)));
    ui.spacing_mut().item_spacing.x = 2.0;
    let mut chosen = false;
    for (option, name) in options {
        let width = segment_width(&ui, size, name);
        if segment_button(&mut ui, size, name, value == option, width).clicked() {
            chosen = value != option;
            *value = *option;
        }
    }
    (chosen, strip)
}

/// A wrapped row as tall as a strip of [`segments`], so that a heading stands in its middle.
pub(crate) fn strip_row(ui: &mut Ui, size: f32, contents: impl FnOnce(&mut Ui)) {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = segment(size).1 + 6.0;
        ui.horizontal_wrapped(contents);
    });
}

/// Moves what follows in a wrapped row to the right, so that `width` is just enough for it.
pub(crate) fn push_right(ui: &mut Ui, width: f32) {
    if ui.available_size_before_wrap().x < width {
        ui.end_row();
    }
    let space = ui.available_size_before_wrap().x - width - 0.5;
    if space > 0.0 {
        ui.add_space(space);
    }
}

/// A drop-down button with the settings chevron.
pub(crate) fn combo(
    id: impl egui::AsIdSalt,
    selected: impl Into<egui::WidgetText>,
) -> egui::ComboBox<'static> {
    egui::ComboBox::from_id_salt(id)
        .selected_text(selected)
        .icon(|ui, rect, visuals, open| {
            let icon = if open {
                icons::CHEVRON_UP
            } else {
                icons::CHEVRON_DOWN
            };
            let rect = Rect::from_center_size(rect.center(), vec2(12.0, 12.0));
            paint(ui.painter(), icon, rect, visuals.text_color());
        })
}

/// A menu for longer lists. The options are only read while it is open.
pub(crate) fn menu<T: AsRef<str>>(
    ui: &mut Ui,
    label: &str,
    selected: &str,
    options: impl Iterator<Item = T>,
) -> Option<usize> {
    let mut chosen = None;
    menu_with(ui, label, selected, |ui| {
        for (index, name) in options.enumerate() {
            let name = name.as_ref();
            if ui
                .selectable_label(name == selected, phrase(ui, name))
                .clicked()
            {
                chosen = Some(index);
            }
        }
    });
    chosen
}

/// A menu row whose open list is drawn by `list`.
pub(crate) fn menu_with(
    ui: &mut Ui,
    label: &str,
    selected: &str,
    list: impl FnOnce(&mut Ui),
) -> Response {
    let selected = phrase(ui, selected);
    let width = menu_width(ui, selected);
    let mut response = None;
    row(ui, label, None, width, |ui, title| {
        let menu = combo(label, selected).width(width).truncate();
        response = Some(menu.show_ui(ui, list).response.labelled_by(title));
    });
    response.expect("Menu")
}

/// A menu across the whole card, below its muted label.
pub(crate) fn wide_menu(
    ui: &mut Ui,
    label: &str,
    icon: Option<Icon>,
    selected: &str,
    list: impl FnOnce(&mut Ui),
) -> Response {
    let look = Look::of(ui);
    ui.add_space(3.0);
    let title = ui
        .label(RichText::new(phrase(ui, label)).color(look.muted))
        .id;
    ui.add_space(3.0);
    let font = TextStyle::Body.resolve(ui.style());
    let mut text = egui::text::LayoutJob::default();
    let indent = if icon.is_some() { 20.0 } else { 0.0 };
    text.append(
        phrase(ui, selected),
        indent,
        egui::TextFormat::simple(font, look.text),
    );
    let menu = combo(label, text).width(ui.available_width()).truncate();
    let response = menu.show_ui(ui, list).response.labelled_by(title);
    if let Some(icon) = icon {
        let left = response.rect.left() + ui.spacing().button_padding.x + 6.5;
        let mark = egui::pos2(left, response.rect.center().y);
        let mark = Rect::from_center_size(mark, vec2(13.0, 13.0));
        paint(ui.painter(), icon, mark, look.muted);
    }
    response
}

pub(crate) fn menu_width(ui: &Ui, selected: &str) -> f32 {
    let padding = 2.0 * ui.spacing().button_padding.x + ui.spacing().icon_spacing;
    (text_width(ui, selected) + padding + 16.0).min(ui.available_width())
}

/// A one-line text field in the settings style.
pub(crate) fn text_edit(text: &mut String) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text)
        .margin(Margin::symmetric(8, 6))
        .align(egui::Align2::LEFT_CENTER)
}

/// A labeled text field across the whole card.
pub(crate) fn field(ui: &mut Ui, label: &str, text: egui::TextEdit<'_>) -> Response {
    let title = ui.colored_label(Look::of(ui).muted, phrase(ui, label));
    ui.add(text.desired_width(f32::INFINITY))
        .labelled_by(title.id)
}

/// A [`field`] with an example inside it, or below it when it is too long to fit.
pub(crate) fn hint_field(
    ui: &mut Ui,
    label: &str,
    hint: &str,
    text: egui::TextEdit<'_>,
) -> Response {
    let hint = phrase(ui, hint);
    if hint_fits(ui, hint, ui.available_width()) {
        return field(ui, label, text.hint_text(hint));
    }
    let response = field(ui, label, text);
    note(ui, hint);
    response
}

/// Whether a text field this wide shows all of `hint`.
pub(crate) fn hint_fits(ui: &Ui, hint: &str, width: f32) -> bool {
    text_width(ui, hint) + 17.0 <= width
}

/// A read-only value in the shape of a text field.
pub(crate) fn value(ui: &mut Ui, text: &str, width: f32) {
    let line = ui.visuals().widgets.inactive.bg_stroke;
    let (rect, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
    let fill = ui.visuals().extreme_bg_color;
    super::bordered(ui.painter(), rect, 7, fill, line);
    let inside = egui::UiBuilder::new()
        .max_rect(rect.shrink2(vec2(8.0, 0.0)))
        .layout(Layout::left_to_right(Align::Center));
    // Text selected in the window would be copied like any other text.
    let text = egui::Label::new(text).truncate().selectable(false);
    ui.new_child(inside).add(text);
}

/// A text link with an icon.
pub(crate) fn link(icon: Icon, text: &str) -> impl egui::Widget {
    move |ui: &mut Ui| {
        let text = phrase(ui, text);
        let color = ui.visuals().hyperlink_color;
        let font = egui::TextStyle::Small.resolve(ui.style());
        let label = ui.painter().layout_no_wrap(text.into(), font, color);
        let size = vec2(label.size().x + 15.0, label.size().y.max(18.0));
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, ui.is_enabled(), text));
        let mark = egui::Align2::LEFT_CENTER.align_size_within_rect(vec2(11.0, 11.0), rect);
        paint(ui.painter(), icon, mark, color);
        let at = egui::pos2(rect.left() + 15.0, rect.center().y - label.size().y / 2.0);
        let text = egui::Rect::from_min_size(at, label.size());
        ui.painter().galley(at, label, color);
        if response.hovered() || response.has_focus() {
            let line = egui::Stroke::new(1.0, color);
            ui.painter().hline(text.x_range(), text.bottom(), line);
        }
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    }
}

/// The number beside a slider, and the space before it.
const NUMBER: f32 = 42.0;

/// A percentage slider with its value at the right. Returns whether the reset button was pressed.
pub(crate) fn slider<N: egui::emath::Numeric>(
    ui: &mut Ui,
    title: &str,
    undo: Option<&str>,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
    step: f64,
) -> (bool, Option<Response>) {
    let look = Look::of(ui);
    let mut width = (ui.available_width() * 0.42).clamp(90.0, 260.0);
    // In a narrow window a shorter track stays beside its title. The reset button that appears
    // during a drag has room as well.
    let beside = ui.available_width() - text_width(ui, phrase(ui, title)) - 32.0 - NUMBER;
    if beside < width && beside >= 56.0 {
        width = beside;
    }
    let mut response = None;
    let control = |ui: &mut Ui, _: Id| {
        let number = ui
            .scope(|ui| {
                let widgets = &mut ui.visuals_mut().widgets;
                widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                widgets.inactive.bg_stroke.color = Color32::TRANSPARENT;
                ui.spacing_mut().button_padding.x = 2.0;
                ui.spacing_mut().interact_size.x = 28.0;
                ui.visuals_mut().override_text_color = Some(look.muted);
                let number = egui::DragValue::new(value)
                    .range(range.clone())
                    .speed(step)
                    .clamp_existing_to_range(false)
                    .update_while_editing(false);
                ui.add(number)
            })
            .inner;
        let track = ui
            .scope(|ui| {
                // The handle stays inside the track.
                ui.spacing_mut().slider_width = width + 11.0;
                ui.spacing_mut().interact_size.y = 16.0;
                let widgets = &mut ui.visuals_mut().widgets;
                for state in [
                    &mut widgets.inactive,
                    &mut widgets.hovered,
                    &mut widgets.active,
                ] {
                    state.bg_fill = Color32::TRANSPARENT;
                    state.bg_stroke = Stroke::NONE;
                    state.fg_stroke = Stroke::NONE;
                }
                let slider = egui::Slider::new(value, range.clone())
                    .step_by(step)
                    .clamping(egui::SliderClamping::Edits)
                    .show_value(false);
                ui.add(slider)
            })
            .inner;
        let name = phrase(ui, title);
        let value_name = fill(ui, "{name} value", &[("name", &name)]);
        for (id, name) in [(track.id, name), (number.id, &value_name)] {
            ui.ctx()
                .accesskit_node_builder(id, |node| node.set_label(name));
        }
        let rail = Rect::from_center_size(
            track.rect.center(),
            vec2(track.rect.width() - track.rect.height() * 0.8, 2.0),
        );
        let [low, now, high] = [range.start(), &*value, range.end()].map(|value| value.to_f64());
        let part = ((now - low) / (high - low)).clamp(0.0, 1.0) as f32;
        let mut mesh = egui::Mesh::default();
        for (x, strength) in [(rail.left(), 0.22), (rail.right(), 1.0)] {
            let color = look.tint(look.accent, strength);
            mesh.colored_vertex(egui::pos2(x, rail.top()), color);
            mesh.colored_vertex(egui::pos2(x, rail.bottom()), color);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 2, 3);
        let painter = ui.painter();
        painter.add(mesh);
        let thumb = egui::pos2(egui::lerp(rail.x_range(), part), rail.center().y);
        painter.circle_filled(thumb, 6.5, look.accent);
        if track.has_focus() {
            painter.circle_stroke(thumb, 9.0, Stroke::new(1.5, look.accent));
        }
        response = Some(track | number);
    };
    let pressed = of_height(ui, ROW - 1.0, |ui| {
        row(ui, title, undo, width + NUMBER, control)
    });
    (pressed, response)
}

/// One line that opens and closes what is below it. `title` is also its accessible name,
/// followed by `detail`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn disclosure(
    ui: &mut Ui,
    id: Id,
    icon: Option<Icon>,
    title: RichText,
    badge: &str,
    detail: &str,
    expanded: bool,
    height: f32,
) -> Response {
    let [badge, detail] = [badge, detail].map(|text| phrase(ui, text));
    let look = Look::of(ui);
    // Rows inside a card start at its edge. Sections have their own margin.
    let (margin, indent) = if icon.is_some() {
        (11.0, 34.0)
    } else {
        (0.0, 0.0)
    };
    let name = [title.text(), badge, detail];
    let name = name.into_iter().filter(|part| !part.is_empty());
    let name = name.collect::<Vec<_>>().join(" · ");
    let lay = |ui: &Ui, text: RichText, wrap, width: f32| {
        egui::WidgetText::from(text).into_galley(ui, Some(wrap), width.max(0.0), TextStyle::Body)
    };
    let quiet = if icon.is_some() {
        look.readable()
    } else {
        look.muted
    };
    let small = |ui: &Ui, text: &str, width| {
        let text = RichText::new(text).small().color(quiet);
        lay(ui, text, TextWrapMode::Truncate, width)
    };
    let tag = |ui: &Ui, text: &str, width| {
        let size = TextStyle::Small.resolve(ui.style()).size * 0.95;
        let text = RichText::new(text).size(size).color(look.muted);
        lay(ui, text, TextWrapMode::Truncate, width)
    };
    let room = ui.available_width() - indent - margin - 17.0;
    // The title needs its line more than the note beside it.
    let whole = lay(ui, title.clone(), TextWrapMode::Extend, 0.0).size().x;
    let spare = room - whole - 10.0;
    let detail_room = (room * 0.5).clamp(0.0, 150.0).min(spare);
    let detail =
        (!detail.is_empty() && detail_room >= 24.0).then(|| small(ui, detail, detail_room));
    let room = room - detail.as_ref().map_or(0.0, |detail| detail.size().x + 10.0);
    // The title may need a second line. The rest stays on one.
    let title = lay(ui, title, TextWrapMode::Wrap, room);
    let height = height.max(title.size().y + 6.0);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let mut response = ui.interact(rect, id, Sense::click());
    let expanded = expanded ^ response.clicked();
    if response.clicked() {
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::labeled(Role::DisclosureTriangle, ui.is_enabled(), &name));
    ui.ctx()
        .accesskit_node_builder(id, |node| node.set_expanded(expanded));
    let painter = ui.painter();
    if response.has_focus() {
        let focus = Stroke::new(1.5, look.accent);
        painter.rect_stroke(rect.shrink(1.0), 6, focus, StrokeKind::Inside);
    }
    let lit = response.hovered() || expanded;
    let middle = rect.center().y;
    let square = |x, size| Rect::from_center_size(egui::pos2(x, middle), vec2(size, size));
    if let Some(icon) = icon {
        let color = if lit { look.text } else { look.muted };
        paint(
            painter,
            icon,
            square(rect.left() + margin + 7.5, 15.0),
            color,
        );
    }
    let chevron = if expanded {
        icons::CHEVRON_UP
    } else {
        icons::CHEVRON_DOWN
    };
    let right = rect.right() - margin;
    paint(painter, chevron, square(right - 6.0, 12.0), look.muted);
    let place = |galley: std::sync::Arc<egui::Galley>, x: f32| {
        let at = egui::pos2(x, middle - galley.size().y / 2.0);
        painter.galley(at, galley, look.text);
    };
    if let Some(detail) = detail {
        place(detail.clone(), right - 17.0 - detail.size().x);
    }
    let left = rect.left() + indent;
    let title_width = title.size().x;
    place(title, left);
    let badge = (!badge.is_empty()).then(|| tag(ui, badge, room - title_width - 17.0));
    if let Some(badge) = badge.filter(|badge| badge.size().x > 0.0) {
        let left = left + title_width + 14.0;
        let rect = Rect::from_min_max(
            egui::pos2(left - 6.0, middle - 8.5),
            egui::pos2(left + badge.size().x + 6.0, middle + 8.5),
        );
        let border = Stroke::new(1.0, look.line(0.2));
        painter.rect_stroke(rect, 4, border, StrokeKind::Inside);
        place(badge, left);
    }
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    response
}

/// Contents under a [`disclosure`] that remembers whether it is open. `open` changes that.
pub(crate) fn fold(
    ui: &mut Ui,
    id: &str,
    title: RichText,
    detail: &str,
    open: Option<bool>,
    height: f32,
    add: impl FnOnce(&mut Ui),
) -> Fold {
    let id = ui.make_persistent_id(id);
    let mut state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
    if let Some(open) = open {
        state.set_open(open);
    }
    let header = disclosure(
        ui,
        id.with("title"),
        None,
        title,
        "",
        detail,
        state.is_open(),
        height,
    );
    if header.clicked() {
        state.toggle(ui);
    }
    state.show_body_unindented(ui, |ui| {
        ui.data_mut(|data| data.insert_temp(divider_id(), false));
        add(ui);
    });
    Fold {
        openness: state.openness(ui.ctx()),
        response: header,
    }
}

/// The heading of a foldable group and how far the group is open.
pub(crate) struct Fold {
    pub(crate) response: Response,
    pub(crate) openness: f32,
}

/// A card that opens and closes.
pub(crate) fn fold_card(
    ui: &mut Ui,
    title: &str,
    detail: &str,
    open: Option<bool>,
    add: impl FnOnce(&mut Ui),
) -> Fold {
    let text = caption(ui, title, Look::of(ui).muted.gamma_multiply(0.9));
    titled_fold_card(ui, title, text, detail, open, add)
}

/// Like [`fold_card`] with a title in small letters.
pub(crate) fn plain_fold_card(
    ui: &mut Ui,
    title: &str,
    open: Option<bool>,
    add: impl FnOnce(&mut Ui),
) -> Fold {
    let text = RichText::new(phrase(ui, title)).color(Look::of(ui).muted);
    titled_fold_card(ui, title, text, "", open, add)
}

fn titled_fold_card(
    ui: &mut Ui,
    title: &str,
    text: RichText,
    detail: &str,
    open: Option<bool>,
    add: impl FnOnce(&mut Ui),
) -> Fold {
    frame_with(ui, [10, 3, 3], LINE, None, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        fold(ui, title, text, detail, open, 22.0, |ui| {
            style(ui);
            add(ui);
            ui.add_space(5.0);
        })
    })
    .inner
}

/// A foldable group inside a card, below a hairline.
pub(crate) fn fold_row(
    ui: &mut Ui,
    title: &str,
    detail: &str,
    open: Option<bool>,
    add: impl FnOnce(&mut Ui),
) -> Fold {
    divider(ui);
    fold(
        ui,
        title,
        RichText::new(phrase(ui, title)).color(Look::of(ui).muted),
        detail,
        open,
        ROW - 2.0,
        add,
    )
}

/// Draws one frame, or clicks the topmost control with that name and draws the next one.
#[cfg(test)]
pub(crate) fn clicked<T>(click: Option<&str>, add: impl FnMut(&mut Ui) -> T) -> T {
    clicked_all(click.as_slice(), add)
}

/// Like [`clicked`] for several clicks in the same window.
#[cfg(test)]
pub(crate) fn clicked_all<T>(names: &[&str], mut add: impl FnMut(&mut Ui) -> T) -> T {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut draw = |events| {
        let mut result = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(420.0, 1200.0),
                )),
                ..Default::default()
            },
            |ui| result = Some(add(ui)),
        );
        output.textures_delta.clear();
        let tree = output.platform_output.accesskit_update.unwrap();
        (result.unwrap(), tree)
    };
    let (mut result, _) = draw(Vec::new());
    for name in names {
        // A drawer is only measured in its first frame.
        let (_, tree) = draw(Vec::new());
        let (target, node) = tree
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.label() == Some(*name) && node.role() != egui::accesskit::Role::Label
            })
            .min_by(|(_, a), (_, b)| {
                let top = |node: &egui::accesskit::Node| node.bounds().map_or(0.0, |rect| rect.y0);
                top(a).total_cmp(&top(b))
            })
            .unwrap_or_else(|| panic!("no control named {name}"));
        assert!(!node.is_disabled(), "{name} is disabled");
        let click = egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: *target,
            data: None,
        };
        result = draw(vec![egui::Event::AccessKitActionRequest(click)]).0;
    }
    result
}

/// The labels drawn by a settings panel and whether each one is enabled.
#[cfg(all(test, desktop))]
pub(crate) fn drawn<R>(
    mut panel: impl FnMut(&mut Ui) -> R,
) -> std::collections::BTreeMap<String, bool> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            vec2(700.0, 900.0),
        )),
        focused: true,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        panel(ui);
    });
    output.textures_delta.clear();
    let tree = output.platform_output.accesskit_update.unwrap();
    let mut labels = std::collections::BTreeMap::new();
    for (_, node) in &tree.nodes {
        // Selectable text adds a second node that is never disabled.
        if let Some(label) = node.label().or(node.value()) {
            *labels.entry(label.to_owned()).or_insert(true) &= !node.is_disabled();
        }
    }
    labels
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::{Action, ActionRequest, TreeId};

    #[test]
    fn switches_report_their_state_and_options_wrap_in_a_narrow_window() {
        for width in [700.0, 212.0] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut on = false;
            let mut value = 0;
            let mut frame = |events| {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        events,
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(width, 400.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        card(ui, "Placement", |ui| {
                            switch_row(ui, "Fixture switch", &mut on);
                            let options = [(0, "Auto-hide"), (1, "Always visible")];
                            choices(ui, "Visibility", &mut value, &options);
                        });
                    },
                );
                output.textures_delta.clear();
                output.platform_output.accesskit_update.unwrap()
            };
            let tree = frame(Vec::new());
            let node = |name| {
                tree.nodes
                    .iter()
                    .find(|(_, node)| node.label() == Some(name))
                    .unwrap()
            };
            for name in ["Fixture switch", "Auto-hide", "Always visible"] {
                let bounds = node(name).1.bounds().unwrap();
                assert!(bounds.x1 <= f64::from(width), "{name} at {width}");
            }
            let target = node("Fixture switch").0;
            frame(vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: target,
                data: None,
            })]);
            assert!(on);
        }
    }

    #[test]
    fn a_slider_names_its_track_and_its_number_and_a_changing_title_keeps_the_focus() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut percent = 40_u8;
        let mut frame = |title: &str, focus: bool| {
            let mut button = None;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                card(ui, "Data", |ui| {
                    slider(ui, "Zoom", None, &mut percent, 0..=100, 1.0);
                    let clear = button_row_as(ui, "retained", title, "Clear", true);
                    if focus {
                        clear.request_focus();
                    }
                    button = Some((clear.id, clear.has_focus()));
                });
            });
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update.unwrap();
            (tree.nodes, button.unwrap())
        };
        let (nodes, _) = frame("None kept", false);
        let labels = |role| {
            let nodes = nodes.iter().filter(move |(_, node)| node.role() == role);
            nodes.map(|(_, node)| node.label()).collect::<Vec<_>>()
        };
        use egui::accesskit::Role;
        assert_eq!(labels(Role::Slider), [Some("Zoom")]);
        assert_eq!(labels(Role::SpinButton), [Some("Zoom value")]);
        frame("None kept", true);
        let (_, (before, _)) = frame("None kept", false);
        assert_eq!(frame("3 kept", false).1, (before, true));
    }
}
