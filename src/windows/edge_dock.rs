mod cards;
mod geometry;
#[cfg_attr(target_os = "linux", path = "unix/glass.rs")]
#[cfg_attr(target_os = "macos", path = "mac/glass.rs")]
mod glass;
mod hover;
mod items;
mod native;
mod places;
mod rail_motion;
mod shape;
mod stack;

use super::codex_limits::account_switch::{Buttons, Cli};
use super::{
    Action,
    appearance::{Glass, Palette, TextSize},
    currency, dispatch,
    display_options::Options,
    limit_readings::{self, Provider, Quota},
    limit_settings::{self, QuotaHistory},
    profile_json, session_settings,
    surface::{Display, Rect, displays},
    surface_facts::{self, Facts},
    system_monitor::{Metric, dock::Watch},
};
use crate::desktop_locale::{self, Language, Text, language, language_of, phrase};
use crate::desktop_look::rows::{
    card, hero, menu, note, slider, surface, undo, undo_choices, undo_menu, undo_switch,
};
use crate::system_monitor::service::{Monitor, Need};
pub(super) use cards::{Kind, Line, Meter};
use eframe::egui::{Context, Ui};
use geometry::{Card, Edge, OFFSET, Place, Scales, rail_length};
use items::{Cell, Item};
use places::{Home, Moved};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Instant;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Layout {
    enabled: bool,
    #[serde(deserialize_with = "profile_json::read_known")]
    edge: Edge,
    display: Option<String>,
    /// How far down the single dock sits.
    #[serde(deserialize_with = "places::read_offset")]
    offset: u16,
    /// How far across the screen the single dock floats.
    #[serde(
        deserialize_with = "places::read_across",
        skip_serializing_if = "Option::is_none"
    )]
    across: Option<u16>,
    /// A dock on every display instead of the chosen one.
    all_displays: bool,
    /// `None` follows `edge`, which stays with the single dock.
    #[serde(
        deserialize_with = "profile_json::read_known",
        skip_serializing_if = "Option::is_none"
    )]
    all_displays_edge: Option<Edge>,
    /// Where the dock of each display was dragged to.
    #[serde(
        deserialize_with = "places::read_places",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    places: BTreeMap<String, Place>,
    auto_hide: bool,
    /// Older settings only have `auto_hide`.
    #[serde(
        deserialize_with = "profile_json::read_known",
        skip_serializing_if = "Option::is_none"
    )]
    mode: Option<Visibility>,
    #[serde(deserialize_with = "profile_json::read_known")]
    trigger_range: TriggerRange,
    hide_on_fullscreen: bool,
    #[serde(deserialize_with = "profile_json::read_known")]
    size: Size,
    custom_scale: u8,
    /// `None` follows the rail.
    #[serde(deserialize_with = "profile_json::read_known")]
    detail_size: Option<Size>,
    detail_custom_scale: u8,
    glass: GlassStyle,
    warn_colors: bool,
    /// The ring of a tool at work turns.
    running_mark: bool,
    /// The accounts whose limits the dock leaves out.
    hidden_accounts: Vec<u64>,
    #[serde(deserialize_with = "profile_json::read_known")]
    quota_history: QuotaHistory,
    /// The three rows of a dock from before new ones began with the limits. A file that says
    /// nothing about them is such a dock.
    #[serde(default = "first_rows", deserialize_with = "read_order")]
    order: Option<[Card; 3]>,
    /// `None` keeps the rows in `order`, or shows the connected limits without them.
    #[serde(
        deserialize_with = "read_items",
        skip_serializing_if = "Option::is_none"
    )]
    items: Option<Vec<Item>>,
    /// The providers with a reading, in the order of the limits.
    #[serde(skip)]
    connected: Vec<Provider>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Visibility {
    AutoHide,
    Always,
    AlwaysExceptFullScreen,
}

impl Visibility {
    const ALL: [Self; 3] = [Self::AutoHide, Self::Always, Self::AlwaysExceptFullScreen];

