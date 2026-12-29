//! The card with the history of an account: a trend, two weeks of daily use and a window to
//! choose.

use super::super::limit_settings::QuotaHistory;
use super::{Account, DETAILS, ends, font, line};
use crate::desktop_locale::{fill, language, phrase};
use crate::desktop_look::rows::segment_button;
use crate::desktop_look::{Look, bold_font};
use crate::windows::limit_history::{Chart, DAYS, spend_days};
use crate::windows::limit_readings::{End, Window};
use crate::windows::limit_settings;
use chrono::{DateTime, Local, TimeDelta, Utc};
use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Sense, Shape, Stroke, Ui};
use eframe::egui::{pos2, vec2};

const WIDTH: f32 = 286.0;

/// Opens the card from `area`, where the meters of the account are.
pub(super) fn attach(ui: &Ui, area: Rect, account: &Account, windows: &[Window], color: Color32) {
    let opens = limit_settings::history_card(ui.ctx());
    if opens == QuotaHistory::Off || !windows.iter().any(history_window) {
        return;
    }
    let id = ui.scope_id().with(("history", account.place));
    let click = opens == QuotaHistory::Click;
    let sense = if click {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(area, id, sense);
    if !click {
        response.on_hover_ui(|ui| card(ui, account, windows, color));
        return;
    }
    let label = format!("{} · {}", phrase(ui, "Quota history"), account.title(ui));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    if response.has_focus() {
        let ring = Stroke::new(1.5, Look::of(ui).accent);
        let outside = egui::StrokeKind::Outside;
        ui.painter().rect_stroke(area.expand(3.0), 4, ring, outside);
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    egui::Popup::menu(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| card(ui, account, windows, color));
}

fn history_window(window: &Window) -> bool {
    window.used.is_some()
        || window
            .spend
            .as_ref()
            .is_some_and(|spend| spend.counter.is_some())
}

/// The window chosen last for this provider, else its weekly one, else its first one.
fn chosen<'a>(ui: &Ui, provider: &str, windows: &[&'a Window]) -> Option<&'a Window> {
    let last = limit_settings::history_window(ui.ctx(), provider);
    let find = |wanted: &dyn Fn(&Window) -> bool| windows.iter().find(|window| wanted(window));
    let found = find(&|window| last.as_deref() == Some(window.label.as_str()))
        .or_else(|| find(&|window| window.length == Some(TimeDelta::days(7))))
        .or(windows.first());
    found.copied()
}

