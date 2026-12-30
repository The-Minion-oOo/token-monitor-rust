//! The view button, the refresh button and the settings button below every view.

use super::date_control::menu_keys;
use super::display_options::Options;
use super::*;
use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::outlined;
use eframe::egui::{Key, Modifiers, PointerButton, Popup, Rect, Response, Sense, Stroke};
use std::time::Duration;

/// How long to hold the view button before it opens the menu.
const HOLD: f64 = 0.42;
/// How long the menu stays open after the pointer leaves it.
const LEAVE: f64 = 0.16;
const MENU_PADDING: f32 = 7.0;
/// How long the refresh button shows how a refresh ended.
const SETTLED: f64 = 0.7;
/// The longest a refresh may take. A scan stops after 30 seconds, and can wait for another.
const LIMIT: f64 = 120.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Choice {
    View(Page),
    DashboardWindow,
}

/// The view's name goes to the next view, and the arrow beside it opens the list.
#[derive(Default)]
pub(super) struct Switcher {
    open: bool,
    /// The menu's place in the last frame.
    menu: Option<Rect>,
    /// Whether the pointer has been over the open menu or its button.
    entered: bool,
    left: Option<f64>,
    over_arrow: bool,
    pressed: Option<f64>,
    held: bool,
}

impl Switcher {
    fn show(
        &mut self,
        ui: &mut Ui,
        views: &[(Page, Text)],
        current: Page,
        max_width: f32,
    ) -> Option<Choice> {
        // Without room for its name, the view has only its icon.
        let compact = max_width < COMPACT;
        let arrow_width = if compact { 18.0 } else { 24.0 };
        let now = ui.input(|input| input.time);
        let name = desktop_locale::text(ui, workspace_views::label(current));
        let index = views.iter().position(|(page, _)| *page == current);
        let next = views[index.map_or(0, |index| (index + 1) % views.len())];

        let shown = if compact { "" } else { name };
        let text = galley(ui, shown, (max_width - arrow_width - 38.0).max(0.0));
        let beside = if compact { 28.0 } else { text.size().x + 38.0 };
        let size = egui::vec2(beside + arrow_width, 30.0);
        let (rect, area) = ui.allocate_exact_size(size, Sense::hover());
        let (left, right) = rect.split_left_right_at_x(rect.right() - arrow_width);
        let label = ui.interact(left, area.id.with("next"), Sense::click());
        let arrow = ui.interact(right, area.id.with("choose"), Sense::click());

        // The pointer opens the menu without moving the focus. A click right after that
        // leaves it open.
        let mut focus = false;
        let over_arrow = arrow.contains_pointer();
        if over_arrow && !std::mem::replace(&mut self.over_arrow, over_arrow) {
            self.open = true;
        }
        self.over_arrow = over_arrow;
        if arrow.clicked_by(PointerButton::Primary) {
            focus = !self.open;
            self.open = true;
        } else if arrow.clicked() {
            self.open = !self.open;
            focus = self.open;
        }
        if label.secondary_clicked() || self.holds(ui, &label, now) {
            self.open = true;
            focus = true;
        }
        let mut choice = None;
        if label.clicked() && !self.held {
            self.open = false;
            choice = Some(Choice::View(next.0));
        }
        if self.held && !ui.input(|input| input.pointer.primary_down()) {
            // The release counts as a click outside the menu and would drop the focus.
            self.held = false;
            focus = self.open;
        }
        if self.open && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
            self.open = false;
            arrow.request_focus();
        }
        self.leave(ui, rect, now);

        let look = Look::of(ui);
        let lit = [&label, &arrow].map(|part| self.open || part.hovered() || part.has_focus());
        let colors = |lit| match lit {
            true => (
                look.tint(look.accent, 0.08),
                look.tint(look.accent, 0.24),
                look.text,
            ),
            false => (
                ui.visuals().widgets.inactive.weak_bg_fill,
                ui.visuals().widgets.hovered.bg_stroke.color,
                look.muted,
            ),
        };
        let painter = ui.painter();
        let sides = [
            egui::CornerRadius {
                nw: 7,
                sw: 7,
                ..Default::default()
            },
            egui::CornerRadius {
                ne: 7,
                se: 7,
                ..Default::default()
            },
        ];
        for ((part, corners), lit) in [left, right].into_iter().zip(sides).zip(lit) {
            let (fill, border, _) = colors(lit);
            let stroke = Stroke::new(1.0, border);
            // The arrow's border is the only line between the two.
            let shape = part.with_max_x(part.right() + if part == left { 2.0 } else { 0.0 });
            let painter = painter.with_clip_rect(part.intersect(painter.clip_rect()));
            crate::desktop_look::bordered(&painter, shape, corners, fill, stroke);
        }
        for (part, corners) in [&label, &arrow].into_iter().zip(sides) {
            if outlined(part) {
                let ring = Stroke::new(2.0, look.tint(look.accent, 0.9));
                painter.rect_stroke(part.rect, corners, ring, egui::StrokeKind::Inside);
            }
        }
        let [(.., color), (.., arrow_color)] = lit.map(colors);
        let mark = left.left_center() + egui::vec2(16.5, 0.0);
        let mark = Rect::from_center_size(mark, egui::Vec2::splat(15.0));
        paint(painter, workspace_views::icon(current), mark, color);
        let at = left.left_center() + egui::vec2(30.0, -text.size().y / 2.0);
        painter.galley_with_override_text_color(at, text, color);
        let turn = motion::turn(ui, area.id, self.open, motion::allowed());
        let chevron = [(-3.0, -1.5), (0.0, 1.5), (3.0, -1.5)]
            .map(|(x, y)| right.center() + egui::emath::Rot2::from_angle(turn) * egui::vec2(x, y));
        painter.line(chevron.into(), Stroke::new(1.1, arrow_color));