    fn label(self) -> &'static str {
        match self {
            Self::AutoHide => "Auto-hide",
            Self::Always => "Always visible",
            Self::AlwaysExceptFullScreen => "Fullscreen auto-hide",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum TriggerRange {
    #[default]
    Rail,
    Handle,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Size {
    Small,
    #[default]
    Medium,
    Large,
    Custom,
}

impl Size {
    const ALL: [(Self, &str); 4] = [
        (Self::Small, "Small"),
        (Self::Medium, "Medium"),
        (Self::Large, "Large"),
        (Self::Custom, "Custom"),
    ];
    const CUSTOM: std::ops::RangeInclusive<u8> = 75..=150;

    fn percent(self, custom: u8) -> u32 {
        match self {
            Self::Small => 85,
            Self::Medium => 100,
            Self::Large => 125,
            Self::Custom => custom
                .clamp(*Self::CUSTOM.start(), *Self::CUSTOM.end())
                .into(),
        }
    }
}

/// The material behind the dock.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum GlassStyle {
    #[default]
    Inherit,
    System,
    Transparent,
}

impl GlassStyle {
    const ALL: [Self; 3] = [Self::Inherit, Self::System, Self::Transparent];

    fn label(self) -> Text {
        match self {
            Self::Inherit => Text::DashboardBackgroundInherit,
            Self::System => Text::GlassBackdropSystem,
            Self::Transparent => Text::GlassBackdropTransparent,
        }
    }

    fn over(self, widget: Glass) -> Glass {
        Glass {
            blur: match self {
                Self::Inherit => widget.blur,
                Self::System => true,
                Self::Transparent => false,
            },
            ..widget
        }
    }
}

/// Returns whether the pointer still holds the slider.
fn scale_row(ui: &mut Ui, label: &str, percent: &mut u8, first: u8) -> bool {
    let undo = undo(ui, label, *percent != first);
    let (reset, response) = slider(ui, label, undo.as_deref(), percent, Size::CUSTOM, 5.0);
    if reset {
        *percent = first;
    }
    response.is_some_and(|response| response.dragged())
}

#[derive(Clone, Copy)]
pub(super) enum Shortcut {
    Toggle,
    Mode(Visibility),
    Side(Edge),
}

/// What a dock on the screen tells the app.
#[derive(Debug)]
pub(super) enum Event {
    Moved(Moved),
    /// A click on the live rate, to read it in the other unit.
    Unit {
        per_minute: bool,
    },
    /// A click on the button that Codex gets the account of this slot with.
    Account(Cli, u64),
    /// The rail can be seen now, or no longer.
    Seen,
    /// A display was added, removed or changed.
    Displays,
}

/// A new dock shows no more than so many of the connected limits.
const NEW_LIMITS: usize = 3;
const SAVE_FAILED: &str = "Could not save Edge Dock settings.";
const READ_FAILED: &str = "Could not read saved Edge Dock settings.";

impl Default for Layout {
    fn default() -> Self {
        Self {
            enabled: false,
            edge: Edge::Right,
            display: None,
            offset: OFFSET,
            across: None,
            all_displays: false,
            all_displays_edge: None,
            places: BTreeMap::new(),
            auto_hide: true,
            mode: None,
            trigger_range: TriggerRange::default(),
            hide_on_fullscreen: true,
            size: Size::default(),
            custom_scale: 100,
            detail_size: None,
            detail_custom_scale: 100,
            glass: GlassStyle::default(),
            warn_colors: false,
            running_mark: true,
            hidden_accounts: Vec::new(),
            quota_history: QuotaHistory::default(),
            order: None,
            items: None,
            connected: Vec::new(),
        }
    }
}

impl Layout {
    fn items(&self) -> Vec<Item> {
        let first = |card| match card {
            Card::Usage => Item::TODAY,
            Card::Sessions => Item::RECENT,
            Card::Limits => Item::QUOTA,
        };
        match (&self.items, self.order) {
            (Some(items), _) => items.clone(),
            (None, Some(order)) => order.map(first).to_vec(),
            (None, None) => {
                let connected = self.connected.iter().take(NEW_LIMITS);
                connected.copied().map(Item::limits).collect()
            }
        }
    }

    /// Whether it still has the rows a new dock begins with.
    fn is_new(&self) -> bool {
        self.items.is_none() && self.order.is_none()
    }

    /// Whether each cell of the rail has a ring.
    fn rings(&self) -> Vec<bool> {
        let items = self.items();
        let ring =
            |item: &Item| matches!(item, Item::Limits { .. } | Item::System { metric: Some(_) });
        items.iter().map(ring).collect()
    }

    fn visibility(&self) -> Visibility {
        self.mode.unwrap_or(if self.auto_hide {
            Visibility::AutoHide
        } else {
            Visibility::Always
        })
    }

    fn set_visibility(&mut self, mode: Visibility) {
        if self.visibility() != mode {
            self.mode = Some(mode);
            self.auto_hide = mode == Visibility::AutoHide;
        }
    }

    /// Fullscreen auto-hide keeps the handle within reach instead.
    fn hides_on_fullscreen(&self) -> bool {
        self.hide_on_fullscreen && !self.collapses_on_fullscreen()
    }

    fn collapses_on_fullscreen(&self) -> bool {
        self.visibility() == Visibility::AlwaysExceptFullScreen
    }

    /// An enlarged rail stops growing when it reaches the work area.
    fn scales(&self, dpi: u32, work: Rect, edge: Edge) -> Scales {
        let scale = |percent| (dpi * percent + 50) / 100;
        let length = rail_length(&self.rings(), edge) as u32;
        let room = if edge.horizontal() {
            work.width
        } else {
            work.height
        };
        let fitting = room.max(0) as u32 * 96 / (length + 16);
        let rail = scale(self.size.percent(self.custom_scale));
        let rail = rail.min(fitting.max(dpi));
        let detail = self
            .detail_size
            .map(|size| scale(size.percent(self.detail_custom_scale)));
        Scales {
            dpi,
            rail,
            card: detail.unwrap_or(rail),
        }
    }
}

fn read_items<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<Item>>, D::Error> {
    Ok(surface_facts::known_items(deserializer)?.map(items::normalized))
}

fn first_rows() -> Option<[Card; 3]> {
    Some(Card::ALL)
}

fn read_order<'de, D>(deserializer: D) -> Result<Option<[Card; 3]>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    if value.is_null() {
        return Ok(None);
    }
    let cards = value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| value.as_str())
        .map(|name| serde_json::Value::String(name.to_ascii_lowercase()))
        .filter_map(|value| Card::deserialize(value).ok());
    let mut order = Card::ALL;
    let mut seen = 0;
    for card in cards.chain(Card::ALL) {
        if !order[..seen].contains(&card) {
            order[seen] = card;
            seen += 1;
        }
    }
    Ok(Some(order))
}

#[derive(Clone, Debug, PartialEq)]
struct Readouts {
    cells: Vec<Cell>,
    scope: Option<&'static str>,
    language: Language,
    palette: Palette,
    text_size: TextSize,
    glass: Glass,
}

