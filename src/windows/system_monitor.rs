//! How busy this computer and the other devices are: the System page of the Dashboard and the
//! parts of it on Home and in the Edge Dock.

mod charts;
pub(super) mod dock;
mod facts;
pub(super) mod home;
mod panel;
mod settings;

use crate::desktop_locale::{Language, Text, language, phrase};
use crate::desktop_look::{Look, bold_font, bordered, font, icons, marks};
use crate::device_kind::Kind;
use crate::live_rate::{Rate, RateUnit};
use crate::system_monitor::service::{Monitor, Need, State};
use crate::system_monitor::{Field, Reading};
use crate::usage::HomeSession;
use crate::vendors::model_vendor;
use crate::windows::dashboard_window::{DeviceMode, DeviceState};
use crate::windows::{device_icons, motion};
use charts::{Chart, Line};
use chrono::{DateTime, Local, Utc};
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    Align2, Color32, Context, FontId, Galley, Margin, Mesh, Popup, PopupCloseBehavior, Pos2, Rect,
    RectAlign, Response, RichText, Role, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, Vec2,
    WidgetInfo,
    epaint::{PathStroke, RectShape, text::TextWrapping},
    pos2, vec2,
};
use panel::Panel;
use serde::{Deserialize, Serialize};
pub(super) use settings::{Settings, target};
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Instant;

/// Something the monitor shows.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Metric {
    Cpu,
    Memory,
    Gpu,
    Network,
    Disk,
    Storage,
}

impl Metric {
    pub(super) const ALL: [Self; 6] = [
        Self::Cpu,
        Self::Memory,
        Self::Gpu,
        Self::Storage,
        Self::Network,
        Self::Disk,
    ];
    /// Those with a line of their own. The storage changes too slowly for one.
    pub(super) const LIVE: [Self; 5] = [
        Self::Cpu,
        Self::Memory,
        Self::Gpu,
        Self::Network,
        Self::Disk,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Memory => "Memory",
            Self::Gpu => "GPU",
            Self::Network => "Network",
            Self::Disk => "Disk I/O",
            Self::Storage => "Storage",
        }
    }

    fn mark(self) -> &'static str {
        match self {
            Self::Cpu => "system-cpu",
            Self::Memory => "system-memory",
            Self::Gpu => "system-gpu",
            Self::Network => "system-network",
            Self::Disk => "system-disk",
            Self::Storage => "system-storage",
        }
    }

    pub(super) fn ink(self, dark: bool) -> Color32 {
        let [light, on_dark] = match self {
            Self::Cpu => [0x14_7960, 0x71_dfbd],
            Self::Memory => [0x75_50b3, 0xb6_9afa],
            Self::Gpu => [0x27_67ab, 0x7f_baff],
            Self::Network => [0x00_6e87, 0x5c_d4eb],
            Self::Disk => [0xa0_4b0e, 0xff_b072],
            Self::Storage => [0x95_620c, 0xeb_bf72],
        };
        rgb(if dark { on_dark } else { light })
    }

    /// What it reads, and the other direction where it has two, with the names of both.
    fn fields(self) -> (Field, Option<(Field, [&'static str; 2])>) {
        match self {
            Self::Cpu => (Field::Cpu, None),
            Self::Memory => (Field::Ram, None),
            Self::Gpu => (Field::Gpu, None),
            Self::Storage => (Field::Storage, None),
            Self::Network => (Field::Received, Some((Field::Sent, ["Download", "Upload"]))),
            Self::Disk => (Field::Read, Some((Field::Written, ["Read", "Write"]))),
        }
    }
}

fn rgb(color: u32) -> Color32 {
    let [_, red, green, blue] = color.to_be_bytes();
    Color32::from_rgb(red, green, blue)
}

/// The colour of the other direction.
fn second_ink(dark: bool) -> Color32 {
    rgb(if dark { 0xee_91c9 } else { 0xa1_3978 })
}

/// A value with its unit, such as "38%", "4.3 GiB" or "2.2 KB/s". A short one has a letter.
pub(super) fn amount(field: Field, value: Option<f64>, short: bool) -> String {
    let Some(value) = value.filter(|value| value.is_finite()) else {
        return "—".to_owned();
    };
    match field {
        Field::Cpu | Field::Gpu | Field::Storage => format!("{:.0}%", value.round()),
        Field::Ram => {
            const UNITS: [[&str; 2]; 4] =
                [[" B", "B"], [" KiB", "K"], [" MiB", "M"], [" GiB", "G"]];
            let unit = match value {
                value if value >= 1_073_741_824.0 => 3,
                value if value >= 1_048_576.0 => 2,
                value if value >= 1024.0 => 1,
                _ => 0,
            };
            let digits = match (unit, short) {
                (3, true) => 1,
                (3, false) => 2,
                _ => 0,
            };
            let amount = format!("{:.digits$}", value / 1024_f64.powi(unit));
            let amount = if digits > 0 {
                amount.trim_end_matches('0').trim_end_matches('.')
            } else {
                &amount
            };
            format!("{amount}{}", UNITS[unit as usize][usize::from(short)])
        }
        _ => {
            let power = ((value.max(1.0).log10() / 3.0).floor() as i32).clamp(0, 3);
            let value = value / 1000_f64.powi(power);
            let digits = usize::from(value < 10.0 && power > 0);
            let unit = ["B", "K", "M", "G"][power as usize];
            match (short, power) {
                (true, _) => format!("{value:.digits$}{unit}"),
                (false, 0) => format!("{value:.0} B/s"),
                _ => format!("{value:.digits$} {unit}B/s"),
            }
        }
    }
}

/// The size of a disk, such as "512.1 GB".
fn size(bytes: f64) -> String {
    let amount = format!("{:.1}", bytes / 1e9);
    format!("{} GB", amount.strip_suffix(".0").unwrap_or(&amount))
}

/// The share of memory in use, or the value itself.
fn percent(metric: Metric, reading: &Reading) -> Option<f64> {
    match metric {
        Metric::Memory => (reading.total > 0.0).then(|| reading.ram / reading.total * 100.0),
        _ => reading.get(metric.fields().0),
    }
}

/// The time of day of a reading.
fn clock(language: Language, at: i64) -> String {
    let at = DateTime::from_timestamp_millis(at).unwrap_or_default();
    let wide = matches!(language, Language::SimplifiedChinese | Language::Portuguese);
    language.clock(at.with_timezone(&Local), wide, true)
}

/// One line of text, cut short where the room ends.
fn cut(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

/// Draws a text at a point of its left or right side, on its middle, and returns where it is.
fn put(ui: &Ui, at: Pos2, align: Align2, galley: Arc<Galley>) -> Rect {
    let rect = align.anchor_size(at, galley.size());
    ui.painter().galley(rect.min, galley, Color32::PLACEHOLDER);
    rect
}

/// The last minute of a value, from nothing to all of it.
struct Spark {
    ink: Color32,
    width: f32,
    filled: bool,
    /// Its older part is paler.
    fades: bool,
    /// Two readings further apart than this have a gap between them.
    far: i64,
}

impl Spark {
    fn draw(
        &self,
        ui: &Ui,
        rect: Rect,
        history: &[Reading],
        share: impl Fn(&Reading) -> Option<f64>,
    ) {
        let end = history.last().map_or(0, |last| last.at);
        let mut runs: Vec<Vec<Pos2>> = vec![Vec::new()];
        let mut last = None;
        // One reading before the left edge draws the line up to it.
        let first = history.partition_point(|row| row.at < end - 60_000);
        for row in &history[first.saturating_sub(1)..] {
            let share = share(row);
            if share.is_none() || last.is_some_and(|last| row.at - last > self.far) {
                runs.push(Vec::new());
            }
            last = share.map(|_| row.at);
            if let (Some(share), Some(run)) = (share, runs.last_mut()) {
                let across = 1.0 - (end - row.at) as f32 / 60_000.0;
                let up = share.clamp(0.0, 100.0) as f32 / 100.0;
                run.push(pos2(
                    rect.left() + rect.width() * across.max(0.0),
                    rect.bottom() - rect.height() * up,
                ));
            }
        }
        let (ink, fades) = (self.ink, self.fades);
        let [left, wide] = [rect.left(), rect.width().max(1.0)];
        let color = move |x: f32| {
            let across = ((x - left) / wide / 0.4).clamp(0.0, 1.0);
            ink.gamma_multiply(if fades { 0.6 + 0.4 * across } else { 1.0 })
        };
        for run in runs.into_iter().filter(|run| run.len() > 1) {
            if self.filled {
                let mut mesh = Mesh::default();
                for (index, point) in run.iter().enumerate() {
                    let fill = color(point.x).gamma_multiply(0.1);
                    mesh.colored_vertex(*point, fill);
                    mesh.colored_vertex(pos2(point.x, rect.bottom()), fill);
                    if index > 0 {
                        let at = index as u32 * 2;
                        mesh.add_triangle(at - 2, at - 1, at);
                        mesh.add_triangle(at - 1, at, at + 1);
                    }
                }
                ui.painter().add(mesh);
            }
            let line = PathStroke::new_uv(self.width, move |_, at| color(at.x));
            ui.painter().add(Shape::line(run, line));
        }
    }
}

/// Looks at the monitor for a part of the window, which is drawn again with each new reading.
pub(super) fn look<T>(
    monitor: &Monitor,
    ctx: &Context,
    part: impl Hash,
    need: Need,
    see: impl FnOnce(&State) -> T,
) -> Option<T> {
    let window = ctx.viewport_id();
    let mut key = std::hash::DefaultHasher::new();
    (window, part).hash(&mut key);
    let wake = || -> Arc<dyn Fn() + Send + Sync> {
        let ctx = ctx.clone();
        Arc::new(move || ctx.request_repaint_of(window))
    };
    monitor.look(key.finish(), need, wake, see)
}

/// A device in the list of all.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Machine {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// Its system, such as "Windows 11".
    pub system: String,
    pub stale: bool,
    pub sessions: usize,
    /// Tokens per second, once it is known.
    pub rate: Option<f64>,
    /// What each model writes, the fastest first. Other devices tell their sum alone.
    pub models: Vec<(String, f64)>,
}

/// Which devices the Dashboard shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Scope {
    #[default]
    All,
    One(String),
}

