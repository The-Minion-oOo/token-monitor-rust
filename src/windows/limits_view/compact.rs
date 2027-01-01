//! The limits on Home and on the Dashboard.

use super::{
    Account, antigravity, by_remaining, countdown, font, next_countdown, reading, reset_dates,
    resets,
};
use crate::desktop_locale::{Text, language, phrase, text};
use crate::desktop_look::marks::{self, Mark};
use crate::desktop_look::{Look, bold, icons, outlined, paint, scaled};
use crate::windows::appearance::Palette;
use crate::windows::display_options::{Options as Display, vendor_ink};
use crate::windows::home::usage_lines::heading_line;
use crate::windows::home::{LimitDisplay, fading_line, jump_mark, section_open, text_column};
use crate::windows::limit_readings::{AntigravityLane, End, Kind, Status, Window};
use crate::windows::limit_settings;
use chrono::{DateTime, Utc};
use eframe::egui::{self, Align, Color32, FontId, Layout, Rect, RichText, Sense, Ui, vec2};
use std::time::Duration;

/// Where the text of a row starts, after the mark.
const INDENT: f32 = 17.0;
const GAP: f32 = 8.0;
const LOW: Color32 = Color32::from_rgb(0xf1, 0xd9, 0x73);

#[derive(Clone, Copy)]
pub(in crate::windows) struct Options {
    pub(in crate::windows) display: LimitDisplay,
    /// Color what is almost or completely used.
    pub(in crate::windows) highlight: bool,
    pub(in crate::windows) most: usize,
    /// Name the provider of an account that isn't the only one.
    pub(in crate::windows) names: bool,
    /// Keep the order of the accounts. Otherwise the lowest comes first.
    pub(in crate::windows) ordered: bool,
    /// Bars keep the provider's color and `2h 0m` is just `2h`.
    pub(in crate::windows) dashboard: bool,
}

impl Options {
    pub(in crate::windows) const DASHBOARD: Self = Self {
        display: LimitDisplay::Default,
        highlight: true,
        most: 24,
        names: true,
        ordered: false,
        dashboard: true,
    };
}

/// The limits on Home. A click opens the Limits page.
pub(in crate::windows) fn home(ui: &mut Ui, accounts: &[Account], options: Options) -> bool {
    let look = Look::of(ui);
    let panel = Panel::new(ui, accounts, options);
    let small = font(ui, 10.0);
    let section = ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.5;
        heading_line(ui, |ui| {
            let title = bold(ui, text(ui, Text::Limits).to_uppercase());
            ui.label(title.color(ui.visuals().strong_text_color()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                jump_mark(ui, icons::LIMITS, look.muted);
                let waiting = |own: &Account| own.status == Status::Pending;
                let status = if !panel.is_empty() {
                    heading(ui)
                } else if accounts.iter().any(waiting) {
                    phrase(ui, "Fetching live limit data…")
                } else {
                    phrase(ui, "No live limit windows yet")
                };
                ui.label(RichText::new(status).font(small).color(look.muted));
            });
        });
        if panel.is_empty() {
            ghosts(ui, 2);
        } else {
            panel.draw(ui);
        }
    });
    let rect = section.response.rect;
    section_open(ui, rect, "home-limits-panel", phrase(ui, "Open Limits"))
}

/// The limits on the Dashboard, which scroll inside `height` when they are beside the stage.
pub(in crate::windows) fn dashboard(
    ui: &mut Ui,
    accounts: &[Account],
    options: Options,
    height: f32,
) {
    let look = Look::of(ui);
    let panel = Panel::new(ui, accounts, options);
    let small = font(ui, 11.0);
    ui.spacing_mut().interact_size.y = 16.0;
    ui.horizontal(|ui| {
        ui.label(bold(ui, text(ui, Text::Limits)).size(scaled(ui, 12.0)));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let status = if panel.is_empty() {
                text(ui, Text::DashboardLimitsEmpty)
            } else {
                heading(ui)
            };
            let status = RichText::new(status).font(small).color(look.muted);
            ui.add(egui::Label::new(status).truncate());
        });
    });
    let draw = |ui: &mut Ui| {
        if panel.is_empty() {
            ghosts(ui, 3);
        } else {
            panel.draw(ui);
        }
    };
    let gap = ui.spacing().item_spacing.y;
    ui.add_space(11.0 - gap);
    if height <= 0.0 {
        return draw(ui);
    }
    let left = (height - ui.min_rect().height() - gap).max(80.0);
    egui::ScrollArea::vertical()
        .id_salt("dashboard-limits")
        .auto_shrink([false, false])
        .max_height(left)
        .min_scrolled_height(left)
        .show(ui, draw);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Warning {
    None,
    Low,
    Exhausted,
}

