//! What keeps this computer busy: the processes, one of them in detail, and the device itself.

use super::charts::{self, Chart, Line};
use super::facts::{Adapter, Device, Facts, Identity, Sensors, display_name};
use super::{
    Metric, amount, available, clock, cut, focus_ring, option, put, second_ink, size, track,
};
use crate::desktop_locale::{language, phrase};
use crate::desktop_look::{Look, bold_font, bordered, font, icons, marks};
use crate::system_monitor::service::State;
use crate::system_monitor::{Field, Process, Reading};
use crate::usage::Tool;
use eframe::egui::{
    self, Align2, Color32, Pos2, Rect, Response, Role, ScrollArea, Sense, Shape, Stroke,
    TextureHandle, TextureOptions, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Instant;

const FIELDS: [Field; 5] = [
    Field::Cpu,
    Field::Gpu,
    Field::Ram,
    Field::Read,
    Field::Written,
];
/// Fifteen minutes at the pace of the lists.
const MOST_SAMPLES: usize = 320;
const PAGE: usize = 12;
const ROW: f32 = 40.0;
const PADDING: f32 = 19.0;

fn field_metric(field: Field) -> Metric {
    match field {
        Field::Cpu => Metric::Cpu,
        Field::Gpu => Metric::Gpu,
        Field::Ram => Metric::Memory,
        _ => Metric::Disk,
    }
}

fn field_ink(field: Field, dark: bool) -> Color32 {
    if field == Field::Written {
        second_ink(dark)
    } else {
        field_metric(field).ink(dark)
    }
}

/// Windows counts what processes read and write, whether it comes from a disk or not.
fn field_name(ui: &Ui, field: Field) -> &'static str {
    let name = match field {
        Field::Cpu => "CPU",
        Field::Gpu => "GPU",
        Field::Ram => "RAM",
        Field::Read if cfg!(windows) => "I/O read",
        Field::Read => "Read",
        _ if cfg!(windows) => "I/O write",
        _ => "Write",
    };
    phrase(ui, name)
}

/// A small share keeps a digit after the point.
fn share(field: Field, value: Option<f64>) -> String {
    match value {
        Some(value) if matches!(field, Field::Cpu | Field::Gpu) && value > 0.0 && value < 10.0 => {
            format!("{value:.1}%")
        }
        value => amount(field, value, false),
    }
}

/// A process, or an app with its processes.
#[derive(Clone)]
struct Row {
    id: Identity,
    name: Arc<str>,
    values: [Option<f64>; 5],
    /// The places of its processes in the list. A single process has none.
    members: Vec<usize>,
}

impl Row {
    fn of(process: &Process) -> Self {
        Self {
            id: Identity::of(process),
            name: display_name(process).into(),
            values: FIELDS.map(|field| process.get(field)),
            members: Vec::new(),
        }
    }

    fn get(&self, field: Field) -> Option<f64> {
        let at = FIELDS.iter().position(|known| *known == field)?;
        self.values[at]
    }

    fn found(&self, query: &str) -> bool {
        self.name.to_lowercase().contains(query) || self.id.pid.to_string().contains(query)
    }
}

/// The first sample of a process among all, and its figures since then.
type Track = (usize, VecDeque<[f32; 5]>);

/// What each process and each app did before.
#[derive(Default)]
struct Past {
    times: VecDeque<i64>,
    /// How many samples there ever were.
    count: usize,
    tracks: HashMap<(bool, Identity), Track>,
}

impl Past {
    fn record(&mut self, at: i64, processes: &[Row], apps: &[Row]) {
        if self.times.len() == MOST_SAMPLES {
            self.times.pop_front();
        }
        self.times.push_back(at);
        let mut before = std::mem::take(&mut self.tracks);
        for (grouped, rows) in [(false, processes), (true, apps)] {
            for row in rows {
                let key = (grouped, row.id);
                let mut track = before
                    .remove(&key)
                    .unwrap_or_else(|| (self.count, VecDeque::new()));
                if track.1.len() == MOST_SAMPLES {
                    track.1.pop_front();
                }
                let values = row
                    .values
                    .map(|value| value.map_or(f32::NAN, |value| value as f32));
                track.1.push_back(values);
                self.tracks.insert(key, track);
            }
        }
        self.count += 1;
    }

    /// The samples of one field since a time. A missing one is there as well.
    fn points(&self, grouped: bool, id: Identity, field: Field, since: i64) -> Vec<(i64, f64)> {
        let Some((_, track)) = self.tracks.get(&(grouped, id)) else {
            return Vec::new();
        };
        let column = FIELDS.iter().position(|known| *known == field).unwrap_or(0);
        let times = self.times.iter().rev().zip(track.iter().rev());
        let mut points: Vec<_> = times
            .take_while(|(at, _)| **at >= since)
            .map(|(at, values)| (*at, f64::from(values[column])))
            .collect();
        points.reverse();
        points
    }
}

pub(super) struct Panel {
    facts: Facts,
    pub metric: Metric,
    /// The chart of `metric` stands in the place of the device.
    pub whole: bool,
    sort: Field,
    /// What the chart of a process shows.
    field: Field,
    grouped: bool,
    selected: Option<Identity>,
    child: Option<Identity>,
    query: String,
    limit: usize,
    /// The newest list, and the one that is drawn.
    list: (u64, Arc<[Process]>, i64),
    drawn: u64,
    processes: Vec<Row>,
    apps: Vec<Row>,
    /// Whether the system tells what processes do on the graphics card.
    graphics: bool,
    past: Past,
    icons: HashMap<Identity, TextureHandle>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            facts: Facts::default(),
            metric: Metric::Cpu,
            whole: false,
            sort: Field::Cpu,
            field: Field::Cpu,
            grouped: true,
            selected: None,
            child: None,
            query: String::new(),
            limit: PAGE,
            list: (0, Arc::default(), 0),
            drawn: 0,
            processes: Vec::new(),
            apps: Vec::new(),
            graphics: false,
            past: Past::default(),
            icons: HashMap::new(),
        }
    }
}

impl Panel {
    pub(super) fn reset(&mut self) {
        let facts = std::mem::take(&mut self.facts);
        *self = Self {
            facts,
            metric: self.metric,
            ..Self::default()
        };
    }

    pub(super) fn show_metric(&mut self, metric: Metric) {
        (self.selected, self.child) = (None, None);
        (self.metric, self.whole) = (metric, true);
    }

    pub(super) fn sensors(&self) -> Option<&Sensors> {
        self.facts.sensors.as_ref()
    }

    /// Takes a new list of the processes.
    pub(super) fn follow(&mut self, state: &State) {
        if state.revision != self.list.0 && !state.processes.is_empty() {
            let at = state.local().map_or(0, |reading| reading.at);
            self.list = (state.revision, Arc::clone(&state.processes), at);
        }
    }

