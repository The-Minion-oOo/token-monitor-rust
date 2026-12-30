//! The four steps: welcome, the tools found, where the app shows itself, and the look.

use super::{ACCENTS, Choices, Discovery, Event, Found, Scan, Service, Surface, scenes};
use crate::collection::Cadence;
use crate::desktop_locale::{self, Language, Text, fill, phrase, text};
use crate::desktop_look::marks::{self, Mark};
use crate::desktop_look::{self, Look, bold, icons, rows, sans_style};
use crate::windows::appearance::Palette;
use crate::windows::dashboard_backdrop::Background;
use crate::windows::theme::{Choice, hex, is_light};
use crate::windows::{currency, detail_tokens, motion};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Id, Key, Label, Layout, Popup, Rect, Response,
    RichText, Role, Sense, Stroke, StrokeKind, TextStyle, TextWrapMode, Ui, UiBuilder, Vec2,
    ViewportCommand, WidgetInfo, WidgetText, pos2, vec2,
};
use std::sync::Arc;

pub(super) const SIZE: Vec2 = vec2(680.0, 520.0);

/// The window has one size, so its own text keeps the size of the design too.
fn font(ui: &Ui, size: f32) -> egui::FontId {
    egui::FontId::new(size, desktop_look::font(ui, 0.0).family)
}

fn bold_font(ui: &Ui, size: f32) -> egui::FontId {
    egui::FontId::new(size, desktop_look::bold_font(ui, 0.0).family)
}

const LAST: usize = 3;
const FOOTER: f32 = 58.0;
/// Tools that fit in the grid, and marks that fit in the row of the first step.
const CARDS: usize = 12;
const MARKS: usize = 7;
/// How long a step takes to appear, in seconds.
const APPEAR: f64 = 0.36;

#[cfg(windows)]
const MATERIALS: &[Background] = &[Background::Accent, Background::Acrylic, Background::Mica];
#[cfg(not(windows))]
const MATERIALS: &[Background] = &[Background::Transparent, Background::Solid];
const THEMES: [Choice; 3] = [Choice::System, Choice::Dark, Choice::Light];
const SURFACES: [Surface; 3] = [Surface::Main, Surface::Dock, Surface::Tray];

pub(super) struct View {
    pub(super) first: bool,
    pub(super) start: Choices,
    pub(super) now: Choices,
    pub(super) found: Discovery,
    /// Whether tools inside WSL are scanned, if WSL is installed.
    wsl: Option<bool>,
    pub(super) failed: bool,
    /// How opaque the window is over its material.
    pub(super) alpha: u8,
    step: usize,
    /// When the step opened.
    opened: Option<f64>,
    centered: bool,
}

impl View {
    pub(super) fn new(first: bool, choices: Choices, wsl: Option<bool>) -> Self {
        Self {
            first,
            start: choices,
            now: choices,
            found: Discovery::default(),
            wsl,
            failed: false,
            alpha: u8::MAX,
            step: 0,
            opened: None,
            centered: false,
        }
    }

