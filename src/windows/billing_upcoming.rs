//! The Subscriptions section on Home: the next 30 days as a line, and the first payments on it.

use super::appearance::Palette;
use super::billing_calendar::paint_payment;
use super::billing_cards::{self as cards, money};
use super::billing_services as services;
use super::billing_summary::{Data, HORIZON};
use super::home::{section_open, usage_lines::heading};
use super::subscriptions::Event;
use crate::desktop_locale::{self, Text, phrase};
use crate::desktop_look::{Look, font, icons};
use chrono::Days;
use eframe::egui::{Align2, Rect, RichText, Role, Sense, Stroke, Ui, Vec2, WidgetInfo, pos2, vec2};

/// The payments listed below the line.
const ROWS: usize = 3;
/// Payments this many days apart share a pin.
const MERGE: i64 = 2;
/// The tiles on one pin. The others are counted.
const TILES: usize = 3;
const TILE: f32 = 18.0;

struct Pin {
    days: i64,
    /// Positions in the list of payments.
    payments: Vec<usize>,
}

fn pins(days: impl Iterator<Item = i64>) -> Vec<Pin> {
    let mut pins: Vec<Pin> = Vec::new();
    for (index, days) in days.enumerate() {
        match pins.last_mut() {
            Some(pin) if days - pin.days <= MERGE => pin.payments.push(index),
            _ => pins.push(Pin {
                days,
                payments: vec![index],
            }),
        }
    }
    pins
}

/// Returns true to open the Subscriptions view.
pub(super) fn show(ui: &mut Ui, data: Data<'_>) -> bool {
    let language = desktop_locale::language(ui);
    let panel = ui.vertical(|ui| {
        let monthly = money(language, data.key.frame.rates, data.overview.monthly);
        let monthly = format!("{monthly} / {}", language.phrase("mo"));
        let title = language.text(Text::Subscriptions);
        heading(ui, title, Some(&monthly), icons::SUBSCRIPTIONS);
        let upcoming = &data.overview.upcoming;
        if upcoming.is_empty() {
            let text = RichText::new(phrase(ui, "No upcoming renewals"));
            ui.label(text.size(font(ui, 9.0).size).color(Look::of(ui).muted));
            return;
        }
        runway(ui, upcoming, data);
        for entry in upcoming.iter().take(ROWS) {
            // Two lines of text with 5 points around them.
            let lines = font(ui, 12.0).size + font(ui, 9.0).size;
            let size = vec2(ui.available_width(), 12.0 + lines * 7.0 / 6.0);
            let (rect, row) = ui.allocate_exact_size(size, Sense::hover());
            let name = paint_payment(ui, rect, entry, true, [11.0, 9.0, 12.0], data);
            row.widget_info(|| WidgetInfo::labeled(Role::Label, true, &name));
        }
    });
    let label = phrase(ui, "Open subscriptions");
    section_open(ui, panel.response.rect, "home-subscriptions", label)
}

/// Today at the left, and a pin on each day with a payment.
pub(super) fn runway(ui: &mut Ui, upcoming: &[Event], data: Data<'_>) {
    let look = Look::of(ui);
    let language = desktop_locale::language(ui);
    let today = data.key.today;
    let small = font(ui, 9.0);
    let size = vec2(ui.available_width(), 40.0 + small.size * 1.25);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let track = Rect::from_min_size(area.min + vec2(12.0, 4.0), vec2(area.width() - 24.0, 30.0));
    let horizon = HORIZON as i64;
    let at = |days: i64| track.left() + track.width() * days as f32 / horizon as f32;
    let line = track.bottom() - 4.5;
    let painter = ui.painter();
    painter.hline(track.x_range(), line, Stroke::new(1.0, look.line(0.18)));
    painter.circle_filled(pos2(track.left(), line), 3.5, look.text);
    let days = upcoming.iter().map(|entry| (entry.day - today).num_days());
    for pin in pins(days) {
        let x = at(pin.days.clamp(0, horizon));
        let stem = if pin.days <= cards::SOON {
            Palette::workspace(ui).caution()
        } else {
            look.line(0.3)
        };
        let bottom = track.bottom() - 4.0;
        painter.vline(x, bottom - 5.0..=bottom, Stroke::new(1.0, stem));
        let shown = pin.payments.len().min(TILES);
        let more = pin.payments.len() - shown;
        let more = (more > 0)
            .then(|| painter.layout_no_wrap(format!("+{more}"), small.clone(), look.muted));
        let step = TILE * 0.7;
        let tiles = TILE + step * (shown - 1) as f32;
        let wide = tiles + more.as_ref().map_or(0.0, |more| more.size().x + 3.0);
        let mut tile =
            Rect::from_min_size(pos2(x - wide / 2.0, bottom - 8.0 - TILE), Vec2::splat(TILE));
        for (index, &payment) in pin.payments.iter().take(shown).enumerate() {
            let record = &data.records[upcoming[payment].record];
            if index > 0 {
                // A gap in the window's colour keeps the tiles apart.
                let gap = tile.expand(1.5);
                painter.rect_filled(gap, TILE * 0.28 + 1.5, ui.visuals().panel_fill);
            }
            let color = services::color(record, Palette::workspace(ui));
            let name = services::shown(language, record);
            services::paint_tile(ui, tile, &record.provider, name, color);
            tile = tile.translate(vec2(step, 0.0));
        }
        if let Some(more) = more {
            let place = pos2(x - wide / 2.0 + tiles + 3.0, tile.center().y);
            let rect = Align2::LEFT_CENTER.anchor_size(place, more.size());
            painter.galley(rect.min, more, look.muted);
        }
    }
    let date = |days| {
        let day = today.checked_add_days(Days::new(days));
        day.map_or_else(String::new, |day| language.named_date(day, today))
    };
    let top = track.bottom() + 4.0;
    for (x, align, text) in [
        (
            area.left(),
            Align2::LEFT_TOP,
            language.phrase("Today").to_owned(),
        ),
        (at(horizon / 2), Align2::CENTER_TOP, date(HORIZON / 2)),
        (area.right(), Align2::RIGHT_TOP, date(HORIZON)),
    ] {
        painter.text(pos2(x, top), align, text, small.clone(), look.muted);
    }
}
