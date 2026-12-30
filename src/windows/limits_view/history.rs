//! The card with the history of an account: a trend, two weeks of daily use and a window to
//! choose.

use super::super::limit_settings::QuotaHistory;
use super::{Account, DETAILS, ends, font, line};
use crate::desktop_locale::{fill, language, phrase};
use crate::desktop_look::{Look, bold_font};
use crate::windows::limit_history::{Chart, DAYS, spend_days};
use crate::windows::limit_readings::{End, Window};
use crate::windows::limit_settings;
use crate::windows::surface;
use chrono::{DateTime, Local, TimeDelta, Utc};
use eframe::egui::{self, Align2, Color32, FontId, Id, Rect, RichText, Sense, Shape, Stroke, Ui};
use eframe::egui::{Vec2, ViewportBuilder, ViewportId, pos2, vec2};
use std::sync::Arc;
use std::time::Duration;

const WIDTH: f32 = OUTER - 26.0;

/// How long the pointer rests on an account before its card opens, and how long the card stays
/// after the pointer left both.
const REST: f64 = 0.16;
const STAY: f64 = 0.6;
/// The card and its window, which has room for the border.
const OUTER: f32 = 310.0;
const FIRST_HEIGHT: f32 = 377.0;
const GAP: f32 = 8.0;

/// The open card. It has a window of its own, because it can be wider than the app.
#[derive(Clone, Copy)]
struct Open {
    account: Id,
    /// Where the app was, on the screen. The card closes once that changes.
    app: Rect,
    work: Rect,
    height: f32,
    /// When the pointer left the account and the card.
    left: Option<f64>,
    /// The frame that showed it last.
    seen: u64,
}

/// How high the card was drawn last.
#[derive(Clone, Copy, PartialEq)]
struct Height(f32);

fn open_id() -> Id {
    Id::unique("quota-history-card")
}

pub(in crate::windows) fn viewport() -> ViewportId {
    ViewportId::from_hash_of("quota-history-card")
}

/// Where the card stands: on the side of the app with more room, and over the app without any.
fn beside(app: Rect, row: f32, size: Vec2, work: Rect) -> Rect {
    let sides = [app.left() - size.x - GAP, app.right() + GAP];
    let right = app.center().x < work.center().x;
    let order = if right { [1, 0] } else { [0, 1] };
    let room = work.shrink(GAP);
    let fits = |x: &f32| *x >= room.left() && x + size.x <= room.right();
    let side = order.map(|side| sides[side]).into_iter().find(fits);
    let x = side.unwrap_or(app.right() - size.x);
    let within = |at: f32, low: f32, high: f32| at.min(high).max(low).round();
    let min = pos2(
        within(x, room.left(), room.right() - size.x),
        within(row - 22.0, room.top(), room.bottom() - size.y),
    );
    Rect::from_min_size(min, size)
}

