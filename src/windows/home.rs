mod date_tabs;
pub(super) mod model_rows;
pub(super) mod session_rows;
pub(super) mod tool_rows;
pub(super) mod usage_lines;

use super::display_options::home_mark;
use super::limits_view::compact;
use super::{
    Period, activity_stage::Metric, atomic_file, ordered_rows, overflow_text, profile_json,
};
use crate::desktop_locale::{self, phrase};
use crate::desktop_look::rows::{
    menu_with, note, undo_choices, undo_menu, undo_number, undo_switch,
};
use crate::desktop_look::{Look, bold, icons, marks::Mark, paint};
use crate::live_rate::RateUnit;
use crate::usage::{HOME_DEFAULT_ROWS, HOME_MAX_ROWS};
use eframe::egui::{self, RichText, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io;
use std::path::{Path, PathBuf};

const FILE_LIMIT: u64 = 8 * 1024;
const MOST_LIMITS: u8 = 12;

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

pub(super) fn text_column(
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

pub(super) fn tool_mark(ui: &Ui, center: egui::Pos2, tool: crate::usage::Tool, ink: egui::Color32) {
    let color = super::Palette::workspace(ui).tool_color(tool);
    home_mark(ui, Mark::Tool(tool), center, ink, color);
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
    // 12 points on both sides.
    let size = egui::vec2(ui.available_width(), 25.0 - 2.0 * usage_lines::LINE_GAP);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let line = egui::Stroke::new(1.0, Look::of(ui).line(0.06));
    ui.painter().hline(rect.x_range(), rect.center().y, line);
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
    Tools,
    Devices,
    Subscriptions,
}

/// Every section in the order of a new profile. Usage trends and the activity calendar are one
/// section in Javis.
const ORDER: [Section; 8] = [
    Section::Limits,
    Section::Tools,
    Section::Models,
    Section::Sessions,
    Section::Devices,
    Section::Activity,
    Section::Trends,
    Section::Subscriptions,
];

/// Javis starts without Tools and Devices too.
const DEFAULT_HIDDEN: [bool; ORDER.len()] = [false, true, false, false, true, false, false, false];

/// The sections that an older version can't read, with the names their places are saved under.
/// A profile without them gets them last, in this order.
const LATER: [(Section, [&str; 2]); 3] = [
    (Section::Tools, ["toolsPosition", "toolsHidden"]),
    (Section::Devices, ["devicesPosition", "devicesHidden"]),
    (
        Section::Subscriptions,
        ["subscriptionsPosition", "subscriptionsHidden"],
    ),
];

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
            Self::Tools => "Tools",
            Self::Devices => "Devices",
            Self::Subscriptions => "Subscriptions",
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
    order: [Section; ORDER.len()],
    hidden: [bool; ORDER.len()],
    #[serde(deserialize_with = "profile_json::read_known")]
    default_range: Period,
    #[serde(
        default = "default_middle_range",
        deserialize_with = "profile_json::read_known"
    )]
    middle_range: Period,
    #[serde(default, deserialize_with = "date_tabs::deserialize_order")]
    date_tabs: Vec<Period>,
    #[serde(default, deserialize_with = "profile_json::read_known")]
    show_live_rate: bool,
    #[serde(default, deserialize_with = "profile_json::read_known")]
    rate_unit: RateUnit,
    #[serde(default, deserialize_with = "profile_json::read_known")]
    limit_display: LimitDisplay,
    #[serde(
        default = "default_limit_accounts",
        deserialize_with = "read_limit_accounts"
    )]
    limit_accounts: u8,
    #[serde(default, deserialize_with = "profile_json::read_known")]
    highlight_low_limits: bool,
    #[serde(default = "yes", deserialize_with = "read_yes")]
    limit_provider_names: bool,
    #[serde(default, deserialize_with = "profile_json::read_known")]
    show_exact_trend_tokens: bool,
    #[serde(default, deserialize_with = "profile_json::read_known")]
    active_days_range: ActiveDaysRange,
    #[serde(default, deserialize_with = "profile_json::read_known")]
    heatmap_metric: Metric,
    #[serde(default = "default_row_count", deserialize_with = "read_row_count")]
    tool_rows: u8,
    #[serde(default = "default_row_count", deserialize_with = "read_row_count")]
    model_rows: u8,
    #[serde(default = "default_row_count", deserialize_with = "read_row_count")]
    session_rows: u8,
    #[serde(default, deserialize_with = "profile_json::read_known")]
    detailed_sessions: bool,
    #[serde(default = "default_device_rows", deserialize_with = "read_device_rows")]
    device_rows: u8,
}

