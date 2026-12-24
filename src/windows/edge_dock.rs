mod geometry;
mod hover;
mod native;

use super::{
    Action,
    appearance::{Palette, TextSize},
    compact_tokens, currency, dispatch, format_tokens, limit_settings, ordered_rows, profile_json,
    snapshot_totals,
    surface::{Display, Rect, displays},
};
use crate::desktop_locale::phrase;
use crate::desktop_locale::{self, Text};
use crate::desktop_look::rows::{card, choices, hero, menu, slider, surface, switch_row};
use crate::tray_quota::Observation;
use crate::usage::{ByTool, ModelReport, Snapshot, Tool};
use chrono::{Local, Utc};
use eframe::egui::{Context, Ui};
use geometry::{Card, Edge, RAIL_HEIGHT, Scales};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Instant;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Layout {
    enabled: bool,
    edge: Edge,
    display: Option<String>,
    auto_hide: bool,
    /// Older settings only have `auto_hide`.
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<Visibility>,
    trigger_range: TriggerRange,
    hide_on_fullscreen: bool,
    size: Size,
    custom_scale: u8,
    /// `None` follows the rail.
    detail_size: Option<Size>,
    detail_custom_scale: u8,
    warn_colors: bool,
    #[serde(deserialize_with = "read_order")]
    order: [Card; 3],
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

/// Returns whether the pointer still holds the slider.
fn scale_row(ui: &mut Ui, label: &str, percent: &mut u8) -> bool {
    let (_, response) = slider(ui, label, None, percent, Size::CUSTOM, 5.0);
    response.is_some_and(|response| response.dragged())
}

#[derive(Clone, Copy)]
pub(super) enum Shortcut {
    Toggle,
    Mode(Visibility),
    Side(Edge),
}

const SAVE_FAILED: &str = "Could not save Edge Dock settings.";
const READ_FAILED: &str = "Could not read saved Edge Dock settings.";

impl Default for Layout {
    fn default() -> Self {
        Self {
            enabled: false,
            edge: Edge::Right,
            display: None,
            auto_hide: true,
            mode: None,
            trigger_range: TriggerRange::default(),
            hide_on_fullscreen: true,
            size: Size::default(),
            custom_scale: 100,
            detail_size: None,
            detail_custom_scale: 100,
            warn_colors: false,
            order: Card::ALL,
        }
    }
}

impl Layout {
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
    fn scales(&self, dpi: u32, work: Rect) -> Scales {
        let scale = |percent| (dpi * percent + 50) / 100;
        let fitting = work.height.max(0) as u32 * 96 / (RAIL_HEIGHT as u32 + 16);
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

fn read_order<'de, D>(deserializer: D) -> Result<[Card; 3], D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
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
    Ok(order)
}

#[derive(Clone, Debug, PartialEq)]
struct Readouts {
    rail: [String; 3],
    cards: [Vec<String>; 3],
    quota_left: Option<f64>,
    palette: Palette,
    text_size: TextSize,
}

/// Today's total and cost surround the tools on the tallest card.
#[cfg(test)]
const MAX_CARD_ROWS: usize = MAX_TOOL_ROWS + 2;
const MAX_TOOL_ROWS: usize = 7;

fn tool_rows(counts: ByTool<u64>) -> Vec<String> {
    let mut tools: Vec<_> = Tool::ALL
        .into_iter()
        .zip(counts)
        .filter(|&(tool, count)| tool.is_core() || count > 0)
        .collect();
    if tools.len() > MAX_TOOL_ROWS {
        tools.retain(|&(_, count)| count > 0);
    }
    let mut rest = Vec::new();
    if tools.len() > MAX_TOOL_ROWS {
        tools.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
        rest = tools.split_off(MAX_TOOL_ROWS - 1);
    }
    let mut rows: Vec<_> = tools
        .into_iter()
        .map(|(tool, count)| format!("{} · {} tokens", tool.name(), format_tokens(count)))
        .collect();
    if !rest.is_empty() {
        let total: u64 = rest.iter().map(|(_, count)| count).sum();
        rows.push(format!(
            "{} other tools · {} tokens",
            rest.len(),
            format_tokens(total)
        ));
    }
    rows
}

type Usage<'a> = (
    Option<&'a Snapshot>,
    Option<&'a ModelReport>,
    Option<Observation>,
);

pub(super) struct Dock {
    path: PathBuf,
    saved: Layout,
    unreadable: bool,
    message: Option<&'static str>,
    unavailable: bool,
    /// The saved settings while a slider previews another size.
    before_drag: Option<Layout>,
    displays: Option<Vec<Display>>,
    window: Option<native::Window>,
    sender: Sender<Action>,
    last_style: Option<(Palette, TextSize, currency::Display)>,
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
            window: None,
            sender,
            last_style: None,
            expiry: None,
            dirty: true,
            benchmark,
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.saved.enabled
    }

    pub(super) fn invalidate(&mut self) {
        self.dirty = true;
    }

    pub(super) fn checked(&self, shortcut: Shortcut) -> bool {
        match shortcut {
            Shortcut::Toggle => self.saved.enabled,
            Shortcut::Mode(mode) => self.saved.visibility() == mode,
            Shortcut::Side(edge) => self.saved.edge == edge,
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
            Shortcut::Side(edge) => next.edge = edge,
        }
        if next == self.saved {
            return Ok(false);
        }
        if !self.save_layout(next) {
            return Err(SAVE_FAILED);
        }
        Ok(enabled != self.saved.enabled)
    }

    fn save_layout(&mut self, layout: Layout) -> bool {
        let before_drag = self.before_drag.take();
        self.invalidate();
        let result = profile_json::save(
            &self.path,
            &layout,
            &mut self.unreadable,
            profile_json::read,
        );
        let Ok(saved) = result else {
            if let Some(layout) = before_drag {
                self.saved = layout;
            }
            self.message = Some(SAVE_FAILED);
            return false;
        };
        let (loaded, message) = saved.outcome();
        let written = loaded.is_none();
        self.message = message;
        self.saved = loaded.unwrap_or(layout);
        self.unavailable = false;
        written
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, quota: Option<Observation>) -> bool {
        let enabled = self.enabled();
        let mut next = self.saved.clone();
        let mut mode = next.visibility();
        let mut chosen = false;
        let mut dragging = false;
        let title = desktop_locale::text(ui, Text::EdgeDock);
        hero(
            ui,
            title,
            "A slim rail at the screen edge for limits and usage. Push the pointer to the edge to reveal it.",
            &[mode.label(), next.edge.label()]
                .map(|text| phrase(ui, text))
                .join(" · "),
            &mut next.enabled,
        );
        surface(ui, next.enabled, |ui| {
            card(ui, "Visibility & position", |ui| {
                let modes = Visibility::ALL.map(|mode| (mode, mode.label()));
                chosen |= choices(ui, "Visibility", &mut mode, &modes);
                next.set_visibility(mode);
                if mode != Visibility::Always {
                    let ranges = [
                        (TriggerRange::Rail, "Dock span"),
                        (TriggerRange::Handle, "Near the handle only"),
                    ];
                    chosen |= choices(ui, "Reveal trigger area", &mut next.trigger_range, &ranges);
                }
                let edges = [Edge::Left, Edge::Right].map(|edge| (edge, edge.label()));
                chosen |= choices(ui, "Screen edge", &mut next.edge, &edges);
                chosen |= self.display_menu(ui, &mut next.display);
                if mode != Visibility::AlwaysExceptFullScreen {
                    switch_row(ui, "Hide during fullscreen", &mut next.hide_on_fullscreen);
                }
            });
            card(ui, "Items & indicators", |ui| {
                if let Some((from, to)) = ordered_rows::edit(ui, next.order.map(Card::label), None)
                {
                    next.order.swap(from, to);
                }
                switch_row(ui, "Highlight low limits in colour", &mut next.warn_colors);
            });
            card(ui, "Size & appearance", |ui| {
                chosen |= choices(ui, "Size", &mut next.size, &Size::ALL);
                if next.size == Size::Custom {
                    dragging |= scale_row(ui, "Custom size", &mut next.custom_scale);
                }
                let mut sizes = vec![(None, "Follow sidebar")];
                sizes.extend(Size::ALL.map(|(size, name)| (Some(size), name)));
                chosen |= choices(ui, "Detail window size", &mut next.detail_size, &sizes);
                if next.detail_size == Some(Size::Custom) {
                    dragging |= scale_row(ui, "Custom detail size", &mut next.detail_custom_scale);
                }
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
            card(ui, "Local Codex quota", |ui| {
                let mut windows = quota
                    .iter()
                    .flat_map(|quota| quota.current(Utc::now()).0)
                    .peekable();
                if windows.peek().is_none() {
                    ui.label("No recent local quota reading.");
                }
                for window in windows {
                    ui.label(window.label(limit_settings::show_used(ui.ctx())));
                }
            });
        }
        self.enabled() != enabled
    }

    fn display_menu(&mut self, ui: &mut Ui, selected: &mut Option<String>) -> bool {
        let monitors = self.displays.get_or_insert_with(displays);
        let name = selected.as_deref().map_or_else(
            || "Primary display".into(),
            |name| {
                monitors
                    .iter()
                    .find(|display| display.matches(name))
                    .map_or_else(|| "Saved display unavailable".into(), Display::label)
            },
        );
        let names = std::iter::once_with(|| {
            *monitors = displays();
            let mut names = vec!["Primary display".to_owned()];
            names.extend(monitors.iter().map(Display::label));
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

    pub(super) fn update<'a>(
        &mut self,
        ctx: &Context,
        currency: currency::Display,
        text_size: TextSize,
        usage: impl FnOnce() -> Usage<'a>,
    ) {
        if !self.enabled() {
            self.window = None;
            self.expiry = None;
            return;
        }
        let now = Instant::now();
        let palette = Palette::active(ctx);
        let style = (palette, text_size, currency);
        if !self.dirty
            && self.last_style == Some(style)
            && self.expiry.is_none_or(|when| now < when)
        {
            if let Some(when) = self.expiry {
                ctx.request_repaint_after(when - now);
            }
            return;
        }
        self.dirty = false;
        self.last_style = Some(style);
        let (snapshot, model_report, quota) = usage();
        let snapshot = snapshot.filter(|snapshot| snapshot.day == Local::now().date_naive());
        let (windows, expiration) = quota.as_ref().map_or((None, None), |quota| {
            let (windows, expiration) = quota.current(Utc::now());
            (Some(windows), expiration)
        });
        self.expiry = expiration.map(|delay| now + delay);
        if let Some(delay) = expiration {
            ctx.request_repaint_after(delay);
        }
        let mut cards = [vec![], vec![], vec![]];
        let mut rail = ["—".into(), "—".into(), "—".into()];
        if let Some(snapshot) = snapshot {
            rail[0] = compact_tokens(snapshot.total);
            cards[0].push(format!("{} tokens", format_tokens(snapshot.total)));
            cards[0].extend(tool_rows(snapshot_totals(snapshot)));
            if let Some(report) = model_report.filter(|report| report.matches_today(snapshot)) {
                let (label, _, unpriced) =
                    super::estimated_cost(report, currency, super::Language::English);
                cards[0].push(if unpriced > 0 && unpriced < u128::from(snapshot.total) {
                    format!("{label} (partial)")
                } else {
                    label
                });
            }
            rail[1] = snapshot.sessions.len().to_string();
            for session in snapshot.sessions.iter().take(3) {
                let time = session
                    .last_active_ms
                    .and_then(chrono::DateTime::from_timestamp_millis)
                    .map(|time| format!("{} · ", time.with_timezone(&Local).format("%H:%M")))
                    .unwrap_or_default();
                cards[1].push(format!(
                    "{time}{} · {} tokens",
                    session.tool.name(),
                    format_tokens(session.total())
                ));
            }
            if cards[1].is_empty() {
                cards[1].push("No sessions today".into());
            }
        } else {
            cards[0].push("Usage unavailable".into());
            cards[1].push("Sessions unavailable".into());
        }
        let show_used = limit_settings::show_used(ctx);
        let mut lowest: Option<f64> = None;
        for window in windows.into_iter().flatten() {
            let remaining = 100.0 - window.used_percent;
            lowest = Some(lowest.map_or(remaining, |old| old.min(remaining)));
            cards[2].push(window.label(show_used));
        }
        if let Some(lowest) = lowest {
            rail[2] = format!("{:.0}%", if show_used { 100.0 - lowest } else { lowest });
        } else {
            cards[2].push("No recent local quota reading".into());
        }

        if self.window.is_none() && !self.unavailable {
            let wake = ctx.clone();
            let sender = self.sender.clone();
            self.window = native::Window::new(self.benchmark, move |card| {
                let action = if card == Card::Sessions {
                    Action::Sessions
                } else {
                    Action::Show
                };
                dispatch(&sender, &wake, action);
            });
            self.unavailable = self.window.is_none();
        }
        if let Some(window) = &mut self.window {
            window.update(
                &self.saved,
                Readouts {
                    rail,
                    cards,
                    quota_left: lowest,
                    palette,
                    text_size,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;
    use serde_json::json;

    #[test]
    fn saving_after_a_failed_read_keeps_the_original_file() {
        use std::os::windows::fs::OpenOptionsExt;

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("edge-dock.json");
        let saved = br#"{"enabled":true}"#;
        std::fs::write(&path, saved).unwrap();
        let locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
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
                dock.ui(ui, None);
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
                dock.ui(ui, None);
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
                dock.ui(ui, None);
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
            ..Layout::default()
        };
        let sizes = |layout: &Layout, dpi, work| {
            let scales = layout.scales(dpi, work);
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
            height: 209,
            ..work
        };
        assert_eq!(sizes(&layout, 96, short), (96, 105, 82));
    }

    #[test]
    fn today_lists_every_tool_until_the_smallest_share_one_row() {
        let mut counts = crate::usage::core_counts(140, 260);
        for extra in 0..=Tool::ALL.len() - 2 {
            if extra > 0 {
                counts[extra + 1] = extra as u64;
            }
            let rows = tool_rows(counts);
            assert_eq!(rows.len(), (extra + 2).min(MAX_TOOL_ROWS));
            if extra + 2 <= MAX_TOOL_ROWS {
                assert_eq!(
                    rows[..2],
                    ["Codex · 140 tokens", "Claude Code · 260 tokens"]
                );
                assert!(!rows.iter().any(|row| row.contains("other tools")));
            } else {
                assert_eq!(rows[0], "Claude Code · 260 tokens");
                let hidden = extra as u64 - 4;
                assert_eq!(
                    rows[MAX_TOOL_ROWS - 1],
                    format!(
                        "{hidden} other tools · {} tokens",
                        format_tokens(hidden * (hidden + 1) / 2)
                    )
                );
            }
        }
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
    fn saved_rail_order_preserves_other_preferences() {
        let profile = json!({
            "enabled": true,
            "edge": "left",
            "display": "Own display",
            "autoHide": false,
            "hideOnFullscreen": false
        });
        let legacy: Layout = serde_json::from_value(profile.clone()).unwrap();
        assert_eq!(legacy.order, Card::ALL);
        for value in [json!(false), json!(null), json!(["unknown", 4])] {
            let mut raw = profile.clone();
            raw["order"] = value;
            assert_eq!(serde_json::from_value::<Layout>(raw).unwrap(), legacy);
        }
        let mut raw = profile;
        raw["order"] = json!(["LIMITS", {"usage": null}, "unknown", "limits", "sessions"]);
        let reordered = serde_json::from_value::<Layout>(raw).unwrap();
        assert_eq!(reordered.order, [Card::Limits, Card::Sessions, Card::Usage]);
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