fn warning(left: Option<f64>, enabled: bool) -> Warning {
    match left {
        Some(left) if enabled && left <= 0.0 => Warning::Exhausted,
        Some(left) if enabled && left < 20.0 => Warning::Low,
        _ => Warning::None,
    }
}

struct Row {
    name: String,
    reset: String,
    reading: String,
    /// What is said about the row, with the word the heading gives.
    spoken: String,
    left: Option<f64>,
    share: f32,
    show_meter: bool,
    pace: Option<f32>,
    /// How long the text of the row stays.
    lasts: Option<Duration>,
    /// The reset in words, for the two earlier layouts.
    ends: String,
    /// Whether the window is so short that its meter stands out.
    strong: bool,
}

impl Row {
    fn new(ui: &Ui, window: &Window, short: bool, now: DateTime<Utc>) -> Self {
        let show_used = limit_settings::show_used(ui.ctx());
        let left = window.reset.map(|reset| reset - now);
        let paced = window.used.is_some() && window.end == End::Reset;
        let length = window.length.filter(|_| paced);
        let pace = left
            .zip(length)
            .map(|(left, length)| left.as_seconds_f32() / length.as_seconds_f32())
            .filter(|left| (0.0..=1.0).contains(left))
            .map(|left| if show_used { 1.0 - left } else { left });
        let name = window.title(language(ui), true);
        let mut reset = left.map_or_else(String::new, countdown);
        if short && (reset.ends_with(" 0h") || reset.ends_with(" 0m")) {
            reset.truncate(reset.len() - 3);
        }
        Self {
            spoken: format!("{name} {}", reading(language(ui), window, show_used)),
            name,
            reset,
            reading: window.value(language(ui), show_used),
            left: window.left_or_empty(),
            share: window.meter_share(show_used),
            show_meter: window.shows_meter(),
            pace,
            lasts: left.map(next_countdown),
            ends: window.reset.map_or_else(String::new, |reset| {
                super::reset_text(language(ui), window.end, reset, now)
            }),
            strong: matches!(window.kind, Kind::Session | Kind::Daily),
        }
    }

    fn group_period(&mut self, ui: &Ui, window: &Window, group: &str) {
        let period = phrase(ui, antigravity::period(window));
        self.name = group.into();
        self.ends = if self.ends.is_empty() {
            period.into()
        } else {
            format!("{period} · {}", self.ends)
        };
        if self.reset.is_empty() {
            self.reset = period.into();
        } else {
            self.reset = format!("{period} · {}", self.reset);
        }
    }
}

