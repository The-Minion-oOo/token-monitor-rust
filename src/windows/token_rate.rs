//! The average rate beside the title mark, and the live rate in the footer with its card.

use super::*;
use crate::desktop_locale::{fill, language, phrase};
use crate::desktop_look::{
    bold, display,
    marks::{self, Mark},
};
use crate::live_rate::{Latest, RateUnit, Reading, Tracker};
use crate::scanner_report::Counters;
use eframe::egui::{
    Align, Color32, Event, Key, Layout, Modifiers, Popup, Pos2, Rect, Response, Role, Sense, Shape,
    Stroke, pos2, vec2,
};

const HEIGHT: f32 = 30.0;
const MAX_WIDTH: f32 = 116.0;
/// Between the button and its card.
const GAP: f32 = 5.0;
const CARD: f32 = 280.0;
const FLASH: f64 = 0.62;

pub(super) fn amount(ui: &Ui, rate: f64) -> String {
    detail_tokens::compact(ui.ctx()).rate(rate)
}

pub(super) fn reading(ui: &Ui, usage: Counters, unit: RateUnit) -> String {
    format!("{} {}", amount(ui, unit.of(usage)), unit.label())
}

fn galley(ui: &Ui, text: RichText, width: f32) -> Arc<egui::Galley> {
    egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        width,
        egui::TextStyle::Body,
    )
}

#[derive(Clone, Copy)]
struct Fleet<'a> {
    rate: Option<Reading>,
    history: &'a std::collections::VecDeque<(Instant, Reading)>,
    devices: &'a [DeviceModels],
}

/// The models that a device uses now.
pub(super) struct DeviceModels {
    pub(super) name: String,
    pub(super) models: Vec<(String, Counters)>,
}

impl Fleet<'_> {
    fn latest(self) -> Option<(Reading, bool)> {
        self.rate
            .map(|sample| (sample, false))
            .or_else(|| self.history.back().map(|&(_, sample)| (sample, true)))
    }
}

fn value(rate: Reading, unit: RateUnit) -> f64 {
    match unit {
        RateUnit::TokensPerSecond => rate.tokens_per_second,
        RateUnit::TokensPerMinute => rate.tokens_per_minute,
    }
}

/// The live rate in the middle of the footer. The pointer or the focus opens its card.
#[derive(Default)]
pub(super) struct Pill {
    /// The card's place in the last frame, while it's open.
    card: Option<Rect>,
    /// Whether the button or its card had the focus in the last frame.
    focus: bool,
    /// Closed with Escape, until the pointer and the focus have left.
    dismissed: bool,
    revision: u64,
    flash: Option<f64>,
}