/// What the Dashboard knows about the devices.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Frame {
    pub scope: Scope,
    pub machines: Vec<Machine>,
}

impl Frame {
    /// This device and the others of its Hub, with how fast they write.
    pub(super) fn new(
        own: Machine,
        devices: &DeviceState,
        rates: &BTreeMap<String, (Rate, Instant)>,
    ) -> Self {
        let scope = match devices.mode() {
            DeviceMode::All => Scope::All,
            DeviceMode::Local => Scope::One(own.id.clone()),
            DeviceMode::Peer => devices
                .peers()
                .next()
                .map_or(Scope::All, |peer| Scope::One(peer.id.clone())),
        };
        let mut machines = vec![own];
        machines.extend(devices.current_peers().map(|peer| {
            Machine {
                id: peer.id.clone(),
                name: peer.name.clone(),
                kind: peer.kind,
                system: peer.system.clone(),
                stale: peer.stale,
                sessions: 0,
                models: Vec::new(),
                rate: rates
                    .get(&peer.id)
                    .map(|(rate, _)| rate.value(RateUnit::TokensPerSecond)),
            }
        }));
        Self { scope, machines }
    }

    /// Counts what runs on the other devices, as far as they share their sessions.
    pub(super) fn count_sessions(&mut self, sessions: &[HomeSession], now: DateTime<Utc>) {
        for machine in self.machines.iter_mut().skip(1) {
            let own = sessions.iter().filter(|session| {
                session.device.as_deref() == Some(&machine.id)
                    && session.state(now) != crate::session_activity::State::Idle
            });
            machine.sessions = own.count();
        }
    }
}

/// How the devices are sorted.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Order {
    #[default]
    AsKnown,
    By(Metric),
    Rate,
}

/// The System page of the Dashboard.
pub(super) struct Page {
    monitor: Monitor,
    generation: u64,
    /// The last readings while the page is paused.
    paused: Option<Arc<Shown>>,
    pause: bool,
    /// The device that was opened from the list of all.
    selected: Option<String>,
    minutes: i64,
    order: Order,
    /// The devices in the order they were met.
    known: Vec<String>,
    panel: Panel,
    /// When the newest reading of another device arrived, for its line to glide in.
    arrived: Option<(String, i64, f64)>,
}

/// The readings of one device as the page draws them.
#[derive(Clone, Default)]
struct Shown {
    own: String,
    device: String,
    history: Vec<Reading>,
    others: Vec<(String, Reading)>,
    /// The last minute of every device, while the page lists all of them.
    minutes: BTreeMap<String, Vec<Reading>>,
    local: Option<Reading>,
    failed: bool,
}