fn default_middle_range() -> Period {
    Period::Month
}

fn yes() -> bool {
    true
}

fn default_limit_accounts() -> u8 {
    3
}

fn default_row_count() -> u8 {
    HOME_DEFAULT_ROWS
}

fn default_device_rows() -> u8 {
    4
}

fn read_yes<'de, D: serde::Deserializer<'de>>(input: D) -> Result<bool, D::Error> {
    Ok(Value::deserialize(input)?.as_bool().unwrap_or(true))
}

fn read_limit_accounts<'de, D: serde::Deserializer<'de>>(input: D) -> Result<u8, D::Error> {
    let saved = Value::deserialize(input)?.as_u64();
    let known = saved.and_then(|count| u8::try_from(count).ok());
    Ok(known.unwrap_or(default_limit_accounts()))
}

fn read_row_count<'de, D: serde::Deserializer<'de>>(input: D) -> Result<u8, D::Error> {
    Ok(row_count(&Value::deserialize(input)?).unwrap_or(HOME_DEFAULT_ROWS))
}

fn read_device_rows<'de, D: serde::Deserializer<'de>>(input: D) -> Result<u8, D::Error> {
    Ok(row_count(&Value::deserialize(input)?).unwrap_or(default_device_rows()))
}

fn row_count(value: &Value) -> Option<u8> {
    let count = value.as_i64()?;
    Some(count.clamp(1, i64::from(HOME_MAX_ROWS)) as u8)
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
    let hidden = layout["sessionsHidden"] == true;
    insert(layout, place, Section::Sessions, hidden);
}

/// Adds the sections of [`LATER`] to a layout with its sessions in place.
fn place_later(layout: &mut Value) {
    // A layout nobody changed gets the places and the hidden sections of a new profile.
    let old: Vec<_> = ORDER
        .into_iter()
        .filter(|section| LATER.iter().all(|(later, _)| later != section))
        .collect();
    let shown = json!(vec![false; old.len()]);
    if layout["order"] == json!(old)
        && layout["hidden"] == shown
        && layout["showLimits"] != false
        && LATER.iter().all(|(_, [place, _])| layout[place].is_null())
    {
        layout["order"] = json!(ORDER);
        layout["hidden"] = json!(DEFAULT_HIDDEN);
        return;
    }
    let mut later = LATER.map(|(section, [place, hidden])| {
        let place = layout[place].as_u64().map_or(usize::MAX, |place| {
            usize::try_from(place).unwrap_or(usize::MAX)
        });
        (place, section, layout[hidden] == true)
    });
    later.sort_by_key(|(place, ..)| *place);
    for (place, section, hidden) in later {
        insert(layout, place, section, hidden);
    }
}

fn insert(layout: &mut Value, place: usize, section: Section, hidden: bool) {
    for (list, value) in [("order", json!(section)), ("hidden", json!(hidden))] {
        if let Some(list) = layout.get_mut(list).and_then(Value::as_array_mut) {
            list.insert(place.min(list.len()), value);
        }
    }
}

/// Takes the later sections and then the sessions out again, because an older version reads
/// exactly four sections.
fn split_later(layout: &mut Value) {
    let mut taken = Vec::new();
    for (section, names) in LATER {
        let order = layout["order"].as_array().into_iter().flatten();
        let section = json!(section);
        taken.push((order.into_iter().position(|row| *row == section), names));
    }
    // From the last to the first, so the places of the others still hold.
    taken.sort_by_key(|(place, _)| std::cmp::Reverse(*place));
    let sessions = json!(Section::Sessions);
    for (place, names) in taken {
        split(layout, place, names);
    }
    let order = layout["order"].as_array().into_iter().flatten();
    let place = order.into_iter().position(|section| *section == sessions);
    split(layout, place, ["sessionsPosition", "sessionsHidden"]);
}