impl Pill {
    /// Draws the rate in the middle of `row`. Returns true when the unit should change.
    fn show(
        &mut self,
        ui: &mut Ui,
        row: Rect,
        tracker: &Tracker,
        unit: RateUnit,
        animated: bool,
        fleet: Option<Fleet<'_>>,
    ) -> bool {
        let now = Instant::now();
        let latest = fleet.is_none().then(|| tracker.latest(now)).flatten();
        let sample = fleet.and_then(Fleet::latest).or_else(|| {
            latest.as_ref().map(|sample| {
                (
                    Reading {
                        tokens_per_second: RateUnit::TokensPerSecond.of(sample.usage),
                        tokens_per_minute: RateUnit::TokensPerMinute.of(sample.usage),
                        expires: sample.until,
                    },
                    sample.idle,
                )
            })
        });
        if let Some((sample, idle)) = sample
            && (!idle || fleet.is_none())
        {
            ui.ctx()
                .request_repaint_after(sample.expires.saturating_duration_since(now));
        }
        let look = Look::of(ui);
        let body = egui::TextStyle::Body.resolve(ui.style()).size;
        let shown = sample.map_or_else(
            || format!("— {}", unit.label()),
            |(sample, _)| format!("{} {}", amount(ui, value(sample, unit)), unit.label()),
        );
        let text = bold(ui, &shown).size(body).color(look.text);
        let text = galley(ui, text, MAX_WIDTH - 14.0 - 14.0 - 5.0);
        let width = 14.0 + 14.0 + 5.0 + text.size().x;
        let rect = Rect::from_center_size(row.center(), vec2(width, HEIGHT));
        let response = ui.interact(rect, ui.scope_id().with("live-rate"), Sense::click());
        let name = accessible_name(ui, latest.as_ref(), sample, &shown, unit, fleet.is_some());
        response.widget_info(|| egui::WidgetInfo::labeled(Role::Button, true, &name));

        let idle = sample.is_none_or(|(_, idle)| idle);
        let opacity = if idle { 0.52 } else { 1.0 };
        let mut painter = ui.painter().clone();
        painter.multiply_opacity(opacity);
        if response.hovered() {
            painter.rect_filled(rect, 7, look.overlay(0.055));
        }
        if response.has_focus() {
            let ring = Stroke::new(2.0, look.tint(look.accent, 0.9));
            painter.rect_stroke(rect, 7, ring, egui::StrokeKind::Outside);
        }
        let mark = rect.left_center() + vec2(7.0 + 7.0, 0.0);
        let revision = fleet.map_or_else(
            || tracker.revision(),
            |fleet| fleet.rate.map_or(0, |sample| value(sample, unit).to_bits()),
        );
        let (scale, glow) = self.flash(ui, revision, !idle && animated);
        let mark = Rect::from_center_size(mark, egui::Vec2::splat(14.0 * scale));
        if glow > 0.0 {
            let shadow = egui::Shadow {
                blur: 5,
                color: look.tint(look.accent, 0.4 * glow),
                ..egui::Shadow::NONE
            };
            painter.add(shadow.as_shape(mark.shrink(5.0), 2));
        }
        paint(&painter, icons::ZAP, mark, look.accent);
        let at = rect.left_center() + vec2(7.0 + 14.0 + 5.0, -text.size().y / 2.0);
        painter.galley(at, text, look.text);

        let mut switch = response.clicked();
        let open = self.opens(ui, &response);
        let focused = std::mem::replace(&mut self.focus, response.has_focus());
        if open {
            let room = ui.ctx().content_rect();
            let width = CARD.min(room.width() - 24.0);
            let height = rect.top() - room.top() - GAP - 8.0;
            let frame = egui::Frame::popup(ui.style()).inner_margin(egui::Margin {
                left: 14,
                right: 14,
                top: 12,
                bottom: 10,
            });
            let popup = Popup::new(
                response.id.with("card"),
                ui.ctx().clone(),
                rect,
                ui.layer_id(),
            )
            .align(egui::RectAlign::TOP)
            .gap(GAP)
            .frame(frame)
            .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
            .show(|ui| {
                ui.set_width(width - 28.0);
                let area = egui::ScrollArea::vertical().max_height(height - 22.0);
                let area = area.show(ui, |ui| {
                    scroll_keys(ui, &response, height);
                    card(ui, tracker, latest.as_ref(), sample, unit, now, fleet)
                });
                area.inner
            });
            if let Some(popup) = popup {
                self.card = Some(popup.response.rect);
                self.focus |= popup.inner.has_focus();
                switch |= popup.inner.clicked();
            }
        }
        if focused && !self.focus {
            // The card closes in the next frame.
            ui.ctx().request_repaint();
        }
        switch
    }

    /// Closes the card with the button.
    pub(super) fn hide(&mut self) {
        self.card = None;
        self.focus = false;
    }

    fn opens(&mut self, ui: &Ui, button: &Response) -> bool {
        let at = ui.input(|input| input.pointer.latest_pos());
        // The gap below the card counts as part of it, so the pointer can cross it.
        let over = button.contains_pointer()
            || self.card.zip(at).is_some_and(|(card, at)| {
                button.rect.contains(at) || card.with_max_y(button.rect.top()).contains(at)
            });
        // Tab needs the card for one more frame to move the focus into it.
        let near = over || button.has_focus() || self.focus;
        if self.card.is_some()
            && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.dismissed = true;
            if self.focus {
                button.request_focus();
            }
        }
        self.dismissed &= near;
        let open = near && !self.dismissed;
        if !open {
            self.card = None;
        }
        open
    }

    /// The size and the glow of the bolt, which jumps with each new reading.
    fn flash(&mut self, ui: &Ui, revision: u64, animated: bool) -> (f32, f32) {
        let now = ui.input(|input| input.time);
        if std::mem::replace(&mut self.revision, revision) != revision {
            self.flash = Some(now);
        }
        let Some(done) = self
            .flash
            .map(|start| (now - start) / FLASH)
            .filter(|done| animated && *done < 1.0)
        else {
            self.flash = None;
            return (1.0, 0.0);
        };
        ui.ctx().request_repaint();
        motion::flash(done)
    }
}