pub(super) struct Dock {
    path: PathBuf,
    saved: Layout,
    unreadable: bool,
    message: Option<&'static str>,
    unavailable: bool,
    /// The saved settings while a slider previews another size.
    before_drag: Option<Layout>,
    displays: Option<Vec<Display>>,
    windows: BTreeMap<Home, native::Window>,
    /// Whether `windows` has the docks that the settings and displays need.
    placed: bool,
    sender: Sender<Action>,
    /// The providers that are on, in the order of the limits.
    providers: Vec<Provider>,
    last_style: Option<(
        Palette,
        Language,
        TextSize,
        rail_motion::Style,
        [bool; 2],
        Glass,
    )>,
    last_forecast: Option<String>,
    switches: Buttons,
    /// Whether the monitor of the system is on.
    monitored: bool,
    system: Watch,
    expiry: Option<Instant>,
    dirty: bool,
    benchmark: bool,
}

impl Dock {
    pub(super) fn open(root: &Path, sender: Sender<Action>, benchmark: bool) -> Self {
        let path = root.join("edge-dock.json");
        let (saved, unreadable) = match profile_json::read::<Layout>(&path) {
            Ok(layout) => (layout, false),
            Err(_) => (Layout::default(), true),
        };
        Self {
            path,
            saved,
            unreadable,
            message: None,
            unavailable: false,
            before_drag: None,
            displays: None,
            windows: BTreeMap::new(),
            placed: false,
            sender,
            providers: Vec::new(),
            last_style: None,
            last_forecast: None,
            switches: Vec::new(),
            monitored: false,
            system: Watch::default(),
            expiry: None,
            dirty: true,
            benchmark,
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.saved.enabled
    }

    /// The Codex quota, the Claude quota and the live rate, when an item shows it.
    pub(super) fn wants(&self) -> [bool; 3] {
        if !self.enabled() || self.unavailable {
            return [false; 3];
        }
        if self.saved.is_new() {
            return [true, true, false];
        }
        let items = self.saved.items();
        let limits = |provider| items.iter().any(|item| item.is_limits(provider));
        [
            limits(Provider::CODEX),
            limits(Provider::CLAUDE),
            items.iter().any(|item| item.shows_rate()),
        ]
    }

    /// Whether someone can see a rail with cards that list sessions.
    pub(super) fn wants_sessions(&self) -> bool {
        let listed = |item: &Item| match item {
            Item::Sessions { .. } | Item::CacheHit => true,
            Item::Limits { provider, .. } => provider.tool().is_some(),
            _ => false,
        };
        self.is_seen() && self.saved.items().iter().any(listed)
    }

    /// Follows the monitor of the system while someone can see what it reads. `None` is off, and
    /// `names` tells the names of the devices beside `own`.
    pub(super) fn follow_system(
        &mut self,
        ctx: &Context,
        monitor: Option<&Monitor>,
        own: &str,
        names: impl FnOnce() -> BTreeMap<String, String>,
    ) {
        if self.monitored != monitor.is_some() {
            self.monitored = monitor.is_some();
            self.invalidate();
        }
        let Some(monitor) = monitor.filter(|_| self.enabled()) else {
            self.system = Watch::default();
            return;
        };
        if !self.is_seen() {
            return;
        }
        let mut need = Need::default();
        let mut wanted = false;
        for item in self.saved.items() {
            if let Item::System { metric } = item {
                wanted = true;
                need.processes |= metric.is_some_and(Metric::has_programs);
                need.io |= matches!(metric, None | Some(Metric::Gpu | Metric::Disk));
                need.storage_only |= metric != Some(Metric::Storage);
                need.fleet |= metric.is_none();
            }
        }
        need.storage_only = !need.storage_only;
        if wanted && self.system.follow(ctx, monitor, need, own, names) {
            self.invalidate();
        }
    }

    fn is_seen(&self) -> bool {
        self.windows.values().any(native::Window::is_seen)
    }

    /// Tells which providers are on, and whether each has a reading, even an old one.
    pub(super) fn connect(&mut self, states: impl Iterator<Item = (Provider, bool)>) {
        let mut connected = Vec::new();
        self.providers.clear();
        for (provider, read) in states {
            if !self.providers.contains(&provider) {
                self.providers.push(provider);
            }
            if read && !connected.contains(&provider) {
                connected.push(provider);
            }
        }
        if connected != self.saved.connected {
            self.saved.connected = connected;
            self.invalidate();
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.dirty = true;
    }

    pub(super) fn checked(&self, shortcut: Shortcut) -> bool {
        match shortcut {
            Shortcut::Toggle => self.saved.enabled,
            Shortcut::Mode(mode) => self.saved.visibility() == mode,
            Shortcut::Side(edge) => !self.saved.floats() && self.saved.edge() == edge,
        }
    }

    pub(super) fn apply_shortcut(&mut self, shortcut: Shortcut) -> Result<bool, &'static str> {
        if self.unreadable {
            return Err(READ_FAILED);
        }
        let enabled = self.saved.enabled;
        let mut next = self.saved.clone();
        match shortcut {
            Shortcut::Toggle => next.enabled = !enabled,
            Shortcut::Mode(mode) => next.set_visibility(mode),
            Shortcut::Side(edge) => next.set_edge(edge),
        }
        if next == self.saved {
            return Ok(false);
        }
        if !self.save_layout(next) {
            return Err(SAVE_FAILED);
        }
        Ok(enabled != self.saved.enabled)
    }

    /// Returns whether the tray menu has to follow.
    pub(super) fn handle(&mut self, event: Event) -> bool {
        self.invalidate();
        match event {
            Event::Moved(moved) => {
                let mut next = self.saved.clone();
                next.apply(&moved);
                next != self.saved && self.save_layout(next)
            }
            Event::Unit { per_minute } => {
                let mut next = self.saved.clone();
                let mut items = next.items();
                for item in &mut items {
                    if let Item::LiveRate {
                        per_minute: unit, ..
                    } = item
                    {
                        *unit = per_minute;
                    }
                }
                next.items = Some(items);
                self.save_layout(next);
                false
            }
            Event::Seen | Event::Account(..) => false,
            Event::Displays => {
                self.displays = None;
                self.placed = false;
                false
            }
        }
    }

    fn save_layout(&mut self, layout: Layout) -> bool {
        let before_drag = self.before_drag.take();
        self.placed = false;
        self.invalidate();
        let result = profile_json::save_items(
            &self.path,
            &layout,
            &mut self.unreadable,
            profile_json::read,
        );
        let Ok((loaded, message)) = result else {
            if let Some(layout) = before_drag {
                self.saved = layout;
            }
            self.message = Some(SAVE_FAILED);
            return false;
        };
        let written = loaded.is_none();
        self.message = message;
        let connected = layout.connected.clone();
        self.saved = Layout {
            connected,
            ..loaded.unwrap_or(layout)
        };
        self.unavailable = false;
        written
    }

    /// Returns whether the dock now needs other readings.
    pub(super) fn ui(&mut self, ui: &mut Ui, quotas: &[Quota]) -> bool {
        let wanted = self.wants();
        let mut next = self.saved.clone();
        let mut mode = next.visibility();
        let mut chosen = false;
        let mut dragging = false;
        let title = desktop_locale::text(ui, Text::EdgeDock);
        hero(
            ui,
            title,
            "A slim rail at the screen edge for limits and usage. Push the pointer to the edge to reveal it. Drag to move or switch edges.",
            &if next.floats() {
                [Visibility::Always.label(), "Floating"]
            } else {
                [mode.label(), next.edge().label()]
            }
            .map(|text| phrase(ui, text))
            .join(" · "),
            &mut next.enabled,
        );
        let first = Layout::default();
        surface(ui, next.enabled, |ui| {
            card(ui, "Visibility & position", |ui| {
                let modes = Visibility::ALL.map(|mode| (mode, mode.label()));
                chosen |= undo_choices(ui, "Visibility", &mut mode, &modes, first.visibility());
                next.set_visibility(mode);
                if mode != Visibility::Always && !next.floats() {
                    let ranges = [
                        (TriggerRange::Rail, "Dock span"),
                        (TriggerRange::Handle, "Near the handle only"),
                    ];
                    let (range, first) = (&mut next.trigger_range, first.trigger_range);
                    chosen |= undo_choices(ui, "Reveal trigger area", range, &ranges, first);
                }
                let all = &mut next.all_displays;
                undo_switch(ui, "Show on all displays", all, first.all_displays);
                note(
                    ui,
                    "Each display remembers where you drag its Dock. Screen edge sets the default.",
                );
                let edges = Edge::ALL.map(|edge| (Some(edge), edge.label()));
                let before = (!next.floats()).then(|| next.edge());
                let mut edge = before;
                let right = Some(first.edge());
                chosen |= undo_choices(ui, "Screen edge", &mut edge, &edges, right);
                if edge != before
                    && let Some(edge) = edge
                {
                    next.set_edge(edge);
                }
                if !next.all_displays {
                    chosen |= self.display_menu(ui, &mut next.display);
                }
                if mode != Visibility::AlwaysExceptFullScreen {
                    let hide = &mut next.hide_on_fullscreen;
                    undo_switch(ui, "Hide during fullscreen", hide, first.hide_on_fullscreen);
                }
            });
            card(ui, "Items & indicators", |ui| {
                let (items, new) = (next.items(), next.is_new());
                let hidden = &mut next.hidden_accounts;
                if let Some(items) = items::editor(
                    ui,
                    &items,
                    new,
                    &self.providers,
                    quotas,
                    self.monitored,
                    hidden,
                ) {
                    if items.is_none() {
                        next.order = None;
                    }
                    next.items = items;
                }
                let opens = QuotaHistory::ALL.map(|(opens, _)| opens);
                let name = |shown| {
                    let choice = QuotaHistory::ALL.iter().find(|(opens, _)| *opens == shown);
                    choice.map_or("", |(_, name)| name)
                };
                let history = &mut next.quota_history;
                undo_menu(
                    ui,
                    "Quota history",
                    history,
                    opens,
                    name,
                    first.quota_history,
                );
                let warn = &mut next.warn_colors;
                undo_switch(
                    ui,
                    "Highlight low limits in colour",
                    warn,
                    first.warn_colors,
                );
                let mark = &mut next.running_mark;
                undo_switch(ui, "Show running indicator", mark, first.running_mark);
            });
            card(ui, "Size & appearance", |ui| {
                chosen |= undo_choices(ui, "Size", &mut next.size, &Size::ALL, first.size);
                if next.size == Size::Custom {
                    let first = first.custom_scale;
                    dragging |= scale_row(ui, "Custom size", &mut next.custom_scale, first);
                }
                let mut sizes = vec![(None, "Follow sidebar")];
                sizes.extend(Size::ALL.map(|(size, name)| (Some(size), name)));
                let (size, initial) = (&mut next.detail_size, first.detail_size);
                chosen |= undo_choices(ui, "Detail window size", size, &sizes, initial);
                if next.detail_size == Some(Size::Custom) {
                    let (scale, first) = (&mut next.detail_custom_scale, first.detail_custom_scale);
                    dragging |= scale_row(ui, "Custom detail size", scale, first);
                }
                let language = language(ui);
                let name = |glass: GlassStyle| language.text(glass.label());
                let glass = &mut next.glass;
                undo_menu(ui, "Glass style", glass, GlassStyle::ALL, name, first.glass);
            });
        });
        let changed = next != self.saved || (self.unreadable && chosen);
        if dragging {
            if changed {
                let saved = std::mem::replace(&mut self.saved, next);
                self.before_drag.get_or_insert(saved);
                self.invalidate();
                ui.ctx().request_repaint();
            }
        } else if changed || self.before_drag.is_some() {
            self.save_layout(next);
            ui.ctx().request_repaint();
        }
        if let Some(message) = self.message.or(self.unreadable.then_some(READ_FAILED)) {
            ui.label(phrase(ui, message));
        }
        if self.unavailable {
            ui.label(phrase(ui, "Could not open the Edge Dock window."));
        }
        if self.enabled() {
            card(ui, "Codex quota", |ui| {
                let quota = limit_readings::find(quotas, Provider::CODEX);
                let mut windows = quota.into_iter().flat_map(Quota::account).peekable();
                if windows.peek().is_none() {
                    ui.label(phrase(ui, "No recent quota reading."));
                }
                for window in windows {
                    ui.label(window.brief(language(ui), limit_settings::show_used(ui.ctx())));
                }
                if quota.is_some_and(|quota| quota.stale) {
                    ui.label(phrase(ui, "Stale"));
                }
            });
        }
        self.wants() != wanted
    }

    fn display_menu(&mut self, ui: &mut Ui, selected: &mut Option<String>) -> bool {
        let language = language(ui);
        let monitors = self.displays.get_or_insert_with(displays);
        let name = selected.as_deref().map_or_else(
            || "Primary display".into(),
            |name| {
                monitors
                    .iter()
                    .find(|display| display.matches(name))
                    .map_or_else(
                        || "Saved display unavailable".into(),
                        |display| display.label(language),
                    )
            },
        );
        let names = std::iter::once_with(|| {
            *monitors = displays();
            let mut names = vec!["Primary display".to_owned()];
            names.extend(monitors.iter().map(|display| display.label(language)));
            names
        });
        let index = menu(ui, "Display", &name, names.flatten());
        if let Some(index) = index {
            *selected = index
                .checked_sub(1)
                .map(|index| monitors[index].preferred_id().to_owned());
        }
        index.is_some()
    }

    /// The accounts that a CLI can be switched to, for the card of its limits.
    pub(super) fn set_switches(&mut self, buttons: Buttons) {
        if self.switches != buttons {
            self.switches = buttons;
            self.invalidate();
        }
    }

    pub(super) fn update<'a>(
        &mut self,
        ctx: &Context,
        currency: currency::Display,
        text_size: TextSize,
        facts: impl FnOnce() -> Facts<'a>,
    ) {
        if !self.enabled() {
            self.windows.clear();
            self.placed = false;
            self.expiry = None;
            return;
        }
        let now = Instant::now();
        let palette = Palette::active(ctx);
        let show_used = limit_settings::show_used(ctx);
        let language = language_of(ctx);
        let masked = limit_settings::masks_emails(ctx);
        let context_left = session_settings::context_left(ctx);
        let motion = rail_motion::Style {
            numbers: Options::of(ctx).numbers,
            compact: super::detail_tokens::compact(ctx),
            currency,
            show_used,
        };
        let glass = self.saved.glass.over(Glass::of(ctx));
        let style = (
            palette,
            language,
            text_size,
            motion,
            [masked, context_left],
            glass,
        );
        let forecast = super::reset_forecast::line(ctx);
        if !self.dirty
            && self.last_style == Some(style)
            && self.last_forecast == forecast
            && self.expiry.is_none_or(|when| now < when)
        {
            if let Some(when) = self.expiry {
                ctx.request_repaint_after(when - now);
            }
            return;
        }
        self.dirty = false;
        self.last_style = Some(style);
        self.last_forecast.clone_from(&forecast);
        let mut layout = self.saved.clone();
        // They come back with the monitor.
        if let Some(items) = layout.items.as_mut().filter(|_| !self.monitored) {
            items.retain(|item| !matches!(item, Item::System { .. }));
        }
        let items = layout.items();
        let style = items::Style {
            palette,
            context_left,
            currency,
            show_used,
            automatic: self.saved.items.is_none() && self.saved.order.is_some(),
            history: self.saved.quota_history != QuotaHistory::Off,
            forecast,
            running: self.saved.running_mark,
            mask_emails: masked,
            hidden: self.saved.hidden_accounts.clone(),
            switches: self.switches.clone(),
            system: self.system.view(),
        };
        let facts = facts();
        let items::Cells { cells, next } = items::cells(&items, &facts, &style);
        // Nobody sees what changes by itself. The rail asks for it when it opens.
        let next = next.filter(|_| self.is_seen());
        self.expiry = next;
        if let Some(when) = next {
            ctx.request_repaint_after(when.saturating_duration_since(now));
        }

        if !self.placed && !self.unavailable {
            self.place(ctx);
        }
        let scope = items
            .iter()
            .any(|item| matches!(item, Item::Usage { .. }))
            .then(|| facts.all_devices_scope(language, None))
            .flatten();
        let readouts = Readouts {
            cells,
            scope,
            language,
            palette,
            text_size,
            glass,
        };
        for window in self.windows.values_mut() {
            window.update(&layout, readouts.clone(), motion);
        }
    }

