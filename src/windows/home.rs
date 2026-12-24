mod date_tabs;
pub(super) mod model_rows;
pub(super) mod session_rows;

use super::{
    Period, activity_stage::Metric, appearance::Palette, atomic_file, limit_settings, ordered_rows,
    overflow_text, profile_json,
};
use crate::desktop_locale::phrase;
use crate::desktop_look::rows::{choices, menu_with, note, row, switch_row};
use crate::desktop_look::{Look, bold, icons, paint};
use crate::live_rate::RateUnit;
use crate::{
    desktop_locale::{self, Text},
    tray_quota::{Observation, Window, duration_label},
    usage::{HOME_DEFAULT_ROWS, HOME_MAX_ROWS},
};
use chrono::{DateTime, TimeDelta, Utc};
use eframe::egui::{self, RichText, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const FILE_LIMIT: u64 = 8 * 1024;

pub(super) fn limits(ui: &mut Ui, quota: Option<Observation>, display: LimitDisplay) -> bool {
    let palette = Palette::workspace(ui);
    let rows = limit_rows(ui, quota);
    let populated = rows[0].is_some();
    let small = egui::TextStyle::Small.resolve(ui.style()).size;
    let font = egui::FontId::monospace(small);
    let panel = ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(bold(ui, "LIMITS").color(palette.secondary));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                jump_mark(ui, icons::LIMITS, palette.secondary);
                let status = if populated {
                    desktop_locale::Language::English.text(limits_heading(ui))
                } else {
                    "No live limit windows yet"
                };
                ui.label(
                    RichText::new(status)
                        .font(font.clone())
                        .color(palette.secondary),
                );
            });
        });
        if populated {
            ui.label(
                RichText::new("◈  Codex")
                    .font(font.clone())
                    .color(palette.text),
            );
            draw_limit_rows(ui, &rows, &font, palette, |_| LimitPaint {
                color: palette.text,
                untouched: false,
                display,
                pace: None,
            });
        } else {
            quota_placeholders(ui, small, palette);
        }
        ui.add_space(5.0);
    });
    section_open(
        ui,
        panel.response.rect,
        "home-limits-panel",
        "Open Codex Limits",
    )
}

/// Readings are bare percentages, so the heading says which way they count.
pub(super) fn limits_heading(ui: &Ui) -> Text {
    if limit_settings::show_used(ui.ctx()) {
        Text::DashboardLimitsUsed
    } else {
        Text::DashboardLimitsRemaining
    }
}

pub(super) fn limit_rows(ui: &Ui, quota: Option<Observation>) -> [Option<LimitRow>; 2] {
    let Some(quota) = quota else {
        return [None, None];
    };
    let now = Utc::now();
    let (mut windows, next) = quota.current(now);
    if let Some(wait) = next {
        ui.ctx()
            .request_repaint_after(wait.min(Duration::from_secs(30)));
    }
    let show_used = limit_settings::show_used(ui.ctx());
    [windows.next(), windows.next()].map(|window| window.map(|w| LimitRow::new(w, show_used, now)))
}

pub(super) fn draw_limit_rows(
    ui: &mut Ui,
    rows: &[Option<LimitRow>; 2],
    font: &egui::FontId,
    palette: Palette,
    paint: impl Fn(&LimitRow) -> LimitPaint,
) -> [Option<LimitMarker>; 2] {
    let widths = ui.fonts_mut(|fonts| {
        let mut measure = |value: &str| {
            fonts
                .layout_no_wrap(value.to_owned(), font.clone(), palette.text)
                .size()
                .x
        };
        rows.iter().flatten().fold([0.0_f32; 3], |widths, row| {
            [
                widths[0].max(measure(&row.name)),
                widths[1].max(measure(&row.reset)),
                widths[2].max(measure(&row.reading)),
            ]
        })
    });
    rows.each_ref().map(|row| {
        row.as_ref()
            .and_then(|row| row.ui(ui, widths, font, palette, paint(row)))
    })
}