        let next = fill(
            ui,
            "Next: {view}",
            &[("view", &desktop_locale::text(ui, next.1))],
        );
        label.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &next));
        let choose = phrase(ui, "Choose view");
        arrow.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, choose));
        ui.ctx()
            .accesskit_node_builder(arrow.id, |node| node.set_expanded(self.open));

        if self.open {
            let popup = Popup::new(area.id.with("menu"), ui.ctx().clone(), rect, ui.layer_id())
                .align(egui::RectAlign::TOP_START)
                .gap(6.0)
                .frame(menu_frame(ui))
                .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
                .show(|ui| shaded(ui, |ui| menu(ui, views, current, rect.width(), focus)));
            if let Some(popup) = popup {
                self.menu = Some(popup.response.rect);
                if popup.inner.is_some() {
                    self.open = false;
                    choice = popup.inner;
                }
            }
            if choice == Some(Choice::View(current)) {
                arrow.request_focus();
                choice = None;
            }
        }
        choice
    }

    /// Whether the view button has just been held long enough to open the menu.
    fn holds(&mut self, ui: &Ui, label: &Response, now: f64) -> bool {
        let (pressed, down) = ui.input(|input| {
            (
                input.pointer.primary_pressed(),
                input.pointer.primary_down(),
            )
        });
        if !down || !label.contains_pointer() {
            self.pressed = None;
        } else if pressed {
            self.pressed = Some(now);
        }
        let Some(pressed) = self.pressed else {
            return false;
        };
        let rest = HOLD - (now - pressed);
        if rest > 0.0 {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(rest));
            return false;
        }
        self.pressed = None;
        self.held = true;
        true
    }

    /// Closes the menu after the pointer leaves it, on a press elsewhere, or with the
    /// window's focus.
    fn leave(&mut self, ui: &Ui, button: Rect, now: f64) {
        let (at, pressed, blurred) = ui.input(|input| {
            let blurred = input
                .events
                .iter()
                .any(|event| matches!(event, egui::Event::WindowFocused(false)));
            let pointer = &input.pointer;
            (pointer.latest_pos(), pointer.any_pressed(), blurred)
        });
        if blurred {
            self.open = false;
            self.pressed = None;
        }
        if !self.open {
            self.menu = None;
            self.entered = false;
            self.left = None;
            return;
        }
        let inside = at.is_some_and(|at| {
            button.contains(at) || self.menu.is_some_and(|menu| menu.contains(at))
        });
        if inside {
            self.entered = true;
            self.left = None;
        } else if pressed {
            self.open = false;
        } else if self.entered {
            let rest = LEAVE - (now - *self.left.get_or_insert(now));
            if rest > 0.0 {
                ui.ctx()
                    .request_repaint_after(Duration::from_secs_f64(rest));
            } else {
                self.open = false;
            }
        }
    }
}

/// The least width of the view button that shows a name.
const COMPACT: f32 = 100.0;

fn galley(ui: &Ui, text: &str, width: f32) -> Arc<egui::Galley> {
    // A placeholder color lets the text follow the button's state.
    let text = RichText::new(text).color(egui::Color32::PLACEHOLDER);
    egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        width,
        egui::TextStyle::Body,
    )
}

/// The surface behind the view and date menus.
pub(super) fn menu_frame(ui: &Ui) -> egui::Frame {
    let look = Look::of(ui);
    egui::Frame::popup(ui.style())
        .fill(look.panel)
        .stroke(Stroke::new(1.0, look.line(0.22)))
        .corner_radius(7)
        .inner_margin(4)
        .shadow(egui::Shadow {
            offset: [0, 10],
            blur: 28,
            spread: 0,
            color: egui::Color32::from_black_alpha(51),
        })
}

/// Draws the shade of a menu behind its lines. It is lighter at the bottom.
pub(super) fn shaded<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let shade = ui.painter().add(egui::Shape::Noop);
    let result = add(ui);
    let look = Look::of(ui);
    let rect = ui.min_rect().expand(4.0);
    let mut edge = Vec::new();
    let shape = egui::epaint::RoundedRect::new(rect, 6.0);
    egui::epaint::tessellator::path::rounded_rectangle(&mut edge, shape);
    let mut mesh = egui::Mesh::default();
    for point in std::iter::once(&rect.center()).chain(&edge) {
        let down = (point.y - rect.top()) / rect.height();
        mesh.colored_vertex(*point, look.overlay(egui::lerp(0.075..=0.025, down)));
    }
    let count = edge.len() as u32;
    for index in 0..count {
        mesh.add_triangle(0, 1 + index, 1 + (index + 1) % count);
    }
    ui.painter().set(shade, mesh);
    result
}

/// One line of those menus. An icon shows at its given size.
pub(super) fn menu_item(
    ui: &mut Ui,
    width: f32,
    icon: Option<(icons::Icon, f32)>,
    label: &str,
    selected: bool,
) -> Response {
    let look = Look::of(ui);
    let start = MENU_PADDING + if icon.is_some() { 23.0 } else { 0.0 };
    let text = galley(ui, label, width - start - MENU_PADDING);
    let (rect, item) = ui.allocate_exact_size(egui::vec2(width, 28.0), Sense::click());
    item.widget_info(|| egui::WidgetInfo::selected(egui::Role::MenuItem, true, selected, label));
    let (fill, color) = match (selected, item.hovered() || item.has_focus()) {
        (true, _) => (look.tint(look.accent, 0.12), look.accent),
        (_, true) => (look.overlay(0.07), look.text),
        _ => (egui::Color32::TRANSPARENT, look.muted),
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 5, fill);
    if outlined(&item) {
        let ring = Stroke::new(1.5, look.accent);
        painter.rect_stroke(rect, 5, ring, egui::StrokeKind::Inside);
    }
    if let Some((icon, size)) = icon {
        let mark = rect.left_center() + egui::vec2(MENU_PADDING + 7.5, 0.0);
        let mark = Rect::from_center_size(mark, egui::Vec2::splat(size));
        paint(painter, icon, mark, color);
    }
    let at = rect.left_center() + egui::vec2(start, -text.size().y / 2.0);
    painter.galley_with_override_text_color(at, text, color);
    item
}