/// Everything the button and its card say, in one line.
fn accessible_name(
    ui: &Ui,
    latest: Option<&Latest<'_>>,
    sample: Option<(Reading, bool)>,
    shown: &str,
    unit: RateUnit,
    fleet: bool,
) -> String {
    let speed = unit == RateUnit::TokensPerSecond;
    let text = match (sample.is_some_and(|(_, idle)| idle), speed) {
        (false, true) => "Live generation speed ({scope}): {value}. Click to show live TPM.",
        (false, false) => "Live token burn ({scope}): {value}. Click to show live tok/s.",
        (true, true) => "Last observed generation speed ({scope}): {value}. Click to show TPM.",
        (true, false) => "Last observed token burn ({scope}): {value}. Click to show tok/s.",
    };
    let scope = if fleet {
        crate::desktop_locale::text(ui, crate::desktop_locale::Text::DashboardAllDevices)
    } else {
        phrase(ui, "This device")
    };
    let mut parts = vec![fill(ui, text, &[("scope", &scope), ("value", &shown)])];
    if let Some((sample, _)) = sample {
        parts.push(format!(
            "≈ {} {}",
            amount(ui, value(sample, unit.other())),
            unit.other().label()
        ));
    }
    if let Some(latest) = latest {
        let models = ranked(latest, unit).into_iter();
        parts.extend(models.map(|(_, model, usage)| {
            let reading = reading(ui, usage, unit);
            format!("{model}: {reading}")
        }));
    }
    parts.join(", ")
}

fn ranked<'a>(latest: &Latest<'a>, unit: RateUnit) -> Vec<(crate::usage::Tool, &'a str, Counters)> {
    let mut models = latest.models.clone();
    models.sort_by(|a, b| {
        let rates = unit.of(b.2).total_cmp(&unit.of(a.2));
        rates.then_with(|| a.1.cmp(b.1))
    });
    models
}

/// Lets the keyboard scroll a card that is taller than the space above the footer.
fn scroll_keys(ui: &mut Ui, button: &Response, page: f32) {
    if !button.has_focus() || ui.min_rect().height() <= ui.clip_rect().height() {
        return;
    }
    let filter = egui::EventFilter {
        vertical_arrows: true,
        ..Default::default()
    };
    ui.memory_mut(|memory| memory.set_focus_lock_filter(button.id, filter));
    let moved = ui.input(|input| {
        let keys = input.events.iter().filter_map(|event| match event {
            Event::Key {
                key, pressed: true, ..
            } => Some(match key {
                Key::ArrowUp => 24.0,
                Key::ArrowDown => -24.0,
                Key::PageUp => page,
                Key::PageDown => -page,
                _ => 0.0,
            }),
            _ => None,
        });
        keys.sum::<f32>()
    });
    if moved != 0.0 {
        ui.scroll_with_delta(vec2(0.0, moved));
    }
}

/// The rate with its history and models. Returns the button that switches the unit.
fn card(
    ui: &mut Ui,
    tracker: &Tracker,
    latest: Option<&Latest<'_>>,
    sample: Option<(Reading, bool)>,
    unit: RateUnit,
    now: Instant,
    fleet: Option<Fleet<'_>>,
) -> Response {
    let look = Look::of(ui);
    let body = egui::TextStyle::Body.resolve(ui.style()).size;
    let scale = body / 11.0;
    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
    ui.spacing_mut().interact_size.y = 0.0;
    let live = sample.is_some_and(|(_, idle)| !idle);
    ui.horizontal(|ui| {
        let status = match sample {
            None => "Waiting for activity",
            Some(_) if live => "Live",
            Some(_) => "Idle",
        };
        let status = RichText::new(phrase(ui, status)).size(10.0 * scale);
        let status = status.color(look.muted);
        // Both are cut in a window that is too narrow for them with the font of this system.
        let whole = ui.available_width() - 16.0;
        let least = galley(ui, status.clone(), whole / 2.0).size().x;
        let title = RichText::new(phrase(ui, "Live rate")).color(look.muted);
        ui.label(galley(ui, title, whole - least));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let room = (ui.available_width() - 13.0).max(0.0);
            ui.label(galley(ui, status, room));
            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 5.0), Sense::hover());
            let color = if live {
                Palette::workspace(ui).success()
            } else {
                look.muted.gamma_multiply(0.5)
            };
            ui.painter()
                .circle_filled(dot.left_center() + vec2(2.5, 0.0), 2.5, color);
        });
    });
    ui.add_space(12.0);

    let width = ui.available_width();
    let chart = width * 0.42;
    let (row, _) = ui.allocate_exact_size(vec2(width, 54.0 * scale), Sense::hover());
    let (left, right) = row.split_left_right_at_x(row.right() - chart);
    let figure = figure(ui, left.with_max_x(left.right() - 12.0), sample, unit);
    let history: Vec<_> = if let Some(fleet) = fleet {
        fleet
            .history
            .iter()
            .map(|(at, rate)| (*at, value(*rate, unit)))
            .collect()
    } else {
        tracker
            .history(now)
            .map(|(at, usage)| (at, unit.of(usage)))
            .collect()
    };
    history_chart(ui, right, &history, unit, live);

    let models = latest.map_or(Vec::new(), |latest| ranked(latest, unit));
    let lists = !models.is_empty() || fleet.is_some_and(|fleet| !fleet.devices.is_empty());
    ui.add_space(if lists { 12.0 } else { 2.0 });
    for (index, (tool, model, usage)) in models.into_iter().enumerate() {
        if index > 0 {
            ui.add_space(8.0);
        }
        model_row(ui, Mark::Tool(tool), model, usage, unit);
    }
    let devices = fleet.map_or(&[][..], |fleet| fleet.devices);
    for (index, device) in devices.iter().enumerate() {
        ui.add_space(if index > 0 { 10.0 } else { 0.0 });
        let name = RichText::new(&device.name).color(look.muted);
        ui.add(egui::Label::new(name.size(10.0 * scale)).truncate());
        let mut models: Vec<_> = device.models.iter().collect();
        models.sort_by(|a, b| {
            let rates = unit.of(b.1).total_cmp(&unit.of(a.1));
            rates.then_with(|| a.0.cmp(&b.0))
        });
        for (model, usage) in models {
            ui.add_space(8.0);
            let mark = home::model_rows::model_mark(model, false);
            model_row(ui, mark, model, *usage, unit);
        }
    }
    figure
}