pub(super) fn section_open(
    ui: &Ui,
    rect: egui::Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
) -> bool {
    let open = ui.interact(rect, ui.scope_id().with(id), egui::Sense::click());
    open.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    if open.has_focus() {
        ui.painter().rect_stroke(
            open.rect,
            4.0,
            ui.visuals().widgets.active.fg_stroke,
            egui::StrokeKind::Inside,
        );
    }
    open.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// The view a heading opens.
pub(super) fn jump_mark(ui: &mut Ui, icon: icons::Icon, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
    paint(ui.painter(), icon, rect, color);
}

fn text_column(
    ui: &mut Ui,
    row: egui::Rect,
    x: std::ops::Range<f32>,
    text: &str,
    font: &egui::FontId,
    color: egui::Color32,
    align: egui::Align,
) {
    let rect = egui::Rect::from_min_max(
        egui::pos2(x.start, row.top()),
        egui::pos2(x.end, row.bottom()),
    );
    if align == egui::Align::Min {
        overflow_text::show(
            ui,
            rect,
            RichText::new(text).font(font.clone()).color(color),
        );
        return;
    }
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    let mut cell = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
    cell.set_clip_rect(cell.clip_rect().intersect(rect));
    cell.add(egui::Label::new(RichText::new(text).font(font.clone()).color(color)).truncate());
}

pub(super) fn tool_mark(
    ui: &Ui,
    center: egui::Pos2,
    tool: crate::usage::Tool,
    color: egui::Color32,
) {
    let stroke = egui::Stroke::new(0.85, color);
    let paint = ui.painter();
    match tool {
        crate::usage::Tool::Codex => {
            paint.circle_stroke(center, 3.45, stroke);
            paint.circle_stroke(center, 1.55, stroke);
        }
        crate::usage::Tool::Claude => {
            for axis in [
                egui::vec2(4.0, 0.0),
                egui::vec2(0.0, 4.0),
                egui::vec2(2.8, 2.8),
                egui::vec2(-2.8, 2.8),
            ] {
                paint.line_segment([center - axis, center + axis], stroke);
            }
        }
        _ => {
            paint.circle_filled(center, 2.4, color);
        }
    }
}

pub(super) struct LimitRow {
    name: String,
    reset: String,
    reading: String,
    pub(super) window_minutes: u32,
    pub(super) remaining_percent: f64,
    shown_percent: f64,
    pub(super) pace: Option<f32>,
}

pub(super) struct LimitPaint {
    pub(super) color: egui::Color32,
    pub(super) untouched: bool,
    pub(super) display: LimitDisplay,
    pub(super) pace: Option<f32>,
}

pub(super) struct LimitMarker {
    pub(super) line: [egui::Pos2; 2],
    pub(super) focused: bool,
}

impl LimitRow {
    fn new(window: Window, show_used: bool, now: DateTime<Utc>) -> Self {
        Self::from_window(
            window.window_minutes,
            window.used_percent,
            window.reset_at(),
            show_used,
            now,
        )
    }

    pub(super) fn from_window(
        minutes: u32,
        used: f64,
        reset: Option<DateTime<Utc>>,
        show_used: bool,
        now: DateTime<Utc>,
    ) -> Self {
        let (shown_percent, _) = limit_settings::shown(used, show_used);
        let until = reset.map(|reset| reset - now);
        let duration = i64::from(minutes) * 60_000;
        let pace = until
            .map(|until| until.num_milliseconds())
            .and_then(|left| {
                (duration > 0 && (0..=duration).contains(&left))
                    .then(|| left as f32 / duration as f32)
            })
            .map(|left| if show_used { 1.0 - left } else { left });
        Self {
            name: match minutes {
                300 => "Session".into(),
                10080 => "Weekly".into(),
                minutes => duration_label(minutes),
            },
            reset: until.map_or_else(String::new, limit_countdown),
            reading: format!("{}%", shown_percent.round() as u8),
            window_minutes: minutes,
            remaining_percent: 100.0 - used,
            shown_percent,
            pace,
        }
    }

    fn ui(
        &self,
        ui: &mut Ui,
        [name, reset, reading]: [f32; 3],
        font: &egui::FontId,
        palette: Palette,
        paint: LimitPaint,
    ) -> Option<LimitMarker> {
        const INDENT: f32 = 17.0;
        const GAP: f32 = 8.0;
        let height = (font.size + 4.0).max(16.0);
        let stacked = paint.display == LimitDisplay::Bars;
        let pace = paint
            .pace
            .filter(|_| paint.display == LimitDisplay::Default);
        let sense = if pace.is_some() {
            egui::Sense::focusable_noninteractive()
        } else {
            egui::Sense::hover()
        };
        let row_height = height + if stacked { 7.0 } else { 0.0 };
        let (row, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), row_height), sense);
        if let Some(pace) = pace {
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::Group,
                    true,
                    format!(
                        "{} {} · {}% pace",
                        self.name,
                        self.reading,
                        (pace * 100.0).round()
                    ),
                )
            });
        }
        let label = |ui: &mut Ui, x, width, text: &str, color, align| {
            if width <= 0.0 || text.is_empty() {
                return;
            }
            let rect =
                egui::Rect::from_min_size(egui::pos2(x, row.top()), egui::vec2(width, height));
            let label = egui::Label::new(RichText::new(text).font(font.clone()).color(color))
                .halign(align)
                .truncate();
            ui.put(rect, label);
        };
        let left = row.left() + INDENT;
        let reading = reading.min(row.width());
        let reading_left = row.right() - reading;
        let available = reading_left - GAP - left;
        let name = name.min(available.max(0.0));
        let reset = reset.min((available - name - GAP).max(0.0));
        let meter_left = left + name + reset + 2.0 * GAP;
        label(
            ui,
            left,
            name,
            &self.name,
            palette.secondary,
            egui::Align::Min,
        );
        label(
            ui,
            left + name + GAP,
            reset,
            &self.reset,
            palette.secondary,
            egui::Align::Max,
        );
        let (track_left, track_right, track_top) = if stacked {
            (left, row.right(), row.top() + height + 1.0)
        } else {
            (meter_left, reading_left - GAP, row.center().y - 2.0)
        };
        let track = egui::Rect::from_min_max(
            egui::pos2(track_left, track_top),
            egui::pos2(track_right, track_top + 4.0),
        );
        if paint.display != LimitDisplay::Text && track.is_positive() {
            let opacity = if paint.untouched { 0.72 } else { 1.0 };
            ui.painter()
                .rect_filled(track, 2.0, palette.text.gamma_multiply(0.13 * opacity));
            if self.shown_percent > 0.0 {
                let fill = egui::Rect::from_min_size(
                    track.min,
                    egui::vec2(
                        track.width() * (self.shown_percent as f32 / 100.0),
                        track.height(),
                    ),
                );
                ui.painter()
                    .rect_filled(fill, 2.0, paint.color.gamma_multiply(0.72 * opacity));
            }
        }
        label(
            ui,
            reading_left,
            reading,
            &self.reading,
            paint.color,
            egui::Align::Max,
        );
        pace.filter(|_| track.is_positive()).map(|pace| {
            let x = track.left() + track.width() * pace;
            LimitMarker {
                line: [
                    egui::pos2(x, track.top() - 3.0),
                    egui::pos2(x, track.bottom()),
                ],
                focused: response.has_focus(),
            }
        })
    }
}

fn limit_countdown(remaining: TimeDelta) -> String {
    let minutes = remaining.num_milliseconds().saturating_add(30_000) / 60_000;
    if minutes >= 1440 {
        format!("{}d {}h", minutes / 1440, minutes % 1440 / 60)
    } else if minutes >= 60 {
        format!("{}h {}m", minutes / 60, minutes % 60)
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        "<1m".into()
    }
}