impl Page {
    pub(super) fn new(monitor: Monitor) -> Self {
        Self {
            monitor,
            generation: 0,
            paused: None,
            pause: false,
            selected: None,
            minutes: 1,
            order: Order::default(),
            known: Vec::new(),
            panel: Panel::default(),
            arrived: None,
        }
    }

    /// Nobody sees the page now. What takes room goes.
    pub(super) fn rest(&mut self) {
        self.panel = Panel::default();
        (self.paused, self.pause, self.selected) = (None, false, None);
        self.monitor.leave(u64::MAX);
    }

    /// Opens the page at a metric of this device, or at the list of all.
    pub(super) fn focus(&mut self, metric: Option<Metric>) {
        self.pause = false;
        self.paused = None;
        self.selected = None;
        match metric {
            Some(metric) => {
                match metric {
                    Metric::Storage => self.panel.reset(),
                    metric => self.panel.show_metric(metric),
                }
                self.selected = Some(String::new());
            }
            None => self.order = Order::default(),
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, frame: &Frame) {
        let own_id = self.monitor.device();
        // An empty name stands for this device, whose name isn't known to who opened the page.
        if self.selected.as_deref() == Some("") {
            self.selected = Some(own_id.clone());
        }
        let others = frame.machines.iter().any(|machine| machine.id != own_id);
        let chosen = match &frame.scope {
            Scope::One(id) => Some(id.clone()),
            Scope::All => self.selected.clone().or((!others).then(|| own_id.clone())),
        };
        let own = chosen.as_ref().is_some_and(|id| *id == own_id);
        let need = Need {
            io: true,
            storage_only: false,
            processes: own && !self.pause,
            fleet: others || chosen.is_some() && !own,
        };
        let (minutes, panel) = (self.minutes, &mut self.panel);
        let seen = look(&self.monitor, ui.ctx(), "system-page", need, |state| {
            if own {
                panel.follow(state);
            }
            let device = chosen.clone().unwrap_or_default();
            let history = state.history(&device);
            // One reading before the left edge draws the line up to it.
            let shown = history.map_or_else(Vec::new, |history| {
                let end = history.back().map_or(0, |last| last.at);
                let first = history.partition_point(|row| row.at < end - minutes * 60_000 - 5000);
                history
                    .iter()
                    .skip(first.saturating_sub(2))
                    .cloned()
                    .collect()
            });
            let every = state.remote().map(|(id, _)| id);
            let every = every.chain([state.device()]);
            let every = every.filter(|_| device.is_empty()).map(|id| {
                let history = state.history(id);
                let end = history
                    .and_then(|history| history.back())
                    .map_or(0, |row| row.at);
                let recent = history.into_iter().flatten();
                // Another device tells its readings about ten seconds apart.
                let recent = recent.filter(|row| row.at >= end - 80_000);
                (id.to_owned(), recent.cloned().collect())
            });
            let shown = Shown {
                own: state.device().to_owned(),
                minutes: every.collect(),
                device,
                history: shown,
                others: state
                    .remote()
                    .map(|(id, reading)| (id.to_owned(), reading.clone()))
                    .collect(),
                local: state.local().cloned(),
                failed: state.failed(),
            };
            (state.generation, shown)
        });
        let Some((generation, shown)) = seen else {
            let look = Look::of(ui);
            ui.colored_label(look.readable(), phrase(ui, "Unavailable"));
            return;
        };
        if generation != self.generation {
            // Another device or another Hub has nothing to do with what was seen before.
            self.generation = generation;
            self.panel.reset();
            self.known.clear();
            (self.paused, self.order) = (None, Order::default());
        }
        let shown = if self.pause {
            Arc::clone(self.paused.get_or_insert_with(|| Arc::new(shown)))
        } else {
            self.paused = None;
            Arc::new(shown)
        };
        ScrollArea::vertical()
            .id_salt("dashboard-system")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                self.toolbar(ui, frame, &shown);
                ui.add_space(16.0);
                if shown.device.is_empty() {
                    self.fleet(ui, frame, &shown);
                } else {
                    self.device(ui, &shown);
                }
                ui.add_space(16.0);
            });
    }

    fn toolbar(&mut self, ui: &mut Ui, frame: &Frame, shown: &Shown) {
        const HEIGHT: f32 = 34.0;
        const PAUSE: f32 = 26.0;
        let look = Look::of(ui);
        let (_, bar) = ui.allocate_space(vec2(ui.available_width(), HEIGHT));
        let middle = bar.center().y;
        let pause =
            Rect::from_center_size(pos2(bar.right() - PAUSE / 2.0, middle), Vec2::splat(PAUSE));
        self.pause_button(ui, pause);
        let mut right = pause.left() - 10.0;
        if shown.device.is_empty() {
            right = self.order_strip(ui, right, middle);
            if shown.failed {
                let text = phrase(ui, "Hub unavailable");
                let text = cut(ui, text, font(ui, 12.0), look.readable(), 200.0);
                right = put(ui, pos2(right, middle), Align2::RIGHT_CENTER, text).left() - 10.0;
            }
        } else if !shown.history.is_empty() {
            let names = [1, 5, 15].map(|minutes| format!("{minutes} min"));
            let options = [1, 5, 15].into_iter().zip(names.iter().map(String::as_str));
            let options: Vec<_> = options.collect();
            right = strip(
                ui,
                pos2(right, middle),
                "range",
                &mut self.minutes,
                &options,
            )
            .left();
        }
        let mut at = pos2(bar.left(), middle);
        let room = right - 12.0;
        let quiet = look.readable();
        let machine = frame
            .machines
            .iter()
            .find(|machine| machine.id == shown.device);
        if self.selected.is_some() && frame.scope == Scope::All && frame.machines.len() > 1 {
            let words = format!("‹ {}", phrase(ui, "All devices"));
            if option(ui, &mut at, "fleet", &words).clicked() {
                self.selected = None;
                self.panel.reset();
            }
            at.x += 10.0;
            let kind = machine.map_or(Kind::Desktop, |machine| machine.kind);
            device_icons::paint(ui, kind, at + vec2(8.0, 0.0), 16.0, look.text);
            at.x += 26.0;
            let name = machine.map_or(shown.device.as_str(), |machine| &machine.name);
            let name = cut(ui, name, bold_font(ui, 16.0), look.text, room - at.x);
            at.x = put(ui, at, Align2::LEFT_CENTER, name).right() + 10.0;
        } else if shown.device.is_empty() {
            let count = self.ids(frame, shown).len();
            let words = crate::desktop_locale::fill(ui, "{count} devices", &[("count", &count)]);
            let words = cut(ui, &words, font(ui, 12.0), quiet, room - at.x);
            put(ui, at, Align2::LEFT_CENTER, words);
            return;
        }
        if let Some(last) = shown.history.last() {
            let words = if shown.device == shown.own {
                phrase(ui, "This device").to_owned()
            } else {
                clock(language(ui), last.at)
            };
            let words = cut(ui, &words, font(ui, 12.0), quiet, room - at.x);
            at.x = put(ui, at, Align2::LEFT_CENTER, words).right() + 15.0;
        }
        if let Some(machine) = machine.filter(|machine| !machine.stale) {
            self.activity(ui, at, machine, look);
        }
    }

    /// The sessions at work on a device and how fast they write.
    /// A click lists the models.
    fn activity(&self, ui: &mut Ui, at: Pos2, machine: &Machine, look: Look) {
        let rate = machine.rate.filter(|rate| rate.round() > 0.0);
        if machine.sessions == 0 && rate.is_none() {
            return;
        }
        let behind = ui.painter().add(Shape::Noop);
        let mut next = at;
        if machine.sessions > 0 {
            next.x = session_count(ui, at, machine.sessions, look.readable()) + 10.0;
        }
        if let Some(rate) = rate {
            let words = format!("{:.0} tok/s", rate.round());
            let words = cut(ui, &words, bold_font(ui, 12.0), look.success, f32::INFINITY);
            next.x = put(ui, next, Align2::LEFT_CENTER, words).right() + 6.0;
        } else {
            next.x -= 4.0;
        }
        let rect = Rect::from_x_y_ranges(at.x - 5.0..=next.x + 15.0, at.y - 11.0..=at.y + 11.0);
        let trigger = ui.interact(rect, ui.scope_id().with("sessions"), Sense::click());
        let name = format!("{} {}", phrase(ui, "Sessions"), machine.sessions);
        trigger.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
        let id = Popup::default_response_id(&trigger);
        let open = Popup::is_id_open(ui.ctx(), id);
        if open || trigger.hovered() {
            let fill = RectShape::filled(rect, 6, look.line(0.06));
            ui.painter().set(behind, fill);
        }
        focus_ring(ui, &trigger, rect, 6);
        let arrow = Rect::from_center_size(next + vec2(5.0, 0.0), Vec2::splat(10.0));
        let icon = if open {
            icons::CHEVRON_UP
        } else {
            icons::CHEVRON_DOWN
        };
        icons::paint(ui.painter(), icon, arrow, look.readable());
        let width = (ui.ctx().content_rect().width() - 16.0).min(320.0);
        let frame = eframe::egui::Frame::popup(ui.style()).inner_margin(Margin::symmetric(10, 8));
        Popup::menu(&trigger)
            .align(RectAlign::BOTTOM_END)
            .gap(6.0)
            .frame(frame)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .accessible_name(phrase(ui, "Live rate"))
            .show(|ui| {
                ui.set_width(width - 20.0);
                let rows = ScrollArea::vertical().max_height(224.0);
                rows.show(ui, |ui| models_ui(ui, machine, rate.is_some()));
            });
    }

    fn pause_button(&mut self, ui: &mut Ui, rect: Rect) {
        let look = Look::of(ui);
        let name = phrase(ui, if self.pause { "Resume" } else { "Pause" });
        let pressed = ui.interact(rect, ui.scope_id().with("pause"), Sense::click());
        pressed.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        let over = pressed.hovered() || pressed.has_focus();
        let line = Stroke::new(1.0, look.line(if over { 0.16 } else { 0.085 }));
        let fill = look.overlay(if over { 0.1 } else { 0.045 });
        bordered(ui.painter(), rect, 8, fill, line);
        let icon = if self.pause {
            icons::SYSTEM_PLAY
        } else {
            icons::SYSTEM_PAUSE
        };
        let place = Rect::from_center_size(rect.center(), Vec2::splat(14.0));
        icons::paint(ui.painter(), icon, place, look.text);
        if pressed.on_hover_text(name).clicked() {
            self.pause = !self.pause;
        }
    }

    /// The five tiles and what is below them.
    fn device(&mut self, ui: &mut Ui, shown: &Arc<Shown>) {
        let look = Look::of(ui);
        let own = shown.device == shown.own;
        let Some(reading) = shown
            .history
            .last()
            .filter(|_| !own || shown.local.is_some())
        else {
            let waits = own && !self.pause;
            let words = if waits {
                "Waiting for readings"
            } else {
                "Unavailable"
            };
            let words = cut(
                ui,
                phrase(ui, words),
                font(ui, 12.0),
                look.readable(),
                400.0,
            );
            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 20.0));
            put(ui, rect.left_center(), Align2::LEFT_CENTER, words);
            return;
        };
        let glide = self.glide(ui, shown, own);
        let chart = Chart {
            history: &shown.history,
            minutes: self.minutes,
            own,
            moves: !self.pause && motion::visible(ui),
            glide,
        };
        let wide = ui.ctx().viewport_rect().width();
        let gap = if wide <= 850.0 { 5.0 } else { 10.0 };
        let side = if wide <= 850.0 { 6.0 } else { 14.0 };
        let (_, row) = ui.allocate_space(vec2(ui.available_width(), 131.0));
        let width = (row.width() - 4.0 * gap) / 5.0;
        for (index, metric) in Metric::LIVE.into_iter().enumerate() {
            let left = row.left() + index as f32 * (width + gap);
            let rect = Rect::from_min_size(pos2(left, row.top()), vec2(width, row.height()));
            let active = self.panel.metric == metric && (self.panel.whole || !own);
            if self.tile(ui, rect, side, metric, reading, &chart, active) {
                self.panel.show_metric(metric);
            }
        }
        ui.add_space(16.0);
        if own {
            self.panel.show(ui, &chart, reading);
        } else {
            let height = (ui.ctx().viewport_rect().height() * 0.5).clamp(300.0, 460.0);
            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
            panel::whole(ui, rect, self.panel.metric, &chart, reading, None);
        }
    }

    /// How far the newest reading of another device has come in, from 0 to 1.
    fn glide(&mut self, ui: &Ui, shown: &Shown, own: bool) -> f64 {
        const SECONDS: f64 = 0.4;
        let Some(last) = shown.history.last().filter(|_| !own) else {
            return 1.0;
        };
        let now = ui.input(|input| input.time);
        let known = self.arrived.as_ref();
        let same = known.is_some_and(|(device, _, _)| *device == shown.device);
        if !same {
            self.arrived = Some((shown.device.clone(), last.at, now - SECONDS));
        } else if known.is_some_and(|(_, at, _)| *at != last.at) {
            self.arrived = Some((shown.device.clone(), last.at, now));
        }
        let since = self.arrived.as_ref().map_or(now, |(_, _, since)| *since);
        let part = ((now - since) / SECONDS).clamp(0.0, 1.0);
        if part < 1.0 {
            ui.ctx().request_repaint();
        }
        part
    }

    #[allow(clippy::too_many_arguments)]
    fn tile(
        &self,
        ui: &mut Ui,
        rect: Rect,
        side: f32,
        metric: Metric,
        reading: &Reading,
        chart: &Chart,
        active: bool,
    ) -> bool {
        let look = Look::of(ui);
        let dark = ui.visuals().dark_mode;
        let window = ui.ctx().viewport_rect().width();
        let ink = metric.ink(dark);
        let (field, second) = metric.fields();
        let name = phrase(ui, metric.name());
        let id = ui.scope_id().with(("tile", metric));
        let pressed = ui.interact(rect, id, Sense::click());
        pressed.widget_info(|| WidgetInfo::selected(Role::Button, true, active, name));
        let (fill, line) = if active {
            (look.tint(ink, 0.1), look.tint(ink, 0.5))
        } else if pressed.hovered() {
            (
                over(look.tint(ink, 0.07), look.overlay(0.04)),
                look.line(0.1),
            )
        } else {
            (look.overlay(0.04), look.line(0.1))
        };
        bordered(ui.painter(), rect, 17, fill, Stroke::new(1.0, line));
        focus_ring(ui, &pressed, rect, 17);
        let small = window <= 850.0;
        let inner = rect.shrink2(vec2(side + 1.0, if small { 10.0 } else { 15.0 }));
        // The heading, with a second figure at its end.
        let head = inner.top() + 10.0;
        let mark = pos2(inner.left() + 9.0, head);
        marks::paint_named(ui, metric.mark(), mark, 18.0, ink);
        let gap = if small { 4.0 } else { 8.0 };
        let size = if small { 12.0 } else { 14.0 };
        let left = inner.left() + 18.0 + gap;
        let title = cut(
            ui,
            name,
            bold_font(ui, size),
            look.text,
            inner.right() - left,
        );
        let title = put(ui, pos2(left, head - 1.0), Align2::LEFT_CENTER, title);
        let sensors = self.panel.sensors().filter(|_| chart.own);
        let celsius = sensors.and_then(|sensors| match metric {
            Metric::Cpu => sensors.cpu_celsius,
            Metric::Gpu => sensors.gpu_celsius,
            _ => None,
        });
        let end = pos2(inner.right(), head);
        let room = inner.right() - title.right() - 8.0;
        if let Some(celsius) = celsius {
            let words = cut(
                ui,
                &format!("{celsius:.0} °C"),
                bold_font(ui, 12.0),
                ink,
                room,
            );
            let place = Align2::RIGHT_CENTER.anchor_size(end, words.size() + vec2(12.0, 4.0));
            ui.painter().rect_filled(place, 6, look.tint(ink, 0.1));
            put(ui, place.center(), Align2::CENTER_CENTER, words);
        } else if window > 1040.0 {
            let note = match (second, metric) {
                (Some((other, [_, name])), _) => {
                    let name = phrase(ui, name);
                    format!("{name} {}", amount(other, reading.get(other), false))
                }
                (None, Metric::Memory) => amount(Field::Cpu, percent(metric, reading), false),
                _ => String::new(),
            };
            let note = cut(ui, &note, font(ui, 11.0), look.readable(), room);
            put(ui, end, Align2::RIGHT_CENTER, note);
        }
        // The value, on one line with the small words around it.
        let size = if small {
            13.0
        } else {
            (window * 0.018).clamp(15.0, 26.0)
        };
        let base = inner.top() + 50.0;
        let mut left = inner.left();
        if let Some((_, [name, _])) = second.filter(|_| window > 1040.0) {
            let words = cut(ui, phrase(ui, name), font(ui, 12.0), ink, inner.width());
            left = on_line(ui, pos2(left, base), words).right() + 6.0;
        }
        let words = amount(field, reading.get(field), false);
        let words = cut(
            ui,
            &words,
            bold_font(ui, size),
            look.text,
            inner.right() - left,
        );
        left = on_line(ui, pos2(left, base), words).right() + 6.0;
        if metric == Metric::Memory && window >= 1080.0 {
            let words = format!("/ {}", amount(field, Some(reading.total), false));
            let words = cut(
                ui,
                &words,
                font(ui, 12.0),
                look.readable(),
                inner.right() - left,
            );
            on_line(ui, pos2(left, base), words);
        }
        let plot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 34.0), inner.max);
        chart.draw(ui, plot, metric, Line::Small);
        pressed.clicked()
    }

    /// All devices in the order they were met, this one first.
    fn ids(&mut self, frame: &Frame, shown: &Shown) -> Vec<String> {
        let mut known = vec![&shown.own];
        known.extend(shown.others.iter().map(|(id, _)| id));
        known.extend(frame.machines.iter().map(|machine| &machine.id));
        self.known.retain(|id| known.contains(&id));
        for id in known {
            if !id.is_empty() && !self.known.contains(id) {
                self.known.push(id.clone());
            }
        }
        self.known.clone()
    }

    fn order_strip(&mut self, ui: &mut Ui, right: f32, middle: f32) -> f32 {
        let mut options = vec![(Order::AsKnown, phrase(ui, "Default").to_owned())];
        let metrics = Metric::ALL.map(|metric| (Order::By(metric), phrase(ui, metric.name())));
        options.extend(metrics.map(|(order, name)| (order, name.to_owned())));
        options.push((Order::Rate, "tok/s".to_owned()));
        for (order, name) in &mut options {
            if *order == self.order && *order != Order::AsKnown {
                name.push_str(" ↓");
            }
        }
        let options: Vec<_> = options
            .iter()
            .map(|(order, name)| (*order, name.as_str()))
            .collect();
        let was = self.order;
        let place = strip(ui, pos2(right, middle), "order", &mut self.order, &options);
        if self.pause {
            self.order = was;
        }
        place.left() - 10.0
    }

    /// A card for each device.
    fn fleet(&mut self, ui: &mut Ui, frame: &Frame, shown: &Shown) {
        let mut ids = self.ids(frame, shown);
        let reading = |id: &str| {
            if id == shown.own {
                return shown.local.as_ref();
            }
            let mut others = shown.others.iter();
            others.find(|(known, _)| known == id).map(|(_, row)| row)
        };
        let machine = |id: &str| frame.machines.iter().find(|machine| machine.id == id);
        let score = |id: &String| match self.order {
            Order::AsKnown => 0.0,
            Order::Rate => machine(id).and_then(|machine| machine.rate).unwrap_or(-1.0),
            Order::By(metric) => reading(id).map_or(-2.0, |row| {
                let (field, second) = metric.fields();
                let Some((other, _)) = second else {
                    return percent(metric, row).unwrap_or(-1.0);
                };
                let both = [row.get(field), row.get(other)];
                both.into_iter()
                    .flatten()
                    .reduce(|a, b| a + b)
                    .unwrap_or(-1.0)
            }),
        };
        ids.sort_by(|a, b| score(b).total_cmp(&score(a)));
        for (index, id) in ids.iter().enumerate() {
            if index > 0 {
                ui.add_space(14.0);
            }
            let own = *id == shown.own;
            let minute = shown.minutes.get(id).map_or(&[][..], Vec::as_slice);
            if card(
                ui,
                id,
                own,
                reading(id).map(|row| (row, minute)),
                machine(id),
            ) {
                self.selected = Some(id.clone());
                self.panel.reset();
            }
        }
    }
}