fn model_row(ui: &mut Ui, mark: Mark, model: &str, usage: Counters, unit: RateUnit) {
    let look = Look::of(ui);
    ui.horizontal(|ui| {
        let (place, _) = ui.allocate_exact_size(vec2(19.0, 12.0), Sense::hover());
        let center = place.left_center() + vec2(6.0, 0.0);
        marks::paint(ui, mark, center, 12.0, look.text);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let value = reading(ui, usage, unit);
            ui.label(RichText::new(value).color(look.muted));
            ui.add_space(7.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let name = RichText::new(model).color(look.text);
                ui.add(egui::Label::new(name).truncate());
            });
        });
    });
}

/// The large rate, and the other unit below it.
fn figure(ui: &mut Ui, area: Rect, sample: Option<(Reading, bool)>, unit: RateUnit) -> Response {
    let look = Look::of(ui);
    let scale = egui::TextStyle::Body.resolve(ui.style()).size / 11.0;
    let (size, small) = match unit {
        RateUnit::TokensPerSecond => (30.0 * scale, 13.0 * scale),
        RateUnit::TokensPerMinute => (24.0 * scale, 11.0 * scale),
    };
    let color = if sample.is_some_and(|(_, idle)| !idle) {
        look.text
    } else {
        look.muted
    };
    let shown = sample.map_or_else(
        || "—".to_owned(),
        |(sample, _)| amount(ui, value(sample, unit)),
    );
    let label = bold(ui, unit.label()).size(small).color(look.muted);
    let label = galley(ui, label, area.width());
    let number = display(ui, &shown).size(size).color(color);
    let room = area.width() - 6.0 - label.size().x;
    let number = galley(ui, number.line_height(Some(size * 1.05)), room);
    let below = sample.map(|(sample, _)| {
        let text = format!(
            "≈ {} {}",
            amount(ui, value(sample, unit.other())),
            unit.other().label()
        );
        galley(ui, RichText::new(text).color(look.muted), area.width())
    });
    let height = number.size().y + below.as_ref().map_or(0.0, |text| 6.0 + text.size().y);
    let at = egui::pos2(area.left(), area.center().y - height / 2.0);
    let line = vec2(number.size().x + 6.0 + label.size().x, number.size().y);
    let rect = Rect::from_min_size(at, line).expand2(vec2(6.0, 2.0));
    let response = ui.interact(rect, ui.scope_id().with("figure"), Sense::click());
    let name = format!("{shown} {}", unit.label());
    let action = phrase(ui, "Switch tok/s and TPM");
    response.widget_info(|| egui::WidgetInfo::labeled(Role::Button, true, &name));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_description(action);
    });
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, 8, look.overlay(0.07));
    }
    if response.has_focus() {
        let ring = Stroke::new(2.0, look.text);
        painter.rect_stroke(rect.expand(2.0), 8, ring, egui::StrokeKind::Outside);
    }
    if response.hovered() || response.has_focus() {
        let swap = Rect::from_center_size(rect.right_top() + vec2(6.0, 8.0), vec2(9.0, 9.0));
        paint(painter, icons::SWAP, swap, look.muted);
    }
    // Both share a baseline, which is a fifth of the size above the bottom.
    let drop = size * 0.2 - small * 0.2;
    let unit_at = at + vec2(number.size().x + 6.0, line.y - drop - label.size().y);
    painter.galley(at, number, color);
    painter.galley(unit_at, label, look.muted);
    if let Some(below) = below {
        painter.galley(at + vec2(0.0, line.y + 6.0), below, look.muted);
    }
    response
}