pub(super) fn quota_placeholders(ui: &mut Ui, small: f32, palette: Palette) {
    for (last, name_width, strength) in [(false, 92.0, 1.0), (true, 68.0, 0.43)] {
        let height = if last { 32.0 } else { (small + 40.0).max(53.0) };
        let (row, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), height),
            egui::Sense::hover(),
        );
        let paint = ui.painter();
        let right = row.width();
        for (x, width, height, y, opacity) in [
            (2.0, 6.0, 6.0, 5.0, 0.28),
            (18.0, name_width, 7.0, 6.0, 0.19),
            (18.0, 48.0, 6.0, 28.0, 0.19),
            (82.0, (right - 124.0).max(0.0), 4.0, 28.0, 0.16),
            (right - 34.0, 34.0, 7.0, 28.0, 0.19),
        ] {
            paint.rect_filled(
                egui::Rect::from_min_size(row.min + egui::vec2(x, y), egui::vec2(width, height)),
                3.0,
                palette.text.gamma_multiply(opacity * strength),
            );
        }
        if !last {
            fading_line(ui, row.x_range(), row.top() + 48.0);
        }
    }
}

/// What Home shows when every section is hidden. Returns true to open its settings.
pub(super) fn empty(ui: &mut Ui) -> bool {
    let look = Look::of(ui);
    let body = egui::TextStyle::Body.resolve(ui.style()).size;
    ui.add_space(28.0);
    ui.spacing_mut().item_spacing.y = 8.0;
    let title = bold(ui, phrase(ui, "Home is empty")).size(body * 13.0 / 11.0);
    ui.label(title.color(look.text));
    ui.scope(|ui| {
        ui.set_max_width(body * 14.0);
        let text = phrase(ui, "Show Home modules to build your overview.");
        let line = Some(body * 1.45);
        ui.label(RichText::new(text).line_height(line).color(look.muted));
    });
    let text = RichText::new(phrase(ui, "Customize Home")).color(look.accent);
    let border = egui::Stroke::new(1.0, look.tint(look.accent, 0.24));
    let button = egui::Button::new(text).stroke(border).corner_radius(7);
    ui.add(button.min_size(egui::vec2(0.0, 28.0))).clicked()
}

/// The hairline between two sections.
pub(super) fn rule(ui: &mut Ui) {
    let size = egui::vec2(ui.available_width(), 14.5);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let line = egui::Stroke::new(1.0, Look::of(ui).line(0.06));
    ui.painter().hline(rect.x_range(), rect.top() + 8.0, line);
}

/// A hairline inside a section, which fades out at both ends.
pub(super) fn fading_line(ui: &Ui, x: egui::Rangef, y: f32) {
    faded(ui, x, y, 0.06);
}