/// A colour on top of another, both of which let the ground through.
fn over(top: Color32, below: Color32) -> Color32 {
    let share = 1.0 - f32::from(top.a()) / 255.0;
    let below = below.gamma_multiply(share);
    let [r, g, b, a] =
        [0, 1, 2, 3].map(|part| top.to_array()[part].saturating_add(below.to_array()[part]));
    Color32::from_rgba_premultiplied(r, g, b, a)
}

fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: u8) {
    if crate::desktop_look::outlined(response) {
        let line = Stroke::new(2.0, Look::of(ui).accent);
        let rect = rect.expand(2.0);
        ui.painter()
            .rect_stroke(rect, radius + 2, line, StrokeKind::Inside);
    }
}

/// Draws a text whose letters stand on a line at the height of `at`.
fn on_line(ui: &Ui, at: Pos2, galley: Arc<Galley>) -> Rect {
    let row = galley.rows.first();
    let glyph = row.and_then(|row| row.glyphs.first());
    let ascent = glyph.map_or(galley.size().y, |glyph| glyph.pos.y);
    put(ui, at - vec2(0.0, ascent), Align2::LEFT_TOP, galley)
}

/// The models of a device with how fast they write.
fn models_ui(ui: &mut Ui, machine: &Machine, live: bool) {
    let look = Look::of(ui);
    let quiet = look.readable();
    ui.spacing_mut().item_spacing.y = 8.0;
    if machine.models.is_empty() {
        let words = if live {
            "Unavailable"
        } else {
            "Waiting for readings"
        };
        let words = RichText::new(phrase(ui, words)).font(font(ui, 12.0));
        ui.label(words.color(quiet));
    }
    for (model, rate) in &machine.models {
        let (_, row) = ui.allocate_space(vec2(ui.available_width(), 16.0));
        let mark = marks::Mark::Vendor(model_vendor(model));
        let at = row.left_center() + vec2(6.0, 0.0);
        marks::paint(ui, mark, at, 12.0, look.text);
        let rate = format!("{rate:.0} tok/s");
        let rate = cut(ui, &rate, font(ui, 12.0), quiet, 120.0);
        let rate = put(ui, row.right_center(), Align2::RIGHT_CENTER, rate);
        let room = rate.left() - row.left() - 28.0;
        let name = cut(ui, model, font(ui, 12.0), look.text, room);
        put(
            ui,
            row.left_center() + vec2(20.0, 0.0),
            Align2::LEFT_CENTER,
            name,
        );
    }
}