fn card(ui: &mut Ui, account: &Account, windows: &[Window], color: Color32) {
    let Some(quota) = &account.quota else { return };
    let provider = account.entry().id;
    let counted: Vec<_> = windows.iter().filter(|own| history_window(own)).collect();
    let Some(window) = chosen(ui, provider, &counted) else {
        return;
    };
    let now = Utc::now();
    let chart = Chart::new(quota, window, now);
    let look = Look::of(ui);
    let language = language(ui);
    let (small, body) = (font(ui, 10.0), font(ui, 11.0));
    let date = |at: DateTime<Utc>| language.numeric_day(at.with_timezone(&Local).date_naive());
    let moment = |at: DateTime<Utc>| {
        let clock = at.with_timezone(&Local).format("%H:%M");
        format!("{}, {clock}", date(at))
    };
    let muted = |ui: &mut Ui, text: &str| {
        ui.label(RichText::new(text).font(small.clone()).color(look.muted));
    };
    let quiet = ("", &small, look.muted);
    ui.set_width(WIDTH);
    ui.spacing_mut().item_spacing = vec2(3.0, 0.0);

    let title = phrase(ui, account.entry().label);
    let name = account.title(ui);
    let title = (title, &bold_font(ui, 13.0), look.text);
    let head = line(ui, 18.0);
    ends(ui, head, 0.0, [title, (&name, &small, look.muted)]);
    if counted.len() > 1 {
        ui.add_space(7.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
            // Rows of at most three, as wide as the card.
            let count = counted.len();
            let columns = if count == 4 { 2 } else { count.min(3) } as f32;
            let width = ((WIDTH - 3.0 * (columns - 1.0)) / columns).floor();
            for own in &counted {
                let name = super::window_title(language, account.provider, own, windows);
                if segment_button(ui, 10.0, &name, own.label == window.label, width).clicked() {
                    limit_settings::set_history_window(ui.ctx(), provider, &own.label);
                }
            }
        });
    }
    ui.add_space(7.0);
    let left = super::value_now(language, window, false, now);
    let title = super::window_title(language, account.provider, window, windows);
    let reading = format!("{title} · {left}");
    let reading = RichText::new(reading).font(bold_font(ui, 11.0));
    ui.label(reading.color(look.text));
    if let Some(detail) = &window.detail {
        muted(ui, &language.refill(&DETAILS, detail));
    }
    if let Some(details) = &window.local_details {
        for detail in details.as_ref() {
            muted(ui, &detail.text(language));
        }
    }
    if let Some(spend) = &window.spend
        && spend.counter.is_some()
    {
        let spent = spend_days(quota, window, now);
        let peak = spent
            .days
            .iter()
            .flatten()
            .copied()
            .fold(f64::MIN_POSITIVE, f64::max);
        ui.add_space(8.0);
        ui.label(phrase(ui, "Daily spending"));
        let bars = spent
            .days
            .map(|day| day.map(|amount| (amount / peak) as f32));
        let picked = ui
            .push_id("spend-days", |ui| draw_days(ui, bars, color))
            .inner;
        let index = picked.unwrap_or(DAYS - 1);
        let name = if index == DAYS - 1 {
            phrase(ui, "Today").to_owned()
        } else {
            date(now - TimeDelta::days((DAYS - 1 - index) as i64))
        };
        let amount = spent.days[index].map_or_else(
            || phrase(ui, "Insufficient data").to_owned(),
            |amount| format!("{} {amount:.2}", spend.currency),
        );
        muted(ui, &format!("{name} · {amount}"));
        if spent.unallocated > 0.0 {
            let amount = format!("{} {:.2}", spend.currency, spent.unallocated);
            muted(
                ui,
                &fill(
                    ui,
                    "Not allocated to time buckets: {amount}",
                    &[("amount", &amount)],
                ),
            );
        }
    }
    let Some(chart) = chart else { return };
    ui.add_space(8.0);
    let trend = if chart.cycle {
        phrase(ui, "Remaining over time").to_owned()
    } else {
        fill(ui, "Last {count} days · remaining", &[("count", &DAYS)])
    };
    let updated = moment(quota.checked);
    let row = line(ui, 14.0);
    let updated = (updated.as_str(), &small, look.muted);
    ends(ui, row, 0.0, [(&trend, &body, look.text), updated]);
    ui.add_space(5.0);
    draw_trend(ui, &chart, color, &small, date);
    if chart.is_empty() {
        muted(ui, phrase(ui, "History starts with successful readings."));
    }

    ui.add_space(10.0);
    let rule = |ui: &mut Ui| {
        let at = line(ui, 1.0);
        let stroke = Stroke::new(1.0, look.line(0.13));
        ui.painter().hline(at.x_range(), at.center().y, stroke);
    };
    rule(ui);
    ui.add_space(9.0);
    let range = fill(ui, "Last {count} days", &[("count", &DAYS)]);
    let heading = phrase(ui, "Daily quota usage");
    let row = line(ui, 14.0);
    let range = (range.as_str(), &small, look.muted);
    ends(ui, row, 0.0, [(heading, &body, look.text), range]);
    ui.add_space(8.0);
    let picked = draw_days(ui, chart.bars(), color);
    let day = |index: usize| date(now - TimeDelta::days((DAYS - 1 - index) as i64));
    ui.add_space(5.0);
    let row = line(ui, 13.0);
    let ends_of = [day(0), day(DAYS - 1)];
    let [first, last] = [&ends_of[0], &ends_of[1]].map(|day| (day.as_str(), &small, look.muted));
    ends(ui, row, 0.0, [first, last]);
    ui.add_space(8.0);
    let name = picked.map_or_else(|| phrase(ui, "Today").to_owned(), day);
    let used = chart.days[picked.unwrap_or(DAYS - 1)].map(|used| format!("{used:.0}%"));
    let used = used.unwrap_or_else(|| phrase(ui, "Insufficient data").to_owned());
    let reading = format!("{name} · {used}");
    let row = line(ui, 16.0);
    ends(ui, row, 0.0, [(&reading, &body, look.text), quiet]);

    let reset = window.reset.filter(|reset| *reset > now);
    let skipped = (chart.skipped >= 0.5).then(|| format!("{:.0}%", chart.skipped));
    if reset.is_none() && skipped.is_none() {
        return;
    }
    ui.add_space(9.0);
    rule(ui);
    ui.add_space(8.0);
    if let Some(reset) = reset {
        let ends = match window.end {
            End::Reset => "Resets {time}",
            End::Expiry => "Expires {time}",
            End::Mixed => "Changes {time}",
        };
        muted(ui, &fill(ui, ends, &[("time", &moment(reset))]));
    }
    if let Some(amount) = skipped {
        let text = "Not allocated to time buckets: {amount}";
        muted(ui, &fill(ui, text, &[("amount", &amount)]));
    }
}