    /// Puts the list together once it is known which app each process belongs to.
    fn build(&mut self) {
        let Some(table) = self
            .facts
            .table
            .clone()
            .filter(|table| table.revision == self.list.0 && table.revision != self.drawn)
        else {
            return;
        };
        self.drawn = table.revision;
        self.processes = table.processes.iter().map(Row::of).collect();
        let mut places = HashMap::<u32, usize>::new();
        let mut apps: Vec<Row> = Vec::new();
        for (index, app) in table.apps.iter().enumerate() {
            let place = *places.entry(app.root).or_insert_with(|| {
                let root = table
                    .processes
                    .iter()
                    .find(|process| process.pid == app.root);
                let root = root.unwrap_or(&table.processes[index]);
                apps.push(Row {
                    id: Identity::of(root),
                    name: Arc::clone(&app.name),
                    values: [None; 5],
                    members: Vec::new(),
                });
                apps.len() - 1
            });
            let row = &mut apps[place];
            row.members.push(index);
            for (sum, value) in row.values.iter_mut().zip(self.processes[index].values) {
                if let Some(value) = value {
                    *sum = Some(sum.unwrap_or_default() + value);
                }
            }
        }
        for app in &mut apps {
            // Two processes on one card can't keep it busier than it can be.
            app.values[1] = app.values[1].map(|busy| busy.min(100.0));
        }
        self.graphics = self.processes.iter().any(|row| row.values[1].is_some());
        if !self.graphics && self.sort == Field::Gpu {
            (self.sort, self.field) = (Field::Cpu, Field::Cpu);
        }
        self.past.record(self.list.2, &self.processes, &apps);
        self.apps = apps;
        let known: HashSet<_> = self.processes.iter().map(|row| row.id).collect();
        self.icons.retain(|id, _| known.contains(id));
    }

    fn columns(&self) -> impl Iterator<Item = Field> + use<> {
        let graphics = self.graphics;
        FIELDS
            .into_iter()
            .filter(move |field| *field != Field::Gpu || graphics)
    }

    pub(super) fn show(&mut self, ui: &mut Ui, chart: &Chart, reading: &Reading) {
        self.facts.follow();
        self.build();
        let window = ui.ctx().viewport_rect();
        let width = ui.available_width();
        const GAP: f32 = 14.0;
        let (left, right) = if window.width() > 980.0 {
            let height = (window.height() * 0.56).clamp(438.0, 600.0);
            let (_, rect) = ui.allocate_space(vec2(width, height));
            let share = ((width - GAP) * 1.48 / 2.48)
                .max(535.0)
                .min(width - GAP - 365.0);
            let (left, right) = rect.split_left_right_at_x(rect.left() + share);
            (left, right.with_min_x(right.left() + GAP))
        } else {
            let (_, first) = ui.allocate_space(vec2(width, 410.0));
            ui.add_space(GAP);
            let (_, second) = ui.allocate_space(vec2(width, 410.0));
            (first, second)
        };
        let shown = self.table(ui, left);
        let list = if self.grouped {
            &self.apps
        } else {
            &self.processes
        };
        let selected = self.selected.filter(|_| !self.whole);
        let active = selected.and_then(|id| list.iter().find(|row| row.id == id).cloned());
        if self.selected.is_some() && active.is_none() && !self.whole {
            (self.selected, self.child) = (None, None);
        }
        if self.whole {
            if whole(
                ui,
                right,
                self.metric,
                chart,
                reading,
                Some(phrase(ui, "Device information")),
            ) {
                self.whole = false;
            }
        } else if let Some(row) = &active {
            self.inspect(ui, right, row, chart, reading);
        } else {
            self.device(ui, right, reading);
        }
        let missing = shown.into_iter().filter_map(|id| {
            let mut processes = self.list.1.iter();
            processes
                .find(|process| Identity::of(process) == id)
                .cloned()
        });
        let missing: Vec<_> = missing.collect();
        let list = (self.list.0 > 0).then_some((self.list.0, &self.list.1));
        let device = !self.whole && active.is_none();
        self.facts
            .ask(ui.ctx(), list, missing.into_iter(), [chart.moves, device]);
    }

    /// The icon of a process, or a letter. Returns whether it still has to be looked for.
    fn icon(&mut self, ui: &Ui, rect: Rect, id: Identity, name: &str) -> bool {
        if let Some(Some(image)) = self.facts.icon(id)
            && !self.icons.contains_key(&id)
        {
            let options = TextureOptions::LINEAR;
            let texture = ui.ctx().load_texture("process", image.clone(), options);
            self.icons.insert(id, texture);
        }
        if let Some(texture) = self.icons.get(&id) {
            egui::Image::new((texture.id(), rect.size()))
                .corner_radius(5)
                .paint_at(ui, rect);
            return false;
        }
        fallback_icon(ui, rect, name);
        self.facts.icon(id).is_none()
    }