    pub(super) fn window(&mut self, ui: &mut Ui) -> Option<Event> {
        if !self.centered
            && let Some(center) = ViewportCommand::center_on_screen(ui.ctx())
        {
            self.centered = true;
            ui.ctx().send_viewport_cmd(center);
            ui.ctx().send_viewport_cmd(ViewportCommand::Focus);
        }
        if ui.input(|input| input.viewport().close_requested()) {
            return Some(Event::Skip);
        }
        let palette = Palette::workspace(ui);
        // Lists and tooltips start from the style of the context.
        let ctx = ui.ctx().clone();
        let shared = ctx.global_style();
        let sans = Arc::new(sans_style(&ctx, &shared));
        ui.set_style(Arc::clone(&sans));
        ctx.set_global_style(sans);
        let event = egui::Frame::new()
            .fill(palette.panel_fill(self.alpha))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                palette.workspace_style(ui, false);
                // At a high zoom the window can be larger than the display.
                egui::ScrollArea::both()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let (area, _) = ui.allocate_exact_size(SIZE, Sense::hover());
                        let mut content = ui.new_child(UiBuilder::new().max_rect(area));
                        self.draw(&mut content, area, palette.dark)
                    })
                    .inner
            })
            .inner;
        ctx.set_global_style(shared);
        event
    }

    fn go(&mut self, step: usize) {
        if self.step != step {
            self.step = step;
            self.opened = None;
        }
    }

    fn draw(&mut self, ui: &mut Ui, area: Rect, dark: bool) -> Option<Event> {
        let mut event = self.keys(ui);
        // The design has a line around the page.
        let area = area.shrink(1.0);
        let bar = area.with_max_y(area.top() + 44.0);
        let drag = ui.interact(area, Id::unique("setup-drag"), Sense::CLICK | Sense::DRAG);
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if self.language(ui, bar) {
            event = Some(Event::Try);
        }
        let footer = area.with_min_y(area.bottom() - FOOTER);

        let now = ui.input(|input| input.time);
        let opened = *self.opened.get_or_insert(now);
        let done = ((now - opened) / APPEAR).clamp(0.0, 1.0);
        let moving = done < 1.0 && motion::visible(ui);
        if moving {
            ui.ctx().request_repaint();
        }
        let done = if moving {
            1.0 - (1.0 - done as f32).powi(3)
        } else {
            1.0
        };
        let body = Rect::from_min_max(
            area.min + vec2(26.0, 50.0),
            pos2(area.right() - 26.0, footer.top() - 14.0),
        );
        let body = body.translate(vec2(0.0, 8.0 * (1.0 - done)));
        let look = Look::of(ui);
        let changed = ui
            .scope_builder(UiBuilder::new().max_rect(body), |ui| {
                ui.set_opacity(done);
                match self.step {
                    0 => self.welcome(ui, body, look),
                    1 => self.tools(ui, body, look),
                    2 => self.presence(ui, body, look, dark),
                    _ => return self.look(ui, body, look, dark),
                }
                false
            })
            .inner;
        if changed {
            event = Some(Event::Try);
        }
        // The keyboard goes through the choices before it reaches the buttons that leave them.
        let step = self.step;
        event = self.footer(ui, footer).or(event);
        if self.step != step {
            ui.ctx().request_repaint();
        }
        if self.failed {
            let top = footer.top() - 42.0;
            let banner = Rect::from_min_size(pos2(body.left(), top), vec2(body.width(), 34.0));
            ui.painter().rect_filled(banner, 10.0, hex(0x7f1d1d));
            let message = "Some choices could not be saved. Try again.";
            let message = RichText::new(phrase(ui, message)).color(hex(0xfecaca));
            centered(ui, banner.shrink2(vec2(12.0, 8.0)), message.size(11.5));
        }
        event
    }

    /// Arrows change the step, Enter goes on and Escape skips, unless a control has the keyboard.
    fn keys(&mut self, ui: &Ui) -> Option<Event> {
        let ctx = ui.ctx();
        if Popup::is_any_open(ctx) || ctx.memory(|memory| memory.focused().is_some()) {
            return None;
        }
        let pressed = |key| ctx.input(|input| input.key_pressed(key));
        if pressed(Key::Escape) {
            Some(Event::Skip)
        } else if pressed(Key::Enter) {
            self.next()
        } else {
            if pressed(Key::ArrowRight) {
                self.go((self.step + 1).min(LAST));
            } else if pressed(Key::ArrowLeft) {
                self.go(self.step.saturating_sub(1));
            }
            None
        }
    }

    fn next(&mut self) -> Option<Event> {
        if self.step == LAST {
            return Some(Event::Finish);
        }
        self.go(self.step + 1);
        None
    }

    /// Returns whether another language was chosen.
    fn language(&mut self, ui: &mut Ui, bar: Rect) -> bool {
        let before = self.now.language;
        let active = desktop_locale::language(ui);
        let look = Look::of(ui);
        let place = Rect::from_min_max(bar.min + vec2(0.0, 12.0), bar.max - vec2(16.0, 0.0));
        let layout = Layout::right_to_left(Align::Center);
        ui.scope_builder(UiBuilder::new().max_rect(place).layout(layout), |ui| {
            let name = text(ui, Text::Language);
            let shown = if before == Language::System {
                active
            } else {
                before
            };
            ui.spacing_mut().item_spacing.x = 0.0;
            quiet(ui, look, vec2(6.0, 4.0), 24.0);
            let shown = bold(ui, shown.label(active)).size(11.0);
            let menu = rows::combo("setup-language", shown);
            let menu = menu.width(0.0).show_ui(ui, |ui| {
                for language in Language::CHOICES {
                    ui.selectable_value(&mut self.now.language, language, language.label(active));
                }
            });
            let info = || WidgetInfo::labeled(Role::ComboBox, true, name);
            menu.response.widget_info(info);
            let (globe, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
            icons::paint(ui.painter(), icons::GLOBE, globe, look.muted);
        });
        self.now.language != before
    }

    fn footer(&mut self, ui: &mut Ui, area: Rect) -> Option<Event> {
        let look = Look::of(ui);
        let line = Stroke::new(1.0, look.line(0.09));
        ui.painter().hline(area.x_range(), area.top(), line);
        let area = area.with_min_y(area.top() + 1.0).shrink2(vec2(24.0, 0.0));
        let mut event = None;

        let (name, action) = match self.step {
            0 => ("Get Started", "next"),
            LAST => ("Enter Token Monitor", "finish"),
            _ => ("Continue", "next"),
        };
        let name = phrase(ui, name);
        let ink = ink(look);
        let label = ui
            .painter()
            .layout_no_wrap(name.to_owned(), bold_font(ui, 12.5), ink);
        let size = vec2(label.size().x + 48.0, 32.0);
        let place = Align2::RIGHT_CENTER.align_size_within_rect(size, area);
        let button = press(ui, place, action, name, Role::Button, None);
        let strength = if button.hovered() { 0.9 } else { 1.0 };
        let accent = look.accent.gamma_multiply(strength);
        ui.painter().rect_filled(place, 9.0, accent);
        focus(ui, &button, 9.0);
        let arrow =
            Rect::from_center_size(place.right_center() - vec2(21.0, 0.0), Vec2::splat(12.0));
        icons::paint(ui.painter(), icons::ONWARD, arrow, ink);
        let at = pos2(place.left() + 15.0, place.center().y - label.size().y / 2.0);
        ui.painter().galley(at, label, ink);
        if button.clicked() {
            event = self.next();
        }

        // The last step of a first setup has nothing left to skip.
        if !(self.first && self.step == LAST) {
            let right = pos2(place.left() - 8.0, area.center().y);
            if ghost(ui, look, right, Align2::RIGHT_CENTER, "Skip") {
                event = Some(Event::Skip);
            }
        }
        if self.step > 0 && ghost(ui, look, area.left_center(), Align2::LEFT_CENTER, "Back") {
            self.go(self.step - 1);
        }

        let width = 18.0 + 3.0 * 6.0 + 3.0 * 6.0;
        let mut left = area.center().x - width / 2.0;
        for step in 0..=LAST {
            let active = step == self.step;
            let width = if active { 18.0 } else { 6.0 };
            let dot = Rect::from_min_size(pos2(left, area.center().y - 3.0), vec2(width, 6.0));
            left += width + 6.0;
            let name = format!("{} {}", phrase(ui, "Setup steps"), step + 1);
            let place = dot.expand2(vec2(3.0, 9.0));
            let button = press(ui, place, ("dot", step), &name, Role::Tab, Some(active));
            let color = match (active, button.hovered()) {
                (true, _) => look.accent,
                (_, true) => look.overlay(0.4),
                _ => look.overlay(0.22),
            };
            ui.painter().rect_filled(dot, 3.0, color);
            focus(ui, &button, 5.0);
            if button.clicked() {
                self.go(step);
            }
        }
        event
    }

    fn welcome(&self, ui: &mut Ui, area: Rect, look: Look) {
        let center = area.center().x;
        let row = |top: f32, height: f32, width: f32| {
            let min = pos2(center - width / 2.0, area.top() + top);
            Rect::from_min_size(min, vec2(width, height))
        };
        marks::paint_app(ui, row(83.5, 66.0, 66.0));
        let title = bold(ui, "Token Monitor").size(29.0).color(look.text);
        centered(ui, row(170.0, 38.0, 600.0), title);
        let tagline = "One live dashboard for every AI coding tool, synced across every machine.";
        let tagline = RichText::new(phrase(ui, tagline)).size(14.0);
        centered(ui, row(216.0, 60.0, 404.0), tagline.color(look.muted));

        let line = row(290.5, 24.0, 600.0);
        let tools = &self.found.tools;
        if tools.is_empty() {
            if self.found.scan != Scan::Done {
                let label = phrase(ui, "Scanning local AI tools…");
                let label = shortened(ui, label, font(ui, 12.0), look.muted, 560.0);
                let size = label.size() + vec2(20.0, 0.0);
                let place = Align2::CENTER_CENTER.align_size_within_rect(size, line);
                let spinner = place.left_center() + vec2(6.0, 0.0);
                motion::spinner(ui, spinner, 12.0, look.muted, motion::visible(ui));
                let at = place.min + vec2(20.0, 0.0);
                ui.painter().galley(at, label, look.muted);
            }
        } else {
            let more = tools.len().saturating_sub(MARKS);
            let shown = tools.len().min(MARKS);
            let width = 36.0 * shown as f32 + if more > 0 { 28.0 } else { 0.0 } - 16.0;
            let mut at = pos2(center - width / 2.0 + 10.0, line.center().y);
            let color = look.text.gamma_multiply(0.74);
            for tool in &tools[..shown] {
                marks::paint(ui, tool.service.mark(), at, 17.0, color);
                at.x += 36.0;
            }
            if more > 0 {
                let more = format!("+{more}");
                let left = pos2(at.x - 12.0, at.y);
                let muted = look.muted.gamma_multiply(0.8);
                let font = font(ui, 11.5);
                ui.painter()
                    .text(left, Align2::LEFT_CENTER, more, font, muted);
            }
        }
        let privacy = "Local-first · Conversations stay on your device; credentials only go to services you connect";
        let color = look.muted.gamma_multiply(0.64);
        let privacy = RichText::new(phrase(ui, privacy)).font(font(ui, 11.0));
        let privacy = WidgetText::from(privacy.color(color)).into_galley(
            ui,
            Some(TextWrapMode::Wrap),
            area.width() - 18.0,
            TextStyle::Body,
        );
        let left = center - (privacy.size().x + 18.0) / 2.0;
        let middle = area.bottom() - 13.5;
        let lock = Rect::from_center_size(pos2(left + 6.0, middle), Vec2::splat(12.0));
        icons::paint(ui.painter(), icons::LOCK, lock, color);
        let at = pos2(left + 18.0, middle - privacy.size().y / 2.0);
        ui.painter().galley(at, privacy, color);
    }

    fn tools(&self, ui: &mut Ui, area: Rect, look: Look) {
        let tools = &self.found.tools;
        let limits = tools.iter().filter(|found| found.limits).count();
        let compact = detail_tokens::compact(ui.ctx());
        let tokens = Id::unique("setup-tokens");
        let animated = motion::visible(ui);
        let tokens = motion::count(ui, tokens, self.found.tokens, "month", animated);
        let mut right = area.right();
        let mut chip = |value: String, unit: &str| {
            let value = shortened(ui, &value, bold_font(ui, 13.5), look.text, 120.0);
            let unit = phrase(ui, unit);
            let unit = shortened(ui, unit, font(ui, 11.0), look.muted, 120.0);
            let size = vec2(value.size().x + unit.size().x + 26.0, 30.0);
            let place = Rect::from_min_size(pos2(right - size.x, area.top() + 5.0), size);
            right = place.left() - 6.0;
            card(ui, place, 8.0, look);
            let left = Align2::LEFT_CENTER.align_size_within_rect(value.size(), place.shrink(11.0));
            let after = left.right() + 4.0;
            ui.painter().galley(left.min, value, look.text);
            let at = pos2(after, place.center().y - unit.size().y / 2.0);
            ui.painter().galley(at, unit, look.muted);
        };
        chip(compact.count(tokens), "this month");
        if limits > 0 {
            chip(limits.to_string(), "limits");
        }
        chip(tools.len().to_string(), "tools");

        let count = [("count", &tools.len() as &dyn std::fmt::Display)];
        let done = self.found.scan == Scan::Done;
        let subtitle = match (tools.is_empty(), done) {
            (false, true) => fill(ui, "{count} local AI tools ready to track.", &count),
            (false, false) => fill(ui, "Found {count} tools so far — still scanning…", &count),
            (true, true) => {
                phrase(ui, "No prior local logs yet — live watcher is standing by.").into()
            }
            (true, false) => phrase(ui, "Scanning local usage in the background…").into(),
        };
        let heading = area.with_max_x(right - 6.0);
        title(ui, heading, "Discover your AI tools", look);
        let line = Rect::from_min_size(heading.min + vec2(0.0, 24.5), vec2(heading.width(), 32.0));
        let subtitle = RichText::new(subtitle).size(12.0).color(look.muted);
        within(ui, line, Layout::top_down(Align::Min), subtitle);

        let mut stage = Rect::from_min_max(area.min + vec2(0.0, 52.0), area.max);
        if let Some(scanned) = self.wsl {
            let label = if scanned {
                "WSL tool scanning enabled"
            } else {
                "WSL detected · enable scanning in Settings anytime"
            };
            let label = shortened(
                ui,
                phrase(ui, label),
                bold_font(ui, 11.0),
                look.muted,
                560.0,
            );
            let size = vec2(label.size().x + 31.0, 24.0);
            let place = Align2::LEFT_BOTTOM.align_size_within_rect(size, stage);
            card(ui, place, 8.0, look);
            let dot = place.left_center() + vec2(12.5, 0.0);
            ui.painter().circle_filled(dot, 2.5, look.accent);
            let at = pos2(place.left() + 21.0, place.center().y - label.size().y / 2.0);
            ui.painter().galley(at, label, look.muted);
            stage.max.y = place.top() - 8.0;
        }
        if tools.is_empty() && !done {
            for place in grid(stage, 6, 3, 68.0, 9.0) {
                ui.painter().rect_filled(place, 12.0, look.overlay(0.055));
            }
        } else if tools.is_empty() {
            let place = Rect::from_center_size(stage.center(), vec2(stage.width(), 150.0));
            card(ui, place, 14.0, look);
            let at = place.center_top() + vec2(0.0, 40.0);
            let icon = Rect::from_center_size(at, Vec2::splat(26.0));
            icons::paint(ui.painter(), icons::SEARCH, icon, look.muted);
            let title = bold(ui, phrase(ui, "Local watcher is ready"));
            let line = Rect::from_min_size(
                place.min + vec2(20.0, 64.0),
                vec2(place.width() - 40.0, 22.0),
            );
            centered(ui, line, title.size(14.5).color(look.text));
            let note = "Start a session in any AI tool and usage will appear here live.";
            let note = RichText::new(phrase(ui, note)).size(12.0).color(look.muted);
            let middle = place.center().x;
            let note_place = Rect::from_min_max(
                pos2(middle - 180.0, place.top() + 90.0),
                pos2(middle + 180.0, place.bottom() - 8.0),
            );
            centered(ui, note_place, note);
        } else {
            let more = tools.len() > CARDS;
            let shown = if more { CARDS - 1 } else { tools.len() };
            let cards = shown + usize::from(more);
            let (columns, gap) = if cards <= 4 { (2, 11.0) } else { (3, 10.0) };
            let mut places = grid(stage, cards, columns, 62.0, gap);
            for (found, place) in tools[..shown].iter().zip(&mut places) {
                self.tool(ui, place, found, look);
            }
            if let Some(place) = places.next() {
                card(ui, place, 12.0, look);
                let rest = &tools[shown..];
                let marks = rest.len().min(4);
                let left = place.center().x - 19.0 * (marks as f32 - 1.0) / 2.0;
                let color = look.text.gamma_multiply(0.66);
                for (index, found) in rest[..marks].iter().enumerate() {
                    let at = pos2(left + 19.0 * index as f32, place.top() + 20.0);
                    marks::paint(ui, found.service.mark(), at, 13.0, color);
                }
                let label = format!("+{} {}", rest.len(), phrase(ui, "more"));
                let line = place.with_min_y(place.top() + 33.0);
                centered(ui, line, bold(ui, label).size(11.5).color(look.muted));
            }
        }
    }

    fn tool(&self, ui: &mut Ui, place: Rect, found: &Found, look: Look) {
        card(ui, place, 12.0, look);
        let inside = place.shrink2(vec2(14.0, 12.0));
        let first = inside.with_max_y(inside.top() + 16.0);
        let second = inside.with_min_y(inside.bottom() - 14.0);
        let quota = phrase(ui, "Quota");
        let value = if found.tokens > 0 || !found.limits {
            detail_tokens::compact(ui.ctx()).count(found.tokens)
        } else if found.left.is_none() {
            phrase(ui, "Balance").to_owned()
        } else {
            quota.to_owned()
        };
        let text = look.text.gamma_multiply(0.82);
        let value = shortened(ui, &value, bold_font(ui, 11.5), text, 90.0);
        let right = Align2::RIGHT_CENTER.align_size_within_rect(value.size(), first);
        ui.painter().galley(right.min, value, text);
        let mark = first.left_center() + vec2(7.5, 0.0);
        marks::paint(ui, found.service.mark(), mark, 15.0, look.text);
        let name = Rect::from_min_max(
            first.min + vec2(22.0, 0.0),
            pos2(right.left() - 8.0, first.max.y),
        );
        let label = bold(ui, found.service.name()).size(12.0).color(look.text);
        within(ui, name, Layout::left_to_right(Align::Center), label);

        let accounts = (found.accounts > 1)
            .then(|| fill(ui, "{count} accounts", &[("count", &found.accounts)]));
        let small = bold_font(ui, 10.5);
        let muted = look.muted;
        let trailing = |ui: &Ui, label: &str| {
            let label = shortened(ui, label, small.clone(), muted, 130.0);
            let place = Align2::RIGHT_CENTER.align_size_within_rect(label.size(), second);
            ui.painter().galley(place.min, label, muted);
            place.left()
        };
        if let Some(left) = found.left {
            let percent = format!("{left:.0}%");
            let label = match accounts {
                Some(accounts) => format!("{accounts} · {percent}"),
                None => percent,
            };
            let end = trailing(ui, &label) - 8.0;
            let track = Rect::from_min_max(
                pos2(second.left(), second.center().y - 1.5),
                pos2(end, second.center().y + 1.5),
            );
            ui.painter().rect_filled(track, 1.5, look.overlay(0.11));
            let width = track.width() * (left / 100.0).clamp(0.0, 1.0) as f32;
            let meter = track.with_max_x(track.left() + width);
            ui.painter().rect_filled(meter, 1.5, look.overlay(0.72));
            return;
        }
        let label = match accounts {
            Some(accounts) => accounts,
            None if found.limits => quota.to_owned(),
            None => phrase(ui, "this month").to_owned(),
        };
        let mut end = second.right();
        if found.tokens > 0 {
            let share = found.tokens as f64 / self.found.tokens.max(1) as f64 * 100.0;
            let share = match share {
                share if share >= 1.0 => format!("{share:.0}%"),
                share if share >= 0.1 => format!("{share:.1}%"),
                _ => "<0.1%".to_owned(),
            };
            end = trailing(ui, &share) - 8.0;
        }
        let label = shortened(ui, &label, small.clone(), muted, end - second.left());
        let place = Align2::LEFT_CENTER.align_size_within_rect(label.size(), second);
        ui.painter().galley(place.min, label, muted);
    }

    fn presence(&mut self, ui: &mut Ui, area: Rect, look: Look, dark: bool) {
        title(ui, area, "Choose your desktop presence", look);
        let stage = area.with_min_y(area.top() + 34.5);
        let size = (stage.size() - Vec2::splat(12.0)) / 2.0;
        let places = [
            stage.min,
            stage.min + vec2(size.x + 12.0, 0.0),
            stage.min + vec2((size.x + 12.0) / 2.0, size.y + 12.0),
        ];
        let shown = |surface: &Surface| {
            !matches!(surface, Surface::Dock) || crate::windows::system::has_small_windows()
        };
        for (surface, place) in SURFACES.into_iter().filter(shown).zip(places) {
            let place = Rect::from_min_size(place, size);
            let name = match surface {
                Surface::Main => text(ui, Text::MainWindow),
                Surface::Dock => text(ui, Text::EdgeDock),
                Surface::Tray => phrase(ui, "System Tray"),
            };
            let on = self.now.presence.shows(surface);
            let id = ("presence", name);
            let button = press(ui, place, id, name, Role::CheckBox, Some(on));
            let foot = place.with_min_y(place.bottom() - 36.0);
            scenes::surface(
                ui.painter(),
                place.with_max_y(foot.top()),
                look,
                dark,
                surface,
                &bold_font(ui, 0.0).family,
            );
            let corners = CornerRadius {
                sw: 13,
                se: 13,
                ..CornerRadius::ZERO
            };
            ui.painter()
                .rect_filled(foot, corners, look.panel.gamma_multiply(0.64));
            let line = match (on, button.hovered()) {
                (true, _) => Stroke::new(2.0, look.accent.gamma_multiply(0.78)),
                (_, true) => Stroke::new(1.0, look.line(0.26)),
                _ => Stroke::new(1.0, look.line(0.12)),
            };
            ui.painter()
                .rect_stroke(place, 13.0, line, StrokeKind::Inside);
            focus(ui, &button, 13.0);
            let label = bold(ui, name).size(12.0).color(look.text);
            let label_place =
                Rect::from_min_max(foot.min + vec2(11.0, 0.0), foot.max - vec2(36.0, 0.0));
            let row = Layout::left_to_right(Align::Center);
            within(ui, label_place, row, label);
            let badge = foot.right_center() - vec2(19.5, 0.0);
            if on {
                ui.painter().circle_filled(badge, 8.5, look.accent);
                let mark = Rect::from_center_size(badge, Vec2::splat(9.5));
                icons::paint(ui.painter(), icons::CHECK, mark, ink(look));
            } else {
                let line = Stroke::new(1.5, look.line(0.25));
                ui.painter().circle_stroke(badge, 7.75, line);
            }
            if button.clicked() {
                self.now.presence = self.now.presence.toggled(surface);
            }
        }
    }

    /// Returns whether the look changed.
    fn look(&mut self, ui: &mut Ui, area: Rect, look: Look, dark: bool) -> bool {
        let before = (self.now.material, self.now.theme, self.now.accent);
        title(ui, area, "Look & preferences", look);
        let mut top = area.top() + 34.5;
        let mut row = |height: f32, gap: f32| {
            let place = Rect::from_min_size(pos2(area.left(), top), vec2(area.width(), height));
            top += height + gap;
            place
        };
        let pickers = row(129.0, 12.0);
        let half = (area.width() - 12.0) / 2.0;
        let left = pickers.with_max_x(pickers.left() + half);
        let right = pickers.with_min_x(pickers.right() - half);
        let places = thumbs(ui, left, "Material", MATERIALS.len(), look);
        for (&material, place) in MATERIALS.iter().zip(places) {
            let name = text(ui, material.label());
            let on = self.now.material == Some(material);
            let art = |painter: &egui::Painter, area| scenes::material(painter, area, material);
            if thumb(ui, place, name, on, look, art) {
                self.now.material = Some(material);
            }
        }
        let places = thumbs(ui, right, "Appearance", THEMES.len(), look);
        for (theme, place) in THEMES.into_iter().zip(places) {
            let name = match theme {
                Choice::System => phrase(ui, "Auto"),
                Choice::Light => text(ui, Text::Light),
                _ => text(ui, Text::Dark),
            };
            let on = self.now.theme == theme;
            let art = |painter: &egui::Painter, area| scenes::theme(painter, area, theme);
            if thumb(ui, place, name, on, look, art) {
                self.now.theme = theme;
            }
        }

        let bar = row(48.0, 10.0);
        card(ui, bar, 13.0, look);
        let label = bold(ui, text(ui, Text::ColorAccent)).size(11.5);
        let inside = bar.shrink2(vec2(15.0, 0.0));
        let line = Layout::left_to_right(Align::Center);
        within(
            ui,
            inside.with_max_x(inside.right() - 210.0),
            line,
            label.color(look.muted),
        );
        for (index, (name, colors)) in ACCENTS.into_iter().enumerate() {
            let after = (ACCENTS.len() - 1 - index) as f32;
            let at = inside.right_center() - vec2(11.0 + 33.0 * after, 0.0);
            let on = self.now.accent == Some(index);
            let place = Rect::from_center_size(at, Vec2::splat(28.0));
            let name = phrase(ui, name);
            let button = press(
                ui,
                place,
                ("accent", index),
                name,
                Role::RadioButton,
                Some(on),
            );
            let color = colors[usize::from(!dark)];
            let size = if on || button.hovered() { 12.1 } else { 11.0 };
            ui.painter().circle_filled(at, size, color);
            let edge = Stroke::new(1.0, Color32::from_gray(128).gamma_multiply(0.32));
            ui.painter().circle_stroke(at, size - 0.5, edge);
            if on {
                let ring = Stroke::new(1.8, color);
                ui.painter().circle_stroke(at, 15.0, ring);
            }
            focus(ui, &button, 14.0);
            if button.on_hover_text(name).clicked() {
                self.now.accent = Some(index);
            }
        }

        let bar = row(46.0, 10.0);
        let split = bar.left() + (bar.width() - 10.0) * 1.25 / 2.25;
        let cadence = self.now.cadence;
        let place = bar.with_max_x(split);
        let name = text(ui, Text::Collection);
        picker(
            ui,
            place,
            "setup-cadence",
            (icons::PULSE, name),
            cadence.label(),
            look,
            |ui| {
                for cadence in Cadence::CHOICES {
                    let label = phrase(ui, cadence.label());
                    ui.selectable_value(&mut self.now.cadence, cadence, label)
                        .on_hover_text(phrase(ui, cadence.description()));
                }
            },
        );
        let place = bar.with_min_x(split + 10.0);
        let name = phrase(ui, "Currency");
        let shown = phrase(ui, currency::label(self.now.currency));
        picker(
            ui,
            place,
            "setup-currency",
            (icons::COIN, name),
            shown,
            look,
            |ui| {
                for code in currency::codes() {
                    let label = phrase(ui, currency::label(code));
                    ui.selectable_value(&mut self.now.currency, code, label);
                }
            },
        );

        let bar = row(42.0, 0.0);
        let half = (bar.width() - 10.0) / 2.0;
        let mut login = self.now.login.unwrap_or_default();
        let place = bar.with_max_x(bar.left() + half);
        let offered = self.now.login.is_some();
        let label = "Launch at login";
        if switch_card(ui, place, icons::POWER, label, offered, &mut login, look) {
            self.now.login = Some(login);
        }
        let place = bar.with_min_x(bar.right() - half);
        let label = "Check GitHub for updates";
        let updates = &mut self.now.updates;
        switch_card(ui, place, icons::IMPORT, label, true, updates, look);
        before != (self.now.material, self.now.theme, self.now.accent)
    }
}