/// The views, then the Dashboard window. `focus` puts the focus on the current view.
fn menu(
    ui: &mut Ui,
    views: &[(Page, Text)],
    current: Page,
    min_width: f32,
    focus: bool,
) -> Option<Choice> {
    const EDGES: f32 = 2.0 * MENU_PADDING + 23.0;
    let screen = ui.ctx().content_rect().size();
    let room = screen.x - 24.0 - 10.0;
    let window = desktop_locale::text(ui, Text::Dashboard);
    let items = views
        .iter()
        .map(|&(page, label)| {
            let icon = workspace_views::icon(page);
            let label = desktop_locale::text(ui, label);
            (Choice::View(page), icon, 15.0, label)
        })
        .chain([(Choice::DashboardWindow, icons::EXTERNAL_LINK, 13.0, window)]);
    let items: Vec<_> = items
        .map(|(choice, icon, size, label)| {
            let text = galley(ui, label, room - EDGES).size().x;
            (choice, (icon, size), label, text)
        })
        .collect();
    let width = items
        .iter()
        .map(|(.., text)| EDGES + text)
        .fold(min_width, f32::max)
        .min(room);
    ui.spacing_mut().item_spacing.y = 2.0;
    // egui would stop a popup at 400 points, which is less than a full list of views.
    let height = (screen.y - 84.0).max(60.0);
    ui.set_max_height(height);
    let scroll = egui::ScrollArea::vertical().max_height(height);
    scroll
        .show(ui, |ui| {
            let mut responses = Vec::with_capacity(items.len());
            let mut picked = None;
            for (choice, icon, label, _) in items {
                if choice == Choice::DashboardWindow {
                    let line = egui::vec2(width, 9.0);
                    let (line, _) = ui.allocate_exact_size(line, Sense::hover());
                    home::faded(ui, line.x_range().shrink(6.0), line.center().y, 0.12);
                }
                let selected = choice == Choice::View(current);
                let item = menu_item(ui, width, Some(icon), label, selected);
                if choice == Choice::DashboardWindow {
                    let name = desktop_locale::text(ui, Text::OpenDashboardWindow);
                    item.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::MenuItem, true, false, name)
                    });
                }
                if item.clicked() {
                    picked = Some(choice);
                }
                if selected && focus {
                    item.scroll_to_me(None);
                }
                responses.push(item);
            }
            let start = views.iter().position(|(page, _)| *page == current);
            menu_keys(ui, &responses, focus.then_some(start.unwrap_or(0)));
            picked
        })
        .inner
}

/// What a refresh waits for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Source {
    Usage,
    Detail,
    Limits,
    Status,
    HubSessions,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    #[default]
    Idle,
    Busy(Source),
    /// Whether the refresh worked, and when the button returns to normal.
    Settled(bool, Option<f64>),
}

#[derive(Default)]
pub(super) struct Refresh {
    state: State,
    /// When the current refresh started.
    since: Option<f64>,
    /// The refresh that a scan has to follow, from [`Collector::refresh`].
    pub(super) usage: u64,
    /// When the shown usage was read.
    pub(super) at: Option<DateTime<Local>>,
    /// Whether the pointer or the focus was near in the last frame.
    revealed: bool,
    focused: bool,
    /// Whether Settings, beside a Refresh in the corner, had the focus in the last frame.
    settings_focused: bool,
}

/// Settings at the end of the footer, with `before` to its left and earlier in the Tab
/// order, so Refresh can follow Settings and cover it.
fn settings_after(ui: &mut Ui, open: bool, before: impl FnOnce(&mut Ui)) -> Response {
    let size = chrome::FOOTER_CONTROL;
    let right = ui.max_rect().right();
    ui.add_space(size.x + 6.0);
    before(ui);
    let center = egui::pos2(right - size.x / 2.0, ui.min_rect().center().y);
    let corner = egui::UiBuilder::new().max_rect(Rect::from_center_size(center, size));
    chrome::settings_button(&mut ui.new_child(corner), open)
}

impl Refresh {
    /// Waits for the scan that follows this refresh.
    pub(super) fn wait_for(&mut self, usage: u64) {
        self.usage = usage;
        self.start(Source::Usage);
    }

    fn start(&mut self, source: Source) {
        self.state = State::Busy(source);
        self.since = None;
    }

    /// Reports a scan. One that was already running can't answer a later refresh.
    pub(super) fn scanned(&mut self, refresh: u64, ok: bool) {
        if refresh >= self.usage {
            self.settle(Source::Usage, ok);
        }
    }

    pub(super) fn settle(&mut self, source: Source, ok: bool) {
        if self.state == State::Busy(source) {
            self.state = State::Settled(ok, None);
        }
    }

    /// Forgets a refresh whose result will never come.
    pub(super) fn cancel(&mut self, source: Source) {
        if self.state == State::Busy(source) {
            self.state = State::Idle;
        }
    }

    /// Forgets a refresh that belonged to the view being left.
    pub(super) fn leave(&mut self) {
        if matches!(self.state, State::Busy(source) if source != Source::Usage) {
            self.state = State::Idle;
        }
    }

    fn name(&self, ui: &Ui) -> String {
        match (self.state, self.at) {
            (State::Busy(_), _) => phrase(ui, "Refreshing…").to_owned(),
            (State::Settled(true, _), _) => phrase(ui, "Refreshed").to_owned(),
            (State::Settled(false, _), _) => phrase(ui, "Refresh failed").to_owned(),
            (State::Idle, None) => phrase(ui, "Refresh stats").to_owned(),
            (State::Idle, Some(at)) => {
                let time = at.format("%H:%M:%S");
                let read = fill(ui, "Stats refreshed {time}", &[("time", &time)]);
                format!("{} · {read}", phrase(ui, "Refresh stats"))
            }
        }
    }