/// How many sessions are at work, after their icon. Returns where it ends.
fn session_count(ui: &Ui, at: Pos2, count: usize, color: Color32) -> f32 {
    let icon = Rect::from_center_size(at + vec2(7.0, 0.0), Vec2::splat(14.0));
    icons::paint(ui.painter(), icons::SESSIONS, icon, color);
    let words = cut(ui, &count.to_string(), font(ui, 12.0), color, 100.0);
    put(ui, at + vec2(18.0, 0.0), Align2::LEFT_CENTER, words).right()
}

/// A button without a frame until the pointer is over it. `at` moves behind it.
fn option(ui: &mut Ui, at: &mut Pos2, name: &str, words: &str) -> Response {
    let look = Look::of(ui);
    let galley = cut(ui, words, font(ui, 12.0), look.text, 300.0);
    let size = galley.size() + vec2(20.0, 12.0);
    let rect = Align2::LEFT_CENTER.anchor_size(*at, size);
    let pressed = ui.interact(rect, ui.scope_id().with(name), Sense::click());
    pressed.widget_info(|| WidgetInfo::labeled(Role::Button, true, words));
    if pressed.hovered() {
        ui.painter().rect_filled(rect, 7, look.line(0.1));
    }
    focus_ring(ui, &pressed, rect, 7);
    put(ui, rect.center(), Align2::CENTER_CENTER, galley);
    at.x = rect.right();
    pressed
}