    /// Opens a dock for each display that needs one and closes the others.
    fn place(&mut self, ctx: &Context) {
        self.placed = true;
        let displays = if self.saved.all_displays {
            displays()
        } else {
            Vec::new()
        };
        let shown = self.windows.keys().cloned().collect();
        let homes = self.saved.homes(&displays, shown);
        self.windows.retain(|home, _| homes.contains(home));
        for home in homes {
            if self.windows.contains_key(&home) {
                continue;
            }
            let (wake, sender) = (ctx.clone(), self.sender.clone());
            let open = move |item| {
                let action = match item {
                    Item::Sessions { .. } => Action::Sessions,
                    Item::Refresh => Action::RefreshTray,
                    Item::System { metric } => Action::OpenSystem(metric),
                    _ => Action::Show,
                };
                dispatch(&sender, &wake, action);
            };
            let (wake, sender) = (ctx.clone(), self.sender.clone());
            let tell = move |event| dispatch(&sender, &wake, Action::Dock(event));
            if let Some(window) = native::Window::new(self.benchmark, home.clone(), open, tell) {
                self.windows.insert(home, window);
            }
        }
        self.unavailable = self.windows.is_empty();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;
    use serde_json::json;

    #[test]
    fn saving_after_a_failed_read_keeps_the_original_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("edge-dock.json");
        let saved = br#"{"enabled":true}"#;
        std::fs::write(&path, saved).unwrap();
        let locked = crate::platform::testing::shut(&path);
        let (sender, _) = std::sync::mpsc::channel();
        let mut dock = Dock::open(root.path(), sender.clone(), true);
        assert!(!dock.save_layout(Layout::default()));
        drop(locked);
        assert!(!dock.save_layout(Layout::default()));
        assert!(dock.saved.enabled);
        assert_eq!(std::fs::read(&path).unwrap(), saved);

        std::fs::write(&path, "{").unwrap();
        let mut dock = Dock::open(root.path(), sender, true);
        assert!(dock.save_layout(Layout::default()));
        let kept = root.path().join("edge-dock.unreadable-1.json");
        assert_eq!(std::fs::read(kept).unwrap(), b"{");
        assert_eq!(
            profile_json::read::<Layout>(&path).unwrap(),
            Layout::default()
        );
    }