    /// Draws the list. Returns the rows whose icon isn't known.
    fn table(&mut self, ui: &mut Ui, rect: Rect) -> Vec<Identity> {
        let look = Look::of(ui);
        let dark = ui.visuals().dark_mode;
        panel(ui, rect);
        let inner = rect.shrink(PADDING);
        let query = self.query.trim().to_lowercase();
        let list = if self.grouped {
            &self.apps
        } else {
            &self.processes
        };
        let mut found: Vec<Row> = list
            .iter()
            .filter(|row| {
                let mut members = row.members.iter().map(|&index| &self.processes[index]);
                query.is_empty() || row.found(&query) || members.any(|row| row.found(&query))
            })
            .cloned()
            .collect();
        let sort = self.sort;
        found.sort_by(|a, b| {
            let value = |row: &Row| row.get(sort).unwrap_or(-1.0);
            let order = value(b).total_cmp(&value(a));
            order.then(a.id.pid.cmp(&b.id.pid))
        });
        // The heading, the search and the switch between apps and processes.
        let middle = inner.top() + 15.0;
        let title = cut(
            ui,
            phrase(ui, "Processes"),
            bold_font(ui, 13.0),
            look.text,
            200.0,
        );
        let title = put(ui, pos2(inner.left(), middle), Align2::LEFT_CENTER, title);
        let count = found.len().to_string();
        let count = cut(ui, &count, font(ui, 12.0), look.readable(), 100.0);
        put(
            ui,
            pos2(title.right() + 10.0, middle),
            Align2::LEFT_CENTER,
            count,
        );
        let words = phrase(ui, "Group by app");
        let galley = cut(ui, words, font(ui, 12.0), look.text, 220.0);
        let size = galley.size() + vec2(20.0, 12.0);
        let place = Align2::RIGHT_CENTER.anchor_size(pos2(inner.right(), middle), size);
        let group = ui.interact(place, ui.scope_id().with("group"), Sense::click());
        let on = self.grouped;
        group.widget_info(|| WidgetInfo::selected(Role::Button, true, on, words));
        if on || group.hovered() {
            ui.painter().rect_filled(place, 7, look.line(0.1));
        }
        focus_ring(ui, &group, place, 7);
        put(ui, place.center(), Align2::CENTER_CENTER, galley);
        if group.clicked() {
            self.grouped = !self.grouped;
            (self.selected, self.child, self.whole) = (None, None, false);
            self.limit = PAGE;
        }
        let width = 180.0_f32.min(inner.width() * 0.45);
        let right = place.left() - 10.0;
        let field = Rect::from_min_max(
            pos2(right - width, middle - 15.0),
            pos2(right, middle + 15.0),
        );
        self.search(ui, field);

        // The names of the columns, by which the list can be sorted.
        let shares: &[f32] = if self.graphics {
            &[0.10, 0.10, 0.15, 0.14, 0.14]
        } else {
            &[0.12, 0.17, 0.16, 0.16]
        };
        let line = Rect::from_min_size(
            pos2(inner.left(), inner.top() + 43.0),
            vec2(inner.width(), 28.0),
        );
        let columns = |line: Rect| -> Vec<Rect> {
            let line = line.shrink2(vec2(6.0, 0.0));
            let mut right = line.right();
            let mut places: Vec<_> = shares
                .iter()
                .rev()
                .map(|share| {
                    let left = right - line.width() * share;
                    let place = Rect::from_x_y_ranges(left..=right, line.y_range());
                    right = left - 2.0;
                    place
                })
                .collect();
            places.push(line.with_max_x(right));
            places.reverse();
            places
        };
        let places = columns(line);
        let name = phrase(ui, if self.grouped { "App" } else { "Processes" });
        let name = cut(ui, name, font(ui, 12.0), look.text, places[0].width());
        put(ui, places[0].left_center(), Align2::LEFT_CENTER, name);
        let fields: Vec<_> = self.columns().collect();
        for (field, place) in fields.iter().zip(&places[1..]) {
            let sorted = *field == self.sort;
            let name = field_name(ui, *field);
            let id = ui.scope_id().with(("sort", field));
            let pressed = ui.interact(*place, id, Sense::click());
            pressed.widget_info(|| WidgetInfo::selected(Role::Button, true, sorted, name));
            let ink = match (sorted, pressed.hovered()) {
                (_, true) => look.text,
                (true, _) => field_ink(*field, dark),
                _ => look.readable(),
            };
            let words = format!("{name}{}", if sorted { " ↓" } else { "" });
            let words = cut(ui, &words, font(ui, 12.0), ink, place.width());
            put(
                ui,
                place.right_center() - vec2(4.0, 0.0),
                Align2::RIGHT_CENTER,
                words,
            );
            focus_ring(ui, &pressed, *place, 4);
            let pressed = match (*field, cfg!(windows)) {
                (Field::Cpu, true) => {
                    pressed.on_hover_text(phrase(ui, "100% = all logical processors"))
                }
                (Field::Cpu, false) => pressed.on_hover_text("1 CPU = 100%"),
                (Field::Read | Field::Written, true) => pressed.on_hover_text(phrase(ui, IO_NOTE)),
                _ => pressed,
            };
            if pressed.clicked() {
                (self.sort, self.field, self.whole) = (*field, *field, false);
            }
        }

        let top = line.bottom() + 12.0;
        let room = ((inner.bottom() - top) / ROW).floor().max(1.0) * ROW;
        let area = Rect::from_min_size(pos2(inner.left(), top), vec2(inner.width(), room));
        let mut unknown = Vec::new();
        if found.is_empty() {
            let words = if query.is_empty() {
                "Waiting for readings"
            } else {
                "No matching processes"
            };
            let words = cut(
                ui,
                phrase(ui, words),
                font(ui, 12.0),
                look.readable(),
                area.width(),
            );
            put(ui, area.min, Align2::LEFT_TOP, words);
            return unknown;
        }
        let largest = found[0].get(self.sort).unwrap_or_default();
        let more = found.len() > self.limit;
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ScrollArea::vertical()
                .id_salt("processes")
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    for row in found.iter().take(self.limit) {
                        let (_, place) = ui.allocate_space(vec2(ui.available_width(), ROW));
                        if !ui.is_rect_visible(place) {
                            continue;
                        }
                        let places = columns(place);
                        if self.row(ui, place, &places, row, &fields, largest) {
                            unknown.push(row.id);
                        }
                    }
                    if more {
                        let (_, place) = ui.allocate_space(vec2(ui.available_width(), ROW));
                        let words = format!("+ {}", phrase(ui, "Show more"));
                        if option(ui, &mut place.left_center(), "more", &words).clicked() {
                            self.limit += PAGE;
                        }
                    }
                });
        });
        unknown
    }

    fn search(&mut self, ui: &mut Ui, rect: Rect) {
        let look = Look::of(ui);
        let hint = phrase(ui, "Name or PID");
        let id = ui.scope_id().with("search");
        let focused = ui.memory(|memory| memory.has_focus(id));
        let line = if focused { look.accent } else { look.line(0.1) };
        bordered(
            ui.painter(),
            rect,
            8,
            look.overlay(0.04),
            Stroke::new(1.0, line),
        );
        let edit = egui::TextEdit::singleline(&mut self.query)
            .id(id)
            .frame(egui::Frame::NONE)
            .font(font(ui, 13.0))
            .hint_text(
                egui::RichText::new(hint)
                    .font(font(ui, 13.0))
                    .color(look.readable()),
            )
            .margin(egui::Margin::ZERO)
            .align(egui::Align2::LEFT_CENTER);
        let inner = rect.shrink2(vec2(10.0, 4.0));
        let changed = ui.put(inner, edit);
        changed.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, hint));
        if changed.changed() {
            self.limit = PAGE;
        }
    }

    /// One line of the list. Returns whether its icon isn't known.
    fn row(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        places: &[Rect],
        row: &Row,
        fields: &[Field],
        largest: f64,
    ) -> bool {
        let look = Look::of(ui);
        let rank = field_ink(self.sort, ui.visuals().dark_mode);
        let on = self.selected == Some(row.id) && !self.whole;
        let pressed = ui.interact(rect, ui.scope_id().with(row.id), Sense::click());
        let name = format!("{} · PID {}", row.name, row.id.pid);
        pressed.widget_info(|| WidgetInfo::selected(Role::Button, true, on, &name));
        if on {
            ui.painter().rect_filled(rect, 7, look.tint(rank, 0.11));
        } else if pressed.hovered() {
            ui.painter().rect_filled(rect, 7, look.overlay(0.04));
        }
        focus_ring(ui, &pressed, rect, 7);
        let mark = Rect::from_center_size(
            pos2(places[0].left() + 10.0, rect.center().y),
            Vec2::splat(20.0),
        );
        let unknown = self.icon(ui, mark, row.id, &row.name);
        // How many processes it has, or the number of the only one.
        let note = if !self.grouped {
            row.id.pid.to_string()
        } else if row.members.len() > 1 {
            format!("×{}", row.members.len())
        } else {
            String::new()
        };
        let note = cut(ui, &note, font(ui, 10.0), look.readable(), 80.0);
        let left = mark.right() + 8.0;
        let room = places[0].right() - left - note.size().x - 8.0;
        let words = cut(ui, &row.name, font(ui, 12.0), look.text, room);
        let words = put(ui, pos2(left, rect.center().y), Align2::LEFT_CENTER, words);
        put(
            ui,
            pos2(words.right() + 8.0, rect.center().y),
            Align2::LEFT_CENTER,
            note,
        );
        for (field, place) in fields.iter().zip(&places[1..]) {
            let sorted = *field == self.sort;
            let value = row.get(*field);
            let place = Rect::from_center_size(place.center(), vec2(place.width(), 28.0));
            let (face, ink) = if sorted {
                let load = value.unwrap_or_default() / largest.max(f64::MIN_POSITIVE);
                let width = place.width() * load.clamp(0.0, 1.0) as f32;
                // The bar is a part of the cell, whose corners are round.
                let painter = ui.painter().with_clip_rect(
                    place
                        .with_max_x(place.left() + width)
                        .intersect(ui.clip_rect()),
                );
                painter.rect_filled(place, 5, look.tint(rank, 0.15));
                (bold_font(ui, 12.0), rank)
            } else {
                (font(ui, 12.0), look.text)
            };
            let words = cut(ui, &share(*field, value), face, ink, place.width());
            put(
                ui,
                place.right_center() - vec2(3.0, 0.0),
                Align2::RIGHT_CENTER,
                words,
            );
        }
        if pressed.clicked() {
            self.selected = if on { None } else { Some(row.id) };
            (self.child, self.whole, self.field) = (None, false, self.sort);
        }
        unknown
    }

    /// One app or one of its processes in detail.
    fn inspect(&mut self, ui: &mut Ui, rect: Rect, app: &Row, chart: &Chart, reading: &Reading) {
        let look = Look::of(ui);
        let quiet = look.readable();
        panel(ui, rect);
        let inner = rect.shrink(PADDING);
        let member = self.child.and_then(|child| {
            let mut members = app.members.iter().map(|&index| &self.processes[index]);
            members.find(|row| row.id == child).cloned()
        });
        let row = member.as_ref().unwrap_or(app);
        let middle = inner.top() + 14.0;
        let mark = Rect::from_center_size(pos2(inner.left() + 13.0, middle), Vec2::splat(26.0));
        self.icon(ui, mark, row.id, &row.name);
        let mut right = inner.right();
        if member.is_some() {
            let words = format!("‹ {}", app.name);
            let galley = cut(ui, &words, font(ui, 12.0), look.text, inner.width() * 0.4);
            let mut at = pos2(right - galley.size().x - 20.0, middle);
            right = at.x - 10.0;
            if option(ui, &mut at, "parent", &words).clicked() {
                self.child = None;
            }
        } else {
            let mut at = pos2(right - 24.0, middle);
            right = at.x - 8.0;
            if close(ui, &mut at, phrase(ui, "Device information")).clicked() {
                (self.selected, self.child) = (None, None);
            }
            let words = if row.members.is_empty() {
                format!("PID {}", row.id.pid)
            } else {
                format!("{} · {}", phrase(ui, "Processes"), row.members.len())
            };
            let words = cut(ui, &words, font(ui, 12.0), quiet, 200.0);
            right = put(ui, pos2(right, middle), Align2::RIGHT_CENTER, words).left() - 10.0;
        }
        let left = mark.right() + 8.0;
        let name = cut(ui, &row.name, bold_font(ui, 16.0), look.text, right - left);
        put(ui, pos2(left, middle), Align2::LEFT_CENTER, name);

        if self.field == Field::Gpu && !self.graphics {
            self.field = Field::Cpu;
        }
        let ink = field_ink(self.field, ui.visuals().dark_mode);
        let names: Vec<_> = self
            .columns()
            .map(|field| (field, field_name(ui, field)))
            .collect();
        let line = inner.top() + 55.0;
        let end = pos2(inner.right(), line);
        let tabs = tabs(ui, end, &mut self.field, &names);
        let field = self.field;
        let words = share(field, row.get(field));
        let words = cut(
            ui,
            &words,
            bold_font(ui, 21.0),
            ink,
            tabs.left() - inner.left(),
        );
        put(ui, pos2(inner.left(), line), Align2::LEFT_CENTER, words);

        let since = reading.at - chart.minutes * 60_000;
        let points = self
            .past
            .points(!row.members.is_empty(), row.id, field, since);
        let top = inner.top() + 86.0;
        let height = inner.height() * 0.3;
        let plot = Rect::from_min_size(pos2(inner.left(), top), vec2(inner.width(), height));
        process_chart(ui, plot, field, &points, reading.at, chart.minutes, ink);
        let values: Vec<_> = points
            .iter()
            .map(|(_, value)| *value)
            .filter(|value| value.is_finite())
            .collect();
        let average = values.iter().sum::<f64>() / values.len() as f64;
        let average = (!values.is_empty()).then_some(average);
        let peak = values.iter().copied().reduce(f64::max);
        let line = plot.bottom() + 20.0;
        let quarter = inner.width() / 4.0;
        for (at, name, value) in [(0.0, "Average", average), (2.0, "Peak", peak)] {
            let left = inner.left() + (at + if at > 0.0 { 0.56 } else { 0.0 }) * quarter;
            let name = cut(ui, phrase(ui, name), font(ui, 12.0), quiet, quarter);
            put(ui, pos2(left, line), Align2::LEFT_CENTER, name);
            let value = cut(
                ui,
                &share(field, value),
                bold_font(ui, 12.0),
                look.text,
                quarter,
            );
            let right = if at > 0.0 {
                inner.right()
            } else {
                inner.left() + 1.62 * quarter
            };
            put(ui, pos2(right, line), Align2::RIGHT_CENTER, value);
        }
        let below = inner.with_min_y(line + 16.0);
        if row.members.is_empty() {
            self.figures(ui, below, row);
        } else {
            self.members(ui, below, row);
        }
    }

    /// All figures of a single process.
    fn figures(&self, ui: &Ui, rect: Rect, row: &Row) {
        let look = Look::of(ui);
        let line = Stroke::new(1.0, look.line(0.1));
        ui.painter().hline(rect.x_range(), rect.top(), line);
        let half = (rect.width() - 12.0) / 2.0;
        let mut bottom = rect.top();
        for (index, field) in self.columns().enumerate() {
            let at = rect.min
                + vec2(
                    (index % 2) as f32 * (half + 12.0),
                    13.0 + (index / 2) as f32 * 54.0,
                );
            let name = cut(
                ui,
                field_name(ui, field),
                font(ui, 12.0),
                look.readable(),
                half,
            );
            put(ui, at, Align2::LEFT_TOP, name);
            let words = share(field, row.get(field));
            let words = cut(ui, &words, bold_font(ui, 17.0), look.text, half);
            put(ui, at + vec2(0.0, 19.0), Align2::LEFT_TOP, words);
            bottom = at.y + 54.0;
        }
        ui.painter().hline(rect.x_range(), bottom, line);
    }

    /// The processes of an app, the busiest first.
    fn members(&mut self, ui: &mut Ui, rect: Rect, app: &Row) {
        let look = Look::of(ui);
        let quiet = look.readable();
        let field = self.field;
        let line = rect.top() + 12.0;
        let title = cut(
            ui,
            phrase(ui, "Top processes"),
            bold_font(ui, 12.0),
            look.text,
            250.0,
        );
        put(ui, pos2(rect.left(), line), Align2::LEFT_CENTER, title);
        let name = cut(ui, field_name(ui, field), font(ui, 12.0), quiet, 100.0);
        put(ui, pos2(rect.right(), line), Align2::RIGHT_CENTER, name);
        let mut members: Vec<_> = app
            .members
            .iter()
            .map(|&index| self.processes[index].clone())
            .collect();
        members.sort_by(|a, b| {
            let value = |row: &Row| row.get(field).unwrap_or(-1.0);
            value(b).total_cmp(&value(a)).then(a.id.pid.cmp(&b.id.pid))
        });
        let area = rect.with_min_y(line + 20.0);
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ScrollArea::vertical()
                .id_salt("members")
                .auto_shrink([false; 2])
                .show_rows(ui, 30.0, members.len(), |ui, range| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    for row in &members[range] {
                        let (_, place) = ui.allocate_space(vec2(ui.available_width(), 30.0));
                        let id = ui.scope_id().with(("member", row.id));
                        let pressed = ui.interact(place, id, Sense::click());
                        let label = format!("{} · PID {}", row.name, row.id.pid);
                        pressed.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
                        if pressed.hovered() {
                            ui.painter().rect_filled(place, 4, look.overlay(0.04));
                        }
                        focus_ring(ui, &pressed, place, 4);
                        let place = place.shrink2(vec2(6.0, 0.0));
                        let value = share(field, row.get(field));
                        let value = cut(ui, &value, bold_font(ui, 12.0), look.text, 100.0);
                        let width = value.size().x.max(70.0);
                        put(ui, place.right_center(), Align2::RIGHT_CENTER, value);
                        let pid = format!("PID {}", row.id.pid);
                        let pid = cut(ui, &pid, font(ui, 12.0), quiet, 100.0);
                        let at = place.right_center() - vec2(width + 10.0, 0.0);
                        let pid = put(ui, at, Align2::RIGHT_CENTER, pid);
                        let room = pid.left() - 10.0 - place.left();
                        let name = cut(ui, &row.name, font(ui, 12.0), look.text, room);
                        put(ui, place.left_center(), Align2::LEFT_CENTER, name);
                        if pressed.clicked() {
                            self.child = Some(row.id);
                        }
                    }
                });
        });
    }

    /// What this computer is made of, and how much of it is in use.
    fn device(&mut self, ui: &mut Ui, rect: Rect, reading: &Reading) {
        let look = Look::of(ui);
        let quiet = look.readable();
        panel(ui, rect);
        let inner = rect.shrink(PADDING);
        let line = Stroke::new(1.0, look.line(0.1));
        let middle = inner.top() + 10.0;
        marks::paint_named(
            ui,
            "system-fleet",
            pos2(inner.left() + 9.0, middle),
            18.0,
            look.text,
        );
        let title = phrase(ui, "Device information");
        let title = cut(
            ui,
            title,
            bold_font(ui, 14.0),
            look.text,
            inner.width() - 26.0,
        );
        let title = put(
            ui,
            pos2(inner.left() + 26.0, middle),
            Align2::LEFT_CENTER,
            title,
        );
        let Some((device, read)) = &self.facts.device else {
            waiting(ui, inner, "Waiting for readings");
            return;
        };
        let Some(device) = device else {
            waiting(ui, inner, "Unavailable");
            return;
        };
        if let Some(model) = &device.model {
            let room = inner.right() - title.right() - 10.0;
            let model = cut(ui, model, font(ui, 12.0), quiet, room);
            put(ui, pos2(inner.right(), middle), Align2::RIGHT_CENTER, model);
        }
        let middle = inner.top() + 45.0;
        let build = device.build.as_ref();
        let build = build.map(|build| format!("{} {build}", phrase(ui, "Build")));
        let about = [
            build,
            device.kernel.clone(),
            Some(std::env::consts::ARCH.to_owned()),
        ];
        let about = about.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let about = cut(ui, &about, font(ui, 12.0), quiet, inner.width() * 0.6);
        let about = put(ui, pos2(inner.right(), middle), Align2::RIGHT_CENTER, about);
        let room = about.left() - inner.left() - 10.0;
        let system = cut(ui, &device.system, bold_font(ui, 21.0), look.text, room);
        put(ui, pos2(inner.left(), middle), Align2::LEFT_CENTER, system);
        let top = inner.top() + 73.0;
        ui.painter().hline(inner.x_range(), top, line);
        let bottom = inner.bottom() - 32.0;
        ui.painter().hline(inner.x_range(), bottom, line);

        let sensors = self.facts.sensors.clone().unwrap_or_default();
        let meters = meters(ui, device, &sensors, reading);
        // They share the room, and scroll when a computer has many cards.
        let area = Rect::from_min_max(pos2(inner.left(), top), pos2(inner.right(), bottom));
        let height = (area.height() / meters.len() as f32).max(69.0);
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ScrollArea::vertical()
                .id_salt("meters")
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    for meter in &meters {
                        let (_, place) = ui.allocate_space(vec2(ui.available_width(), height));
                        meter.draw(ui, place);
                    }
                });
        });
        let up = device.uptime + Instant::now().duration_since(*read).as_secs_f64();
        let words = elapsed(ui, (up / 60.0) as u64);
        let line = inner.bottom() - 8.0;
        let name = cut(ui, phrase(ui, "Uptime"), font(ui, 12.0), quiet, 200.0);
        put(ui, pos2(inner.left(), line), Align2::LEFT_CENTER, name);
        let words = cut(ui, &words, bold_font(ui, 12.0), quiet, inner.width() * 0.7);
        put(ui, pos2(inner.right(), line), Align2::RIGHT_CENTER, words);
    }
}