impl Service {
    fn mark(self) -> Mark<'static> {
        match self {
            Self::Tool(tool) => Mark::Tool(tool),
            Self::Provider(id, _) => Mark::Provider(id),
        }
    }
}

/// Text on the accent color.
/// A switch in a card of its own. Returns whether it was changed.
fn switch_card(
    ui: &mut Ui,
    place: Rect,
    icon: icons::Icon,
    label: &str,
    offered: bool,
    on: &mut bool,
    look: Look,
) -> bool {
    card(ui, place, 13.0, look);
    let place = tile(ui, place.shrink2(vec2(14.0, 0.0)), icon, look);
    let line = Layout::left_to_right(Align::Center);
    let builder = UiBuilder::new().id_salt(label).max_rect(place).layout(line);
    let mut changed = false;
    ui.scope_builder(builder, |ui| {
        ui.add_enabled_ui(offered, |ui| {
            let label = phrase(ui, label);
            let width = ui.available_width() - 42.0;
            let text = Label::new(bold(ui, label).size(12.5)).selectable(false);
            ui.scope(|ui| {
                ui.set_max_width(width);
                ui.add(text.truncate());
            });
            rows::push_right(ui, 34.0);
            changed = rows::switch(ui, label, on);
        });
    });
    changed
}

fn ink(look: Look) -> Color32 {
    if is_light(look.accent) {
        hex(0x121212)
    } else {
        Color32::WHITE
    }
}