/// The recent rates by the time they were read, on a scale up to the largest one.
fn history_chart(ui: &mut Ui, area: Rect, readings: &[(Instant, f64)], unit: RateUnit, live: bool) {
    let look = Look::of(ui);
    let name = fill(
        ui,
        "Up to 60 recent {unit} samples from the last 5 minutes, plotted by time",
        &[("unit", &unit.label())],
    );
    let response = ui.interact(area, ui.scope_id().with("history"), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(Role::Image, true, &name));
    let scale = (area.width() / 150.0).min(area.height() / 64.0);
    let origin = area.center() - vec2(150.0, 64.0) * scale / 2.0 + vec2(3.0, 0.0) * scale;
    let at = |point: Pos2| origin + point.to_vec2() * scale;
    let mix = |text: u8, accent: u8| (f32::from(text) * 0.65 + f32::from(accent) * 0.35) as u8;
    let (text, accent) = (look.text.to_array(), look.accent.to_array());
    let color = Color32::from_rgb(
        mix(text[0], accent[0]),
        mix(text[1], accent[1]),
        mix(text[2], accent[2]),
    );
    let color = color.gamma_multiply(if live { 1.0 } else { 0.7 });
    let painter = ui.painter();
    let base = Stroke::new(1.0, look.line(0.2));
    let ends = [0.0, rate_chart::WIDTH].map(|x| at(pos2(x, rate_chart::BASE)));
    painter.line_segment(ends, base);
    let animated = motion::visible(ui);
    let drawn = rate_chart::show(ui, response.id, readings, unit, live, animated);
    let points: Vec<_> = drawn.curve.into_iter().map(at).collect();
    if let Some(&last) = points.last() {
        let (size, strength) = drawn.dot;
        let color = color.gamma_multiply(strength);
        painter.circle_filled(last, 2.0 * scale.max(0.75) * size, color);
    }
    painter.add(Shape::line(
        points,
        Stroke::new(1.5 * scale.max(0.75), color),
    ));
}

impl TrayApp {
    /// The average rate of the range on screen, for the title.
    pub(super) fn average_rate(&self) -> Option<(f64, RateUnit)> {
        let view = self.shown_view();
        let usage = self.usage_for_headline(view).detail_for_period(
            self.view_period(view),
            self.usage_freshness(),
            &self.retained_history_days,
        );
        let unit = self.home_settings.rate_unit();
        title_rate(usage.pricing?.timing.as_ref()?.all, unit)
    }

    /// The devices at work with their models, this one first.
    fn working_models(&self, ui: &Ui, now: Instant) -> Vec<DeviceModels> {
        let own = self.live_rate.latest(now).filter(|latest| !latest.idle);
        let own = own.map(|latest| DeviceModels {
            name: language(ui).text(Text::DashboardThisDevice).into(),
            models: latest
                .models
                .iter()
                .map(|(_, model, usage)| ((*model).into(), *usage))
                .collect(),
        });
        let others = self.native_rates.models(now).filter_map(|(id, models)| {
            Some(DeviceModels {
                name: self.all_devices.name(id)?.0,
                models: models.to_vec(),
            })
        });
        own.into_iter().chain(others).collect()
    }

    /// The live rate in the footer. `hidden` makes room for something else there.
    pub(super) fn live_rate_ui(&mut self, ui: &mut Ui, row: Rect, hidden: bool) {
        let now = Instant::now();
        let every = self.home_settings.rate_all_devices() && self.all_devices.any();
        let reading = if every {
            self.fleet_rate
        } else {
            self.live_rate.reading(now)
        };
        self.report_live_rate(reading);
        if hidden {
            self.rate_pill.hide();
            return;
        }
        let devices = if every {
            self.working_models(ui, now)
        } else {
            Vec::new()
        };
        let fleet = every.then(|| Fleet {
            rate: self.fleet_rate,
            history: self.native_rates.native_history(),
            devices: &devices,
        });
        let unit = self.home_settings.rate_unit();
        let animated = motion::allowed();
        if self
            .rate_pill
            .show(ui, row, &self.live_rate, unit, animated, fleet)
        {
            self.home_settings.switch_rate_unit();
            ui.ctx().request_repaint();
        }
    }
}

