mod geometry;
mod hover;
mod native;

use super::{
    Action,
    appearance::{TextSize, muted},
    compact_tokens, currency, dispatch, format_tokens, ordered_rows, profile_json, snapshot_totals,
    surface::{Display, displays},
};
use crate::tray_quota::Observation;
use crate::usage::{ByTool, ModelReport, Snapshot, Tool};
use chrono::{Local, Utc};
use eframe::egui::{self, Context, RichText, Ui};
use geometry::{Card, Edge};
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
    hide_on_fullscreen: bool,
    #[serde(deserialize_with = "read_order")]
    order: [Card; 3],
}

#[derive(Clone, Copy)]
pub(super) enum Shortcut {
    Toggle,
    AutoHide(bool),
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
            hide_on_fullscreen: true,
            order: Card::ALL,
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
    dark: bool,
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
    draft: Layout,
    unreadable: bool,
    message: Option<&'static str>,
    unavailable: bool,
    displays: Option<Vec<Display>>,
    window: Option<native::Window>,
    sender: Sender<Action>,
    last_style: Option<(bool, TextSize, currency::Display)>,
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
            draft: saved.clone(),
            saved,
            unreadable,
            message: None,
            unavailable: false,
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
            Shortcut::AutoHide(value) => self.saved.auto_hide == value,
            Shortcut::Side(edge) => self.saved.edge == edge,
        }
    }

    pub(super) fn apply_shortcut(&mut self, shortcut: Shortcut) -> Result<bool, &'static str> {
        if self.unreadable {
            return Err(READ_FAILED);
        }
        fn update<T: Copy + Eq>(saved: &mut T, draft: &mut T, value: T) {
            if draft == saved {
                *draft = value;
            }
            *saved = value;
        }

        let previous = self.saved.clone();
        let mut next = previous.clone();
        let mut draft = self.draft.clone();
        match shortcut {
            Shortcut::Toggle => update(&mut next.enabled, &mut draft.enabled, !previous.enabled),
            Shortcut::AutoHide(value) => update(&mut next.auto_hide, &mut draft.auto_hide, value),
            Shortcut::Side(edge) => update(&mut next.edge, &mut draft.edge, edge),
        }
        if next == previous {
            return Ok(false);
        }
        if !self.save_layout(next) {
            return Err(SAVE_FAILED);
        }
        self.draft = draft;
        Ok(previous.enabled != self.saved.enabled)
    }

    fn save_layout(&mut self, layout: Layout) -> bool {
        if profile_json::write(&self.path, &layout).is_err() {
            self.message = Some(SAVE_FAILED);
            return false;
        }
        self.saved = layout;
        self.unreadable = false;
        self.unavailable = false;
        self.message = Some("Edge Dock saved.");
        self.invalidate();
        true
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, quota: Option<Observation>) -> bool {
        let enabled = self.enabled();
        ui.heading("Edge Dock");
        ui.checkbox(&mut self.draft.enabled, "Enable Edge Dock");
        ui.horizontal_wrapped(|ui| {
            ui.label("Screen edge");
            for edge in [Edge::Left, Edge::Right] {
                ui.selectable_value(&mut self.draft.edge, edge, edge.label());
            }
        });
        ui.horizontal_wrapped(|ui| {
            let display_label = ui.label("Display");
            let monitors = self.displays.get_or_insert_with(displays);
            let name = self.draft.display.as_deref().map_or_else(
                || "Primary display".into(),
                |name| {
                    monitors
                        .iter()
                        .find(|display| display.matches(name))
                        .map_or_else(|| "Saved display unavailable".into(), Display::label)
                },
            );
            egui::ComboBox::from_id_salt("edge-dock-display")
                .selected_text(name)
                .show_ui(ui, |ui| {
                    *monitors = displays();
                    ui.selectable_value(&mut self.draft.display, None, "Primary display");
                    for monitor in monitors {
                        ui.selectable_value(
                            &mut self.draft.display,
                            Some(monitor.preferred_id().to_owned()),
                            monitor.label(),
                        );
                    }
                })
                .response
                .labelled_by(display_label.id);
        });
        ui.checkbox(
            &mut self.draft.auto_hide,
            "Auto-hide to a small edge handle",
        );
        ui.checkbox(&mut self.draft.hide_on_fullscreen, "Hide during fullscreen");
        ui.label("Rail order");
        if let Some((from, to)) = ordered_rows::edit(ui, self.draft.order.map(Card::label), None) {
            self.draft.order.swap(from, to);
        }
        ui.label(RichText::new("Hover over the edge handle or rail for Today, recent sessions, and local Codex quota.").color(muted(ui)));
        if ui
            .add_enabled(
                self.draft != self.saved || self.unreadable,
                egui::Button::new("Save Edge Dock"),
            )
            .clicked()
            && self.save_layout(self.draft.clone())
        {
            ui.ctx().request_repaint();
        }
        if let Some(message) = self.message.or(self.unreadable.then_some(READ_FAILED)) {
            ui.label(message);
        }
        if self.unavailable {
            ui.label("Could not open the Edge Dock window.");
        }
        if self.enabled() {
            ui.separator();
            ui.heading("Local Codex quota");
            let mut windows = quota
                .iter()
                .flat_map(|quota| quota.current(Utc::now()).0)
                .peekable();
            if windows.peek().is_none() {
                ui.label("No recent local quota reading.");
            } else {
                for window in windows {
                    ui.label(window.remaining_label());
                }
            }
        }
        self.enabled() != enabled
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
        let dark = ctx.theme() == egui::Theme::Dark;
        let style = (dark, text_size, currency);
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
                let (label, unpriced) =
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
        let mut lowest: Option<f64> = None;
        for window in windows.into_iter().flatten() {
            let remaining = 100.0 - window.used_percent;
            lowest = Some(lowest.map_or(remaining, |old| old.min(remaining)));
            cards[2].push(window.remaining_label());
        }
        if let Some(lowest) = lowest {
            rail[2] = format!("{lowest:.0}%");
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
                    dark,
                    text_size,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tray_shortcut_keeps_saved_display_fullscreen_choice_and_custom_draft() {
        let root = tempfile::tempdir().unwrap();
        let (sender, _) = std::sync::mpsc::channel();
        let mut dock = Dock::open(root.path(), sender.clone(), true);
        let saved = Layout {
            display: Some("fixture-display".into()),
            hide_on_fullscreen: false,
            ..Layout::default()
        };
        assert!(dock.save_layout(saved.clone()));
        dock.draft = Layout {
            display: Some("draft-display".into()),
            auto_hide: false,
            ..saved.clone()
        };
        let draft = Layout {
            edge: Edge::Left,
            ..dock.draft.clone()
        };
        assert_eq!(dock.apply_shortcut(Shortcut::Side(Edge::Left)), Ok(false));
        assert!(dock.checked(Shortcut::Side(Edge::Left)));
        assert_eq!(dock.draft, draft);
        let reopened = Dock::open(root.path(), sender, true);
        assert_eq!(
            reopened.saved,
            Layout {
                edge: Edge::Left,
                ..saved
            }
        );

        assert!(dock.save_layout(dock.draft.clone()));
        assert_eq!(dock.saved, draft);

        dock.path = dock.path.join("unwritable.json");
        assert_eq!(dock.apply_shortcut(Shortcut::Toggle), Err(SAVE_FAILED));
        assert!(!dock.checked(Shortcut::Toggle));
        assert_eq!(dock.draft, draft);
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