/// What was left, with a line for even use when the window has a start and an end.
fn draw_trend(
    ui: &mut Ui,
    chart: &Chart,
    color: Color32,
    small: &FontId,
    date: impl Fn(DateTime<Utc>) -> String,
) {
    let look = Look::of(ui);
    let area = line(ui, 80.0);
    let scale = area.height() / 80.0;
    let plot = Rect::from_min_max(
        area.min + vec2(26.0, 10.0) * scale,
        pos2(area.right() - 5.0, area.top() + 58.0 * scale),
    );
    let paint = ui.painter();
    let at = |[x, y]: [f32; 2]| {
        pos2(
            egui::lerp(plot.x_range(), x),
            plot.bottom() - y * plot.height(),
        )
    };
    for (left, label) in [(1.0, "100%"), (0.5, ""), (0.0, "0%")] {
        let y = at([0.0, left]).y;
        paint.hline(plot.x_range(), y, Stroke::new(1.0, look.line(0.13)));
        let place = pos2(area.left(), y);
        paint.text(place, Align2::LEFT_CENTER, label, small.clone(), look.muted);
    }
    if chart.cycle {
        let guide = Stroke::new(1.0, look.tint(color, 0.35));
        let even = [at([0.0, 1.0]), at([1.0, 0.0])];
        paint.extend(Shape::dashed_line(&even, guide, 3.0, 4.0));
    }
    for points in &chart.lines {
        let points: Vec<_> = points.iter().copied().map(at).collect();
        match points[..] {
            [point] => _ = paint.circle_filled(point, 1.5, color),
            _ => _ = paint.line(points, Stroke::new(1.5, color)),
        }
    }
    let (start, end) = chart.span;
    // The hours of a short window say more than its one date.
    let label = |at: DateTime<Utc>| {
        if end - start < TimeDelta::days(1) {
            at.with_timezone(&Local).format("%H:%M").to_string()
        } else {
            date(at)
        }
    };
    let ends = [
        (start, plot.left_bottom(), Align2::LEFT_BOTTOM),
        (end, plot.right_bottom(), Align2::RIGHT_BOTTOM),
    ];
    for (time, corner, anchor) in ends {
        let place = pos2(corner.x, area.bottom());
        paint.text(place, anchor, label(time), small.clone(), look.muted);
    }
}

/// The bar of each day. Returns the one under the pointer.
fn draw_days(ui: &mut Ui, values: [Option<f32>; DAYS], color: Color32) -> Option<usize> {
    let look = Look::of(ui);
    let rect = line(ui, 52.0);
    // A click does nothing, but the card stays open while the pointer is on it.
    let bars = ui.interact(rect, ui.scope_id().with("days"), Sense::click());
    let step = (rect.width() + 3.0) / DAYS as f32;
    let picked = bars.hover_pos();
    let picked = picked.map(|at| (((at.x - rect.left()) / step) as usize).min(DAYS - 1));
    let base = Stroke::new(1.0, look.line(0.13));
    ui.painter().hline(rect.x_range(), rect.bottom(), base);
    for (index, bar) in values.into_iter().enumerate() {
        let Some(bar) = bar else { continue };
        let middle = rect.left() + step * index as f32 + (step - 3.0) / 2.0;
        let half = ((step - 3.0) / 2.0).min(5.0);
        let top = rect.bottom() - (bar * rect.height()).max(2.0);
        let bar = Rect::from_min_max(pos2(middle - half, top), pos2(middle + half, rect.bottom()));
        let strength = if picked == Some(index) { 1.0 } else { 0.6 };
        let rounding = egui::CornerRadius {
            nw: 3,
            ne: 3,
            sw: 0,
            se: 0,
        };
        let fill = color.gamma_multiply(strength);
        ui.painter().rect_filled(bar, rounding, fill);
    }
    picked
}