pub(super) const IO_NOTE: &str = "Windows counts every I/O request, including reads served from the file cache, so this can exceed disk activity.";

fn waiting(ui: &Ui, inner: Rect, words: &str) {
    let look = Look::of(ui);
    let words = cut(
        ui,
        phrase(ui, words),
        font(ui, 12.0),
        look.readable(),
        inner.width(),
    );
    put(ui, inner.min + vec2(0.0, 32.0), Align2::LEFT_TOP, words);
}

/// How long the computer has been on, such as "5 days 17 hr 11 min".
fn elapsed(ui: &Ui, minutes: u64) -> String {
    let language = language(ui);
    let (days, hours) = (minutes / 1440, minutes / 60 % 24);
    let mut parts = Vec::new();
    if days > 0 {
        parts.push(language.fill(
            if days == 1 { "{n} day" } else { "{n} days" },
            &[("n", &days)],
        ));
    }
    if hours > 0 {
        parts.push(language.fill("{n} hr", &[("n", &hours)]));
    }
    parts.push(language.fill("{n} min", &[("n", &(minutes % 60))]));
    parts.join(" ")
}

/// How much of one part of the computer is in use.
struct Meter {
    metric: Metric,
    /// What the part is called.
    model: String,
    percent: Option<f64>,
    details: Vec<String>,
    rest: String,
}