fn card(ui: &Ui, place: Rect, corner: f32, look: Look) {
    let line = Stroke::new(1.0, look.line(0.1));
    let painter = ui.painter();
    crate::desktop_look::bordered(painter, place, corner, look.overlay(0.048), line);
}

/// `count` places in rows of `columns`, in the middle of an area.
fn grid(
    area: Rect,
    count: usize,
    columns: usize,
    height: f32,
    gap: f32,
) -> impl Iterator<Item = Rect> {
    let rows = count.div_ceil(columns) as f32;
    let width = (area.width() - gap * (columns as f32 - 1.0)) / columns as f32;
    let top = area.center().y - (rows * height + (rows - 1.0) * gap) / 2.0;
    let left = area.left();
    (0..count).map(move |index| {
        let x = left + (index % columns) as f32 * (width + gap);
        let y = top + (index / columns) as f32 * (height + gap);
        Rect::from_min_size(pos2(x, y), vec2(width, height))
    })
}

fn within(ui: &mut Ui, place: Rect, layout: Layout, text: RichText) {
    ui.scope_builder(UiBuilder::new().max_rect(place).layout(layout), |ui| {
        let label = Label::new(text).selectable(false);
        ui.add(if layout.is_horizontal() {
            label.truncate()
        } else {
            label.wrap()
        });
    });
}