pub(super) fn faded(ui: &Ui, x: egui::Rangef, y: f32, strength: f32) {
    let line = Look::of(ui).line(strength);
    let mut mesh = egui::Mesh::default();
    for (index, (at, color)) in [
        (0.0, egui::Color32::TRANSPARENT),
        (0.15, line),
        (0.85, line),
        (1.0, egui::Color32::TRANSPARENT),
    ]
    .into_iter()
    .enumerate()
    {
        let x = x.min + x.span() * at;
        mesh.colored_vertex(egui::pos2(x, y), color);
        mesh.colored_vertex(egui::pos2(x, y + 1.0), color);
        if index > 0 {
            let next = index as u32 * 2;
            mesh.add_triangle(next - 2, next - 1, next);
            mesh.add_triangle(next, next - 1, next + 1);
        }
    }
    ui.painter().add(mesh);
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Section {
    /// Saved under the name it had while the totals were part of it.
    #[serde(rename = "summary")]
    Limits,
    Models,
    Sessions,
    Trends,
    Activity,
}

impl Section {
    pub(super) fn uses_activity(self) -> bool {
        matches!(self, Self::Trends | Self::Activity)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Limits => "Limits",
            Self::Models => "Model breakdown",
            Self::Sessions => "Sessions",
            Self::Trends => "Usage trends",
            Self::Activity => "Activity calendar",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(super) enum ActiveDaysRange {
    #[default]
    #[serde(rename = "all")]
    AllTime,
    #[serde(rename = "year")]
    Last12Months,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum LimitDisplay {
    Bars,
    Text,
    #[default]
    #[serde(other)]
    Default,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Layout {
    order: [Section; 5],
    hidden: [bool; 5],
    #[serde(deserialize_with = "read_known")]
    default_range: Period,
    #[serde(default = "default_middle_range", deserialize_with = "read_known")]
    middle_range: Period,
    #[serde(default, deserialize_with = "date_tabs::deserialize_order")]
    date_tabs: Vec<Period>,
    #[serde(default)]
    show_live_rate: bool,
    #[serde(default, deserialize_with = "read_known")]
    rate_unit: RateUnit,
    #[serde(default)]
    limit_display: LimitDisplay,
    #[serde(default)]
    show_exact_trend_tokens: bool,
    #[serde(default, deserialize_with = "read_known")]
    active_days_range: ActiveDaysRange,
    #[serde(default, deserialize_with = "read_known")]
    heatmap_metric: Metric,
    #[serde(default = "default_row_count", deserialize_with = "read_row_count")]
    model_rows: u8,
    #[serde(default = "default_row_count", deserialize_with = "read_row_count")]
    session_rows: u8,
}

fn default_middle_range() -> Period {
    Period::Month
}

fn default_row_count() -> u8 {
    HOME_DEFAULT_ROWS
}

/// A choice from a newer version falls back instead of making the whole layout unreadable.
fn read_known<'de, D, T>(input: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    Ok(serde_json::from_value(Value::deserialize(input)?).unwrap_or_default())
}

fn read_row_count<'de, D: serde::Deserializer<'de>>(input: D) -> Result<u8, D::Error> {
    let value = serde_json::Value::deserialize(input)?;
    Ok(value.as_i64().map_or(HOME_DEFAULT_ROWS, |count| {
        count.clamp(1, i64::from(HOME_MAX_ROWS)) as u8
    }))
}

/// Puts the sessions among the sections an older version knows. Before they had a place of
/// their own, they were always shown before the first visible activity section.
fn place_sessions(layout: &mut Value) {
    let activity = [Section::Trends, Section::Activity].map(|section| json!(section));
    let Some(order) = layout["order"].as_array() else {
        return;
    };
    let hidden = layout["hidden"].as_array();
    let shown = |index: usize| hidden.is_none_or(|h| h.get(index) != Some(&true.into()));
    let place = layout["sessionsPosition"].as_u64().map_or_else(
        || (0..order.len()).find(|&index| activity.contains(&order[index]) && shown(index)),
        |place| usize::try_from(place).ok(),
    );
    let place = place.unwrap_or(order.len());
    let hidden = json!(layout["sessionsHidden"] == true);
    for (list, value) in [("order", json!(Section::Sessions)), ("hidden", hidden)] {
        if let Some(list) = layout.get_mut(list).and_then(Value::as_array_mut) {
            list.insert(place.min(list.len()), value);
        }
    }
}

/// Takes the sessions out again, because an older version can't read a fifth section.
fn split_sessions(layout: &mut Value) {
    let sessions = json!(Section::Sessions);
    let order = layout["order"].as_array().into_iter().flatten();
    let Some(place) = order.into_iter().position(|section| *section == sessions) else {
        return;
    };
    for list in ["order", "hidden"] {
        let taken = layout[list]
            .as_array_mut()
            .map(|list| list.remove(place))
            .unwrap_or_default();
        if list == "hidden" {
            layout["sessionsHidden"] = taken;
        }
    }
    layout["sessionsPosition"] = place.into();
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            order: [
                Section::Limits,
                Section::Models,
                Section::Sessions,
                Section::Activity,
                Section::Trends,
            ],
            hidden: [false; 5],
            default_range: Period::Today,
            middle_range: default_middle_range(),
            date_tabs: Vec::new(),
            show_live_rate: false,
            rate_unit: RateUnit::default(),
            limit_display: LimitDisplay::default(),
            show_exact_trend_tokens: false,
            active_days_range: ActiveDaysRange::default(),
            heatmap_metric: Metric::default(),
            model_rows: HOME_DEFAULT_ROWS,
            session_rows: HOME_DEFAULT_ROWS,
        }
    }
}

impl Layout {
    fn read(path: &Path) -> io::Result<Self> {
        let mut saved: Value = profile_json::read_limited(path, FILE_LIMIT)?;
        let limits = saved["showLimits"] != false;
        place_sessions(&mut saved);
        let mut layout: Self = serde_json::from_value(saved)?;
        if !Self::default()
            .order
            .iter()
            .all(|section| layout.order.contains(section))
            || !Period::HOME.contains(&layout.default_range)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if !Period::MIDDLE.contains(&layout.middle_range) {
            layout.middle_range = default_middle_range();
        }
        // Hiding the totals once left the limits on their own, above every section.
        let place = layout.limits();
        if limits && layout.hidden[place] {
            layout.order[..=place].rotate_right(1);
            layout.hidden[..=place].rotate_right(1);
        }
        let place = layout.limits();
        layout.hidden[place] = !limits;
        Ok(layout)
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        atomic_file::write(path, &serde_json::to_vec(&self.to_file()?)?)
    }

    /// Older versions keep the totals in the same section, so only `showLimits` hides it.
    fn to_file(&self) -> serde_json::Result<Value> {
        let mut layout = self.clone();
        let place = layout.limits();
        let hidden = std::mem::take(&mut layout.hidden[place]);
        let mut layout = serde_json::to_value(layout)?;
        layout["showLimits"] = json!(!hidden);
        split_sessions(&mut layout);
        Ok(layout)
    }

    fn limits(&self) -> usize {
        let place = self.order.iter().position(|&row| row == Section::Limits);
        place.expect("every section has a place")
    }

    fn visible(&self) -> impl Iterator<Item = Section> + use<> {
        self.order
            .into_iter()
            .zip(self.hidden)
            .filter_map(|(section, hidden)| (!hidden).then_some(section))
    }

    fn move_row(&mut self, from: usize, to: usize) {
        self.order.swap(from, to);
        self.hidden.swap(from, to);
    }
}

pub(super) struct Settings {
    path: PathBuf,
    saved: Layout,
    draft: Layout,
    unreadable: bool,
    message: Option<&'static str>,
    date_tabs_save_failed: bool,
    live_rate_save_failed: bool,
}

impl Settings {
    pub(super) fn open(root: &Path) -> Self {
        let path = root.join("home-layout.json");
        let (saved, unreadable) = match Layout::read(&path) {
            Ok(layout) => (layout, false),
            Err(error) => (Layout::default(), error.kind() != io::ErrorKind::NotFound),
        };
        Self {
            path,
            draft: saved.clone(),
            saved,
            unreadable,
            message: None,
            date_tabs_save_failed: false,
            live_rate_save_failed: false,
        }
    }

    pub(super) fn default_range(&self) -> Period {
        self.visible_range(self.saved.default_range)
    }

    pub(super) fn saved_default_range(&self) -> Period {
        self.saved.default_range
    }

    pub(super) fn apply_date_fixture(
        &mut self,
        fixture: super::dashboard_dates::MainFixture,
    ) -> io::Result<()> {
        if (!fixture.order.is_empty() && !(3..=6).contains(&fixture.order.len()))
            || !Period::MIDDLE.contains(&fixture.middle)
            || fixture
                .order
                .iter()
                .enumerate()
                .any(|(index, period)| fixture.order[..index].contains(period))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let saved = Layout {
            date_tabs: fixture.order,
            default_range: fixture.default,
            middle_range: fixture.middle,
            ..self.saved.clone()
        };
        self.save_date_preference(saved)?;
        self.draft.default_range = fixture.default;
        Ok(())
    }

    pub(super) fn visible_range(&self, selected: Period) -> Period {
        date_tabs::visible_range(self.date_tabs(), selected)
    }

    pub(super) fn date_tabs(&self) -> &[Period] {
        &self.saved.date_tabs
    }

    pub(super) fn date_tab_settings(&mut self, ui: &mut Ui, selected: &mut Period) {
        if self.date_tabs().is_empty() {
            let language = desktop_locale::language(ui);
            let saved = self.middle_range();
            let mut choice = None;
            let title = language.text(saved.title());
            menu_with(ui, "Default middle date tab", title, |ui| {
                for period in Period::MIDDLE {
                    if ui
                        .selectable_label(period == saved, language.text(period.title()))
                        .clicked()
                    {
                        choice = Some(period);
                    }
                }
            });
            if let Some(period) = choice {
                self.date_tabs_save_failed = self.set_middle_date_tab(period, selected).is_err();
            }
        }
        if let Some(order) = date_tabs::edit(ui, self.date_tabs(), self.middle_range(), *selected) {
            self.date_tabs_save_failed = self.save_date_tabs(order, selected).is_err();
        }
        if self.date_tabs_save_failed {
            note(ui, "Could not save date tabs. Try again.");
        }
    }

    fn set_middle_date_tab(&mut self, period: Period, selected: &mut Period) -> io::Result<()> {
        self.remember_middle_range(period)?;
        if Period::MIDDLE.contains(selected) {
            *selected = period;
        }
        Ok(())
    }

    fn save_date_tabs(&mut self, order: Vec<Period>, selected: &mut Period) -> io::Result<()> {
        if order == self.saved.date_tabs {
            return Ok(());
        }
        let saved = Layout {
            date_tabs: order,
            ..self.saved.clone()
        };
        self.save_date_preference(saved)?;
        *selected = if self.saved.date_tabs.is_empty() && Period::MIDDLE.contains(selected) {
            self.saved.middle_range
        } else {
            self.visible_range(*selected)
        };
        Ok(())
    }

    fn save_date_preference(&mut self, layout: Layout) -> io::Result<()> {
        if self.unreadable {
            return Err(io::ErrorKind::InvalidData.into());
        }
        layout.save(&self.path)?;
        self.draft.middle_range = layout.middle_range;
        self.draft.date_tabs.clone_from(&layout.date_tabs);
        self.saved = layout;
        Ok(())
    }

    pub(super) fn middle_range(&self) -> Period {
        self.saved.middle_range
    }

    pub(super) fn remember_middle_range(&mut self, period: Period) -> io::Result<()> {
        if !Period::MIDDLE.contains(&period) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if self.saved.middle_range == period {
            return Ok(());
        }
        self.save_date_preference(Layout {
            middle_range: period,
            ..self.saved.clone()
        })
    }

    pub(super) fn sections(&self) -> impl Iterator<Item = Section> + use<> {
        self.saved.visible()
    }

    pub(super) fn show_limits(&self) -> bool {
        self.sections().any(|section| section == Section::Limits)
    }

    pub(super) fn limit_display(&self) -> LimitDisplay {
        self.saved.limit_display
    }

    pub(super) fn show_live_rate(&self) -> bool {
        self.saved.show_live_rate
    }

    pub(super) fn rate_unit(&self) -> RateUnit {
        self.saved.rate_unit
    }

    /// The title and the footer show the same unit, and either can switch it.
    pub(super) fn switch_rate_unit(&mut self) {
        self.save_live_rate(self.saved.show_live_rate, self.saved.rate_unit.other());
    }

    fn save_live_rate(&mut self, show_live_rate: bool, rate_unit: RateUnit) {
        let layout = Layout {
            show_live_rate,
            rate_unit,
            ..self.saved.clone()
        };
        self.live_rate_save_failed = self.unreadable || layout.save(&self.path).is_err();
        if !self.live_rate_save_failed {
            self.draft.show_live_rate = show_live_rate;
            self.draft.rate_unit = rate_unit;
            self.saved = layout;
        }
    }

    pub(super) fn show_exact_trend_tokens(&self) -> bool {
        self.saved.show_exact_trend_tokens
    }

    pub(super) fn active_days_range(&self) -> ActiveDaysRange {
        self.saved.active_days_range
    }

    pub(super) fn heatmap_metric(&self) -> Metric {
        self.saved.heatmap_metric
    }

    pub(super) fn model_row_count(&self) -> usize {
        usize::from(self.saved.model_rows)
    }

    pub(super) fn session_row_count(&self) -> u8 {
        self.saved.session_rows
    }

    /// The live rate switch, which Appearance shows with the other usage settings.
    pub(super) fn live_rate_setting(&mut self, ui: &mut Ui) {
        let mut show_live_rate = self.saved.show_live_rate;
        if switch_row(ui, "Show live token rate", &mut show_live_rate) {
            self.save_live_rate(show_live_rate, self.saved.rate_unit);
        }
        note(
            ui,
            "Show the latest generation speed in the footer. Click it to switch between tok/s and TPM.",
        );
        if self.live_rate_save_failed {
            note(ui, "Could not save the live token rate setting. Try again.");
        }
    }

    // Returns the new range only when the saved startup choice changed.
    pub(super) fn ui(&mut self, ui: &mut Ui) -> Option<Period> {
        let previous = self.draft.clone();
        let range = menu_with(
            ui,
            "Default usage range",
            self.draft.default_range.label(),
            |ui| {
                for period in Period::HOME {
                    ui.selectable_value(
                        &mut self.draft.default_range,
                        period,
                        phrase(ui, period.label()),
                    );
                }
            },
        );
        let modes = [
            (LimitDisplay::Default, "Default"),
            (LimitDisplay::Text, "Text"),
            (LimitDisplay::Bars, "Progress bars"),
        ];
        choices(ui, "Limit display", &mut self.draft.limit_display, &modes);
        choices(
            ui,
            "Trend tooltip tokens",
            &mut self.draft.show_exact_trend_tokens,
            &[(false, "Compact"), (true, "Exact")],
        );
        let ranges = [
            (ActiveDaysRange::AllTime, "All time"),
            (ActiveDaysRange::Last12Months, "Last 12 months"),
        ];
        choices(
            ui,
            "Active days range",
            &mut self.draft.active_days_range,
            &ranges,
        );
        let metrics = [(Metric::Cost, "Cost"), (Metric::Tokens, "Tokens")];
        choices(
            ui,
            "Heatmap color",
            &mut self.draft.heatmap_metric,
            &metrics,
        );
        for (title, rows) in [
            ("Model rows", &mut self.draft.model_rows),
            ("Session rows", &mut self.draft.session_rows),
        ] {
            row(ui, title, None, 40.0, |ui, title| {
                ui.add(egui::DragValue::new(rows).range(1..=HOME_MAX_ROWS))
                    .labelled_by(title);
            });
        }
        ui.add_space(6.0);
        note(ui, "Visible sections in display order");
        let labels = self.draft.order.map(Section::label);
        if let Some((from, to)) = ordered_rows::edit(ui, labels, Some(&mut self.draft.hidden)) {
            self.draft.move_row(from, to);
        }
        if self.draft != previous {
            self.message = None;
        }
        ui.add_space(4.0);
        let mut new_range = None;
        ui.horizontal_wrapped(|ui| {
            let save = ui.add_enabled(
                self.draft != self.saved || self.unreadable,
                egui::Button::new(phrase(ui, "Save layout")),
            );
            if save.clicked() {
                match self.draft.save(&self.path) {
                    Ok(()) => {
                        new_range = (self.saved.default_range != self.draft.default_range)
                            .then_some(self.draft.default_range);
                        self.saved.clone_from(&self.draft);
                        self.unreadable = false;
                        self.message = Some("Home layout saved.");
                        if !save.clicked_by(egui::PointerButton::Primary) {
                            range.request_focus();
                        }
                    }
                    Err(_) => self.message = Some("Could not save the Home layout. Try again."),
                }
            }
            if ui.button(phrase(ui, "Reset defaults")).clicked() {
                self.draft = Layout {
                    middle_range: self.saved.middle_range,
                    date_tabs: self.saved.date_tabs.clone(),
                    show_live_rate: self.saved.show_live_rate,
                    rate_unit: self.saved.rate_unit,
                    ..Layout::default()
                };
                self.message = None;
            }
        });
        if let Some(message) = self.message.or(self
            .unreadable
            .then_some("Home settings could not be read. Save a layout to replace them."))
        {
            note(ui, message);
        }
        new_range
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn home_row_counts_clamp_without_resetting_the_layout() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("home-layout.json");
        let mut value = (Layout {
            show_live_rate: true,
            ..Layout::default()
        })
        .to_file()
        .unwrap();
        value["modelRows"] = serde_json::json!(75);
        value["sessionRows"] = serde_json::json!(-1);
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let settings = Settings::open(root.path());
        assert_eq!(settings.model_row_count(), usize::from(HOME_MAX_ROWS));
        assert_eq!(settings.session_row_count(), 1);
        assert!(settings.show_live_rate());
    }

    #[test]
    fn a_choice_from_a_newer_version_keeps_the_rest_of_the_layout() {
        let layout = Layout {
            session_rows: 7,
            ..Layout::default()
        };
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("home-layout.json");
        layout.save(&path).unwrap();
        let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for name in [
            "defaultRange",
            "middleRange",
            "rateUnit",
            "limitDisplay",
            "activeDaysRange",
            "heatmapMetric",
        ] {
            assert!(!saved[name].is_null(), "{name}");
            saved[name] = json!("somethingNew");
        }
        fs::write(&path, saved.to_string()).unwrap();
        assert_eq!(Layout::read(&path).unwrap(), layout);
    }

    #[test]
    fn the_rate_unit_is_saved_apart_from_the_unsaved_layout() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path());
        assert_eq!(settings.rate_unit(), RateUnit::TokensPerSecond);
        settings.draft.hidden[0] = true;
        settings.switch_rate_unit();
        assert!(settings.draft.hidden[0] && !settings.saved.hidden[0]);
        let mut settings = Settings::open(root.path());
        assert_eq!(settings.rate_unit(), RateUnit::TokensPerMinute);
        let path = root.path().join("home-layout.json");
        let saved = fs::read_to_string(&path).unwrap();
        assert!(saved.contains(r#""rateUnit":"tokensPerMinute""#));

        // A unit that can't be saved isn't shown either.
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        settings.switch_rate_unit();
        assert_eq!(settings.rate_unit(), RateUnit::TokensPerMinute);
        assert!(settings.live_rate_save_failed);
    }

    #[test]
    fn middle_date_tab_setting_preserves_other_selections_and_unsaved_layout() {
        use Period::*;
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path());
        settings.draft.default_range = AllTime;
        for (selected, choice, expected) in [
            (Today, Yesterday, Today),
            (AllTime, Last7, AllTime),
            (Month, Last7, Last7),
            (Last7, Week, Week),
        ] {
            let mut selected = selected;
            settings.set_middle_date_tab(choice, &mut selected).unwrap();
            assert_eq!(selected, expected);
            assert_eq!(Settings::open(root.path()).middle_range(), choice);
        }
        assert_eq!(settings.draft.default_range, AllTime);
        assert_eq!(Settings::open(root.path()).default_range(), Today);

        let path = root.path().join("home-layout.json");
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let mut selected = Week;
        assert!(settings.set_middle_date_tab(Last30, &mut selected).is_err());
        assert_eq!(settings.middle_range(), Week);
        assert_eq!(selected, Week);
    }

    #[test]
    fn date_tabs_keep_layout_drafts_and_restore_the_remembered_range() {
        use Period::*;
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path());
        settings.remember_middle_range(Last30).unwrap();
        settings.draft.show_live_rate = true;

        let mut selected = Today;
        let order = vec![Week, Last30, AllTime, Last7, Month, Yesterday];
        settings
            .save_date_tabs(order.clone(), &mut selected)
            .unwrap();
        assert_eq!(selected, Week);
        assert_eq!(settings.default_range(), Week);
        assert_eq!(settings.middle_range(), Last30);
        assert!(settings.draft.show_live_rate);
        assert!(!settings.saved.show_live_rate);

        let mut reopened = Settings::open(root.path());
        assert_eq!(reopened.date_tabs(), order);
        assert_eq!(reopened.default_range(), Week);
        let path = root.path().join("home-layout.json");
        let backup = root.path().join("backup.json");
        fs::rename(&path, &backup).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(reopened.save_date_tabs(Vec::new(), &mut selected).is_err());
        assert_eq!(reopened.date_tabs(), order);
        assert_eq!(selected, Week);
        fs::remove_dir(&path).unwrap();
        fs::rename(&backup, &path).unwrap();

        let without_day = vec![AllTime, Last30, Week];
        reopened
            .save_date_tabs(without_day.clone(), &mut selected)
            .unwrap();
        assert_eq!(selected, Week);
        assert_eq!(reopened.default_range(), AllTime);
        reopened
            .save_date_tabs(vec![AllTime, Last30, Last7], &mut selected)
            .unwrap();
        assert_eq!(selected, AllTime);
        selected = Last7;
        reopened.save_date_tabs(Vec::new(), &mut selected).unwrap();
        assert_eq!(selected, Last30);
        assert_eq!(reopened.default_range(), Today);
        assert!(Settings::open(root.path()).date_tabs().is_empty());
    }

    #[test]
    fn invalid_or_future_date_tabs_keep_other_home_preferences() {
        use Period::*;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("home-layout.json");
        for (tabs, expected) in [
            (serde_json::json!(["week", null, "later", "week"]), &[][..]),
            (serde_json::json!({"week": true}), &[][..]),
            (
                serde_json::json!(["today", {"week": null}, "allTime"]),
                &[][..],
            ),
            (
                serde_json::json!([
                    "last7",
                    "week",
                    "last7",
                    "today",
                    "last30",
                    "allTime",
                    "month",
                    "yesterday"
                ]),
                &[Last7, Week, Today, Last30, AllTime, Month][..],
            ),
            (
                serde_json::json!(["today", "last30", "allTime"]),
                &[Today, Last30, AllTime][..],
            ),
        ] {
            let mut layout = (Layout {
                show_live_rate: true,
                middle_range: Last30,
                ..Layout::default()
            })
            .to_file()
            .unwrap();
            layout["dateTabs"] = tabs;
            fs::write(&path, serde_json::to_vec(&layout).unwrap()).unwrap();
            let settings = Settings::open(root.path());
            assert!(!settings.unreadable);
            assert!(settings.show_live_rate());
            assert_eq!(settings.middle_range(), Last30);
            assert_eq!(settings.date_tabs(), expected);
        }
    }

    #[test]
    fn home_quota_rounds_remaining_and_keeps_short_reset_labels() {
        let now = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let window = serde_json::from_value(serde_json::json!({
            "used_percent": 35.5,
            "window_minutes": 300,
            "resets_at": now.timestamp() + 8_099,
        }))
        .unwrap();
        let used = LimitRow::new(window, true, now);
        assert_eq!(
            (used.reading.as_str(), used.remaining_percent),
            ("36%", 64.5)
        );
        let row = LimitRow::new(window, false, now);
        assert_eq!(used.pace.unwrap(), 1.0 - row.pace.unwrap());
        assert_eq!(row.name, "Session");
        assert_eq!(row.reading, "65%");
        assert_eq!(row.reset, "2h 15m");
        assert_eq!(limit_countdown(TimeDelta::seconds(12)), "<1m");
        assert_eq!(limit_countdown(TimeDelta::seconds(31)), "1m");
        assert_eq!(limit_countdown(TimeDelta::days(2)), "2d 0h");
    }

    #[test]
    fn home_limit_display_keeps_readings_in_all_three_modes() {
        fn draw(display: LimitDisplay) -> (Vec<(String, egui::Rect)>, Vec<egui::Rect>) {
            let now = Utc::now();
            let rows = [
                Some(LimitRow::from_window(
                    10080,
                    0.0,
                    Some(now + TimeDelta::days(5)),
                    false,
                    now,
                )),
                Some(LimitRow::from_window(300, 20.0, None, false, now)),
            ];
            let font = egui::FontId::monospace(17.0);
            let mut output = egui::Context::default().run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(240.0, 120.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let palette = Palette::workspace(ui);
                    draw_limit_rows(ui, &rows, &font, palette, |_| LimitPaint {
                        color: palette.text,
                        untouched: false,
                        display,
                        pace: None,
                    });
                },
            );
            output.textures_delta.clear();
            let mut labels = Vec::new();
            let mut meter_shapes = Vec::new();
            for drawn in output.shapes {
                match drawn.shape {
                    egui::Shape::Text(text) => {
                        labels.push((
                            text.galley.text().to_owned(),
                            text.galley.rect.translate(text.pos.to_vec2()),
                        ));
                    }
                    egui::Shape::Rect(rect) if rect.rect.height() == 4.0 => {
                        meter_shapes.push(rect.rect)
                    }
                    _ => {}
                }
            }
            (labels, meter_shapes)
        }

        let (text_labels, text_meters) = draw(LimitDisplay::Text);
        let (default_labels, inline_meters) = draw(LimitDisplay::Default);
        let (bar_labels, stacked_meters) = draw(LimitDisplay::Bars);
        assert_eq!(text_labels, default_labels);
        for labels in [&text_labels, &bar_labels] {
            assert_eq!(
                labels
                    .iter()
                    .map(|(label, _)| label.as_str())
                    .collect::<Vec<_>>(),
                ["Weekly", "5d 0h", "100%", "Session", "80%"]
            );
            assert!(labels.windows(2).all(|labels| {
                let (_, left) = labels[0];
                let (_, right) = labels[1];
                left.bottom() <= right.top() || left.right() < right.left()
            }));
        }
        assert!(text_meters.is_empty());
        assert_eq!(inline_meters.len(), 4);
        assert_eq!(stacked_meters.len(), 4);
        assert!(stacked_meters[0].top() > bar_labels[0].1.bottom());
        assert!(stacked_meters[0].width() > inline_meters[0].width());
    }

    #[test]
    fn an_empty_home_offers_its_settings_in_every_language() {
        let root = tempfile::tempdir().unwrap();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 300.0));
        for language in desktop_locale::Language::CHOICES {
            let ctx = egui::Context::default();
            desktop_locale::Settings::open(root.path(), &ctx, true).choose(language, &ctx);
            let mut opened = false;
            for key in [Some(egui::Key::Tab), Some(egui::Key::Enter)] {
                let events = key.map(|key| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    events: events.into_iter().collect(),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| opened = empty(ui));
                output.textures_delta.clear();
                for shape in output.shapes {
                    if let egui::Shape::Text(text) = shape.shape {
                        let rect = text.galley.rect.translate(text.pos.to_vec2());
                        assert!(screen.contains_rect(rect), "{language:?}");
                    }
                }
            }
            assert!(opened, "{language:?}");
        }
    }

    #[test]
    fn sessions_keep_their_place_in_older_layouts() {
        use Section::*;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("home-layout.json");
        for (order, hidden, expected) in [
            (
                r#"["summary","models","trends","activity"]"#,
                "[false,false,true,false]",
                vec![Limits, Models, Sessions, Activity],
            ),
            (
                r#"["activity","summary","trends","models"]"#,
                "[false,true,false,false]",
                vec![Limits, Sessions, Activity, Trends, Models],
            ),
            (
                r#"["trends","activity","models","summary"]"#,
                "[true,true,false,true]",
                vec![Limits, Models, Sessions],
            ),
            (
                r#"["trends","activity","models","summary"],"sessionsPosition":0,"sessionsHidden":true,"showLimits":false"#,
                "[false,true,true,false]",
                vec![Trends],
            ),
            (
                r#"["trends","activity","models","summary"],"sessionsPosition":9"#,
                "[false,true,true,false]",
                vec![Trends, Limits, Sessions],
            ),
        ] {
            let layout = format!(r#"{{"order":{order},"hidden":{hidden},"defaultRange":"today"}}"#);
            fs::write(&path, layout).unwrap();
            let settings = Settings::open(root.path());
            assert!(!settings.unreadable, "{order}");
            assert_eq!(settings.sections().collect::<Vec<_>>(), expected, "{order}");
            settings.saved.save(&path).unwrap();
            assert_eq!(Settings::open(root.path()).saved, settings.saved);
            // An older version reads exactly four sections.
            let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            for list in ["order", "hidden"] {
                assert_eq!(saved[list].as_array().unwrap().len(), 4, "{order}");
            }
        }
        fs::write(&path, r#"{"order":3,"hidden":[],"defaultRange":"today"}"#).unwrap();
        assert!(Settings::open(root.path()).unreadable);
    }

    #[test]
    fn older_profile_starts_with_defaults_and_reopens_a_saved_layout() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "token-monitor-home-test-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("home-layout.json");
        assert_eq!(Settings::open(&root).default_range(), Period::Today);
        assert_eq!(Settings::open(&root).limit_display(), LimitDisplay::Default);
        assert_eq!(
            Settings::open(&root).sections().collect::<Vec<_>>(),
            [
                Section::Limits,
                Section::Models,
                Section::Sessions,
                Section::Activity,
                Section::Trends
            ],
        );
        fs::write(
            &path,
            r#"{"order":["summary","models","trends","activity"],"hidden":[false,false,false,true],"defaultRange":"today"}"#,
        )
        .unwrap();
        let mut previous_layout = Settings::open(&root);
        assert!(!previous_layout.unreadable);
        assert!(!previous_layout.show_live_rate());
        assert!(previous_layout.show_limits());
        assert_eq!(previous_layout.limit_display(), LimitDisplay::Default);
        assert!(!previous_layout.show_exact_trend_tokens());
        assert_eq!(
            previous_layout.active_days_range(),
            ActiveDaysRange::AllTime
        );
        assert_eq!(previous_layout.middle_range(), Period::Month);
        assert_eq!(previous_layout.heatmap_metric(), Metric::Cost);
        assert_eq!(
            previous_layout.model_row_count(),
            usize::from(HOME_DEFAULT_ROWS)
        );
        assert_eq!(previous_layout.session_row_count(), HOME_DEFAULT_ROWS);
        previous_layout.draft.show_live_rate = true;
        previous_layout
            .remember_middle_range(Period::Last30)
            .unwrap();
        assert!(!Settings::open(&root).show_live_rate());
        assert!(previous_layout.draft.show_live_rate);
        assert_eq!(Settings::open(&root).default_range(), Period::Today);
        assert_eq!(Settings::open(&root).middle_range(), Period::Last30);
        let backup = root.join("home-backup.json");
        fs::rename(&path, &backup).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(previous_layout.remember_middle_range(Period::Week).is_err());
        assert_eq!(previous_layout.middle_range(), Period::Last30);
        fs::remove_dir(&path).unwrap();
        fs::rename(&backup, &path).unwrap();
        previous_layout
            .remember_middle_range(Period::Last7)
            .unwrap();
        assert_eq!(Settings::open(&root).middle_range(), Period::Last7);
        let mut draft = previous_layout.saved.clone();
        draft.move_row(4, 0);
        assert!(!draft.visible().any(|section| section == Section::Activity));
        draft.hidden[0] = false;
        draft.hidden[2] = true;
        draft.hidden[3] = true;
        draft.default_range = Period::Month;
        draft.show_live_rate = true;
        draft.show_exact_trend_tokens = true;
        draft.limit_display = LimitDisplay::Text;
        draft.active_days_range = ActiveDaysRange::Last12Months;
        draft.heatmap_metric = Metric::Tokens;
        draft.model_rows = 12;
        draft.session_rows = 32;
        draft.save(&path).unwrap();
        let reopened = Settings::open(&root);
        assert_eq!(reopened.default_range(), Period::Month);
        assert_eq!(reopened.middle_range(), Period::Last7);
        assert!(reopened.show_live_rate());
        assert!(reopened.show_exact_trend_tokens());
        assert_eq!(reopened.limit_display(), LimitDisplay::Text);
        assert_eq!(reopened.active_days_range(), ActiveDaysRange::Last12Months);
        assert_eq!(reopened.heatmap_metric(), Metric::Tokens);
        assert_eq!(reopened.model_row_count(), 12);
        assert_eq!(reopened.session_row_count(), 32);
        assert_eq!(
            reopened.sections().collect::<Vec<_>>(),
            [Section::Activity, Section::Models, Section::Limits]
        );
        Layout::default().save(&path).unwrap();
        assert_eq!(Settings::open(&root).saved, Layout::default());
        let mut layout = Layout::default().to_file().unwrap();
        layout["limitDisplay"] = serde_json::json!("future-mode");
        fs::write(&path, serde_json::to_vec(&layout).unwrap()).unwrap();
        let future = Settings::open(&root);
        assert!(!future.unreadable);
        assert_eq!(future.limit_display(), LimitDisplay::Default);
        fs::write(&path, b"{} malformed").unwrap();
        let mut malformed = Settings::open(&root);
        assert!(malformed.unreadable);
        assert!(malformed.remember_middle_range(Period::Last30).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{} malformed");
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