impl Meter {
    fn draw(&self, ui: &Ui, rect: Rect) {
        let look = Look::of(ui);
        let quiet = look.readable();
        let ink = self.metric.ink(ui.visuals().dark_mode);
        let rect = Rect::from_center_size(rect.center(), vec2(rect.width(), 57.0));
        let middle = rect.top() + 12.0;
        marks::paint_named(
            ui,
            self.metric.mark(),
            pos2(rect.left() + 9.0, middle),
            18.0,
            ink,
        );
        let name = cut(
            ui,
            phrase(ui, self.metric.name()),
            bold_font(ui, 13.0),
            look.text,
            200.0,
        );
        let name = put(
            ui,
            pos2(rect.left() + 26.0, middle),
            Align2::LEFT_CENTER,
            name,
        );
        let percent = amount(Field::Cpu, self.percent, false);
        let percent = cut(ui, &percent, bold_font(ui, 15.0), ink, 100.0);
        let percent = put(
            ui,
            pos2(rect.right(), middle),
            Align2::RIGHT_CENTER,
            percent,
        );
        let room = percent.left() - name.right() - 16.0;
        let model = cut(ui, &self.model, font(ui, 12.0), quiet, room);
        put(
            ui,
            pos2(name.right() + 8.0, middle),
            Align2::LEFT_CENTER,
            model,
        );
        let bar = Rect::from_min_size(
            pos2(rect.left(), rect.top() + 28.0),
            vec2(rect.width(), 5.0),
        );
        track(ui, bar, self.percent, ink);
        let middle = rect.top() + 48.0;
        let rest = cut(ui, &self.rest, font(ui, 11.5), quiet, rect.width() / 2.0);
        let rest = put(ui, pos2(rect.right(), middle), Align2::RIGHT_CENTER, rest);
        let room = rest.left() - rect.left() - 8.0;
        let words = cut(ui, &self.details.join(" · "), font(ui, 11.5), quiet, room);
        put(ui, pos2(rect.left(), middle), Align2::LEFT_CENTER, words);
    }
}