    #[test]
    fn tray_shortcut_keeps_the_saved_display_and_fullscreen_choice() {
        let root = tempfile::tempdir().unwrap();
        let (sender, _) = std::sync::mpsc::channel();
        let mut dock = Dock::open(root.path(), sender.clone(), true);
        let saved = Layout {
            display: Some("fixture-display".into()),
            hide_on_fullscreen: false,
            ..Layout::default()
        };
        assert!(dock.save_layout(saved.clone()));
        assert_eq!(dock.apply_shortcut(Shortcut::Side(Edge::Left)), Ok(false));
        assert!(dock.checked(Shortcut::Side(Edge::Left)));
        let reopened = Dock::open(root.path(), sender, true);
        assert_eq!(
            reopened.saved,
            Layout {
                edge: Edge::Left,
                ..saved
            }
        );

        dock.path = dock.path.join("unwritable.json");
        assert_eq!(dock.apply_shortcut(Shortcut::Toggle), Err(SAVE_FAILED));
        assert!(!dock.checked(Shortcut::Toggle));
    }

    #[test]
    fn a_rail_that_comes_back_is_filled_again() {
        use crate::windows::surface_facts::tests::with_facts;

        let root = tempfile::tempdir().unwrap();
        let (sender, _) = std::sync::mpsc::channel();
        let mut dock = Dock::open(root.path(), sender, true);
        dock.saved.enabled = true;
        // Without a place there is no window, so nobody sees the rail.
        dock.unavailable = true;
        let ctx = Context::default();
        let filled = std::cell::Cell::new(0);
        let update = |dock: &mut Dock| {
            with_facts(None, |facts| {
                let read = || {
                    filled.set(filled.get() + 1);
                    *facts
                };
                dock.update(&ctx, currency::Display::usd(), TextSize::default(), read);
            });
            filled.get()
        };
        assert_eq!(update(&mut dock), 1);
        // A session can end meanwhile, but nothing asks for that on a folded rail.
        assert_eq!(dock.expiry, None);
        assert_eq!(update(&mut dock), 1);
        dock.handle(Event::Seen);
        assert_eq!(update(&mut dock), 2);
    }