/// The windows of an account that haven't reset, the shortest first and extra pools last. An
/// old reading keeps them with a mark at its name.
fn rows(ui: &Ui, account: &Account, options: Options, now: DateTime<Utc>) -> Vec<Row> {
    let current = account.quota.as_ref().and_then(|quota| quota.kept(now));
    let Some(current) = current else {
        return Vec::new();
    };
    let mut account = account.clone();
    account.quota = Some(current);
    let mut windows = account.windows();
    windows.retain(|window| !(window.note_only && window.typesafe_usage.is_some()));
    let antigravity = account.provider.id() == "antigravity";
    if antigravity {
        windows.retain(antigravity::visible);
        if options.display != LimitDisplay::Default {
            if let Some(picks) = antigravity::compact(&windows) {
                return picks
                    .into_iter()
                    .map(|(window, group)| {
                        let mut row = Row::new(ui, window, options.dashboard, now);
                        if let Some(group) = group {
                            row.group_period(ui, window, group);
                        }
                        row
                    })
                    .collect();
            }
            windows.retain(|window| window.used.is_some());
        } else {
            windows.retain(|window| window.antigravity_lane != Some(AntigravityLane::Unreported));
        }
    } else {
        windows.sort_by_key(|window| (window.extra, window.kind));
    }
    if options.display != LimitDisplay::Default {
        windows.retain(|window| !window.extra);
        windows.truncate(2);
    }
    let rows = windows.iter().map(|window| {
        let mut row = Row::new(ui, window, options.dashboard, now);
        let period = match window.kind {
            Kind::Session => "Session",
            Kind::Daily => "Daily",
            Kind::Weekly => "Weekly",
            _ => return row,
        };
        // A model's own window says its period beside the general one, as "Fable Weekly".
        if window.shown.is_some()
            && windows.iter().filter(|own| own.kind == window.kind).count() > 1
        {
            let name = format!("{} {}", row.name, phrase(ui, period));
            row.spoken = row.spoken.replacen(&row.name, &name, 1);
            row.name = name;
        }
        row
    });
    rows.collect()
}

/// Readings are bare percentages, so the heading says which way they count.
fn heading(ui: &Ui) -> &'static str {
    let used = limit_settings::show_used(ui.ctx());
    text(
        ui,
        if used {
            Text::DashboardLimitsUsed
        } else {
            Text::DashboardLimitsRemaining
        },
    )
}

/// The accounts with something to show, in the order they are drawn.
struct Panel<'a> {
    accounts: Vec<(&'a Account, Vec<Row>)>,
    options: Options,
}

impl<'a> Panel<'a> {
    fn new(ui: &Ui, accounts: &'a [Account], options: Options) -> Self {
        let now = Utc::now();
        let mut shown: Vec<&Account> = accounts.iter().collect();
        if !options.ordered {
            shown.sort_by(|a, b| by_remaining(a, b));
        }
        let shown = shown.into_iter();
        let rows = shown.map(|account| (account, rows(ui, account, options, now)));
        let accounts = rows.filter(|(_, rows)| !rows.is_empty());
        Self {
            accounts: accounts.take(options.most).collect(),
            options,
        }
    }

    fn is_empty(&self) -> bool {
        self.accounts.is_empty()
    }

    fn draw(&self, ui: &mut Ui) {
        let small = font(ui, 10.0);
        let tiny = font(ui, 9.0);
        let widths = self.widths(ui, &small, &tiny);
        ui.spacing_mut().item_spacing.y = 0.0;
        for (index, (account, rows)) in self.accounts.iter().enumerate() {
            if index > 0 {
                let gap = super::line(ui, 19.0);
                fading_line(ui, gap.x_range(), gap.center().y);
            }
            let id = (account.entry().id, account.place.0);
            ui.push_id(id, |ui| {
                self.account(ui, account, rows, [&small, &tiny], widths)
            });
        }
        let now = Utc::now();
        let quotas = self
            .accounts
            .iter()
            .filter_map(|(account, _)| account.quota.as_ref());
        let current = quotas.filter_map(|quota| quota.current(now));
        let ends = current.map(|quota| (quota.until - now).to_std().unwrap_or_default());
        let rows = self.accounts.iter().flat_map(|(_, rows)| rows);
        let changes = rows.filter_map(|row| row.lasts);
        if let Some(wait) = ends.chain(changes).min() {
            ui.ctx().request_repaint_after(wait);
        }
    }