/// Choices beside each other, which end at `right`. Returns where they are.
fn strip<T: Copy + PartialEq>(
    ui: &mut Ui,
    right: Pos2,
    name: &str,
    value: &mut T,
    options: &[(T, &str)],
) -> Rect {
    let look = Look::of(ui);
    let words: Vec<_> = options
        .iter()
        .map(|(_, name)| cut(ui, name, font(ui, 12.0), look.text, 200.0))
        .collect();
    let wide = |galley: &Arc<Galley>| galley.size().x.ceil() + 20.0;
    let height = words.first().map_or(16.0, |galley| galley.size().y.ceil()) + 12.0;
    let width = words.iter().map(|galley| wide(galley) + 2.0).sum::<f32>() + 4.0;
    let rect = Align2::RIGHT_CENTER.anchor_size(right, vec2(width, height + 6.0));
    // As in the original it is a little darker than the page in every theme.
    ui.painter()
        .rect_filled(rect, 9, Color32::from_black_alpha(41));
    let mut left = rect.left() + 3.0;
    for ((choice, label), galley) in options.iter().zip(words) {
        let place = Rect::from_min_size(pos2(left, rect.top() + 3.0), vec2(wide(&galley), height));
        left = place.right() + 2.0;
        let id = ui.scope_id().with((name, label));
        let pressed = ui.interact(place, id, Sense::click());
        let on = choice == value;
        pressed.widget_info(|| WidgetInfo::selected(Role::Button, true, on, label));
        if on || pressed.hovered() {
            ui.painter().rect_filled(place, 7, look.line(0.1));
        }
        focus_ring(ui, &pressed, place, 7);
        put(ui, place.center(), Align2::CENTER_CENTER, galley);
        if pressed.clicked() {
            *value = *choice;
        }
    }
    rect
}