    #[test]
    fn older_visibility_choices_migrate_and_every_new_choice_reopens() {
        for (raw, expected) in [
            ("{}", Visibility::AutoHide),
            (r#"{"autoHide":false}"#, Visibility::Always),
        ] {
            let layout: Layout = serde_json::from_str(raw).unwrap();
            assert_eq!(layout.visibility(), expected);
            assert_eq!(layout.trigger_range, TriggerRange::Rail);
            assert_eq!((layout.size, layout.detail_size), (Size::Medium, None));
            assert!(!layout.warn_colors);
        }
        let root = tempfile::tempdir().unwrap();
        let (sender, _) = std::sync::mpsc::channel();
        let mut dock = Dock::open(root.path(), sender.clone(), true);
        for mode in Visibility::ALL {
            let mut layout = Layout {
                trigger_range: TriggerRange::Handle,
                size: Size::Custom,
                custom_scale: 115,
                detail_size: Some(Size::Large),
                warn_colors: true,
                ..Layout::default()
            };
            layout.set_visibility(mode);
            assert!(dock.save_layout(layout.clone()));
            let reopened = Dock::open(root.path(), sender.clone(), true).saved;
            assert_eq!(reopened, layout);
            assert_eq!(reopened.visibility(), mode);
            assert_eq!(
                reopened.hides_on_fullscreen(),
                mode != Visibility::AlwaysExceptFullScreen
            );
        }
    }

    #[test]
    fn dependent_rows_appear_only_with_the_choice_that_uses_them() {
        use crate::desktop_look::rows::drawn;

        let root = tempfile::tempdir().unwrap();
        let (sender, _) = std::sync::mpsc::channel();
        let mut dock = Dock::open(root.path(), sender, true);
        dock.displays = Some(Vec::new());
        let rows = [
            "Reveal trigger area",
            "Hide during fullscreen",
            "Custom size",
            "Custom detail size",
        ];
        let mut shown = |mode, size, detail_size| {
            dock.saved.set_visibility(mode);
            dock.saved.size = size;
            dock.saved.detail_size = detail_size;
            let labels = drawn(|ui| {
                dock.ui(ui, &[]);
            });
            rows.map(|row| labels.contains_key(row))
        };
        assert_eq!(
            shown(Visibility::AutoHide, Size::Medium, None),
            [true, true, false, false]
        );
        assert_eq!(
            shown(Visibility::Always, Size::Custom, None),
            [false, true, true, false]
        );
        assert_eq!(
            shown(
                Visibility::AlwaysExceptFullScreen,
                Size::Large,
                Some(Size::Custom)
            ),
            [true, false, false, true]
        );
        assert_eq!(dock.message, None);
        assert!(!dock.path.exists());
    }

    #[test]
    fn a_size_slider_saves_once_on_release_and_on_each_key() {
        use egui::{Event, Key, Modifiers, PointerButton, Pos2, pos2};

        let root = tempfile::tempdir().unwrap();
        let (sender, _) = std::sync::mpsc::channel();
        let mut dock = Dock::open(root.path(), sender.clone(), true);
        dock.displays = Some(Vec::new());
        dock.saved.size = Size::Custom;
        let ctx = Context::default();
        ctx.enable_accesskit();
        let frame = |dock: &mut Dock, events| {
            let input = egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(700.0, 900.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                dock.ui(ui, &[]);
            });
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update.unwrap();
            let (id, node) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == egui::accesskit::Role::Slider)
                .unwrap();
            let bounds = node.bounds().unwrap();
            let y = (bounds.y0 + bounds.y1) as f32 / 2.0;
            (*id, pos2(bounds.x0 as f32, y))
        };
        let (slider, left) = frame(&mut dock, vec![]);
        let start = left + egui::vec2(50.0, 0.0);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(
            &mut dock,
            vec![Event::PointerMoved(start), button(start, true)],
        );
        let mut seen = std::collections::BTreeSet::new();
        for step in 1..=4 {
            let at = start + egui::vec2(8.0 * step as f32, 0.0);
            frame(&mut dock, vec![Event::PointerMoved(at)]);
            seen.insert(dock.saved.custom_scale);
            assert!(!dock.path.exists());
        }
        assert!(seen.len() > 1, "the dock previews {seen:?}");
        let end = start + egui::vec2(32.0, 0.0);
        frame(&mut dock, vec![button(end, false)]);
        let reopened =
            |sender: &Sender<Action>| Dock::open(root.path(), sender.clone(), true).saved;
        assert_eq!(reopened(&sender), dock.saved);
        assert!(dock.before_drag.is_none());