fn centered(ui: &mut Ui, place: Rect, text: RichText) {
    within(ui, place, Layout::top_down(Align::Center), text);
}

fn title(ui: &mut Ui, area: Rect, name: &str, look: Look) {
    let place = area.with_max_y(area.top() + 22.5);
    let name = bold(ui, phrase(ui, name)).size(18.0).color(look.text);
    within(ui, place, Layout::left_to_right(Align::Center), name);
}

fn shortened(
    ui: &Ui,
    text: &str,
    font: egui::FontId,
    color: Color32,
    width: f32,
) -> Arc<egui::Galley> {
    let text = WidgetText::from(RichText::new(text).font(font).color(color));
    text.into_galley(ui, Some(TextWrapMode::Truncate), width, TextStyle::Body)
}

/// A control that is drawn by its caller.
fn press(
    ui: &mut Ui,
    place: Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    name: &str,
    role: Role,
    selected: Option<bool>,
) -> Response {
    let id = Id::unique("setup").with(id);
    let response = ui.interact(place, id, Sense::click());
    response.widget_info(|| match selected {
        Some(selected) => WidgetInfo::selected(role, true, selected, name),
        None => WidgetInfo::labeled(role, true, name),
    });
    response
}

fn focus(ui: &Ui, response: &Response, corner: f32) {
    if response.has_focus() {
        let line = Stroke::new(1.5, Look::of(ui).accent.gamma_multiply(0.7));
        let place = response.rect.expand(2.0);
        ui.painter()
            .rect_stroke(place, corner + 2.0, line, StrokeKind::Inside);
    }
}