/// The part of the app's display that windows may use, in the points of the app.
fn work_area(ui: &Ui, app: Rect) -> Option<Rect> {
    let scale = ui.pixels_per_point();
    let (x, y) = (
        (app.center().x * scale) as i32,
        (app.center().y * scale) as i32,
    );
    let displays = surface::displays();
    let own = displays.iter().find(|own| own.bounds.contains(x, y));
    let work = own.or(displays.first())?.work;
    let at = |x: i32, y: i32| pos2(x as f32, y as f32) / scale;
    Some(Rect::from_min_max(
        at(work.x, work.y),
        at(work.x + work.width, work.y + work.height),
    ))
}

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
    let mut response = ui.interact(area, id, sense);
    if click {
        let label = format!("{} · {}", phrase(ui, "Quota history"), account.title(ui));
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
        if response.has_focus() {
            let ring = Stroke::new(1.5, Look::of(ui).accent);
            let outside = egui::StrokeKind::Outside;
            ui.painter().rect_stroke(area.expand(3.0), 4, ring, outside);
        }
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }

    let now = ui.input(|input| input.time);
    let frame = ui.cumulative_frame_nr();
    let shown: Option<Open> = ui.data(|data| data.get_temp(open_id()));
    // One that the last frame didn't show was left behind with its page.
    let shown = shown.filter(|open| open.seen + 1 >= frame);
    let own = shown.filter(|open| open.account == id);
    let start = if click {
        response.clicked() && own.is_none()
    } else {
        // Another card changes at once.
        own.is_none() && rested(ui, id, response.hovered(), now, shown.is_some())
    };
    let place = ui.input(|input| input.viewport().inner_rect);
    let app = place.unwrap_or(ui.content_rect());
    let mut open = match own {
        Some(open) if click && closes(ui, &response) || open.app != app => {
            ui.data_mut(|data| data.remove::<Open>(open_id()));
            return;
        }
        Some(open) => open,
        None if start => {
            // The last card can have had another height.
            ui.data_mut(|data| data.remove::<Height>(open_id()));
            let work = place.and_then(|app| work_area(ui, app));
            Open {
                account: id,
                app,
                work: work.unwrap_or(app),
                height: FIRST_HEIGHT,
                left: None,
                seen: frame,
            }
        }
        None => return,
    };
    let row = app.top() + area.top();
    let place = beside(app, row, vec2(OUTER, open.height), open.work);
    let builder = ViewportBuilder::default()
        .with_title(phrase(ui, "Quota history"))
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_taskbar(false)
        .with_active(false)
        .with_always_on_top()
        .with_position(place.min)
        .with_inner_size(place.size());
    let style = Arc::clone(ui.style());
    let content = (account.clone(), windows.to_vec());
    let builder = crate::windows::launch::window(builder);
    ui.show_viewport_deferred(viewport(), builder, move |ui, _| {
        ui.set_style(Arc::clone(&style));
        let look = Look::of(ui);
        let frame = egui::Frame::new()
            .fill(look.panel)
            .stroke(Stroke::new(1.0, look.line(0.13)))
            .corner_radius(12)
            .inner_margin(12);
        let (account, windows) = &content;
        let frame = frame.show(ui, |ui| card(ui, account, windows, color));
        let height = Height(frame.response.rect.height().ceil());
        let known: Option<Height> = ui.data(|data| data.get_temp(open_id()));
        if known != Some(height) {
            ui.data_mut(|data| data.insert_temp(open_id(), height));
            ui.request_repaint_of(ViewportId::ROOT);
        }
        // The app doesn't get the keys of this window.
        if click && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            ui.data_mut(|data| data.remove::<Open>(open_id()));
            ui.request_repaint_of(ViewportId::ROOT);
        }
    });
    if let Some(Height(height)) = ui.data(|data| data.get_temp(open_id())) {
        open.height = height.min(open.work.height() - 2.0 * GAP);
    }
    let on = click || response.hovered() || on_the_way(ui, app, area, place);
    open.left = open.left.filter(|_| !on).or((!on).then_some(now));
    open.seen = frame;
    if !click {
        // Nothing tells the app where the pointer is between the two windows.
        ui.request_repaint_after(Duration::from_millis(100));
    }
    let gone = open.left.is_some_and(|left| now - left > STAY);
    ui.data_mut(|data| {
        if gone {
            data.remove::<Open>(open_id());
        } else {
            data.insert_temp(open_id(), open);
        }
    });
}

/// Whether the pointer rested on the account for long enough.
fn rested(ui: &Ui, id: Id, hovered: bool, now: f64, at_once: bool) -> bool {
    let wait = Id::unique("quota-history-rest");
    let since: Option<(Id, f64)> = ui.data(|data| data.get_temp(wait));
    let since = since.filter(|(own, _)| *own == id);
    if !hovered {
        if since.is_some() {
            ui.data_mut(|data| data.remove::<(Id, f64)>(wait));
        }
        return false;
    }
    let (_, start) = since.unwrap_or_else(|| {
        ui.data_mut(|data| data.insert_temp(wait, (id, now)));
        (id, now)
    });
    let left = REST - (now - start);
    if left > 0.0 && !at_once {
        ui.request_repaint_after(Duration::from_secs_f64(left));
    }
    left <= 0.0 || at_once
}

/// A second click, one elsewhere in the app or Escape closes a card that a click opened.
fn closes(ui: &Ui, response: &egui::Response) -> bool {
    response.clicked()
        || response.clicked_elsewhere()
        || ui.input(|input| input.key_pressed(egui::Key::Escape))
}