/// Nothing below one, which would read as a pace of zero.
fn title_rate(usage: Counters, unit: RateUnit) -> Option<(f64, RateUnit)> {
    let rate = unit.of(usage);
    (rate.round() > 0.0).then_some((rate, unit))
}

pub(super) fn title_text(ui: &Ui, (rate, unit): (f64, RateUnit)) -> String {
    let unit = match unit {
        RateUnit::TokensPerSecond => "tok/s",
        RateUnit::TokensPerMinute => "tok/min",
    };
    let language = desktop_locale::language(ui);
    let value = detail_tokens::Mode::read(ui).compact_count(rate.round() as u128, language);
    format!("≈ {value} {unit}")
}

/// The rate beside the title mark races up while the mark is held, and comes back after it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Boost {
    #[default]
    Rest,
    /// Since when, and the rate it started from.
    Held(f64, f64),
    /// Since when, and the rate it had reached.
    Settling(f64, f64),
}

impl Boost {
    const DOUBLES: f64 = 0.52;
    /// Anything shorter is a click.
    const HOLD: f64 = 0.18;
    const SETTLES: f64 = 0.72;
    const MOST: f64 = 1e12;

    fn reached(since: f64, base: f64, now: f64) -> f64 {
        (base * ((now - since) / Self::DOUBLES).exp2()).min(Self::MOST)
    }