/// A bar that is filled up to a share.
fn track(ui: &Ui, rect: Rect, share: Option<f64>, ink: Color32) {
    let painter = ui.painter();
    painter.rect_filled(rect, 4, Look::of(ui).line(0.1));
    let share = share.unwrap_or_default().clamp(0.0, 100.0) as f32 / 100.0;
    let filled = rect.with_max_x(rect.left() + rect.width() * share);
    if filled.width() > 0.0 {
        painter.rect_filled(filled, 4, ink);
    }
}

/// One device in the list of all. Returns whether it was opened.
fn card(
    ui: &mut Ui,
    id: &str,
    own: bool,
    reading: Option<(&Reading, &[Reading])>,
    machine: Option<&Machine>,
) -> bool {
    let look = Look::of(ui);
    let window = ui.ctx().viewport_rect().width();
    // The words below 1120 pixels are two lines, and below 720 the parts too.
    let height = match reading {
        None => 67.0,
        Some(_) if window <= 1120.0 => 265.0,
        Some(_) => 257.0,
    };
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let name = machine.map_or(id, |machine| &machine.name);
    let id = ui.scope_id().with(("device", id));
    let sense = if reading.is_some() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let pressed = ui.interact(rect, id, sense);
    pressed.widget_info(|| WidgetInfo::labeled(Role::Button, reading.is_some(), name));
    let line = Stroke::new(1.0, look.line(0.1));
    let fill = match (reading, pressed.hovered()) {
        (None, _) => Color32::TRANSPARENT,
        (_, true) => over(look.tint(look.text, 0.07), look.overlay(0.04)),
        _ => look.overlay(0.04),
    };
    bordered(ui.painter(), rect, 17, fill, line);
    focus_ring(ui, &pressed, rect, 17);
    let down = if reading.is_some() { 20.5 } else { 14.0 };
    let inner = rect.shrink2(vec2(23.0, down));
    let quiet = look.readable();
    let text = if reading.is_some() { look.text } else { quiet };
    // What it is, and what it does at the end of the line.
    let middle = inner.top() + 19.0;
    let kind = machine.map_or(Kind::Desktop, |machine| machine.kind);
    device_icons::paint(ui, kind, pos2(inner.left() + 11.5, middle), 23.0, text);
    let mut right = inner.right();
    if let Some(machine) = machine.filter(|machine| !machine.stale) {
        let rate = machine.rate.unwrap_or(0.0);
        let unit = cut(ui, " tok/s", font(ui, 12.0), quiet, 100.0);
        right = put(ui, pos2(right, middle + 1.0), Align2::RIGHT_CENTER, unit).left();
        let ink = if rate.round() > 0.0 { text } else { quiet };
        let words = cut(
            ui,
            &format!("{:.0}", rate.round()),
            bold_font(ui, 17.0),
            ink,
            200.0,
        );
        right = put(ui, pos2(right, middle), Align2::RIGHT_CENTER, words).left() - 12.0;
    }
    if let Some(count) = machine.map(|machine| machine.sessions).filter(|n| *n > 0) {
        if right < inner.right() {
            let height = middle - 9.0..=middle + 9.0;
            ui.painter().vline(right, height, line);
            right -= 10.0;
        }
        let words = cut(ui, &count.to_string(), font(ui, 12.0), quiet, 100.0);
        right -= 18.0 + words.size().x;
        session_count(ui, pos2(right, middle), count, quiet);
        right -= 10.0;
    }
    let left = inner.left() + 33.0;
    let room = right - left;
    let words = cut(ui, name, bold_font(ui, 16.0), text, room);
    put(ui, pos2(left, inner.top() - 1.0), Align2::LEFT_TOP, words);
    let status = match reading {
        None => phrase(ui, "Unavailable").to_owned(),
        Some(_) if own => phrase(ui, "This device").to_owned(),
        Some((reading, _)) => {
            let age = (chrono::Utc::now().timestamp_millis() - reading.at).max(0) / 1000;
            if age == 0 {
                phrase(ui, "just now").to_owned()
            } else {
                crate::desktop_locale::fill(ui, "Updated {n}s ago", &[("n", &age)])
            }
        }
    };
    let system = machine.map_or("", |machine| &machine.system);
    let words = if system.is_empty() {
        status
    } else {
        format!("{system}  ·  {status}")
    };
    let words = cut(ui, &words, font(ui, 12.0), quiet, room);
    put(ui, pos2(left, inner.top() + 22.0), Align2::LEFT_TOP, words);
    let Some((reading, minute)) = reading else {
        return false;
    };
    let top = inner.top() + 39.0 + 16.0;
    ui.painter().hline(inner.x_range(), top, line);
    let gap = if window <= 960.0 {
        16.0
    } else {
        (window * 0.03).clamp(20.0, 48.0)
    };
    let width = (inner.width() - 3.0 * gap) / 4.0;
    let below = window <= 1120.0;
    let height = if below { 82.0 } else { 74.0 };
    let metrics = Metric::ALL.into_iter();
    let shares = metrics.filter(|metric| metric.fields().1.is_none());
    for (index, metric) in shares.enumerate() {
        let left = inner.left() + index as f32 * (width + gap);
        let place = Rect::from_min_size(pos2(left, top + 16.0), vec2(width, height));
        peer_metric(ui, place, metric, reading, below);
    }
    let top = top + 16.0 + height + 16.0;
    ui.painter().hline(inner.x_range(), top, line);
    let width = (inner.width() - gap) / 2.0;
    for (index, metric) in [Metric::Network, Metric::Disk].into_iter().enumerate() {
        let left = inner.left() + index as f32 * (width + gap);
        let place = Rect::from_min_size(pos2(left, top + 14.0), vec2(width, 41.0));
        transfer(ui, place, metric, reading, minute, own);
    }
    pressed.clicked()
}