    /// The columns line up across the accounts.
    fn widths(&self, ui: &Ui, small: &FontId, tiny: &FontId) -> [f32; 3] {
        let rows = self.accounts.iter().flat_map(|(_, rows)| rows);
        let measure = |text: &str, font: &FontId| {
            let painter = ui.painter();
            let galley =
                painter.layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER);
            galley.size().x
        };
        rows.fold([0.0_f32; 3], |widths, row| {
            [
                widths[0].max(measure(&row.name, small)),
                widths[1].max(measure(&row.reset, tiny)),
                widths[2].max(measure(&row.reading, small)),
            ]
        })
    }

    fn account(
        &self,
        ui: &mut Ui,
        account: &Account,
        rows: &[Row],
        [small, tiny]: [&FontId; 2],
        widths: [f32; 3],
    ) {
        let look = Look::of(ui);
        let head = super::line(ui, 13.2);
        let fixed = |ui: &mut Ui, height| {
            let size = vec2(ui.available_width(), height);
            ui.allocate_exact_size(size, Sense::hover()).0
        };
        fixed(ui, 6.0);
        let classic = self.options.display != LimitDisplay::Default;
        let bars = self.options.display == LimitDisplay::Bars;
        let mut lines = Vec::new();
        if classic {
            // Two beside each other, and one alone as wide as the card.
            let (indent, gap) = if bars { (0.0, 10.0) } else { (INDENT, 16.0) };
            for (index, pair) in rows.chunks(2).enumerate() {
                if index > 0 {
                    fixed(ui, gap);
                }
                let ends = pair.iter().any(|row| !row.ends.is_empty());
                let height = 11.0 + if bars { 10.0 } else { 0.0 } + if ends { 14.0 } else { 0.0 };
                let line = super::line(ui, height).with_min_x(ui.min_rect().left() + indent);
                let count = if rows.len() == 1 { 1.0 } else { 2.0 };
                let width = (line.width() - gap * (count - 1.0)) / count;
                lines.extend((0..pair.len()).map(|index| {
                    let left = line.left() + (width + gap) * index as f32;
                    Rect::from_min_size(egui::pos2(left, line.top()), vec2(width, line.height()))
                }));
            }
        } else {
            for index in 0..rows.len() {
                if index > 0 {
                    fixed(ui, 3.0);
                }
                // One line of any text size fits in its height.
                let line = fixed(ui, 16.0);
                // Each one reaches the middle of the space between them.
                lines.push(line.expand2(vec2(0.0, 1.5)));
            }
        }
        let whole = lines.iter().fold(head, |all, line| all.union(*line));
        let hovered = ui.rect_contains_pointer(whole);
        let icon = egui::Align2::LEFT_CENTER.align_size_within_rect(vec2(10.0, 10.0), head);
        let logo = Mark::Provider(account.provider.logo());
        if self.options.dashboard || Display::of(ui.ctx()).tool_icons {
            marks::paint(ui, logo, icon.center(), 10.0, look.text);
        } else {
            let dot = look.overlay(0.5);
            ui.painter().circle_filled(icon.center(), 3.0, dot);
        }
        // Without its logo only the name says which provider it is.
        let names = self.options.names || !Display::of(ui.ctx()).tool_icons;
        let name = account.heading(ui, names);
        let body = font(ui, 11.0);
        let galley = ui
            .painter()
            .layout_no_wrap(name.clone(), body.clone(), look.text);
        let aged = super::is_stale(account).then_some(account.quota.as_ref());
        let aged = aged.flatten().map(|quota| {
            let age = language(ui).age(quota.checked, Utc::now());
            format!("{} · {age}", phrase(ui, "Stale"))
        });
        let end = aged.as_deref().or(account.plan()).unwrap_or_default();
        let ends = [
            (name.as_str(), &body, super::name_color(ui, account)),
            (end, small, look.muted),
        ];
        super::ends(ui, head, INDENT, ends);
        let now = Utc::now();
        let count = account.details().and_then(|account| account.reset_credits);
        if let Some((text, _)) = resets(language(ui), account.details(), now) {
            let left = head.left() + INDENT + galley.size().x + 7.0;
            let glyph =
                Rect::from_min_size(egui::pos2(left, head.center().y - 4.0), vec2(8.0, 8.0));
            paint(ui.painter(), icons::RESET, glyph, look.muted);
            let count = count.unwrap_or_default().to_string();
            let after = glyph.right() + 2.0;
            text_column(
                ui,
                head,
                after..after + 24.0,
                &count,
                tiny,
                look.muted,
                Align::Min,
            );
            let hint = ui.interact(
                glyph.expand(4.0),
                ui.scope_id().with("resets"),
                Sense::hover(),
            );
            let dates = reset_dates(language(ui), account.details(), now);
            hint.on_hover_text(format!("{text}\n{dates}").trim_end());
        }
        for (index, (row, rect)) in rows.iter().zip(lines).enumerate() {
            let focus = ui.interact(
                rect,
                ui.scope_id().with(index),
                Sense::focusable_noninteractive(),
            );
            focus.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Group, true, &row.spoken));
            let lit = hovered || outlined(&focus);
            if classic {
                self.classic(ui, account, row, rect, [small, tiny]);
            } else {
                self.row(ui, account, row, rect, [small, tiny], widths, lit);
            }
        }
    }

    /// A window as the two earlier layouts show it: its name and reading, a meter and when it
    /// resets.
    fn classic(
        &self,
        ui: &mut Ui,
        account: &Account,
        row: &Row,
        rect: Rect,
        [small, tiny]: [&FontId; 2],
    ) {
        let look = Look::of(ui);
        let stale = super::is_stale(account);
        let color = match warning(row.left, self.options.highlight) {
            _ if stale => look.muted,
            Warning::None => look.text,
            Warning::Low => look.text.lerp_to_gamma(LOW, 0.62),
            Warning::Exhausted => ui.visuals().error_fg_color,
        };
        let head = rect.with_max_y(rect.top() + 11.0);
        let texts = [
            (row.name.as_str(), small, look.muted),
            (row.reading.as_str(), small, color),
        ];
        super::ends(ui, head, 0.0, texts);
        let mut top = head.bottom() + 4.0;
        if self.options.display == LimitDisplay::Bars {
            let bar = Rect::from_min_size(egui::pos2(rect.left(), top), vec2(rect.width(), 6.0));
            if row.show_meter {
                let fill = super::limit_color(ui, account.provider);
                let faded = if stale { 0.45 } else { 1.0 };
                let strength = if row.strong { 0.95 } else { 0.68 } * faded;
                let painter = ui.painter();
                painter.rect_filled(bar, 3, look.tint(fill, 0.16));
                let used = bar.with_max_x(bar.left() + bar.width() * row.share);
                if row.share > 0.0 {
                    painter.rect_filled(used, 3, look.tint(fill, strength));
                }
            }
            top = bar.bottom() + 4.0;
        }
        let foot = Rect::from_min_max(egui::pos2(rect.left(), top), rect.right_bottom());
        let texts = [
            (row.ends.as_str(), tiny, look.muted),
            ("", tiny, look.muted),
        ];
        super::ends(ui, foot, 0.0, texts);
    }

    #[allow(clippy::too_many_arguments)] // One row and the columns it shares.
    fn row(
        &self,
        ui: &mut Ui,
        account: &Account,
        row: &Row,
        rect: Rect,
        [small, tiny]: [&FontId; 2],
        [name, reset, reading]: [f32; 3],
        lit: bool,
    ) {
        let look = Look::of(ui);
        let palette = Palette::workspace(ui);
        let warning = warning(row.left, self.options.highlight);
        let untouched = row.left.is_some_and(|left| left >= 99.5);
        let stale = super::is_stale(account);
        let color = match warning {
            _ if stale => look.muted,
            Warning::None if untouched => look.muted,
            Warning::None => look.text,
            Warning::Low => look.text.lerp_to_gamma(LOW, 0.62),
            Warning::Exhausted => ui.visuals().error_fg_color,
        };
        let text = rect;
        let left = rect.left() + INDENT;
        let value = rect.right() - reading.min(rect.width());
        let space = (value - GAP - left).max(0.0);
        let name = name.min(space);
        let reset = reset.min((space - name - GAP).max(0.0));
        text_column(
            ui,
            text,
            left..left + name,
            &row.name,
            small,
            look.muted,
            Align::Min,
        );
        let from = left + name + GAP;
        text_column(
            ui,
            text,
            from..from + reset,
            &row.reset,
            tiny,
            look.muted,
            Align::Max,
        );
        text_column(
            ui,
            text,
            value..rect.right(),
            &row.reading,
            small,
            color,
            Align::Max,
        );
        let middle = rect.center().y;
        let from = left + name + reset + 2.0 * GAP;
        let track = Rect::from_min_max(
            egui::pos2(from, middle - 2.0),
            egui::pos2(value - GAP, middle + 2.0),
        );
        if !row.show_meter || !track.is_positive() {
            return;
        }
        let opacity = match (stale, untouched) {
            (true, _) => 0.45,
            (_, true) => 0.72,
            _ => 1.0,
        };
        let fill = match warning {
            _ if self.options.dashboard => account.provider.color(palette),
            Warning::None if lit || Display::of(ui.ctx()).home_vendor_colors => {
                vendor_ink(ui, account.provider.color(palette))
            }
            Warning::None => look.text,
            Warning::Low => LOW,
            Warning::Exhausted => color,
        };
        let painter = ui.painter();
        painter.rect_filled(track, 2, look.overlay(0.09 * opacity));
        if row.share > 0.0 {
            let end = track.left() + track.width() * row.share;
            let bar = track.with_max_x(end);
            if warning == Warning::Low {
                let strength = if ui.visuals().dark_mode { 0.2 } else { 0.1 };
                glow(ui, bar.right_center(), look.tint(fill, strength));
            }
            painter.rect_filled(bar, 2, look.tint(fill, 0.72 * opacity));
            lit_end(ui, bar, look.tint(fill, opacity));
        }
        if let Some(pace) = row.pace.filter(|_| lit) {
            let x = track.left() + track.width() * pace;
            let line = egui::Stroke::new(1.0, look.muted);
            ui.painter()
                .vline(x, track.top() - 3.0..=track.bottom(), line);
            let used = limit_settings::show_used(ui.ctx());
            let hint = if used {
                "Tick: expected used at an even pace. A longer bar is running fast."
            } else {
                "Tick: expected remaining at an even pace. A shorter bar is running fast."
            };
            let id = ui.scope_id().with(("pace", rect.top() as i32));
            ui.interact(track.expand(4.0), id, Sense::hover())
                .on_hover_text(phrase(ui, hint));
        }
    }
}