fn idle(ui: &Ui, busy: Option<f64>) -> String {
    busy.map_or_else(String::new, |busy| {
        format!("{} {:.0}%", phrase(ui, "Idle"), 100.0 - busy.round())
    })
}

fn meters(ui: &Ui, device: &Device, sensors: &Sensors, reading: &Reading) -> Vec<Meter> {
    let word = |text: &'static str| phrase(ui, text);
    let watts = |watts: Option<f64>| watts.map(|watts| format!("{watts:.1} W"));
    let cores = sensors
        .cores
        .filter(|cores| cores.fast > 0 && cores.efficient > 0);
    let count = match cores {
        Some(cores) => {
            let (fast, efficient) = (cores.fast, cores.efficient);
            let all = fast + efficient;
            format!("{all} {} ({fast} + {efficient})", word("cores"))
        }
        None => format!("{} · {}", word("Logical processors"), device.threads),
    };
    let mut details = Vec::new();
    if let Some((cores, [fast, efficient])) =
        cores.and_then(|cores| Some((cores, cores.gigahertz?)))
    {
        details.push(format!("{} × {fast:.2} GHz", cores.fast));
        details.push(format!("{} × {efficient:.2} GHz", cores.efficient));
    } else {
        details.push(count);
        details.extend(sensors.cpu_gigahertz.map(|clock| format!("{clock:.2} GHz")));
    }
    details.extend(watts(sensors.cpu_watts));
    let mut meters = vec![Meter {
        metric: Metric::Cpu,
        model: device.processor.clone(),
        percent: reading.cpu,
        details,
        rest: idle(ui, reading.cpu),
    }];
    if let Some(gpus) = &device.gpus {
        meters.extend(gpus.iter().map(|gpu| graphics(ui, gpu, sensors, reading)));
    } else if device.gpu.is_some() || reading.gpu.is_some() {
        let cores = sensors
            .cores
            .map(|cores| cores.gpu)
            .filter(|cores| *cores > 0);
        let mut details = Vec::new();
        details.extend(cores.map(|cores| format!("{cores} {}", word("cores"))));
        details.extend(watts(sensors.gpu_watts));
        meters.push(Meter {
            metric: Metric::Gpu,
            model: device.gpu.clone().unwrap_or_default(),
            percent: reading.gpu,
            details,
            rest: idle(ui, reading.gpu),
        });
    }
    let used = |metric, [used, total]: [f64; 2], write: &dyn Fn(f64) -> String| Meter {
        metric,
        model: String::new(),
        percent: (total > 0.0).then(|| used / total * 100.0),
        details: vec![format!(
            "{} {} / {}",
            word("Used"),
            write(used),
            write(total)
        )],
        rest: format!("{} {}", word("Available"), write((total - used).max(0.0))),
    };
    let memory = |bytes| amount(Field::Ram, Some(bytes), false);
    meters.push(used(Metric::Memory, [reading.ram, reading.total], &memory));
    if let Some([total, free]) = reading.storage {
        meters.push(used(Metric::Storage, [total - free, total], &size));
    }
    meters
}

fn graphics(ui: &Ui, adapter: &Adapter, sensors: &Sensors, reading: &Reading) -> Meter {
    let row = reading.gpus.iter().find(|gpu| gpu.id == adapter.id);
    // One inside the processor has next to no memory of its own.
    const OWN: f64 = 512.0 * 1_048_576.0;
    let shares = adapter.integrated.unwrap_or_else(|| {
        row.is_some_and(|row| row.shared.is_some()) && adapter.memory.unwrap_or_default() < OWN
    });
    let (name, used, total) = if shares {
        let used = row.and_then(|row| row.shared);
        ("Shared GPU memory", used, adapter.shared)
    } else {
        let total = adapter.memory.or(row.and_then(|row| row.total));
        ("GPU memory", row.and_then(|row| row.dedicated), total)
    };
    let memory = |bytes| amount(Field::Ram, Some(bytes), false);
    let mut details = Vec::new();
    if let Some((used, total)) = used.zip(total.filter(|total| *total > 0.0)) {
        details.push(format!(
            "{} {} / {}",
            phrase(ui, name),
            memory(used),
            memory(total)
        ));
    }
    if let Some(sensor) = sensors.gpus.iter().find(|gpu| gpu.id == adapter.id) {
        if sensor.asleep {
            details.push(phrase(ui, "Asleep").to_owned());
        }
        details.extend(sensor.celsius.map(|celsius| format!("{celsius:.0} °C")));
        details.extend(sensor.megahertz.map(|clock| format!("{clock:.0} MHz")));
        details.extend(sensor.fan.map(|fan| format!("{fan:.0} RPM")));
        details.extend(sensor.watts.map(|watts| format!("{watts:.1} W")));
    }
    let busy = row.and_then(|row| row.busy);
    Meter {
        metric: Metric::Gpu,
        model: adapter.name.clone(),
        percent: busy,
        details,
        rest: idle(ui, busy),
    }
}

/// The ground of a large card.
fn panel(ui: &Ui, rect: Rect) {
    let look = Look::of(ui);
    let line = Stroke::new(1.0, look.line(0.1));
    bordered(ui.painter(), rect, 17, look.overlay(0.04), line);
}