    /// Shows the button beside Settings when the pointer or the focus comes near. With
    /// `over` something else is there, and the button covers it only while it's shown.
    fn beside(
        &mut self,
        ui: &mut Ui,
        settings: &Response,
        open: bool,
        over: bool,
        animated: bool,
    ) -> bool {
        let near = match over && !self.revealed {
            true => settings.rect,
            false => settings.rect.expand2(egui::vec2(40.0, 4.0)),
        };
        let focused = settings.has_focus() || (over && self.focused);
        let revealed = open || focused || ui.rect_contains_pointer(near);
        // One more frame lets Tab move from Settings to the button.
        let before = std::mem::replace(&mut self.revealed, revealed);
        if before != revealed {
            ui.ctx().request_repaint();
        }
        if !over {
            return self.show(ui, revealed, animated);
        }
        self.focused = false;
        if !revealed && !before && self.state == State::Idle {
            return false;
        }
        let place = settings.rect.translate(egui::vec2(-40.0, 0.0));
        ui.painter()
            .rect_filled(place, 7, Palette::workspace(ui).panel);
        let builder = egui::UiBuilder::new()
            .scope_id(egui::Id::unique("refresh-over"))
            .max_rect(place);
        self.show(&mut ui.new_child(builder), true, animated)
    }

    /// The button in the header of the Dashboard, with its resting colors from there.
    pub(super) fn header(&mut self, ui: &mut Ui, side: f32) -> bool {
        let size = [egui::Vec2::splat(side), egui::Vec2::splat(13.2)];
        let rest = dashboard_window::action_background;
        self.draw(ui, true, motion::visible(ui), size, rest)
    }

    /// Returns true when it's time to refresh. `revealed` shows the button while there's
    /// nothing to report.
    fn show(&mut self, ui: &mut Ui, revealed: bool, animated: bool) -> bool {
        let size = [chrome::FOOTER_CONTROL, egui::Vec2::splat(15.0)];
        self.draw(ui, revealed, animated, size, |ui, button| {
            let look = Look::of(ui);
            let (fill, line) = if button.hovered() || button.has_focus() {
                (look.overlay(0.072), look.line(0.32))
            } else {
                let resting = ui.visuals().widgets.inactive;
                (resting.weak_bg_fill, resting.bg_stroke.color)
            };
            frame(ui, button.rect, fill, line);
            look.text
        })
    }

    /// `rest` draws what is behind the icon while there's nothing to report, and returns
    /// the icon's color.
    fn draw(
        &mut self,
        ui: &mut Ui,
        revealed: bool,
        animated: bool,
        [size, spinner]: [egui::Vec2; 2],
        rest: impl FnOnce(&Ui, &Response) -> egui::Color32,
    ) -> bool {
        let now = ui.input(|input| input.time);
        if let State::Busy(source) = self.state {
            let rest = LIMIT - (now - *self.since.get_or_insert(now));
            if rest > 0.0 {
                ui.ctx()
                    .request_repaint_after(Duration::from_secs_f64(rest));
            } else {
                self.settle(source, false);
            }
        }
        if let State::Settled(ok, until) = self.state {
            let until = until.unwrap_or(now + SETTLED);
            if now < until {
                self.state = State::Settled(ok, Some(until));
                ui.ctx()
                    .request_repaint_after(Duration::from_secs_f64(until - now));
            } else {
                self.state = State::Idle;
            }
        }
        let busy = matches!(self.state, State::Busy(_));
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let name = self.name(ui);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, !busy, &name));
        self.focused = response.has_focus();
        let lit = !busy && (response.hovered() || response.has_focus());
        if self.state == State::Idle && !revealed && !lit {
            return response.clicked();
        }
        let look = Look::of(ui);
        let color = match self.state {
            State::Idle => rest(ui, &response),
            State::Busy(_) => {
                let (fill, line) = (look.tint(look.accent, 0.1), look.tint(look.accent, 0.58));
                frame(ui, rect, fill, line);
                look.accent
            }
            State::Settled(true, _) => {
                let success = Palette::workspace(ui).success();
                let (fill, line) = (look.tint(success, 0.12), look.tint(success, 0.64));
                frame(ui, rect, fill, line);
                success
            }
            State::Settled(false, _) => {
                let red = egui::Color32::from_rgb(255, 99, 99);
                let icon = if ui.visuals().dark_mode {
                    egui::Color32::from_rgb(255, 216, 216)
                } else {
                    ui.visuals().error_fg_color
                };
                frame(ui, rect, look.tint(red, 0.11), look.tint(red, 0.68));
                icon
            }
        };
        let painter = ui.painter();
        if outlined(&response) {
            let ring = Stroke::new(1.5, look.accent);
            painter.rect_stroke(rect, 7, ring, egui::StrokeKind::Inside);
        }
        if busy {
            motion::spinner(ui, rect.center(), spinner.x, color, animated);
        } else {
            let mark = Rect::from_center_size(rect.center(), egui::Vec2::splat(8.3));
            paint(painter, icons::REFRESH, mark, color);
        }
        response.on_hover_text(name).clicked() && !busy
    }
}

fn frame(ui: &Ui, rect: Rect, fill: egui::Color32, line: egui::Color32) {
    let painter = ui.painter();
    crate::desktop_look::bordered(painter, rect, 7, fill, Stroke::new(1.0, line));
    painter.add(Look::of(ui).inset(rect, 7.0, 0.08));
}