/// A soft light around the end of a bar that is almost used up.
fn glow(ui: &Ui, center: egui::Pos2, color: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(center, color);
    for step in 0..24 {
        let edge = egui::Vec2::angled(step as f32 * std::f32::consts::TAU / 24.0) * 14.0;
        mesh.colored_vertex(center + edge, Color32::TRANSPARENT);
        mesh.add_triangle(0, step + 1, (step + 1) % 24 + 1);
    }
    ui.painter().add(mesh);
}

/// The last points of a bar get brighter.
fn lit_end(ui: &Ui, bar: Rect, color: Color32) {
    let from = bar.right() - bar.width().min(22.0);
    let mut mesh = egui::Mesh::default();
    let inner = bar.right() - 1.0;
    for (x, color) in [(from, Color32::TRANSPARENT), (inner, color)] {
        mesh.colored_vertex(egui::pos2(x, bar.top()), color);
        mesh.colored_vertex(egui::pos2(x, bar.bottom()), color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(2, 1, 3);
    ui.painter().add(mesh);
}

/// Three rows in the shape of a reading, fading out.
fn ghosts(ui: &mut Ui, count: usize) {
    let look = Look::of(ui);
    for index in 0..count {
        let strength = [1.0, 0.72, 0.4][index.min(2)];
        let last = index + 1 == count;
        let rect = super::line(ui, if last { 38.0 } else { 56.0 });
        let width = rect.width();
        let name = if index % 2 == 0 { 92.0 } else { 68.0 };
        for (x, y, width, height, opacity) in [
            (2.0, 7.0, 6.0, 6.0, 0.14),
            (INDENT, 8.0, name, 7.0, 0.1),
            (INDENT, 30.0, 48.0, 6.0, 0.1),
            (82.0, 31.0, (width - 126.0).max(0.0), 4.0, 0.08),
            (width - 34.0, 30.0, 34.0, 7.0, 0.1),
        ] {
            let bar = Rect::from_min_size(rect.min + vec2(x, y), vec2(width, height));
            ui.painter()
                .rect_filled(bar, 3, look.overlay(opacity * strength));
        }
        if !last {
            fading_line(ui, rect.x_range(), rect.top() + 49.5);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    #[test]
    fn warnings_use_the_unrounded_remaining_percentage() {
        assert_eq!(warning(Some(20.0), true), Warning::None);
        assert_eq!(warning(Some(19.999), true), Warning::Low);
        assert_eq!(warning(Some(0.001), true), Warning::Low);
        assert_eq!(warning(Some(0.0), true), Warning::Exhausted);
        assert_eq!(warning(Some(0.0), false), Warning::None);
        assert_eq!(warning(None, true), Warning::None);
    }

    #[test]
    fn compact_balance_keeps_the_amount_and_shows_the_remaining_share() {
        let mut window = Window::named("Balance".into(), None, None, Some("$4.00".into()), None);
        window.money = Some(("USD".into(), "4".into()));
        window.spend = Some(crate::windows::limit_readings::Spend {
            currency: "USD".into(),
            month: Some(6.0),
            ..Default::default()
        });
        let mut output = egui::Context::default().run_ui(Default::default(), |ui| {
            let row = Row::new(ui, &window, false, Utc::now());
            assert_eq!(row.reading, "$4.00");
            assert_eq!(row.share, 0.4);
            assert_eq!(row.left, None);
            assert_eq!(row.pace, None);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn antigravity_dashboard_keeps_all_periods_and_compact_home_picks_two() {
        let now = Utc::now();
        let provider = super::super::Provider::find("antigravity").unwrap();
        let window = |label: &str, used| Window::named(label.into(), None, used, None, None);
        let mut disabled = window("Claude/GPT · Weekly", None);
        disabled.antigravity_lane = Some(AntigravityLane::Unavailable);
        let windows = vec![
            window("Gemini · 5h", Some(40.0)),
            window("Gemini · Weekly", Some(80.01)),
            window("Claude/GPT · 5h", Some(88.0)),
            disabled,
            window("Gemini 4 Argon · Weekly", Some(1.0)),
        ];
        let account = Account {
            provider,
            status: Status::Ready,
            slot: None,
            name: None,
            mark: None,
            place: (0, 1),
            signed_in: false,
            quota: Some(super::super::Quota::read(
                provider,
                now,
                TimeDelta::minutes(5),
                windows,
            )),
        };
        let context = egui::Context::default();
        let mut output = context.run_ui(Default::default(), |ui| {
            let accounts = std::slice::from_ref(&account);
            let mut options = Options::DASHBOARD;
            options.dashboard = false;
            let dashboard = Panel::new(ui, accounts, options);
            let all = &dashboard.accounts[0].1;
            assert_eq!(all.len(), 5);
            assert_eq!(all[0].name, "Gemini · 5h");
            assert_eq!(all[1].name, "Gemini · Weekly");
            assert!(!all[3].show_meter);
            options.display = LimitDisplay::Text;
            let selected = Panel::new(ui, accounts, options);
            let compact = &selected.accounts[0].1;
            assert_eq!(compact.len(), 2);
            assert_eq!(
                (&*compact[0].name, &*compact[0].reset),
                ("Gemini", "Weekly")
            );
            assert_eq!(
                (&*compact[1].name, &*compact[1].reset),
                ("Claude/GPT", "5-hour")
            );
        });
        output.textures_delta.clear();
    }

    #[test]
    fn an_even_pace_is_marked_where_the_length_of_the_window_is_known() {
        let now = Utc::now();
        let pace = |label: &str, minutes, hours, used| {
            let reset = Some(now + TimeDelta::hours(hours));
            let window = Window::named(label.into(), minutes, used, None, reset);
            let mut pace = None;
            let ctx = egui::Context::default();
            let draw = |ui: &mut Ui| pace = Row::new(ui, &window, false, now).pace;
            let mut output = ctx.run_ui(Default::default(), draw);
            output.textures_delta.clear();
            pace
        };
        assert_eq!(pace("5-hour", None, 1, Some(40.0)), Some(0.2));
        assert_eq!(pace("Weekly", None, 84, Some(40.0)), Some(0.5));
        assert_eq!(pace("Credits", Some(1200.0), 5, Some(40.0)), Some(0.25));
        // Nobody says how long these are, or the reset is further away than they are long.
        assert_eq!(pace("Session", None, 1, Some(40.0)), None);
        assert_eq!(pace("Monthly", None, 1, Some(40.0)), None);
        assert_eq!(pace("5-hour", None, 6, Some(40.0)), None);
        assert_eq!(pace("Weekly", None, 84, None), None);
    }

    #[test]
    fn the_section_has_the_spacing_of_javis() {
        let now = Utc::now();
        let window = |label: &str, hours| {
            let reset = Some(now + TimeDelta::hours(hours));
            Window::named(label.into(), None, Some(40.0), None, reset)
        };
        let windows = [window("5-hour", 1), window("Weekly", 84)];
        let accounts = [0, 1].map(|place| Account {
            provider: super::super::Provider::find("codex").unwrap(),
            status: Status::Pending,
            slot: None,
            name: None,
            mark: None,
            place: (place, 1),
            signed_in: false,
            quota: None,
        });
        for zoom in [1.0, 1.25, 1.5] {
            for count in [1, 2] {
                let ctx = egui::Context::default();
                ctx.set_zoom_factor(zoom);
                let mut options = Options::DASHBOARD;
                options.dashboard = false;
                let mut height = 0.0;
                let mut label = String::new();
                let mut draw = |ui: &mut Ui| {
                    let styles = &mut ui.style_mut().text_styles;
                    styles.insert(egui::TextStyle::Body, FontId::proportional(11.0));
                    styles.insert(egui::TextStyle::Small, FontId::proportional(9.75));
                    let rows = || {
                        windows
                            .each_ref()
                            .map(|window| Row::new(ui, window, false, now))
                    };
                    label = rows()[0].name.clone();
                    let shown = accounts[..count].iter();
                    let accounts = shown.map(|account| (account, rows().into())).collect();
                    let panel = Panel { accounts, options };
                    ui.spacing_mut().item_spacing.y = 0.5;
                    let top = ui.cursor().top();
                    heading_line(ui, |ui| drop(ui.label("LIMITS")));
                    panel.draw(ui);
                    height = ui.min_rect().bottom() - top;
                };
                let mut output = ctx.run_ui(Default::default(), &mut draw);
                output.textures_delta.clear();
                let middle = |wanted: &str| {
                    let mut texts = output.shapes.iter().filter_map(|draw| match &draw.shape {
                        egui::Shape::Text(text) if text.galley.text() == wanted => {
                            Some(text.pos.y + text.galley.rect.center().y)
                        }
                        _ => None,
                    });
                    texts.next().unwrap()
                };
                let title = middle("LIMITS");
                let name = middle(accounts[0].entry().label);
                let first = middle(&label);
                // A heading of 13.2 points, 7 below it, a name of 13.2, 6 below that and rows
                // of 16 with 3 between them.
                let near = |value: f32, wanted: f32| (value - wanted).abs() <= 1.0 / zoom;
                assert!(
                    near(name - title, 20.2),
                    "{zoom}: {} below the heading",
                    name - title
                );
                assert!(
                    near(first - name, 20.6),
                    "{zoom}: {} below the name",
                    first - name
                );
                let wanted = [74.4, 147.6][count - 1];
                assert!(
                    (height - wanted).abs() < 0.6,
                    "{zoom}: {height} instead of {wanted}"
                );
            }
        }
    }
}