fn close(ui: &mut Ui, at: &mut Pos2, name: &str) -> Response {
    let look = Look::of(ui);
    let rect = Align2::LEFT_CENTER.anchor_size(*at, Vec2::splat(24.0));
    let pressed = ui.interact(rect, ui.scope_id().with("close"), Sense::click());
    pressed.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    if pressed.hovered() {
        ui.painter().rect_filled(rect, 7, look.line(0.1));
    }
    focus_ring(ui, &pressed, rect, 7);
    let cross = Rect::from_center_size(rect.center(), Vec2::splat(12.0));
    icons::paint(ui.painter(), icons::CLOSE, cross, look.text);
    pressed
}

/// The choice of a figure, a little tighter than elsewhere.
fn tabs(ui: &mut Ui, right: Pos2, value: &mut Field, options: &[(Field, &'static str)]) -> Rect {
    let look = Look::of(ui);
    let words: Vec<_> = options
        .iter()
        .map(|(_, name)| cut(ui, name, font(ui, 12.0), look.text, 100.0))
        .collect();
    let width = words
        .iter()
        .map(|words| words.size().x.ceil() + 16.0)
        .sum::<f32>()
        + 4.0;
    let rect = Align2::RIGHT_CENTER.anchor_size(right, vec2(width, 32.0));
    ui.painter()
        .rect_filled(rect, 9, Color32::from_black_alpha(41));
    let mut left = rect.left() + 3.0;
    for ((field, name), words) in options.iter().zip(words) {
        let size = vec2(words.size().x.ceil() + 14.0, 26.0);
        let place = Rect::from_min_size(pos2(left, rect.top() + 3.0), size);
        left = place.right() + 2.0;
        let id = ui.scope_id().with(("figure", field));
        let pressed = ui.interact(place, id, Sense::click());
        let on = field == value;
        pressed.widget_info(|| WidgetInfo::selected(Role::Button, true, on, *name));
        if on || pressed.hovered() {
            ui.painter().rect_filled(place, 7, look.line(0.1));
        }
        focus_ring(ui, &pressed, place, 7);
        put(ui, place.center(), Align2::CENTER_CENTER, words);
        if pressed.clicked() {
            *value = *field;
        }
    }
    rect
}

/// What stands for a program without an icon: its logo, or a sign on a square.
pub(super) fn stand_in(name: &str) -> Result<Tool, String> {
    let lower = name.to_lowercase();
    let lower = lower.strip_suffix(".exe").unwrap_or(&lower);
    let tool = match lower {
        "claude" => Tool::Claude,
        "codex" => Tool::Codex,
        "opencode" => Tool::OpenCode,
        "cursor" => Tool::Cursor,
        "copilot" => Tool::Copilot,
        "kiro" => Tool::Kiro,
        _ => {
            const PLAIN: [&str; 13] = [
                "node", "python", "bash", "zsh", "sh", "tokscale", "git", "cargo", "ruby", "java",
                "deno", "bun", "dotnet",
            ];
            let word = |start: &&str| {
                let rest = lower.strip_prefix(start);
                rest.is_some_and(|rest| {
                    rest.is_empty()
                        || rest.starts_with(|next: char| next == '.' || next.is_ascii_digit())
                })
            };
            return Err(if PLAIN.iter().any(word) {
                "›_".to_owned()
            } else {
                let first = name.chars().next();
                first.map_or_else(String::new, |first| first.to_uppercase().to_string())
            });
        }
    };
    Ok(tool)
}

pub(super) fn fallback_icon(ui: &Ui, rect: Rect, name: &str) {
    let look = Look::of(ui);
    let sign = match stand_in(name) {
        Ok(tool) => {
            let mark = marks::Mark::Tool(tool);
            marks::paint(ui, mark, rect.center(), rect.width(), look.text);
            return;
        }
        Err(sign) => sign,
    };
    ui.painter().rect_filled(rect, 5, look.line(0.1));
    let size = rect.width() * 0.55;
    let sign = cut(ui, &sign, bold_font(ui, size), look.text, rect.width());
    put(ui, rect.center(), Align2::CENTER_CENTER, sign);
}

/// The line of one figure of a process.
fn process_chart(
    ui: &mut Ui,
    rect: Rect,
    field: Field,
    points: &[(i64, f64)],
    now: i64,
    minutes: i64,
    ink: Color32,
) {
    const FAR: i64 = 5000;
    let look = Look::of(ui);
    let plot = rect.with_max_y(rect.bottom() - 20.0);
    let values = || {
        points
            .iter()
            .map(|(_, value)| *value)
            .filter(|value| value.is_finite())
    };
    let most = values().fold(1.0, f64::max) * 1.05;
    // Memory changes little, so its line starts below its smallest value.
    let least = if field == Field::Ram {
        values().reduce(f64::min).unwrap_or_default() * 0.95
    } else {
        0.0
    };
    let end = points.last().map_or(now, |(at, _)| *at);
    let span = minutes * 60_000;
    let y = |part: f32| plot.top() + plot.height() * part / 112.0;
    for step in 0..5 {
        let y = y(6.0 + 25.0 * step as f32);
        charts::dashes(ui, plot.x_range(), y, look.text.gamma_multiply(0.12));
    }
    let place = |(at, value): (i64, f64)| {
        let across = (356.0 - (end - at) as f32 / span as f32 * 352.0) / 360.0;
        let up = ((value - least) / (most - least)) as f32;
        pos2(plot.left() + plot.width() * across, y(106.0 - 100.0 * up))
    };
    let stroke = Stroke::new(2.0, ink);
    let mut run: Vec<Pos2> = Vec::new();
    let mut last = None;
    let painter = ui.painter();
    let finish = |run: &mut Vec<Pos2>| match std::mem::take(run)[..] {
        [] => (),
        [point] => _ = painter.circle_filled(point, 1.0, ink),
        ref points => _ = painter.add(Shape::line(points.to_vec(), stroke)),
    };
    for &(at, value) in points {
        if !value.is_finite() || last.is_some_and(|last| at - last > FAR) {
            finish(&mut run);
        }
        last = value.is_finite().then_some(at);
        if value.is_finite() {
            run.push(place((at, value)));
        }
    }
    finish(&mut run);
    let quiet = look.readable();
    if least > 0.0 {
        let words = format!(
            "{} – {}",
            share(field, Some(least)),
            share(field, Some(most))
        );
        let words = cut(ui, &words, font(ui, 10.0), quiet, plot.width());
        put(ui, plot.min, Align2::LEFT_TOP, words);
    }
    let middle = rect.bottom() - 6.0;
    let from = cut(
        ui,
        &clock(language(ui), end - span),
        font(ui, 10.0),
        quiet,
        150.0,
    );
    put(ui, pos2(rect.left(), middle), Align2::LEFT_CENTER, from);
    let to = cut(ui, &clock(language(ui), end), font(ui, 10.0), quiet, 150.0);
    put(ui, pos2(rect.right(), middle), Align2::RIGHT_CENTER, to);

    let area = ui.interact(rect, ui.scope_id().with("process-chart"), Sense::hover());
    if let Some(pointer) = area.hover_pos() {
        let across = (pointer.x - plot.left()) / plot.width() * 360.0;
        let at = end - (span as f32 * (356.0 - across) / 352.0) as i64;
        let near = points.iter().min_by_key(|(time, _)| (time - at).abs());
        if let Some((time, value)) =
            near.filter(|(time, value)| (time - at).abs() < 1700 && value.is_finite())
        {
            let words = format!(
                "{} · {}",
                clock(language(ui), *time),
                share(field, Some(*value))
            );
            charts::tip(ui, rect, pointer.x, &words);
        }
    }
}

/// The large chart of one metric with its average and its peak. Returns whether the button that
/// leads back was pressed.
pub(super) fn whole(
    ui: &mut Ui,
    rect: Rect,
    metric: Metric,
    chart: &Chart,
    reading: &Reading,
    back: Option<&str>,
) -> bool {
    let look = Look::of(ui);
    let dark = ui.visuals().dark_mode;
    panel(ui, rect);
    let inner = rect.shrink(PADDING);
    let ink = metric.ink(dark);
    let mut at = pos2(inner.left(), inner.top() + 14.0);
    let mut pressed = false;
    if let Some(back) = back {
        pressed = option(ui, &mut at, "back", &format!("‹ {back}")).clicked();
        at.x += 8.0;
    }
    marks::paint_named(ui, metric.mark(), at + vec2(9.0, 0.0), 18.0, ink);
    at.x += 26.0;
    let name = cut(
        ui,
        phrase(ui, metric.name()),
        bold_font(ui, 14.0),
        look.text,
        200.0,
    );
    put(ui, at, Align2::LEFT_CENTER, name);
    let (field, second) = metric.fields();
    if let Some((_, names)) = second {
        let mut right = inner.right();
        for (name, ink) in names.into_iter().zip([ink, second_ink(dark)]).rev() {
            let name = cut(ui, phrase(ui, name), bold_font(ui, 12.0), ink, 150.0);
            let place = put(ui, pos2(right, at.y), Align2::RIGHT_CENTER, name);
            right = place.left() - 16.0;
        }
    }
    let foot = inner.bottom() - 60.0;
    let plot = Rect::from_min_max(
        pos2(inner.left(), inner.top() + 46.0),
        pos2(inner.right(), foot - 36.0),
    );
    chart.draw(ui, plot, metric, Line::Large);
    figures_below(ui, inner.with_min_y(foot), field, metric, chart, reading);
    pressed
}

/// The average, the peak and what is left, or the averages of both directions.
pub(super) fn figures_below(
    ui: &Ui,
    rect: Rect,
    field: Field,
    metric: Metric,
    chart: &Chart,
    reading: &Reading,
) {
    let look = Look::of(ui);
    let line = Stroke::new(1.0, look.line(0.1));
    ui.painter().hline(rect.x_range(), rect.top(), line);
    let since = reading.at - chart.minutes * 60_000;
    let values = |field: Field| {
        let rows = chart.history.iter().filter(move |row| row.at >= since);
        rows.filter_map(move |row| row.get(field))
    };
    let average = |field: Field| {
        let count = values(field).count();
        (count > 0).then(|| values(field).sum::<f64>() / count as f64)
    };
    let named = phrase(ui, "Average");
    let mut parts = Vec::new();
    if let (_, Some((other, names))) = metric.fields() {
        for (field, name) in [field, other].into_iter().zip(names) {
            let name = format!("{named} · {}", phrase(ui, name));
            parts.push((name, amount(field, average(field), false)));
        }
    } else {
        parts.push((named.to_owned(), amount(field, average(field), false)));
        let peak = values(field).reduce(f64::max);
        parts.push((phrase(ui, "Peak").to_owned(), amount(field, peak, false)));
    }
    if metric == Metric::Memory {
        let free = Some(reading.total - reading.ram);
        parts.push((
            phrase(ui, "Available").to_owned(),
            amount(field, free, false),
        ));
    }
    let free = reading.storage.filter(|_| !chart.own);
    if free.is_some() {
        let share = amount(Field::Storage, reading.get(Field::Storage), false);
        parts.push((phrase(ui, "Storage").to_owned(), share));
    }
    let last = parts.len() - 1;
    let width = (rect.width() - 12.0 * last as f32) / parts.len() as f32;
    for (index, (name, value)) in parts.into_iter().enumerate() {
        let mut left = rect.left() + index as f32 * (width + 12.0);
        if index > 0 {
            ui.painter()
                .vline(left, rect.top() + 14.0..=rect.bottom(), line);
            left += 15.0;
        }
        let name = cut(ui, &name, font(ui, 12.0), look.readable(), width);
        put(ui, pos2(left, rect.top() + 14.0), Align2::LEFT_TOP, name);
        let value = cut(ui, &value, bold_font(ui, 15.0), look.text, width);
        let value = put(ui, pos2(left, rect.bottom()), Align2::LEFT_BOTTOM, value);
        if let Some([_, free]) = free.filter(|_| index == last) {
            let at = pos2(value.right() + 8.0, value.center().y + 1.0);
            let room = rect.left() + index as f32 * (width + 12.0) + width - at.x;
            let words = cut(
                ui,
                &available(ui, free),
                font(ui, 15.0),
                look.readable(),
                room,
            );
            put(ui, at, Align2::LEFT_CENTER, words);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pid: u32, cpu: f64) -> Row {
        Row {
            id: Identity { pid, start: 1 },
            name: "a".into(),
            values: [Some(cpu), None, None, None, None],
            members: Vec::new(),
        }
    }

    #[test]
    fn a_process_keeps_its_past_until_it_ends() {
        let mut past = Past::default();
        for sample in 0..400_i64 {
            let mut rows = vec![row(1, sample as f64)];
            if sample >= 398 {
                rows.push(row(2, 7.0));
            }
            past.record(sample * 3000, &rows, &[]);
        }
        let id = |pid| Identity { pid, start: 1 };
        let points = past.points(false, id(1), Field::Cpu, 397 * 3000);
        assert_eq!(
            points,
            [(1_191_000, 397.0), (1_194_000, 398.0), (1_197_000, 399.0)]
        );
        assert_eq!(past.points(false, id(1), Field::Cpu, 0).len(), MOST_SAMPLES);
        // It began with the samples it was in, and has no other than those.
        assert_eq!(past.points(false, id(2), Field::Cpu, 0).len(), 2);
        assert!(past.points(true, id(1), Field::Cpu, 0).is_empty());
        assert!(
            past.points(false, id(1), Field::Gpu, 1_197_000)[0]
                .1
                .is_nan()
        );
        past.record(1_200_000, &[row(1, 0.0)], &[]);
        assert!(past.points(false, id(2), Field::Cpu, 0).is_empty());
    }

    #[test]
    fn a_small_share_keeps_a_digit() {
        assert_eq!(share(Field::Cpu, Some(9.24)), "9.2%");
        assert_eq!(share(Field::Cpu, Some(12.4)), "12%");
        assert_eq!(share(Field::Gpu, Some(0.0)), "0%");
        assert_eq!(share(Field::Ram, Some(3.0 * 1_048_576.0)), "3 MiB");
        assert_eq!(share(Field::Read, None), "—");
    }
}