impl TrayApp {
    pub(super) fn workspace_navigation(&mut self, ui: &mut Ui, current: Page) {
        let settings = self.page == Page::Settings;
        let sessions =
            !settings && current == Page::Sessions && !self.hub_receiver.remote_sessions();
        let breakdown = !settings
            && current == Page::Projects
            && self.project_view.show_breakdown(Local::now().date_naive());
        let tool_switch = !settings && current == Page::Tools && self.tools_view.switch;
        let margin = egui::Margin {
            top: 6,
            bottom: 14,
            ..Default::default()
        };
        egui::Panel::bottom("workspace-navigation")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().inner_margin(margin))
            .show(ui, |ui| {
                let picker = if breakdown {
                    project_shares::picker_width(ui)
                } else {
                    0.0
                };
                let stacked = breakdown && !project_shares::fits_workspace_footer(ui, picker);
                if stacked {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.project_view.breakdown.show(ui, picker);
                    });
                }
                if sessions {
                    self.session_view.tool_filters(ui);
                }
                ui.horizontal(|ui| {
                    let row = ui.available_rect_before_wrap();
                    let row = row.with_max_y(row.top() + 30.0);
                    // The speed of this computer has no place below other people.
                    let rate = self.home_settings.show_live_rate() && current != Page::Leaderboard;
                    let views: Vec<_> = self.workspace_views.visible().collect();
                    let width = match rate {
                        true if row.width() < 236.0 => 0.0,
                        true => (row.width() / 2.0 - 66.0).min(112.0),
                        false => (row.width() * 0.52).min(150.0),
                    };
                    match self.switcher.show(ui, &views, current, width) {
                        Some(Choice::View(page)) => {
                            if page == Page::Dashboard {
                                self.dashboard_tab = DashboardTab::Overview;
                            }
                            self.set_page(page, ui.ctx());
                        }
                        Some(Choice::DashboardWindow) => self.open_dashboard_window(ui.ctx()),
                        None => {}
                    }
                    if rate {
                        let covered = settings
                            || (breakdown && !stacked)
                            || tool_switch
                            || self.refresh_button.revealed
                            || self.refresh_button.state != State::Idle;
                        self.live_rate_ui(ui, row, covered);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.utility_buttons(ui, current, tool_switch);
                        ui.spacing_mut().item_spacing.x = 6.0;
                        self.release_check.notice(ui);
                        if breakdown && !stacked {
                            self.project_view.breakdown.show(ui, picker);
                        }
                    });
                });
            });
    }

    fn utility_buttons(&mut self, ui: &mut Ui, current: Page, tool_switch: bool) {
        ui.spacing_mut().item_spacing.x = 6.0;
        let open = self.page == Page::Settings;
        if Options::of(ui.ctx()).swap_buttons {
            return self.swapped_buttons(ui, current, tool_switch);
        }
        let settings = if tool_switch {
            let tools = &mut self.tools_view;
            settings_after(ui, open, |ui| tools.switch(ui))
        } else {
            chrome::settings_button(ui, open)
        };
        if settings.clicked() {
            let page = if open { current } else { Page::Settings };
            self.set_page(page, ui.ctx());
        }
        self.poll_refresh();
        let refresh = &mut self.refresh_button;
        if refresh.beside(ui, &settings, open, tool_switch, motion::allowed()) {
            // Settings covers the view, so Refresh reads the usage there.
            self.refresh_page(self.page, ui.ctx());
        }
    }

    /// Refresh in the corner, with Settings beside it when the pointer or the focus comes near.
    fn swapped_buttons(&mut self, ui: &mut Ui, current: Page, tool_switch: bool) {
        let open = self.page == Page::Settings;
        self.poll_refresh();
        let size = chrome::FOOTER_CONTROL;
        let right = ui.max_rect().right();
        let animated = motion::allowed();
        let refresh = &mut self.refresh_button;
        let shown = refresh.revealed;
        let mut clicked = false;
        if tool_switch {
            ui.add_space(size.x + 6.0);
            self.tools_view.switch(ui);
        } else {
            clicked = refresh.show(ui, true, animated);
        }
        let center = egui::pos2(right - size.x / 2.0, ui.min_rect().center().y);
        let corner = Rect::from_center_size(center, size);
        if tool_switch {
            let builder = egui::UiBuilder::new().max_rect(corner);
            clicked = refresh.show(&mut ui.new_child(builder), true, animated);
        }
        let near = match tool_switch && !shown {
            true => corner,
            false => corner.expand2(egui::vec2(40.0, 4.0)),
        };
        let focused = refresh.focused || refresh.settings_focused;
        refresh.revealed = open || focused || ui.rect_contains_pointer(near);
        if refresh.revealed != shown {
            ui.ctx().request_repaint();
        }
        let visible = refresh.revealed;
        refresh.settings_focused = false;
        // Something else is there, so Settings only takes its place while it's shown.
        if visible || shown || !tool_switch {
            let place = corner.translate(egui::vec2(-40.0, 0.0));
            if tool_switch {
                let fill = Palette::workspace(ui).panel;
                ui.painter().rect_filled(place, 7, fill);
            }
            let builder = egui::UiBuilder::new().scope_id(ui.scope_id().with("beside"));
            let mut beside = ui.new_child(builder.max_rect(place));
            let settings = chrome::settings_button_with(&mut beside, open, visible);
            refresh.settings_focused = settings.has_focus();
            if settings.clicked() {
                let page = if open { current } else { Page::Settings };
                self.set_page(page, ui.ctx());
            }
        }
        if clicked {
            self.refresh_page(self.page, ui.ctx());
        }
    }

    /// Refreshes what the view shows.
    pub(super) fn refresh_page(&mut self, page: Page, ctx: &Context) {
        if page == Page::Leaderboard {
            self.leaderboard.lock().expect("Leaderboard").refresh();
            ctx.request_repaint();
        }
        let source = if page == Page::Limits && self.check_all_limits(ctx) {
            Source::Limits
        } else if page == Page::ProviderStatus
            && (self.provider_status.check(ctx) || self.provider_status.outcome().is_none())
        {
            Source::Status
        } else if page == Page::Sessions && self.hub_receiver.remote_sessions() {
            self.hub_receiver.refresh_sessions();
            Source::HubSessions
        } else if matches!(page, Page::Sessions | Page::Projects) && self.detail_view.is_some() {
            self.refresh_detail();
            Source::Detail
        } else {
            self.refresh();
            if page == Page::Devices {
                self.hub_receiver.refresh();
                ctx.request_repaint();
            }
            let detail = match self.detail_view {
                Some(DetailView::Activity) => true,
                _ => page == Page::Dashboard,
            };
            if detail {
                self.refresh_detail();
            }
            Source::Usage
        };
        self.refresh_button.start(source);
    }

    /// Settles a refresh that reports no result of its own.
    fn poll_refresh(&mut self) {
        let State::Busy(source) = self.refresh_button.state else {
            return;
        };
        let result = match source {
            Source::Usage | Source::Detail => None,
            Source::Limits => self.limits_outcome(),
            Source::Status => self.provider_status.outcome(),
            Source::HubSessions => self.hub_receiver.sessions_outcome(),
        };
        if let Some(ok) = result {
            self.refresh_button.settle(source, ok);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Pos2, ViewportId, pos2};

    const VIEWS: [(Page, Text); 3] = [
        (Page::Usage, Text::Home),
        (Page::Models, Text::Models),
        (Page::Projects, Text::Projects),
    ];

    struct Window {
        ctx: Context,
        switcher: Switcher,
        page: Page,
        time: f64,
        choice: Option<Choice>,
        nodes: Vec<(egui::accesskit::NodeId, egui::accesskit::Node)>,
        repaint: Duration,
    }

    impl Window {
        fn new() -> Self {
            let ctx = Context::default();
            ctx.enable_accesskit();
            let mut window = Self {
                ctx,
                switcher: Switcher::default(),
                page: Page::Models,
                time: 0.0,
                choice: None,
                nodes: Vec::new(),
                repaint: Duration::ZERO,
            };
            window.frame(0.0, vec![]);
            window
        }

        fn frame(&mut self, wait: f64, events: Vec<Event>) {
            self.time += wait;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(340.0, 400.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut output = self.ctx.run_ui(input, |ui| {
                ui.add_space(350.0);
                self.choice = self.switcher.show(ui, &VIEWS, self.page, 150.0);
            });
            output.textures_delta.clear();
            self.nodes = output.platform_output.accesskit_update.unwrap().nodes;
            self.repaint = output.viewport_output[&ViewportId::ROOT].repaint_delay;
        }

        fn at(&self, label: &str) -> Option<Pos2> {
            let (_, node) = self
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label))?;
            let bounds = node.bounds().unwrap();
            let middle = |a, b| ((a + b) / 2.0) as f32;
            Some(pos2(
                middle(bounds.x0, bounds.x1),
                middle(bounds.y0, bounds.y1),
            ))
        }

        fn move_to(&mut self, wait: f64, at: Pos2) {
            self.frame(wait, vec![Event::PointerMoved(at)]);
        }

        fn press(&mut self, wait: f64, at: Pos2, button: PointerButton, pressed: bool) {
            self.frame(
                wait,
                vec![Event::PointerButton {
                    pos: at,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }

        fn key(&mut self, key: Key) {
            let event = |pressed| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            self.frame(0.01, vec![event(true)]);
            let choice = self.choice;
            self.frame(0.01, vec![event(false)]);
            self.choice = choice.or(self.choice);
        }

        fn focused(&self) -> Option<&str> {
            let focus = self.ctx.memory(|memory| memory.focused())?;
            self.nodes
                .iter()
                .find(|(id, _)| *id == focus.accesskit_id())
                .and_then(|(_, node)| node.label())
        }
    }

    #[test]
    fn the_view_name_goes_to_the_next_view_and_wraps_around() {
        let mut window = Window::new();
        let name = window.at("Next: Projects").unwrap();
        window.move_to(0.1, name);
        window.press(0.1, name, PointerButton::Primary, true);
        window.press(0.1, name, PointerButton::Primary, false);
        assert_eq!(window.choice, Some(Choice::View(Page::Projects)));
        assert!(!window.switcher.open);

        window.page = Page::Projects;
        window.key(Key::Tab);
        assert_eq!(window.focused(), Some("Next: Home"));
        window.key(Key::Enter);
        assert_eq!(window.choice, Some(Choice::View(Page::Usage)));
    }

    #[test]
    fn the_menu_opens_under_the_pointer_and_closes_after_it_leaves() {
        let mut window = Window::new();
        let arrow = window.at("Choose view").unwrap();
        window.move_to(0.1, arrow);
        window.frame(0.1, vec![]);
        assert!(window.switcher.open);
        assert_eq!(window.focused(), None);
        // A click that follows leaves it open.
        window.press(0.05, arrow, PointerButton::Primary, true);
        window.press(0.05, arrow, PointerButton::Primary, false);
        assert!(window.switcher.open);

        // The gap below the menu is crossed in less than the delay.
        let item = window.at("Home").unwrap();
        window.move_to(0.05, pos2(330.0, 200.0));
        window.move_to(0.1, item);
        window.frame(1.0, vec![]);
        assert!(window.switcher.open);
        window.move_to(0.05, pos2(330.0, 20.0));
        window.frame(0.1, vec![]);
        assert!(window.switcher.open);
        window.frame(0.1, vec![]);
        assert!(!window.switcher.open);
        for _ in 0..20 {
            window.frame(0.1, vec![]);
        }
        assert_eq!(window.repaint, Duration::MAX);
    }

    #[test]
    fn holding_the_view_name_opens_the_menu_and_stays_on_the_view() {
        let mut window = Window::new();
        let name = window.at("Next: Projects").unwrap();
        window.move_to(0.1, name);
        window.press(0.1, name, PointerButton::Primary, true);
        window.frame(0.41, vec![]);
        assert!(!window.switcher.open);
        window.frame(0.02, vec![]);
        window.frame(0.02, vec![]);
        assert!(window.switcher.open);
        window.press(0.02, name, PointerButton::Primary, false);
        assert_eq!(window.choice, None);
        window.frame(0.02, vec![]);
        assert!(window.switcher.open);
        assert_eq!(window.focused(), Some("Models"));

        // The next short click works again.
        window.press(0.1, name, PointerButton::Primary, true);
        window.press(0.1, name, PointerButton::Primary, false);
        assert_eq!(window.choice, Some(Choice::View(Page::Projects)));
    }

    #[test]
    fn the_keyboard_moves_through_the_menu_and_escape_returns_to_the_button() {
        let mut window = Window::new();
        let name = window.at("Next: Projects").unwrap();
        window.move_to(0.1, name);
        window.press(0.1, name, PointerButton::Secondary, true);
        window.press(0.1, name, PointerButton::Secondary, false);
        window.frame(0.1, vec![]);
        assert_eq!(window.focused(), Some("Models"));
        for (key, item) in [
            (Key::ArrowDown, "Projects"),
            (Key::ArrowRight, "Open Dashboard window"),
            (Key::ArrowDown, "Home"),
            (Key::ArrowLeft, "Open Dashboard window"),
            (Key::ArrowUp, "Projects"),
            (Key::Home, "Home"),
            (Key::End, "Open Dashboard window"),
        ] {
            window.key(key);
            assert_eq!(window.focused(), Some(item), "{key:?}");
        }
        window.key(Key::Escape);
        assert!(!window.switcher.open);
        assert_eq!(window.focused(), Some("Choose view"));

        // The arrow button opens and closes it too, and a choice closes it.
        window.key(Key::Enter);
        assert!(window.switcher.open);
        assert_eq!(window.focused(), Some("Models"));
        window.key(Key::Home);
        window.key(Key::Enter);
        assert_eq!(window.choice, Some(Choice::View(Page::Usage)));
        assert!(!window.switcher.open);
    }

    #[test]
    fn a_menu_opened_without_the_pointer_stays_open() {
        use egui::accesskit::{Action, ActionRequest, TreeId};
        for expand in [false, true] {
            let mut window = Window::new();
            crate::desktop_look::follow_expand_requests(&window.ctx);
            if expand {
                let mut nodes = window.nodes.iter();
                let arrow = nodes.find(|(_, node)| node.label() == Some("Choose view"));
                let request = ActionRequest {
                    action: Action::Expand,
                    target_tree: TreeId::ROOT,
                    target_node: arrow.unwrap().0,
                    data: None,
                };
                window.frame(0.1, vec![Event::AccessKitActionRequest(request)]);
            } else {
                window.key(Key::Tab);
                window.key(Key::Tab);
                assert_eq!(window.focused(), Some("Choose view"));
                window.key(Key::Enter);
            }
            // The first frames are close together while the arrow turns.
            for wait in [0.016; 30].into_iter().chain([0.5; 10]) {
                window.frame(wait, vec![]);
                assert!(window.switcher.open, "expand: {expand}, {}", window.time);
                assert_eq!(window.focused(), Some("Models"));
            }
            window.key(Key::Escape);
            assert!(!window.switcher.open);
        }
    }

    #[test]
    fn a_tall_window_shows_every_view_without_scrolling() {
        let ctx = Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(480.0, 900.0));
        let views = [VIEWS[0]; 13];
        let mut inside = Rect::NOTHING;
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let at = Rect::from_min_size(pos2(14.0, 856.0), egui::vec2(90.0, 30.0));
                let popup = Popup::new(
                    egui::Id::unique("menu"),
                    ui.ctx().clone(),
                    at,
                    ui.layer_id(),
                )
                .align(egui::RectAlign::TOP_START)
                .show(|ui| menu(ui, &views, Page::Usage, 90.0, false));
                inside = popup.unwrap().response.rect;
            });
            output.textures_delta.clear();
        }
        // Thirteen views, the line and the Dashboard window, with a gap between each two.
        let content = 14.0 * 28.0 + 9.0 + 14.0 * 2.0;
        assert!(inside.height() >= content, "{inside:?}");
        assert!(screen.contains_rect(inside), "{inside:?}");
    }

    #[test]
    fn the_menu_closes_on_a_press_elsewhere_and_with_the_window_focus() {
        let mut window = Window::new();
        let arrow = window.at("Choose view").unwrap();
        for close in [
            vec![Event::WindowFocused(false)],
            vec![
                Event::PointerMoved(pos2(330.0, 20.0)),
                Event::PointerButton {
                    pos: pos2(330.0, 20.0),
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
        ] {
            window.move_to(1.0, arrow);
            window.frame(0.1, vec![]);
            assert!(window.switcher.open);
            window.frame(0.01, close);
            window.frame(0.01, vec![]);
            assert!(!window.switcher.open);
            window.move_to(0.1, pos2(300.0, 10.0));
        }
    }

    #[test]
    fn the_refresh_button_shows_each_state_and_then_rests() {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut refresh = Refresh::default();
        let mut time = 0.0;
        let mut frame = |refresh: &mut Refresh, wait: f64, animated| {
            time += wait;
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                refresh.show(ui, true, animated);
            });
            output.textures_delta.clear();
            let nodes = output.platform_output.accesskit_update.unwrap().nodes;
            let (label, disabled) = nodes
                .iter()
                .find(|(_, node)| node.role() == egui::accesskit::Role::Button)
                .map(|(_, node)| (node.label().unwrap().to_owned(), node.is_disabled()))
                .unwrap();
            let delay = output.viewport_output[&ViewportId::ROOT].repaint_delay;
            (label, disabled, delay)
        };
        for _ in 0..5 {
            frame(&mut refresh, 0.1, true);
        }
        let idle = ("Refresh stats".to_owned(), false, Duration::MAX);
        assert_eq!(frame(&mut refresh, 0.1, true), idle);

        for (ok, ended) in [(true, "Refreshed"), (false, "Refresh failed")] {
            refresh.start(Source::Usage);
            let (label, disabled, delay) = frame(&mut refresh, 0.1, true);
            assert_eq!((label.as_str(), disabled), ("Refreshing…", true));
            // One frame per spoke, and with animations turned off only the one at the limit.
            assert!(delay <= Duration::from_millis(113), "{delay:?}");
            assert!(frame(&mut refresh, 0.1, false).2 > Duration::from_secs(100));
            refresh.settle(Source::Detail, ok);
            // This scan was already running when the refresh was asked for.
            refresh.usage = 2;
            refresh.scanned(1, true);
            assert_eq!(refresh.state, State::Busy(Source::Usage));
            refresh.scanned(2, ok);
            let (label, disabled, _) = frame(&mut refresh, 0.1, true);
            assert_eq!((label.as_str(), disabled), (ended, false));
            assert_eq!(frame(&mut refresh, 0.69, true).0, ended);
            assert_eq!(frame(&mut refresh, 0.02, true), idle);
        }

        refresh.at = Some(Local::now());
        let read = refresh.at.unwrap().format("%H:%M:%S");
        let label = format!("Refresh stats · Stats refreshed {read}");
        assert_eq!(frame(&mut refresh, 0.1, true).0, label);

        // A reply that never comes can't keep the button turning.
        refresh.at = None;
        for source in [
            Source::Usage,
            Source::Detail,
            Source::Limits,
            Source::Status,
            Source::HubSessions,
        ] {
            refresh.start(source);
            assert_eq!(frame(&mut refresh, 0.1, true).0, "Refreshing…");
            assert_eq!(frame(&mut refresh, LIMIT - 0.1, true).0, "Refreshing…");
            assert_eq!(frame(&mut refresh, 0.2, true).0, "Refresh failed");
            assert_eq!(frame(&mut refresh, SETTLED, true), idle);

            refresh.start(source);
            refresh.leave();
            let kept = source == Source::Usage;
            assert_eq!(refresh.state != State::Idle, kept);
            refresh.cancel(source);
        }
    }

    #[test]
    fn refresh_covers_the_tool_switch_only_near_settings_or_with_the_focus() {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut refresh = Refresh::default();
        let mut models = false;
        let mut frame = |events: Vec<Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(340.0, 60.0))),
                events,
                ..Default::default()
            };
            let mut spots = [Rect::NOTHING; 2];
            let mut clicked = false;
            let mut output = ctx.run_ui(input, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let settings = settings_after(ui, false, |ui| {
                        if let Some(shown) = usage_rows::switch(ui, models) {
                            models = shown;
                        }
                        spots[0] = ui.min_rect();
                    });
                    spots[1] = settings.rect;
                    clicked = refresh.beside(ui, &settings, false, true, true);
                });
            });
            output.textures_delta.clear();
            let update = output.platform_output.accesskit_update.unwrap();
            let label = |id| {
                let (_, node) = update.nodes.iter().find(|(node, _)| *node == id)?;
                node.label().map(str::to_owned)
            };
            let shown = update
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Refresh stats"));
            (shown, clicked, label(update.focus), spots, models)
        };
        let press = |at, pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let (shown, .., [_, settings], _) = frame(vec![]);
        let covered = settings.center() - egui::vec2(40.0, 0.0);
        assert!(!shown);

        // The switch keeps its whole width until the pointer is on Settings.
        frame(vec![Event::PointerMoved(covered)]);
        frame(vec![press(covered, true)]);
        let (shown, clicked, .., models) = frame(vec![press(covered, false)]);
        assert_eq!((shown, clicked, models), (false, false, true));
        frame(vec![Event::PointerMoved(settings.center())]);
        assert!(frame(vec![Event::PointerMoved(covered)]).0);
        frame(vec![press(covered, true)]);
        assert!(frame(vec![press(covered, false)]).1);
        for _ in 0..2 {
            frame(vec![Event::PointerMoved(pos2(5.0, 5.0))]);
        }
        assert!(!frame(vec![]).0);

        // Tab goes from the switch to Settings and then to Refresh.
        ctx.memory_mut(|memory| memory.stop_text_input());
        let mut seen = Vec::new();
        for _ in 0..4 {
            frame(vec![tab(true)]);
            let (shown, _, focus, ..) = frame(vec![tab(false)]);
            seen.push((focus.unwrap_or_default(), shown));
        }
        let expected = [
            ("Tokens", false),
            ("Models", false),
            ("Settings", true),
            ("Refresh stats", true),
        ];
        assert_eq!(seen, expected.map(|(name, shown)| (name.to_owned(), shown)));
    }

    fn tab(pressed: bool) -> Event {
        Event::Key {
            key: Key::Tab,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn the_footer_fits_a_narrow_window_in_every_language() {
        let root = tempfile::tempdir().unwrap();
        for language in Language::CHOICES {
            for (width, zoom) in [(212.5, 1.2), (320.0, 1.0), (340.0, 1.2)] {
                let ctx = Context::default();
                desktop_locale::Settings::open(root.path(), &ctx, true).choose(language, &ctx);
                let mut switcher = Switcher {
                    open: true,
                    ..Default::default()
                };
                let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 400.0));
                for _ in 0..3 {
                    let input = egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| {
                        for font in ui.style_mut().text_styles.values_mut() {
                            font.size *= zoom;
                        }
                        ui.add_space(350.0);
                        let room = (ui.available_width() * 0.52).min(150.0);
                        switcher.show(ui, &VIEWS, Page::Subscriptions, room);
                        assert!(ui.min_rect().width() <= 150.0 + 1.0);
                    });
                    output.textures_delta.clear();
                    for shape in output.shapes {
                        if let egui::Shape::Text(text) = shape.shape {
                            let rect = text.galley.rect.translate(text.pos.to_vec2());
                            assert!(screen.contains_rect(rect), "{language:?}, {width}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_screen_reader_expands_and_collapses_the_menu() {
        use egui::accesskit::{Action, ActionRequest, TreeId};
        let mut window = Window::new();
        crate::desktop_look::follow_expand_requests(&window.ctx);
        let request = |window: &mut Window, action| {
            let arrow = window
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some("Choose view"));
            let request = ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node: arrow.unwrap().0,
                data: None,
            };
            window.frame(0.1, vec![Event::AccessKitActionRequest(request)]);
            window.frame(0.1, vec![]);
            let arrow = window
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some("Choose view"));
            (window.switcher.open, arrow.unwrap().1.is_expanded())
        };
        assert_eq!(request(&mut window, Action::Expand), (true, Some(true)));
        assert_eq!(request(&mut window, Action::Collapse), (false, Some(false)));
        assert_eq!(request(&mut window, Action::Click), (true, Some(true)));
        assert_eq!(request(&mut window, Action::Click), (false, Some(false)));
    }
}