/// A button without a frame, beside `at`.
fn ghost(ui: &mut Ui, look: Look, at: egui::Pos2, side: Align2, name: &str) -> bool {
    let label = phrase(ui, name);
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), bold_font(ui, 12.5), look.muted);
    let place = side.anchor_size(at, vec2(text.size().x + 22.0, 30.0));
    let button = press(ui, place, name, label, Role::Button, None);
    let color = if button.hovered() {
        ui.painter().rect_filled(place, 8.0, look.overlay(0.08));
        look.text
    } else {
        look.muted
    };
    focus(ui, &button, 8.0);
    let at = place.center() - text.size() / 2.0;
    ui.painter()
        .galley_with_override_text_color(at, text, color);
    button.clicked()
}

/// A card with a name and the places of its three choices.
fn thumbs(
    ui: &mut Ui,
    place: Rect,
    name: &str,
    count: usize,
    look: Look,
) -> impl Iterator<Item = Rect> + use<> {
    card(ui, place, 14.0, look);
    let inside = place.shrink(13.0);
    let label = bold(ui, phrase(ui, name)).size(11.5).color(look.muted);
    let line = Layout::left_to_right(Align::Center);
    within(ui, inside.with_max_y(inside.top() + 16.0), line, label);
    let width = (inside.width() + 8.0) / count as f32 - 8.0;
    (0..count).map(move |index| {
        let left = inside.left() + index as f32 * (width + 8.0);
        Rect::from_min_max(
            pos2(left, inside.top() + 24.0),
            pos2(left + width, inside.bottom()),
        )
    })
}