fn split(layout: &mut Value, place: Option<usize>, names: [&str; 2]) {
    let Some(place) = place else {
        return;
    };
    let mut take = |list: &str| {
        let list = layout[list].as_array_mut();
        list.map(|list| list.remove(place)).unwrap_or_default()
    };
    take("order");
    layout[names[1]] = take("hidden");
    layout[names[0]] = place.into();
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            order: ORDER,
            hidden: DEFAULT_HIDDEN,
            default_range: Period::Today,
            middle_range: default_middle_range(),
            date_tabs: Vec::new(),
            show_live_rate: false,
            rate_unit: RateUnit::default(),
            limit_display: LimitDisplay::default(),
            limit_accounts: default_limit_accounts(),
            highlight_low_limits: false,
            limit_provider_names: true,
            show_exact_trend_tokens: false,
            active_days_range: ActiveDaysRange::default(),
            heatmap_metric: Metric::default(),
            tool_rows: HOME_DEFAULT_ROWS,
            model_rows: HOME_DEFAULT_ROWS,
            session_rows: HOME_DEFAULT_ROWS,
            detailed_sessions: false,
            device_rows: default_device_rows(),
        }
    }
}

impl Layout {
    fn read(path: &Path) -> io::Result<Self> {
        let mut saved: Value = profile_json::read_limited(path, FILE_LIMIT)?;
        let limits = saved["showLimits"] != false;
        place_sessions(&mut saved);
        place_later(&mut saved);
        let mut layout: Self = serde_json::from_value(saved)?;
        if !ORDER.iter().all(|section| layout.order.contains(section))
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
        split_later(&mut layout);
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
            let mut period = saved;
            let title = |period: Period| language.text(period.title());
            let (all, first) = (Period::MIDDLE, default_middle_range());
            let label = "Default middle date tab";
            if undo_menu(ui, label, &mut period, all, title, first) {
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

    pub(super) fn shows(&self, wanted: Section) -> bool {
        self.sections().any(|section| section == wanted)
    }

    pub(super) fn show_limits(&self) -> bool {
        self.shows(Section::Limits)
    }

    /// `ordered` keeps the order the user gave the providers.
    pub(super) fn limit_options(&self, ordered: bool) -> compact::Options {
        compact::Options {
            display: self.saved.limit_display,
            highlight: self.saved.highlight_low_limits,
            most: self.saved.limit_accounts.clamp(1, MOST_LIMITS).into(),
            names: self.saved.limit_provider_names,
            ordered,
            dashboard: false,
        }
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

    /// Returns whether the default range changed.
    fn save_draft(&mut self) -> io::Result<bool> {
        let write = || self.draft.save(&self.path);
        let saved = profile_json::save_with(&self.path, &mut self.unreadable, Layout::read, write)?;
        let (loaded, message) = saved.outcome();
        if let Some(loaded) = loaded {
            self.draft = loaded;
        }
        let range_changed = self.saved.default_range != self.draft.default_range;
        self.saved.clone_from(&self.draft);
        self.message = message.or(Some("Home layout saved."));
        Ok(range_changed)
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

    pub(super) fn detailed_sessions(&self) -> bool {
        self.saved.detailed_sessions
    }

    pub(super) fn tool_row_count(&self) -> usize {
        usize::from(self.saved.tool_rows)
    }

    pub(super) fn device_row_count(&self) -> usize {
        usize::from(self.saved.device_rows)
    }

    /// The live rate switch, which Appearance shows with the other usage settings.
    pub(super) fn live_rate_setting(&mut self, ui: &mut Ui) {
        let mut show_live_rate = self.saved.show_live_rate;
        undo_switch(ui, "Show live token rate", &mut show_live_rate, false);
        if show_live_rate != self.saved.show_live_rate {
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
        let first = Layout::default();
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
        let display = &mut self.draft.limit_display;
        undo_choices(ui, "Limit display", display, &modes, first.limit_display);
        let count = &mut self.draft.limit_accounts;
        let most = 1..=MOST_LIMITS;
        undo_number(ui, "Accounts shown", count, most, first.limit_accounts);
        let highlight = &mut self.draft.highlight_low_limits;
        undo_switch(
            ui,
            "Highlight low limits",
            highlight,
            first.highlight_low_limits,
        );
        let names = &mut self.draft.limit_provider_names;
        let label = "Show provider names for multiple accounts";
        undo_switch(ui, label, names, first.limit_provider_names);
        undo_choices(
            ui,
            "Trend tooltip tokens",
            &mut self.draft.show_exact_trend_tokens,
            &[(false, "Compact"), (true, "Exact")],
            first.show_exact_trend_tokens,
        );
        let ranges = [
            (ActiveDaysRange::AllTime, "All time"),
            (ActiveDaysRange::Last12Months, "Last 12 months"),
        ];
        undo_choices(
            ui,
            "Active days range",
            &mut self.draft.active_days_range,
            &ranges,
            first.active_days_range,
        );
        let metrics = [(Metric::Cost, "Cost"), (Metric::Tokens, "Tokens")];
        undo_choices(
            ui,
            "Heatmap color",
            &mut self.draft.heatmap_metric,
            &metrics,
            first.heatmap_metric,
        );
        let draft = &mut self.draft;
        for (title, rows, first) in [
            ("Tool rows", &mut draft.tool_rows, first.tool_rows),
            ("Model rows", &mut draft.model_rows, first.model_rows),
            ("Device rows", &mut draft.device_rows, first.device_rows),
            ("Session rows", &mut draft.session_rows, first.session_rows),
        ] {
            undo_number(ui, title, rows, 1..=HOME_MAX_ROWS, first);
        }
        note(
            ui,
            "Running and waiting sessions are always shown, even beyond this count.",
        );
        undo_choices(
            ui,
            "Session display",
            &mut self.draft.detailed_sessions,
            &[(false, "Compact"), (true, "Detailed")],
            first.detailed_sessions,
        );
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
                match self.save_draft() {
                    Ok(range_changed) => {
                        new_range = range_changed.then_some(self.saved.default_range);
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
            // The sections added since then follow the ones the profile already had.
            let expected = [expected, vec![Tools, Devices, Subscriptions]].concat();
            assert_eq!(settings.sections().collect::<Vec<_>>(), expected, "{order}");
            let mut layout = settings.saved;
            layout.save(&path).unwrap();
            assert_eq!(Settings::open(root.path()).saved, layout);
            layout.move_row(7, 0);
            layout.move_row(5, 6);
            layout.hidden[0] = true;
            layout.save(&path).unwrap();
            assert_eq!(Settings::open(root.path()).saved, layout);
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
    fn an_odd_choice_falls_back_on_its_own() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("home-layout.json");
        let mut layout = Layout::default();
        layout.order.swap(0, 1);
        layout.default_range = Period::Month;
        layout.model_rows = 9;
        let plain = layout.to_file().unwrap();
        for name in [
            "detailedSessions",
            "showLiveRate",
            "highlightLowLimits",
            "limitProviderNames",
            "showExactTrendTokens",
            "limitDisplay",
            "limitAccounts",
        ] {
            for odd in [json!("yes"), json!(-1), json!(null), json!([true])] {
                let mut saved = plain.clone();
                assert!(!saved[name].is_null(), "{name}");
                saved[name] = odd;
                fs::write(&path, saved.to_string()).unwrap();
                let settings = Settings::open(root.path());
                assert!(!settings.unreadable, "{saved}");
                assert_eq!(settings.saved, layout, "{saved}");
            }
        }
    }

    #[test]
    fn a_layout_nobody_changed_hides_tools_and_devices_like_a_new_profile() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("home-layout.json");
        let write = |changes: Value| {
            let mut layout = json!({
                "order": ["summary", "models", "activity", "trends"],
                "hidden": [false, false, false, false],
                "sessionsPosition": 2,
                "sessionsHidden": false,
                "showLimits": true,
                "defaultRange": "month",
            });
            for (key, value) in changes.as_object().unwrap() {
                layout[key] = value.clone();
            }
            fs::write(&path, layout.to_string()).unwrap();
            Settings::open(root.path()).saved
        };
        let untouched = write(json!({}));
        assert_eq!(untouched.default_range, Period::Month);
        assert_eq!((untouched.order, untouched.hidden), (ORDER, DEFAULT_HIDDEN));
        assert_eq!((untouched.tool_rows, untouched.device_rows), (5, 4));
        let last = [Section::Tools, Section::Devices, Section::Subscriptions];
        for changes in [
            json!({"hidden": [false, true, false, false]}),
            json!({"showLimits": false}),
            json!({"sessionsPosition": 0}),
        ] {
            let layout = write(changes.clone());
            assert_eq!(layout.order[5..], last, "{changes}");
            assert_eq!(layout.hidden[5..], [false; 3], "{changes}");
        }
        let counts = write(json!({"toolRows": 90, "deviceRows": 0}));
        assert_eq!((counts.tool_rows, counts.device_rows), (HOME_MAX_ROWS, 1));
        let counts = write(json!({"toolRows": "many", "deviceRows": null}));
        assert_eq!((counts.tool_rows, counts.device_rows), (5, 4));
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
        assert_eq!(
            Settings::open(&root).limit_options(false).display,
            LimitDisplay::Default
        );
        assert_eq!(
            Settings::open(&root).sections().collect::<Vec<_>>(),
            [
                Section::Limits,
                Section::Models,
                Section::Sessions,
                Section::Activity,
                Section::Trends,
                Section::Subscriptions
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
        assert_eq!(
            previous_layout.limit_options(false).display,
            LimitDisplay::Default
        );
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
        draft.detailed_sessions = true;
        draft.save(&path).unwrap();
        let reopened = Settings::open(&root);
        assert_eq!(reopened.default_range(), Period::Month);
        assert_eq!(reopened.middle_range(), Period::Last7);
        assert!(reopened.show_live_rate());
        assert!(reopened.show_exact_trend_tokens());
        assert_eq!(reopened.limit_options(false).display, LimitDisplay::Text);
        assert_eq!(reopened.active_days_range(), ActiveDaysRange::Last12Months);
        assert_eq!(reopened.heatmap_metric(), Metric::Tokens);
        assert_eq!(reopened.model_row_count(), 12);
        assert_eq!(reopened.session_row_count(), 32);
        assert!(reopened.detailed_sessions());
        assert_eq!(
            reopened.sections().collect::<Vec<_>>(),
            [
                Section::Activity,
                Section::Models,
                Section::Limits,
                Section::Tools,
                Section::Devices,
                Section::Subscriptions
            ]
        );
        Layout::default().save(&path).unwrap();
        assert_eq!(Settings::open(&root).saved, Layout::default());
        let mut layout = Layout::default().to_file().unwrap();
        layout["limitDisplay"] = serde_json::json!("future-mode");
        fs::write(&path, serde_json::to_vec(&layout).unwrap()).unwrap();
        let future = Settings::open(&root);
        assert!(!future.unreadable);
        assert_eq!(future.limit_options(false).display, LimitDisplay::Default);
        fs::write(&path, b"{} malformed").unwrap();
        let mut malformed = Settings::open(&root);
        assert!(malformed.unreadable);
        assert!(malformed.remember_middle_range(Period::Last30).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{} malformed");
        malformed.draft.model_rows = 9;
        assert!(!malformed.save_draft().unwrap());
        let kept = path.with_extension("unreadable-1.json");
        assert_eq!(fs::read(&kept).unwrap(), b"{} malformed");
        assert_eq!(Settings::open(&root).saved, malformed.draft);
        fs::remove_file(kept).unwrap();
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