        let dragged = dock.saved.custom_scale;
        let key = Event::Key {
            key: Key::ArrowLeft,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(
            &mut dock,
            vec![Event::AccessKitActionRequest(
                egui::accesskit::ActionRequest {
                    action: egui::accesskit::Action::Focus,
                    target_tree: egui::accesskit::TreeId::ROOT,
                    target_node: slider,
                    data: None,
                },
            )],
        );
        frame(&mut dock, vec![key]);
        assert_eq!(dock.saved.custom_scale, dragged - 5);
        assert_eq!(reopened(&sender), dock.saved);

        let saved = dock.saved.clone();
        dock.before_drag = Some(saved.clone());
        dock.saved.custom_scale = 75;
        dock.path = root.path().to_owned();
        assert!(!dock.save_layout(dock.saved.clone()));
        assert_eq!((&dock.saved, dock.message), (&saved, Some(SAVE_FAILED)));
    }

    #[test]
    fn choosing_the_default_replaces_an_unreadable_file() {
        use egui::accesskit::{Action as Press, ActionRequest, TreeId};

        let root = tempfile::tempdir().unwrap();
        let (sender, _) = std::sync::mpsc::channel();
        std::fs::write(root.path().join("edge-dock.json"), "{damaged").unwrap();
        let mut dock = Dock::open(root.path(), sender, true);
        dock.displays = Some(Vec::new());
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut frame = |events| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                dock.ui(ui, &[]);
            });
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let tree = frame(vec![]);
        let target = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Auto-hide"))
            .unwrap()
            .0;
        assert!(root.path().join("edge-dock.json").exists());
        frame(vec![egui::Event::AccessKitActionRequest(ActionRequest {
            action: Press::Click,
            target_tree: TreeId::ROOT,
            target_node: target,
            data: None,
        })]);
        assert!(!dock.unreadable && dock.message.unwrap().contains("was kept"));
        assert_eq!(dock.saved, Layout::default());
        let kept = root.path().join("edge-dock.unreadable-1.json");
        assert_eq!(std::fs::read(kept).unwrap(), b"{damaged");
        let saved: Layout = profile_json::read(&dock.path).unwrap();
        assert_eq!(saved, Layout::default());
    }

    #[test]
    fn rail_and_detail_sizes_scale_separately_and_fit_the_work_area() {
        let work = Rect {
            height: 1040,
            ..Rect::default()
        };
        let mut layout = Layout {
            size: Size::Large,
            order: first_rows(),
            ..Layout::default()
        };
        let sizes = |layout: &Layout, dpi, work| {
            let scales = layout.scales(dpi, work, Edge::Right);
            (scales.dpi, scales.rail, scales.card)
        };
        assert_eq!(sizes(&Layout::default(), 144, work), (144, 144, 144));
        assert_eq!(sizes(&layout, 96, work), (96, 120, 120));
        layout.detail_size = Some(Size::Small);
        assert_eq!(sizes(&layout, 96, work), (96, 120, 82));
        layout.size = Size::Custom;
        layout.custom_scale = 200;
        assert_eq!(sizes(&layout, 96, work), (96, 144, 82));
        let short = Rect {
            height: 292,
            ..work
        };
        assert_eq!(sizes(&layout, 96, short), (96, 105, 82));
    }

    #[test]
    fn saved_layouts_gain_fullscreen_hiding_and_allow_opt_out() {
        let previous: Layout =
            serde_json::from_str(r#"{"enabled":true,"edge":"left","autoHide":false}"#).unwrap();
        assert!(previous.enabled && previous.hide_on_fullscreen);
        assert!(!previous.auto_hide);
        let opted_out: Layout = serde_json::from_str(r#"{"hideOnFullscreen":false}"#).unwrap();
        assert!(!opted_out.hide_on_fullscreen);
    }

    #[test]
    fn a_choice_from_a_newer_version_keeps_the_rest_of_the_layout() {
        let layout: Layout = serde_json::from_value(json!({
            "enabled": true,
            "autoHide": false,
            "edge": "corner",
            "mode": "sometimes",
            "triggerRange": "corner",
            "size": "huge",
            "detailSize": "huge",
            "quotaHistory": "always",
            "items": [{"type": "weather"}, {"type": "cacheHit"}, {"type": "limits", "provider": "later"}]
        }))
        .unwrap();
        let kept = Layout {
            enabled: true,
            auto_hide: false,
            items: Some(vec![Item::CacheHit]),
            order: first_rows(),
            ..Layout::default()
        };
        assert_eq!(layout, kept);
    }

    #[test]
    fn a_click_on_the_live_rate_saves_the_other_unit() {
        let root = tempfile::tempdir().unwrap();
        let (sender, _) = std::sync::mpsc::channel();
        let mut dock = Dock::open(root.path(), sender.clone(), true);
        let items = |per_minute| {
            Some(vec![
                Item::TODAY,
                Item::LiveRate {
                    per_minute,
                    all_devices: false,
                },
            ])
        };
        assert!(dock.save_layout(Layout {
            items: items(false),
            ..Layout::default()
        }));
        for per_minute in [true, false] {
            dock.handle(Event::Unit { per_minute });
            let reopened = Dock::open(root.path(), sender.clone(), true);
            assert_eq!(reopened.saved.items, items(per_minute));
        }
    }

    #[test]
    fn a_new_dock_shows_the_connected_limits_and_a_saved_one_keeps_its_rows() {
        let root = tempfile::tempdir().unwrap();
        let (sender, _) = std::sync::mpsc::channel();
        let mut dock = Dock::open(root.path(), sender.clone(), true);
        assert_eq!(dock.wants(), [false; 3]);
        assert_eq!(dock.apply_shortcut(Shortcut::Toggle), Ok(true));
        assert_eq!(dock.wants(), [true, true, false]);
        assert_eq!(dock.saved.items(), []);
        let named = |name| Provider::find(name).unwrap();
        let providers = ["claude", "claude", "codex", "deepseek", "openrouter"].map(named);
        dock.connect(providers.map(|provider| (provider, true)).into_iter());
        let limits = ["claude", "codex", "deepseek"].map(|name| Item::limits(named(name)));
        assert_eq!(dock.saved.items(), limits);
        // It stays a new dock after another setting and a restart.
        assert_eq!(dock.apply_shortcut(Shortcut::Side(Edge::Left)), Ok(false));
        assert_eq!(dock.saved.items(), limits);
        let mut dock = Dock::open(root.path(), sender.clone(), true);
        dock.connect([(Provider::CODEX, true)].into_iter());
        assert_eq!(dock.saved.items(), [Item::limits(Provider::CODEX)]);

        // The rows of a dock from before stay, with and without its order in the file.
        for (saved, first) in [
            (json!({"enabled": true}), Item::TODAY),
            (
                json!({"enabled": true, "order": ["limits", "sessions", "usage"]}),
                Item::QUOTA,
            ),
        ] {
            std::fs::write(&dock.path, saved.to_string()).unwrap();
            let mut dock = Dock::open(root.path(), sender.clone(), true);
            dock.connect([(Provider::CLAUDE, true)].into_iter());
            assert_eq!(
                (dock.saved.items().len(), dock.saved.items()[0]),
                (3, first)
            );
            dock.apply_shortcut(Shortcut::Side(Edge::Left)).unwrap();
            let dock = Dock::open(root.path(), sender.clone(), true);
            assert_eq!(dock.saved.items()[0], first);
        }
    }

    #[test]
    fn saved_rail_order_preserves_other_preferences() {
        let profile = json!({
            "enabled": true,
            "edge": "left",
            "display": "Own display",
            "autoHide": false,
            "hideOnFullscreen": false
        });
        let legacy: Layout = serde_json::from_value(profile.clone()).unwrap();
        assert_eq!(legacy.order, Some(Card::ALL));
        for value in [json!(false), json!(["unknown", 4])] {
            let mut raw = profile.clone();
            raw["order"] = value;
            assert_eq!(serde_json::from_value::<Layout>(raw).unwrap(), legacy);
        }
        let mut raw = profile;
        raw["order"] = json!(["LIMITS", {"usage": null}, "unknown", "limits", "sessions"]);
        let reordered = serde_json::from_value::<Layout>(raw).unwrap();
        let order = [Card::Limits, Card::Sessions, Card::Usage];
        assert_eq!(reordered.order, Some(order));
        assert_eq!(
            reordered,
            Layout {
                order: reordered.order,
                ..legacy
            }
        );
        let saved = serde_json::to_value(&reordered).unwrap();
        assert_eq!(saved["order"], json!(["limits", "sessions", "usage"]));
        assert_eq!(serde_json::from_value::<Layout>(saved).unwrap(), reordered);
    }
}