/// A share of one part of a device. `below` puts the small words under it.
fn peer_metric(ui: &Ui, rect: Rect, metric: Metric, reading: &Reading, below: bool) {
    let look = Look::of(ui);
    let (quiet, ink) = (look.readable(), metric.ink(ui.visuals().dark_mode));
    let head = rect.top() + 10.5;
    marks::paint_named(ui, metric.mark(), pos2(rect.left() + 8.0, head), 16.0, ink);
    let title = phrase(ui, metric.name());
    let title = cut(ui, title, font(ui, 13.0), quiet, rect.width() - 23.0);
    let at = pos2(rect.left() + 23.0, head);
    put(ui, at, Align2::LEFT_CENTER, title);
    let share = percent(metric, reading);
    let words = amount(Field::Cpu, share, false);
    let size = if below { 19.0 } else { 21.0 };
    let words = cut(ui, &words, bold_font(ui, size), look.text, rect.width());
    let note = match (metric, reading.storage) {
        (Metric::Memory, _) => {
            let [used, all] =
                [reading.ram, reading.total].map(|bytes| amount(Field::Ram, Some(bytes), false));
            format!("{used} / {all}")
        }
        (Metric::Storage, Some([_, free])) => available(ui, free),
        _ => String::new(),
    };
    if below {
        put(ui, rect.min + vec2(0.0, 22.0), Align2::LEFT_TOP, words);
        let note = cut(ui, &note, font(ui, 11.0), quiet, rect.width());
        put(ui, rect.min + vec2(0.0, 47.0), Align2::LEFT_TOP, note);
    } else {
        let base = rect.top() + 48.0;
        let end = on_line(ui, pos2(rect.left(), base), words).right() + 8.0;
        let note = cut(ui, &note, font(ui, 11.0), quiet, rect.right() - end);
        on_line(ui, pos2(end, base), note);
    }
    let bar = pos2(rect.left(), rect.bottom() - 10.0);
    let bar = Rect::from_min_size(bar, vec2(rect.width(), 5.0));
    track(ui, bar, share, ink);
}

/// How much of a disk is free, such as "512.1 GB available".
fn available(ui: &Ui, free: f64) -> String {
    crate::desktop_locale::fill(ui, "{size} available", &[("size", &size(free))])
}

/// What goes over the network or the disk in both directions, with the last minute behind them.
fn transfer(ui: &Ui, rect: Rect, metric: Metric, reading: &Reading, minute: &[Reading], own: bool) {
    let (field, Some((other, _))) = metric.fields() else {
        return;
    };
    let look = Look::of(ui);
    let dark = ui.visuals().dark_mode;
    let small = ui.ctx().viewport_rect().width() <= 960.0;
    let names = if metric == Metric::Network {
        [Text::NetworkDownload, Text::NetworkUpload].map(|name| language(ui).text(name))
    } else {
        ["Disk read", "Disk write"].map(|name| phrase(ui, name))
    };
    // They point down and up for the network, and right and left for the disk.
    let turns = match metric {
        Metric::Network => [-1.0, 1.0],
        _ => [2.0, 0.0],
    };
    let inks = [metric.ink(dark), second_ink(dark)];
    let gap = if small { 7.0 } else { 12.0 };
    let texts = [0, 1].map(|index| {
        let name = cut(
            ui,
            names[index],
            font(ui, 12.0),
            look.readable(),
            rect.width(),
        );
        let value = amount(
            [field, other][index],
            reading.get([field, other][index]),
            false,
        );
        let (value, unit) = value.split_once(' ').unwrap_or((&value, ""));
        let size = if small { 16.0 } else { 18.0 };
        let value = cut(ui, value, bold_font(ui, size), look.text, rect.width());
        let unit = cut(ui, unit, font(ui, 12.0), look.readable(), rect.width());
        (name, value, unit)
    });
    let least = texts.each_ref().map(|(name, value, unit)| {
        (name.size().x + 22.0).max(value.size().x + 4.0 + unit.size().x)
    });
    let part = (rect.width() - 2.0 * gap) / 4.0;
    let widths = least.map(|least| {
        if small {
            least.max(84.0)
        } else {
            least.max(part)
        }
    });
    let mut left = rect.left();
    for (index, (name, value, unit)) in texts.into_iter().enumerate() {
        let icon = Rect::from_center_size(pos2(left + 8.0, rect.top() + 8.0), Vec2::splat(16.0));
        arrow(ui, icon, turns[index], inks[index]);
        put(
            ui,
            pos2(left + 22.0, rect.top() + 8.0),
            Align2::LEFT_CENTER,
            name,
        );
        let base = pos2(left, rect.top() + 38.0);
        let end = on_line(ui, base, value).right() + 4.0;
        on_line(ui, pos2(end, base.y), unit);
        left += widths[index] + gap;
    }
    let height = if small { 30.0 } else { 38.0 };
    let plot = Rect::from_x_y_ranges(
        left..=rect.right().max(left),
        rect.center().y - height / 2.0..=rect.center().y + height / 2.0,
    );
    if plot.width() < 8.0 {
        return;
    }
    let end = minute.last().map_or(0, |last| last.at);
    let recent = minute.iter().filter(|row| row.at >= end - 60_000);
    let most = recent.flat_map(|row| [row.get(field), row.get(other)]);
    let most = most.flatten().fold(1.0, f64::max);
    for (field, ink, width) in [(field, inks[0], 1.55), (other, inks[1], 1.35)] {
        let spark = Spark {
            ink,
            width,
            filled: width > 1.5,
            fades: true,
            far: if own { 3000 } else { 18_500 },
        };
        spark.draw(ui, plot, minute, |row| {
            row.get(field).map(|value| value / most * 100.0)
        });
    }
}

/// An arrow to the left, turned so many quarters clockwise.
fn arrow(ui: &Ui, rect: Rect, turns: f32, ink: Color32) {
    let turn = eframe::egui::emath::Rot2::from_angle(turns * std::f32::consts::FRAC_PI_2);
    let unit = rect.width() / 24.0;
    let line = Stroke::new(2.0 * unit, ink);
    let place = |[x, y]: [f32; 2]| rect.center() + turn * (vec2(x - 12.0, y - 12.0) * unit);
    for points in [
        &[[12.0, 19.0], [5.0, 12.0], [12.0, 5.0]][..],
        &[[19.0, 12.0], [5.0, 12.0]],
    ] {
        let points = points.iter().copied().map(place).collect();
        ui.painter().add(Shape::line(points, line));
    }
}

#[cfg(test)]
mod tests;