/// Whether the pointer is on the account, on the card or between them on the screen.
fn on_the_way(ui: &Ui, app: Rect, area: Rect, card: Rect) -> bool {
    let Some(at) = surface::cursor() else {
        return false;
    };
    let at = pos2(at.x as f32, at.y as f32) / ui.pixels_per_point();
    let row = area.translate(app.min.to_vec2());
    let between = if card.left() >= app.right() {
        Rect::from_x_y_ranges(row.right()..=card.left(), row.y_range())
    } else {
        Rect::from_x_y_ranges(card.right()..=row.left(), row.y_range())
    };
    let between = between.with_min_y(row.top().min(card.top()));
    let between = between.with_max_y(row.bottom().max(card.bottom()));
    [row, card, between].iter().any(|part| part.contains(at))
}

fn history_window(window: &Window) -> bool {
    window.used.is_some()
        || window
            .spend
            .as_ref()
            .is_some_and(|spend| spend.counter.is_some())
}

/// One of the windows of the account. Returns whether it was clicked.
fn choice(ui: &mut Ui, name: &str, selected: bool, width: f32) -> bool {
    let look = Look::of(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, name));
    if selected {
        ui.painter().rect_filled(rect, 5, look.overlay(0.12));
    }
    if response.has_focus() {
        let line = Stroke::new(1.5, look.accent);
        let inside = egui::StrokeKind::Inside;
        ui.painter().rect_stroke(rect, 5, line, inside);
    }
    let color = if selected { look.text } else { look.muted };
    let text = RichText::new(name).font(font(ui, 10.0)).color(color);
    let text = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        width - 8.0,
        egui::TextStyle::Body,
    );
    let at = rect.center() - text.size() / 2.0;
    ui.painter().galley(at, text, color);
    response.clicked()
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
    let name = match account.plan() {
        Some(plan) if !account.goes_by_name() => plan.to_owned(),
        _ => account.title(ui),
    };
    let title = (title, &bold_font(ui, 13.0), look.text);
    let head = line(ui, 18.0);
    ends(ui, head, 0.0, [title, (&name, &small, look.muted)]);
    if counted.len() > 1 {
        ui.add_space(7.0);
        let inside = WIDTH - 4.0;
        let group = egui::Frame::new().fill(look.overlay(0.06)).corner_radius(7);
        group.inner_margin(2).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
                // Rows of at most three, as wide as the card.
                let count = counted.len();
                let columns = if count == 4 { 2 } else { count.min(3) } as f32;
                let width = ((inside - 3.0 * (columns - 1.0)) / columns).floor();
                for own in &counted {
                    let name = super::window_title(language, account.provider, own, windows);
                    if choice(ui, &name, own.label == window.label, width) {
                        limit_settings::set_history_window(ui.ctx(), provider, &own.label);
                    }
                }
            });
        });
    }
    ui.add_space(if counted.len() > 1 { 13.0 } else { 7.0 });
    let left = super::value_now(language, window, false, now);
    let title = super::window_title(language, account.provider, window, windows);
    let reading = format!("{title} · {left}");
    let reading = RichText::new(reading).font(body.clone());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_stands_beside_the_app_where_it_has_room() {
        let work = Rect::from_min_size(pos2(0.0, 0.0), vec2(1920.0, 1040.0));
        let app = |left| Rect::from_min_size(pos2(left, 100.0), vec2(240.0, 900.0));
        let size = vec2(OUTER, 377.0);
        let card = |left, row| beside(app(left), row, size, work).min;
        assert_eq!(card(20.0, 300.0), pos2(268.0, 278.0));
        assert_eq!(card(1680.0, 300.0), pos2(1362.0, 278.0));
        // Near the lower edge it stays on the screen.
        assert_eq!(card(20.0, 990.0), pos2(268.0, 655.0));
        // An app as wide as the screen leaves no side free.
        let wide = Rect::from_min_size(pos2(0.0, 0.0), vec2(1920.0, 1040.0));
        assert_eq!(beside(wide, 300.0, size, work).min, pos2(1602.0, 278.0));
    }
}