fn thumb(
    ui: &mut Ui,
    place: Rect,
    name: &str,
    on: bool,
    look: Look,
    art: impl FnOnce(&egui::Painter, Rect),
) -> bool {
    let button = press(ui, place, ("look", name), name, Role::RadioButton, Some(on));
    let picture = Rect::from_min_size(place.min + vec2(2.0, 2.0), vec2(place.width() - 4.0, 54.0));
    art(ui.painter(), picture);
    let (line, side) = if on {
        (Stroke::new(2.0, look.accent), StrokeKind::Outside)
    } else {
        (Stroke::new(1.0, look.line(0.16)), StrokeKind::Inside)
    };
    ui.painter().rect_stroke(picture, 8.0, line, side);
    focus(ui, &button, 10.0);
    let line = place.with_min_y(picture.bottom() + 4.0);
    let color = if on { look.text } else { look.muted };
    let label = |size, wrap| {
        let text = RichText::new(name).font(bold_font(ui, size)).color(color);
        let text = WidgetText::from(text);
        text.into_galley(ui, Some(wrap), line.width(), TextStyle::Body)
    };
    let mut fitted = label(11.5, TextWrapMode::Truncate);
    if fitted.elided {
        // Long names take two lines.
        fitted = label(9.5, TextWrapMode::Wrap);
    }
    let at = Align2::CENTER_CENTER.align_size_within_rect(fitted.size(), line);
    ui.painter().galley(at.min, fitted, color);
    button.clicked()
}