    /// The rate to show for `rate`, and whether this press was too long for a click.
    pub(super) fn step(&mut self, held: bool, rate: f64, now: f64) -> (f64, bool) {
        let mut long = false;
        match *self {
            Self::Held(..) if held => {}
            Self::Held(since, base) => {
                long = now - since >= Self::HOLD;
                *self = match long {
                    true => Self::Settling(now, Self::reached(since, base, now)),
                    false => Self::Rest,
                };
            }
            _ if held => *self = Self::Held(now, rate),
            Self::Settling(since, _) if now - since >= Self::SETTLES => *self = Self::Rest,
            _ => {}
        }
        let shown = match *self {
            Self::Rest => rate,
            Self::Held(since, base) => Self::reached(since, base, now),
            Self::Settling(since, from) => {
                let left = 1.0 - ((now - since) / Self::SETTLES).min(1.0);
                rate + (from - rate) * left.powi(3)
            }
        };
        (shown, long)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_rate::ModelCounters;
    use crate::usage::Tool;
    use eframe::egui::{PointerButton, Pos2, ViewportId, pos2};
    use std::time::Duration;

    fn counters(tokens: u128, output: u128, ms: u128) -> Counters {
        Counters {
            timed_tokens: tokens,
            timed_output_tokens: output,
            total_duration_ms: ms,
        }
    }

    /// Two models, read `ago`.
    fn tracker(ago: Duration) -> Tracker {
        let at = Instant::now().checked_sub(ago).unwrap();
        let mut tracker = Tracker::default();
        let mut rows = ModelCounters::new();
        tracker.observe(rows.clone(), at);
        let codex = (Tool::Codex, "gpt-5.4".to_owned());
        let claude = (Tool::Claude, "claude-sonnet-4-6".to_owned());
        rows.insert(codex, counters(200, 40, 2_000));
        rows.insert(claude, counters(8_000, 120, 2_000));
        tracker.observe(rows, at);
        tracker
    }

    struct Window {
        ctx: Context,
        size: egui::Vec2,
        zoom: f32,
        pill: Pill,
        tracker: Tracker,
        unit: RateUnit,
        animated: bool,
        time: f64,
        nodes: Vec<(egui::accesskit::NodeId, egui::accesskit::Node)>,
        shapes: Vec<egui::epaint::ClippedShape>,
        repaint: Duration,
    }

    impl Window {
        fn new(tracker: Tracker) -> Self {
            let ctx = Context::default();
            ctx.enable_accesskit();
            Self {
                ctx,
                size: vec2(340.0, 400.0),
                zoom: 1.0,
                pill: Pill::default(),
                tracker,
                unit: RateUnit::default(),
                animated: true,
                time: 0.0,
                nodes: Vec::new(),
                shapes: Vec::new(),
                repaint: Duration::ZERO,
            }
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.1;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut output = self.ctx.run_ui(input, |ui| {
                for font in ui.style_mut().text_styles.values_mut() {
                    font.size *= self.zoom;
                }
                let row = ui.max_rect();
                let row = row.with_min_y(row.bottom() - HEIGHT);
                if self
                    .pill
                    .show(ui, row, &self.tracker, self.unit, self.animated, None)
                {
                    self.unit = self.unit.other();
                }
            });
            output.textures_delta.clear();
            self.nodes = output.platform_output.accesskit_update.unwrap().nodes;
            self.shapes = output.shapes;
            self.repaint = output.viewport_output[&ViewportId::ROOT].repaint_delay;
        }

        fn move_to(&mut self, at: Pos2) {
            self.frame(vec![Event::PointerMoved(at)]);
            self.frame(vec![]);
        }

        fn click(&mut self, at: Pos2) {
            for pressed in [true, false] {
                self.frame(vec![Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
        }

        fn key(&mut self, key: Key) {
            for pressed in [true, false] {
                self.frame(vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }]);
            }
        }

        fn at(&self, label: &str) -> Option<Pos2> {
            let mut nodes = self.nodes.iter().map(|(_, node)| node);
            let node = nodes.find(|node| node.label().is_some_and(|l| l.starts_with(label)))?;
            let bounds = node.bounds().unwrap();
            let middle = |a, b| ((a + b) / 2.0) as f32;
            Some(pos2(
                middle(bounds.x0, bounds.x1),
                middle(bounds.y0, bounds.y1),
            ))
        }

        fn texts(&self) -> Vec<(&str, Rect, Rect)> {
            let texts = self.shapes.iter().filter_map(|shape| match &shape.shape {
                Shape::Text(text) => {
                    let rect = text.galley.rect.translate(text.pos.to_vec2());
                    Some((text.galley.text(), rect, shape.clip_rect))
                }
                _ => None,
            });
            texts.collect()
        }
    }

    #[test]
    fn the_card_follows_the_pointer_and_either_rate_switches_the_unit() {
        let mut window = Window::new(tracker(Duration::ZERO));
        window.frame(vec![]);
        let button = window.at("Live generation speed").unwrap();
        assert_eq!(button, pos2(170.0, 385.0));
        assert!(window.at("40 tok/s").is_none());
        window.move_to(button);
        window.frame(vec![]);
        // Both the card and the button have the same numbers.
        let figure = window.at("40 tok/s").unwrap();
        let texts: Vec<_> = window
            .texts()
            .iter()
            .map(|text| text.0.to_owned())
            .collect();
        for text in [
            "Live rate",
            "Live",
            "≈ 123.0K TPM",
            "60 tok/s",
            "20 tok/s",
            "gpt-5.4",
        ] {
            assert!(texts.iter().any(|t| t == text), "{text}: {texts:?}");
        }

        // The pointer can cross the gap between them.
        window.move_to(pos2(170.0, 367.0));
        window.move_to(figure);
        assert!(window.pill.card.is_some());
        window.click(figure);
        assert_eq!(window.unit, RateUnit::TokensPerMinute);
        window.frame(vec![]);
        assert!(window.at("123.0K TPM").is_some());
        assert!(
            window
                .at("Live token burn (This device): 123.0K TPM")
                .is_some()
        );
        window.move_to(button);
        window.click(button);
        assert_eq!(window.unit, RateUnit::TokensPerSecond);

        window.move_to(pos2(20.0, 20.0));
        assert!(window.pill.card.is_none());
        assert!(window.at("40 tok/s").is_none());
    }

    #[test]
    fn the_keyboard_opens_the_card_and_escape_closes_it() {
        let mut window = Window::new(tracker(Duration::from_secs(20)));
        window.frame(vec![]);
        assert!(window.at("Last observed generation speed").is_some());
        window.key(Key::Tab);
        window.frame(vec![]);
        assert!(window.pill.card.is_some());
        window.key(Key::Tab);
        assert!(window.pill.focus && window.pill.card.is_some());
        for _ in 0..5 {
            window.frame(vec![]);
        }
        // Only the end of the reading asks for another frame.
        assert!(window.repaint > Duration::from_secs(5));
        window.key(Key::Enter);
        assert_eq!(window.unit, RateUnit::TokensPerMinute);
        window.key(Key::Escape);
        window.frame(vec![]);
        assert!(window.pill.card.is_none() && window.pill.dismissed);
        for _ in 0..5 {
            window.frame(vec![]);
        }
        assert!(window.repaint > Duration::from_secs(5));
        // It opens again after the pointer comes and goes.
        window.ctx.memory_mut(|memory| {
            let focused = memory.focused().unwrap();
            memory.surrender_focus(focused);
        });
        window.move_to(pos2(20.0, 20.0));
        window.move_to(pos2(170.0, 385.0));
        assert!(window.pill.card.is_some());
    }

    #[test]
    fn a_reading_flashes_once_and_leaves_no_repaint_running() {
        for (animated, ago) in [(true, 0), (false, 0), (true, 60)] {
            let mut window = Window::new(tracker(Duration::from_secs(ago)));
            window.animated = animated;
            window.frame(vec![]);
            let flashes = animated && ago == 0;
            assert_eq!(window.pill.flash.is_some(), flashes);
            for _ in 0..20 {
                window.frame(vec![]);
            }
            assert!(window.pill.flash.is_none());
            // Only the end of the reading asks for another frame.
            assert!(window.repaint > Duration::from_secs(5));
        }
        let mut window = Window::new(Tracker::default());
        for _ in 0..20 {
            window.frame(vec![]);
        }
        assert!(
            window
                .at("Live generation speed (This device): — tok/s")
                .is_some()
        );
        assert_eq!(window.repaint, Duration::MAX);
        let steps: Vec<_> = (0..=10)
            .map(|i| motion::flash(f64::from(i) / 10.0))
            .collect();
        for (step, scale) in [(0, 0.86), (4, 1.13), (10, 1.0)] {
            assert!((steps[step].0 - scale).abs() < 0.001, "{steps:?}");
        }
    }

    #[test]
    fn the_card_fits_a_narrow_window_in_every_language() {
        let root = tempfile::tempdir().unwrap();
        for language in Language::CHOICES {
            for (width, zoom) in [(212.5, 1.2), (320.0, 1.0), (340.0, 1.2)] {
                for unit in [RateUnit::TokensPerSecond, RateUnit::TokensPerMinute] {
                    let mut window = Window::new(tracker(Duration::ZERO));
                    desktop_locale::Settings::open(root.path(), &window.ctx, true)
                        .choose(language, &window.ctx);
                    (window.size.x, window.zoom, window.unit) = (width, zoom, unit);
                    window.frame(vec![]);
                    window.move_to(pos2(width / 2.0, 385.0));
                    window.frame(vec![]);
                    window.frame(vec![]);
                    let screen = Rect::from_min_size(Pos2::ZERO, window.size);
                    let texts = window.texts();
                    assert_eq!(texts.len(), 10, "{language:?}, {width}");
                    for (index, (text, rect, clip)) in texts.iter().enumerate() {
                        assert!(screen.contains_rect(*rect), "{language:?}, {width}: {text}");
                        assert!(clip.expand(1.0).contains_rect(*rect), "{text}");
                        for (other, place, _) in &texts[..index] {
                            let both = rect.intersect(*place).shrink(1.0);
                            assert!(
                                !both.is_positive(),
                                "{language:?}, {width}: {text}, {other}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn holding_the_title_mark_races_the_rate_and_a_click_does_not() {
        let mut boost = Boost::default();
        assert_eq!(boost.step(false, 40.0, 0.0), (40.0, false));
        assert_eq!(boost.step(true, 40.0, 1.0), (40.0, false));
        // Let go after a tenth of a second, it was a click.
        assert_eq!(boost.step(false, 40.0, 1.1), (40.0, false));
        assert_eq!(boost, Boost::Rest);

        boost.step(true, 40.0, 2.0);
        assert_eq!(boost.step(true, 40.0, 2.0 + 2.0 * Boost::DOUBLES).0, 160.0);
        let end = 2.0 + 2.0 * Boost::DOUBLES;
        assert_eq!(boost.step(false, 40.0, end), (160.0, true));
        let half = boost.step(false, 40.0, end + Boost::SETTLES / 2.0);
        assert!((half.0 - 55.0).abs() < 0.001 && !half.1, "{half:?}");
        assert_eq!(boost.step(false, 40.0, end + 1.0), (40.0, false));
        assert_eq!(boost, Boost::Rest);

        boost.step(true, 40.0, 5.0);
        assert_eq!(boost.step(true, 40.0, 500.0).0, Boost::MOST);
    }

    #[test]
    fn the_title_leaves_out_a_rate_that_rounds_to_zero() {
        let ctx = Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let text = |usage, unit| title_rate(usage, unit).map(|rate| title_text(ui, rate));
            let (speed, burn) = (RateUnit::TokensPerSecond, RateUnit::TokensPerMinute);
            let usage = counters(350_000, 300, 7_000);
            assert_eq!(text(usage, speed).unwrap(), "≈ 43 tok/s");
            assert_eq!(text(usage, burn).unwrap(), "≈ 3M tok/min");
            assert_eq!(text(counters(5, 2, 7_000), speed), None);
            assert_eq!(text(Counters::default(), burn), None);
        });
        output.textures_delta.clear();
    }
}