/// Drop-downs with small text and no frame until the pointer is over them.
fn quiet(ui: &mut Ui, look: Look, padding: Vec2, height: f32) {
    let style = ui.style_mut();
    style.spacing.button_padding = padding;
    style.spacing.interact_size.y = height;
    style.spacing.icon_width = 12.0;
    let visuals = &mut style.visuals;
    visuals.override_text_color = None;
    let widgets = &mut visuals.widgets;
    let shown = (look.overlay(0.08), look.line(0.12), look.text);
    let still = (Color32::TRANSPARENT, Color32::TRANSPARENT, look.muted);
    for (state, (fill, line, text)) in [
        (&mut widgets.inactive, still),
        (&mut widgets.hovered, shown),
        (&mut widgets.active, shown),
        (&mut widgets.open, shown),
    ] {
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, line);
        state.fg_stroke.color = text;
        state.corner_radius = CornerRadius::same(7);
        state.expansion = 0.0;
    }
}

/// An icon on a small square at the left. Returns the place right of it.
fn tile(ui: &Ui, inside: Rect, icon: icons::Icon, look: Look) -> Rect {
    let center = inside.left_center() + vec2(11.0, 0.0);
    let square = Rect::from_center_size(center, Vec2::splat(22.0));
    ui.painter().rect_filled(square, 6.0, look.overlay(0.07));
    let icon_place = Rect::from_center_size(center, Vec2::splat(13.0));
    icons::paint(ui.painter(), icon, icon_place, look.text);
    inside.with_min_x(square.right() + 9.5)
}

/// A card with an icon, a name and a drop-down list.
fn picker(
    ui: &mut Ui,
    place: Rect,
    id: &'static str,
    (icon, name): (icons::Icon, &str),
    shown: &str,
    look: Look,
    list: impl FnOnce(&mut Ui),
) {
    card(ui, place, 13.0, look);
    let inside = tile(ui, place.shrink2(vec2(13.0, 0.0)), icon, look);
    let line = Layout::right_to_left(Align::Center);
    let title = ui.painter();
    let title = title.layout_no_wrap(name.to_owned(), bold_font(ui, 12.5), look.text);
    // Without what the menu has around its text.
    let room = inside.width() - title.size().x - 54.0;
    ui.scope_builder(UiBuilder::new().max_rect(inside).layout(line), |ui| {
        let menu = ui.scope(|ui| {
            quiet(ui, look, vec2(10.0, 4.0), 26.0);
            let still = &mut ui.visuals_mut().widgets.inactive;
            still.weak_bg_fill = look.overlay(0.05);
            still.bg_stroke.color = look.line(0.14);
            still.fg_stroke.color = look.text;
            // A long choice is cut off, so that the name beside it is not.
            let shown = phrase(ui, shown);
            let shown = shortened(ui, shown, bold_font(ui, 11.5), look.text, room);
            let menu = rows::combo(id, shown).width(0.0).height(224.0);
            menu.show_ui(ui, list).response
        });
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let name = bold(ui, name).size(12.5).color(look.text);
            let name = ui.add(Label::new(name).selectable(false).truncate());
            menu.inner.labelled_by(name.id);
        });
    });
}
