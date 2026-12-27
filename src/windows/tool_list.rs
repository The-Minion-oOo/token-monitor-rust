//! The tool list in Collection settings: which tools are collected, and which ones the Tools
//! view shows, in what order.

use super::ordered_rows;
use super::profile_json::{self, Stored};
use crate::desktop_locale::{Language, fill, phrase};
use crate::desktop_look::icons::{self, Icon, paint};
use crate::desktop_look::marks::{self, Mark};
use crate::desktop_look::{Look, bold, outlined, rows};
use crate::usage::{ByTool, Tool};
use eframe::egui::collapsing_header::CollapsingState;
use eframe::egui::{
    self, Align, Color32, Key, Layout, Modifiers, Rect, Response, RichText, Role, Sense, Stroke,
    StrokeKind, TextStyle, TextWrapMode, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use serde::{Deserialize, Deserializer, Serialize};
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::io;
use std::path::Path;

/// A tool in a settings file. A newer version can have saved one that this version doesn't know.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(untagged)]
pub(super) enum SavedTool {
    Known(Tool),
    Unknown(String),
}

impl From<Tool> for SavedTool {
    fn from(tool: Tool) -> Self {
        Self::Known(tool)
    }
}

impl PartialEq<Tool> for SavedTool {
    fn eq(&self, tool: &Tool) -> bool {
        self.known() == Some(*tool)
    }
}

impl SavedTool {
    pub(super) fn known(&self) -> Option<Tool> {
        match self {
            Self::Known(tool) => Some(*tool),
            Self::Unknown(_) => None,
        }
    }
}

/// `tools` with the ones that only a newer version knows, each after the tool it followed.
fn with_unknown(tools: &[Tool], before: &[SavedTool]) -> Vec<SavedTool> {
    let mut kept: Vec<SavedTool> = tools.iter().copied().map(SavedTool::from).collect();
    let mut previous = None;
    for tool in before {
        if tool.known().is_none() {
            let after = kept.iter().position(|kept| Some(kept) == previous);
            kept.insert(after.map_or(0, |index| index + 1), tool.clone());
        }
        previous = Some(tool);
    }
    kept
}

const FILE: &str = "tool-list.json";

/// The order the settings start with, as in Javis.
const ORDER: [Tool; Tool::ALL.len()] = [
    Tool::Claude,
    Tool::Codex,
    Tool::OpenCode,
    Tool::Hermes,
    Tool::OpenClaw,
    Tool::Cursor,
    Tool::Antigravity,
    Tool::Gemini,
    Tool::Cline,
    Tool::Amp,
    Tool::Droid,
    Tool::Kimi,
    Tool::Qwen,
    Tool::Grok,
    Tool::Copilot,
    Tool::Pi,
    Tool::Omp,
    Tool::Senpi,
    Tool::Goose,
    Tool::Zed,
    Tool::Kilo,
    Tool::CommandCode,
    Tool::Mimo,
    Tool::Muse,
    Tool::Zcode,
    Tool::Kiro,
    Tool::CodeBuddy,
    Tool::WorkBuddy,
    Tool::Proma,
    Tool::CatPaw,
    Tool::Qoder,
    Tool::QoderCn,
    Tool::Reasonix,
    Tool::Dsh,
    Tool::CherryStudio,
    Tool::LmStudio,
    Tool::Unsloth,
    Tool::Devin,
    Tool::Fx,
    Tool::Mcode,
    Tool::Mistral,
    Tool::PrimeAgent,
    Tool::Jcode,
    Tool::Junie,
    Tool::OpenCodeReview,
    Tool::Raven,
    Tool::Augment,
];

#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct Saved {
    /// Every tool in the order the list was dragged to. Empty means by usage.
    order: Vec<SavedTool>,
    /// The tools that come first while the others stay in order of usage.
    pinned: Vec<SavedTool>,
    hidden: BTreeSet<SavedTool>,
}

impl Saved {
    fn place(&self, tool: Tool) -> usize {
        let chosen = self.pinned.iter().chain(&self.order);
        chosen.take_while(|&chosen| *chosen != tool).count()
    }

    fn pins(&self, tool: Tool) -> bool {
        self.pinned.iter().any(|pinned| *pinned == tool)
    }

    fn hides(&self, tool: Tool) -> bool {
        self.hidden.contains(&tool.into())
    }

    fn all(&self) -> Vec<Tool> {
        let mut tools = ORDER.to_vec();
        tools.sort_by_key(|&tool| self.place(tool));
        tools
    }

    fn pin(&mut self, tool: Tool) {
        self.order.clear();
        if self.pins(tool) {
            self.pinned.retain(|pinned| *pinned != tool);
        } else {
            self.pinned.push(tool.into());
        }
    }

    /// Moves a tool to a place in `shown`. Moving a pinned tool among the pinned ones keeps
    /// them pinned. Any other move saves the whole order.
    fn move_to(&mut self, tool: Tool, target: usize, shown: &[Tool]) {
        let mut moved = shown.to_vec();
        moved.retain(|&other| other != tool);
        moved.insert(target.min(moved.len()), tool);
        let mut next = moved.into_iter();
        let order: Vec<_> = self
            .all()
            .into_iter()
            .map(|tool| {
                if shown.contains(&tool) {
                    next.next().unwrap_or(tool)
                } else {
                    tool
                }
            })
            .collect();
        let pinned = self.pinned.iter().filter_map(SavedTool::known).count();
        let (first, _) = order.split_at(pinned);
        if !first.is_empty() && first.iter().all(|&tool| self.pins(tool)) {
            self.pinned = with_unknown(first, &self.pinned);
        } else {
            self.pinned.append(&mut self.order);
            self.order = with_unknown(&order, &self.pinned);
            self.pinned.clear();
        }
    }
}

/// The Codex and Claude Code rows that versions before this list kept with the appearance.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Earlier {
    #[serde(deserialize_with = "earlier_rows")]
    tool_rows: Option<Rows>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct Rows {
    order: [Tool; 2],
    hidden: [bool; 2],
}

impl Rows {
    /// Whether the appearance in `appearance` has to keep them, because the tool list isn't
    /// written yet.
    pub(super) fn needed(appearance: &Path) -> bool {
        !appearance.with_file_name(FILE).exists()
    }
}

pub(super) fn earlier_rows<'de, D: Deserializer<'de>>(rows: D) -> Result<Option<Rows>, D::Error> {
    let rows = serde_json::Value::deserialize(rows)?;
    Ok(serde_json::from_value(rows).ok())
}

fn load(path: &Path) -> io::Result<Saved> {
    if path.try_exists()? {
        let mut saved: Saved = profile_json::read(path)?;
        for tools in [&mut saved.order, &mut saved.pinned] {
            let mut seen = BTreeSet::new();
            tools.retain(|tool| seen.insert(tool.clone()));
        }
        return Ok(saved);
    }
    let earlier = path.with_file_name("appearance.json");
    let Some(Rows { order, hidden }) = profile_json::read::<Earlier>(&earlier)
        .unwrap_or_default()
        .tool_rows
        .filter(|rows| rows.order[0] != rows.order[1])
    else {
        return Ok(Saved::default());
    };
    let reordered = order != [Tool::Codex, Tool::Claude];
    Ok(Saved {
        order: Vec::new(),
        pinned: if reordered {
            order.map(SavedTool::from).to_vec()
        } else {
            Vec::new()
        },
        hidden: order
            .into_iter()
            .zip(hidden)
            .filter_map(|(tool, hidden)| hidden.then_some(tool.into()))
            .collect(),
    })
}

pub(super) struct Settings {
    saved: Stored<Saved>,
    query: String,
    /// Whether the tools that aren't found and those that aren't tracked are listed.
    open: [bool; 2],
    /// The tool that shows its details.
    detailed: Option<Tool>,
}

/// What this device has of a tool.
#[derive(Clone, Copy)]
pub(super) struct Found {
    pub(super) used: bool,
    /// Whether it has a source folder, once that has been checked.
    pub(super) source: Option<bool>,
    /// Whether some of its records could not be read.
    pub(super) unread: bool,
    /// Whether the app fetches its usage and the last try failed.
    pub(super) failing: bool,
}

const REVIEW: &str = "Needs review";

impl Found {
    fn state(self, tool: Tool, tracked: bool) -> Option<&'static str> {
        // Their usage comes from copies made elsewhere, so nothing here can tell.
        let unknown = matches!(tool, Tool::Cursor | Tool::Antigravity);
        match (tracked, self.used) {
            (true, _) if self.unread => Some(REVIEW),
            // Usage from before the failure would hide it.
            (true, _) if self.failing => Some(ATTENTION),
            (true, true) => Some("Tracked"),
            (false, true) => Some("Has data"),
            (true, false) if self.source == Some(false) && !unknown => Some(MISSING),
            (true, false) => Some("Waiting for data"),
            (false, false) => (self.source == Some(true)).then_some("Detected"),
        }
    }
}

const ATTENTION: &str = "Needs attention";
const MISSING: &str = "Not installed";

enum Edit {
    Open(Tool),
    Track(Tool),
    Hide(Tool),
    Pin(Tool),
    Move(Tool, usize),
}

impl Settings {
    pub(super) fn open(state_root: &Path) -> Self {
        let saved = Stored::open(state_root.join(FILE), load);
        // The appearance settings then drop the earlier rows with their next change.
        if saved.message.is_none() && saved.value != Saved::default() && !saved.path.exists() {
            let _ = profile_json::write(&saved.path, &saved.value);
        }
        Self {
            saved,
            query: String::new(),
            open: [false; 2],
            detailed: None,
        }
    }

    /// The tracked tools that have usage, that may need a look and that aren't installed.
    pub(super) fn summary(
        &self,
        language: Language,
        untracked: &BTreeSet<Tool>,
        found: impl Fn(Tool) -> Found,
    ) -> String {
        let tools = || {
            Tool::ALL
                .into_iter()
                .filter(|tool| !untracked.contains(tool))
        };
        let states: Vec<_> = tools().map(|tool| (tool, found(tool))).collect();
        if states.iter().any(|(_, found)| found.source.is_none()) {
            let saved = &self.saved.value;
            let shown = Tool::ALL.into_iter().filter(|&tool| !saved.hides(tool));
            return language.fill(
                "{tracked} tracked · {visible} visible · {pinned} pinned",
                &[
                    ("tracked", &states.len()),
                    ("visible", &shown.count()),
                    (
                        "pinned",
                        &saved.pinned.iter().filter_map(SavedTool::known).count(),
                    ),
                ],
            );
        }
        let count = |state| {
            let states = states.iter().map(|(tool, found)| found.state(*tool, true));
            states.filter(|&other| other == Some(state)).count()
        };
        language.fill(
            "Healthy {healthy} · Review {review} · Not installed {unavailable}",
            &[
                ("healthy", &count("Tracked")),
                (
                    "review",
                    &(count("Waiting for data") + count(ATTENTION) + count(REVIEW)),
                ),
                ("unavailable", &count(MISSING)),
            ],
        )
    }

    /// The tools with usage that the Tools view lists, in the chosen order. The others follow
    /// by usage.
    pub(super) fn listed(&self, totals: ByTool<u128>) -> Vec<Tool> {
        let saved = &self.saved.value;
        let mut tools: Vec<_> = Tool::ALL
            .into_iter()
            .filter(|&tool| totals[tool.index()] != 0 && !saved.hides(tool))
            .collect();
        tools.sort_by_key(|&tool| (saved.place(tool), Reverse(totals[tool.index()])));
        tools
    }

    /// Codex and Claude Code, as far as they are shown.
    pub(super) fn first_two(&self) -> Vec<Tool> {
        let both = |tool: &Tool| matches!(tool, Tool::Codex | Tool::Claude);
        let saved = &self.saved.value;
        let tools = saved.all().into_iter().filter(both);
        tools.filter(|&tool| !saved.hides(tool)).collect()
    }

    /// The collection settings save `untracked`.
    pub(super) fn ui(
        &mut self,
        ui: &mut Ui,
        untracked: &mut BTreeSet<Tool>,
        found: impl Fn(Tool) -> Found,
        mut details: impl FnMut(&mut Ui, Tool),
    ) {
        let detailed = self.detailed;
        let mut next = self.saved.value.clone();
        ui.horizontal_top(|ui| {
            let changed = !next.order.is_empty() || !next.pinned.is_empty();
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                let reset = |ui: &mut Ui| rows::icon_button(ui, icons::RESET, "Reset order");
                if ui.add_enabled_ui(changed, reset).inner.clicked() {
                    next.order.clear();
                    next.pinned.clear();
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    rows::note(
                        ui,
                        "Track controls collection. Show controls the main Tools list. Drag a row to reorder.",
                    );
                });
            });
        });
        ui.add_space(2.0);
        let hint = phrase(ui, "Search tools");
        let search = |query| {
            let margin = egui::Margin {
                left: 24,
                right: 8,
                top: 5,
                bottom: 5,
            };
            rows::text_edit(query)
                .margin(margin)
                .hint_text(hint)
                .char_limit(64)
                .desired_width(f32::INFINITY)
        };
        let id = ui.make_persistent_id("tool-search");
        let focused = ui.memory(|m| m.has_focus(id) || m.had_focus_last_frame(id));
        // Escape clears the search first, and only then leaves the settings.
        let clear = focused
            && !self.query.is_empty()
            && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        if clear {
            self.query.clear();
        }
        let search = ui.add(search(&mut self.query).id(id));
        if clear {
            search.request_focus();
        }
        search
            .widget_info(|| WidgetInfo::text_edit(ui.is_enabled(), &self.query, &self.query, hint));
        let center = search.rect.left_center() + vec2(13.0, 0.0);
        let glass = Rect::from_center_size(center, vec2(11.0, 11.0));
        paint(ui.painter(), icons::SEARCH, glass, Look::of(ui).muted);

        let all = next.all();
        let (off, tracked): (Vec<_>, Vec<_>) =
            all.iter().partition(|&tool| untracked.contains(tool));
        let last_one = tracked.len() == 1;
        // A tool that isn't found stays tracked. It only leaves the first list.
        let (missing, shown): (Vec<Tool>, Vec<Tool>) = tracked
            .into_iter()
            .partition(|&tool| found(tool).state(tool, true) == Some(MISSING));
        let row = |tool| {
            let tracks = !untracked.contains(&tool);
            Row {
                tool,
                state: found(tool).state(tool, tracks),
                tracked: tracks.then_some(last_one),
                order: None,
                open: detailed == Some(tool),
            }
        };
        let query = self.query.trim().to_lowercase();
        let mut edit = None;
        if query.is_empty() {
            let label = fill(ui, "Tracked · {count}", &[("count", &shown.len())]);
            ui.add_space(6.0);
            ui.label(group_label(ui, label));
            ui.add_space(2.0);
            for (index, &tool) in shown.iter().enumerate() {
                let row = Row {
                    order: Some((index, &shown)),
                    ..row(tool)
                };
                edit = row.show(ui, &next, &mut details).or(edit);
            }
            let groups = [
                ("Not found · {count}", &missing),
                ("Not tracked · {count}", &off),
            ];
            for (open, (name, tools)) in self.open.iter_mut().zip(groups) {
                if tools.is_empty() {
                    continue;
                }
                group(ui, name, tools, open);
                if *open {
                    for &tool in tools {
                        edit = row(tool).show(ui, &next, &mut details).or(edit);
                    }
                }
            }
        } else {
            let matches = all.iter().filter(|tool| {
                let names = [tool.search_name(), tool.id()];
                names
                    .iter()
                    .any(|name| name.to_lowercase().contains(&query))
            });
            if matches.clone().next().is_none() {
                rows::note(ui, "No matching tools");
            }
            for &tool in matches {
                edit = row(tool).show(ui, &next, &mut details).or(edit);
            }
        }
        ui.add_space(4.0);
        match edit {
            Some(Edit::Open(tool)) => {
                self.detailed = (detailed != Some(tool)).then_some(tool);
            }
            Some(Edit::Track(tool)) => {
                if !untracked.remove(&tool) {
                    untracked.insert(tool);
                }
            }
            Some(Edit::Hide(tool)) => {
                let tool = tool.into();
                if !next.hidden.remove(&tool) {
                    next.hidden.insert(tool);
                }
            }
            Some(Edit::Pin(tool)) => next.pin(tool),
            Some(Edit::Move(tool, target)) => next.move_to(tool, target, &shown),
            None => {}
        }
        self.saved.save(next, load);
        if let Some(message) = self.saved.message {
            rows::note(ui, message);
        }
    }
}

/// The line that opens a group of tools, with the marks of the first ones.
fn group(ui: &mut Ui, name: &str, tools: &[Tool], open: &mut bool) {
    let look = Look::of(ui);
    let name = fill(ui, name, &[("count", &tools.len())]);
    let size = vec2(ui.available_width(), 28.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *open = !*open;
    }
    let open = *open;
    response.widget_info(|| WidgetInfo::labeled(Role::DisclosureTriangle, ui.is_enabled(), &name));
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_expanded(open));
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, 6, look.overlay(0.05));
    }
    focus_ring(ui, rect, &response);
    let lay = |text: RichText| {
        egui::WidgetText::from(text).into_galley(
            ui,
            Some(TextWrapMode::Extend),
            f32::INFINITY,
            TextStyle::Small,
        )
    };
    let middle = rect.center().y;
    let title = lay(group_label(ui, name.clone()));
    let action = phrase(ui, if open { "Collapse" } else { "Show all" });
    let action = lay(RichText::new(action).small().color(look.muted));
    let chevron = Rect::from_center_size(pos2(rect.right() - 6.0, middle), vec2(12.0, 12.0));
    let icon = if open {
        icons::CHEVRON_UP
    } else {
        icons::CHEVRON_DOWN
    };
    paint(painter, icon, chevron, look.muted);
    let right = chevron.left() - 8.0 - action.size().x;
    let left = rect.left() + title.size().x + 17.0;
    let top = |galley: &egui::Galley| middle - galley.size().y / 2.0;
    painter.galley(pos2(rect.left(), top(&title)), title, look.text);
    painter.galley(pos2(right, top(&action)), action, look.muted);
    if open {
        return;
    }
    for (index, &tool) in tools.iter().take(5).enumerate() {
        let center = pos2(left + 14.0 * index as f32, middle);
        if center.x + 9.0 > right {
            break;
        }
        let line = Stroke::new(1.0, look.line(0.16));
        painter.circle(center, 9.0, look.panel, line);
        marks::paint(ui, Mark::Tool(tool), center, 10.0, look.muted);
    }
}

fn group_label(ui: &Ui, text: String) -> RichText {
    let size = TextStyle::Small.resolve(ui.style()).size * 0.93;
    bold(ui, text)
        .size(size)
        .extra_letter_spacing(size * 0.04)
        .color(Look::of(ui).readable())
}

/// The tool's logo, or a small letter in a frame of the same size.
pub(super) fn logo(ui: &Ui, mark: Mark<'_>, center: egui::Pos2, color: Color32) {
    const SIZE: f32 = 14.0;
    if mark.logo().is_ok() {
        return marks::paint(ui, mark, center, SIZE, color);
    }
    let look = Look::of(ui);
    let frame = Rect::from_center_size(center, vec2(SIZE, SIZE));
    let line = Stroke::new(1.0, look.line(0.24));
    ui.painter().rect_stroke(frame, 4, line, StrokeKind::Inside);
    marks::paint(ui, mark, center, 7.3, look.muted);
}

fn focus_ring(ui: &Ui, rect: Rect, response: &Response) {
    if outlined(response) {
        let line = Stroke::new(1.5, Look::of(ui).accent);
        ui.painter().rect_stroke(rect, 6, line, StrokeKind::Inside);
    }
}

struct Row<'a> {
    tool: Tool,
    state: Option<&'static str>,
    /// Whether a tracked tool is the only one left.
    tracked: Option<bool>,
    /// The place among the tools that can be reordered.
    order: Option<(usize, &'a [Tool])>,
    open: bool,
}

impl Row<'_> {
    fn show(self, ui: &mut Ui, saved: &Saved, details: impl FnOnce(&mut Ui, Tool)) -> Option<Edit> {
        let tool = self.tool;
        let id = ui.make_persistent_id(("tool-list", tool.id()));
        ui.scope_builder(UiBuilder::new().scope_id(id), |ui| {
            let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, false);
            state.set_open(self.open);
            let edit = self.contents(ui, saved);
            state.show_body_unindented(ui, |ui| details(ui, tool));
            edit
        })
        .inner
    }

    fn contents(self, ui: &mut Ui, saved: &Saved) -> Option<Edit> {
        let tool = self.tool;
        let look = Look::of(ui);
        ui.add_space(1.0);
        let sense = if self.order.is_some() {
            Sense::click_and_drag()
        } else {
            Sense::click()
        };
        let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), sense);
        ui.add_space(1.0);
        let mut edit = row.clicked().then_some(Edit::Open(tool));
        let name = fill(ui, "Details for {name}", &[("name", &tool.name())]);
        let open = self.open;
        row.widget_info(|| WidgetInfo::labeled(Role::DisclosureTriangle, ui.is_enabled(), &name));
        ui.ctx()
            .accesskit_node_builder(row.id, |node| node.set_expanded(open));
        focus_ring(ui, rect, &row);
        if let Some((index, shown)) = self.order {
            row.dnd_set_drag_payload(tool);
            if row.dragged() {
                let line = Stroke::new(1.0, look.tint(look.accent, 0.62));
                crate::desktop_look::bordered(ui.painter(), rect, 6, look.overlay(0.06), line);
            }
            edit = ordered_rows::drop(ui, &row, tool, index, shown)
                .map(|(dragged, target)| Edit::Move(dragged, target))
                .or(edit);
        }

        let layout = Layout::right_to_left(Align::Center);
        let mut controls = ui.new_child(UiBuilder::new().max_rect(rect).layout(layout));
        controls.spacing_mut().item_spacing.x = 4.0;
        let mut tracks = self.tracked.is_some();
        let last_one = self.tracked == Some(true);
        let name = fill(ui, "Track {name}", &[("name", &tool.name())]);
        let switch = controls
            .add_enabled_ui(!last_one, |ui| {
                rows::switch_response(ui, &name, &mut tracks)
            })
            .inner;
        if last_one {
            switch
                .clone()
                .on_disabled_hover_text(phrase(ui, "Keep at least one tool tracked."));
        }
        if switch.changed() {
            edit = Some(Edit::Track(tool));
        }
        if let Some((index, shown)) = self.order
            && let Some(target) = ordered_rows::keys(ui, &switch, index, shown.len() - 1)
        {
            edit = Some(Edit::Move(tool, target));
        }
        let hidden = saved.hides(tool);
        if let Some(state) = self.state {
            // The name and the two buttons of a tracked tool come first.
            let buttons = if self.tracked.is_some() { 52.0 } else { 0.0 };
            let name = rows::text_width(ui, tool.name());
            let room = controls.available_width() - 46.0 - name - buttons;
            status(&mut controls, state, room);
        }
        if self.tracked.is_some() {
            let pinned = saved.pins(tool);
            let pin = if pinned {
                "Unpin {name}"
            } else {
                "Pin {name} to top"
            };
            let (view, eye) = if hidden {
                ("Show {name} in the Tools list", icons::HIDE)
            } else {
                ("Hide {name} from the Tools list", icons::SHOW)
            };
            // They show up with the pointer or the focus, unless they are in use.
            let lit = ui.rect_contains_pointer(rect);
            let pin = glyph(&mut controls, icons::PIN, pin, tool, pinned, lit || pinned);
            let eye = glyph(&mut controls, eye, view, tool, !hidden, lit || hidden);
            if pin.clicked() {
                edit = Some(Edit::Pin(tool));
            }
            if eye.clicked() {
                edit = Some(Edit::Hide(tool));
            }
        }

        let color = if tracks { look.text } else { look.muted };
        let chevron = if open {
            icons::CHEVRON_DOWN
        } else {
            icons::CHEVRON_RIGHT
        };
        let place = Rect::from_center_size(rect.left_center() + vec2(6.0, 0.0), vec2(12.0, 12.0));
        paint(ui.painter(), chevron, place, look.muted);
        let center = rect.left_center() + vec2(26.0, 0.0);
        logo(ui, Mark::Tool(tool), center, color);
        let left = rect.left() + 40.0;
        let room = controls.min_rect().left() - 6.0 - left;
        let text = egui::WidgetText::from(tool.name()).into_galley(
            ui,
            Some(TextWrapMode::Truncate),
            room.max(0.0),
            TextStyle::Body,
        );
        let color = if hidden && tracks {
            color.gamma_multiply(0.58)
        } else {
            color
        };
        let place = pos2(left, rect.center().y - text.size().y / 2.0);
        ui.painter()
            .galley_with_override_text_color(place, text, color);
        edit
    }
}

/// A dot for a tracked tool with usage. The other states are words, or a gray dot when there
/// is no `room` for them.
fn status(ui: &mut Ui, state: &str, room: f32) {
    let look = Look::of(ui);
    let used = state == "Tracked";
    let (text_color, dot) = if state == ATTENTION {
        let orange = ui.visuals().warn_fg_color;
        (orange, orange)
    } else {
        (look.muted, look.line(0.4))
    };
    let text = phrase(ui, state);
    if !used && rows::text_width(ui, text) + 10.0 <= room {
        ui.label(RichText::new(text).small().color(text_color));
        let (rect, _) = ui.allocate_exact_size(vec2(6.0, 20.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 3.0, text_color);
        return;
    }
    let (rect, response) = ui.allocate_exact_size(vec2(10.0, 20.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, ui.is_enabled(), text));
    let color = if used { look.success } else { dot };
    ui.painter().circle_filled(rect.center(), 3.0, color);
    response.on_hover_text(text);
}

fn glyph(ui: &mut Ui, icon: Icon, name: &str, tool: Tool, on: bool, shown: bool) -> Response {
    let look = Look::of(ui);
    let name = fill(ui, name, &[("name", &tool.name())]);
    let (rect, response) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), on, &name));
    let lit = response.hovered() || response.has_focus();
    if lit {
        ui.painter().rect_filled(rect, 6, look.overlay(0.06));
    }
    if shown || lit {
        let color = if lit { look.text } else { look.muted };
        paint(ui.painter(), icon, rect.shrink(5.0), color);
    }
    focus_ring(ui, rect, &response);
    response.on_hover_text(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_look::rows::clicked as frame;
    use std::fs;

    const USED: Found = Found {
        used: true,
        source: None,
        unread: false,
        failing: false,
    };
    const UNUSED: Found = Found {
        used: false,
        source: None,
        unread: false,
        failing: false,
    };

    #[test]
    fn each_tool_says_what_was_found() {
        let state = |tool, tracked, used, source| {
            let found = Found {
                used,
                source,
                unread: false,
                failing: false,
            };
            found.state(tool, tracked)
        };
        let tracked = |used, source| state(Tool::Grok, true, used, source);
        assert_eq!(tracked(true, Some(false)), Some("Tracked"));
        assert_eq!(tracked(false, None), Some("Waiting for data"));
        assert_eq!(tracked(false, Some(true)), Some("Waiting for data"));
        assert_eq!(tracked(false, Some(false)), Some("Not installed"));
        for tool in [Tool::Cursor, Tool::Antigravity] {
            let nothing = state(tool, true, false, Some(false));
            assert_eq!(nothing, Some("Waiting for data"));
        }
        let off = |used, source| state(Tool::Grok, false, used, source);
        assert_eq!(off(true, Some(true)), Some("Has data"));
        assert_eq!(off(false, Some(true)), Some("Detected"));
        assert_eq!(off(false, Some(false)), None);
        assert_eq!(off(false, None), None);
        for found in [USED, UNUSED] {
            let unread = Found {
                unread: true,
                ..found
            };
            assert_eq!(unread.state(Tool::Grok, true), Some("Needs review"));
            let off = found.state(Tool::Grok, false);
            assert_eq!(unread.state(Tool::Grok, false), off);
        }
        // A failed fetch shows in spite of earlier usage, but only while the tool is tracked.
        let failed = Found {
            failing: true,
            ..USED
        };
        assert_eq!(failed.state(Tool::Cursor, true), Some("Needs attention"));
        assert_eq!(failed.state(Tool::Cursor, false), Some("Has data"));
    }

    fn totals(usage: &[(Tool, u128)]) -> ByTool<u128> {
        let mut totals = crate::usage::empty_tool_counts();
        for &(tool, tokens) in usage {
            totals[tool.index()] = tokens;
        }
        totals
    }

    #[test]
    fn the_list_orders_pins_and_hides_tools_and_reopens() {
        let folder = tempfile::tempdir().unwrap();
        let mut list = Settings::open(folder.path());
        let usage = totals(&[(Tool::Codex, 5), (Tool::Claude, 30), (Tool::Amp, 20)]);
        assert_eq!(list.listed(usage), [Tool::Claude, Tool::Amp, Tool::Codex]);

        let mut untracked = BTreeSet::from([Tool::CatPaw]);
        let mut click = |list: &mut Settings, name: &str| {
            frame(Some(name), |ui| {
                list.ui(ui, &mut untracked, |_| USED, |_, _| {})
            });
            untracked.clone()
        };
        click(&mut list, "Pin Codex to top");
        assert_eq!(list.listed(usage), [Tool::Codex, Tool::Claude, Tool::Amp]);
        click(&mut list, "Hide Claude from the Tools list");
        assert_eq!(list.listed(usage), [Tool::Codex, Tool::Amp]);
        assert_eq!(list.first_two(), [Tool::Codex]);
        let off = click(&mut list, "Track Amp");
        assert_eq!(off, [Tool::Amp, Tool::CatPaw].into());

        let mut list = Settings::open(folder.path());
        assert_eq!(list.listed(usage), [Tool::Codex, Tool::Amp]);
        click(&mut list, "Reset order");
        click(&mut list, "Show Claude in the Tools list");
        assert!(list.saved.value == Saved::default());
        assert_eq!(list.open, [false; 2]);
        click(&mut list, "Not tracked · 2");
        assert_eq!(list.open, [false, true]);
        assert_eq!(click(&mut list, "Track CatPaw"), [Tool::Amp].into());
    }

    #[test]
    fn tools_that_are_not_found_are_folded_and_stay_tracked() {
        let folder = tempfile::tempdir().unwrap();
        let mut list = Settings::open(folder.path());
        let mut untracked = BTreeSet::from([Tool::CatPaw]);
        let found = |tool| Found {
            source: Some(false),
            used: matches!(tool, Tool::Codex | Tool::Claude),
            unread: false,
            failing: false,
        };
        let mut click = |list: &mut Settings, name: &str| {
            frame(Some(name), |ui| {
                list.ui(ui, &mut untracked, found, |_, _| {});
            });
            untracked.clone()
        };
        // Codex, Claude, and Cursor and Antigravity, which nothing here can look for.
        let missing = format!("Not found · {}", Tool::ALL.len() - 5);
        assert_eq!(click(&mut list, &missing), [Tool::CatPaw].into());
        assert_eq!(list.open, [true, false]);
        assert!(list.saved.value == Saved::default());
        let off = click(&mut list, "Track Amp");
        assert_eq!(off, [Tool::Amp, Tool::CatPaw].into());
        let missing = format!("Not found · {}", Tool::ALL.len() - 6);
        click(&mut list, &missing);
        assert_eq!(list.open, [false; 2]);
    }

    #[test]
    fn a_tool_without_a_logo_keeps_its_place_with_a_framed_letter() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            for (tool, y) in [(Tool::Codex, 20.0), (Tool::Senpi, 60.0)] {
                logo(ui, Mark::Tool(tool), pos2(20.0, y), Color32::WHITE);
            }
        });
        output.textures_delta.clear();
        let mut sizes = Vec::new();
        let mut letters = Vec::new();
        for draw in &output.shapes {
            match &draw.shape {
                egui::Shape::Text(text) => letters.push(text.galley.text()),
                egui::Shape::Noop => {}
                egui::Shape::Rect(frame) => sizes.push(frame.rect.size()),
                logo => sizes.push(logo.visual_bounding_rect().size()),
            }
        }
        assert_eq!(sizes, [vec2(14.0, 14.0); 2]);
        assert_eq!(letters, ["O"]);
    }

    #[test]
    fn the_first_order_has_every_tool_once() {
        let tools: BTreeSet<_> = ORDER.into_iter().collect();
        assert_eq!(tools.len(), Tool::ALL.len());
    }

    #[test]
    fn a_move_keeps_pins_only_among_themselves() {
        let mut saved = Saved::default();
        saved.pin(Tool::Amp);
        saved.pin(Tool::Claude);
        let shown = saved.all();
        assert_eq!(shown[..3], [Tool::Amp, Tool::Claude, Tool::Codex]);
        saved.move_to(Tool::Claude, 0, &shown);
        assert_eq!(saved.pinned, [Tool::Claude, Tool::Amp]);
        assert!(saved.order.is_empty());

        // Tools that aren't tracked keep their places.
        let mut shown = saved.all();
        let skipped = shown.remove(3);
        saved.move_to(Tool::Claude, 3, &shown);
        assert!(saved.pinned.is_empty());
        assert_eq!(saved.order.len(), Tool::ALL.len());
        assert_eq!(saved.order[3], skipped);
        assert_eq!(saved.order[4], Tool::Claude);
    }

    #[test]
    fn a_tool_from_a_newer_version_keeps_the_rest_of_the_list() {
        let folder = tempfile::tempdir().unwrap();
        let saved =
            r#"{"order":["later","kilo"],"pinned":["zed","later"],"hidden":["later","amp"]}"#;
        fs::write(folder.path().join("tool-list.json"), saved).unwrap();
        let mut settings = Settings::open(folder.path());
        assert!(settings.saved.message.is_none());
        let usage = totals(&[(Tool::Amp, 1), (Tool::Codex, 1), (Tool::Zed, 1)]);
        assert_eq!(settings.listed(usage), [Tool::Zed, Tool::Codex]);

        // Saving a change keeps the tool for the version that knows it.
        frame(Some("Show Amp in the Tools list"), |ui| {
            settings.ui(ui, &mut BTreeSet::new(), |_| USED, |_, _| {});
        });
        let saved: Saved = profile_json::read(&folder.path().join(FILE)).unwrap();
        let later = SavedTool::Unknown("later".into());
        assert_eq!(saved.order, [later.clone(), Tool::Kilo.into()]);
        assert_eq!(saved.pinned, [Tool::Zed.into(), later.clone()]);
        assert_eq!(saved.hidden, [later].into());
    }

    #[test]
    fn a_move_keeps_a_tool_from_a_newer_version_after_the_same_tool() {
        let later = SavedTool::Unknown("later".into());
        let mut saved = Saved {
            pinned: vec![Tool::Amp.into(), later.clone(), Tool::Claude.into()],
            ..Saved::default()
        };
        let shown = saved.all();
        assert_eq!(shown[..3], [Tool::Amp, Tool::Claude, Tool::Codex]);
        saved.move_to(Tool::Claude, 0, &shown);
        let pinned = [Tool::Claude.into(), Tool::Amp.into(), later.clone()];
        assert_eq!(saved.pinned, pinned);

        let shown = saved.all();
        saved.move_to(Tool::Codex, 0, &shown);
        assert!(saved.pinned.is_empty());
        assert_eq!(saved.order[0], Tool::Codex);
        assert_eq!(saved.order[1..4], pinned);
    }

    #[test]
    fn a_list_that_names_a_tool_twice_can_still_be_reordered() {
        let folder = tempfile::tempdir().unwrap();
        let twice = vec![Tool::Amp; Tool::ALL.len() + 1];
        let saved = serde_json::json!({"order": twice, "pinned": twice});
        fs::write(folder.path().join(FILE), saved.to_string()).unwrap();
        let mut saved = Settings::open(folder.path()).saved.value;
        assert_eq!((saved.order.len(), saved.pinned.len()), (1, 1));
        let shown = saved.all();
        saved.move_to(Tool::Amp, 1, &shown);
        assert_eq!(saved.all()[1], Tool::Amp);
    }

    #[test]
    fn the_earlier_tool_rows_are_kept_once() {
        let folder = tempfile::tempdir().unwrap();
        let earlier = folder.path().join("appearance.json");
        let rows = r#"{"toolRows":{"order":["claude","codex"],"hidden":[false,true]}}"#;
        fs::write(&earlier, rows).unwrap();
        assert_eq!(Settings::open(folder.path()).first_two(), [Tool::Claude]);
        fs::write(&earlier, "{}").unwrap();
        assert_eq!(Settings::open(folder.path()).first_two(), [Tool::Claude]);

        fs::remove_file(folder.path().join("tool-list.json")).unwrap();
        for bad in [
            "{",
            r#"{"toolRows":{"order":["claude","claude"],"hidden":[true,true]}}"#,
        ] {
            fs::write(&earlier, bad).unwrap();
            let both = Settings::open(folder.path()).first_two();
            assert_eq!(both, [Tool::Claude, Tool::Codex]);
        }
    }

    #[test]
    fn escape_clears_the_search_and_then_goes_on() {
        let folder = tempfile::tempdir().unwrap();
        let mut list = Settings::open(folder.path());
        list.query = "claude".into();
        let ctx = egui::Context::default();
        let mut untracked = BTreeSet::new();
        let mut frame = |list: &mut Settings, key: Option<Key>, focus: bool| {
            let events = key.map(|key| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
            let input = egui::RawInput {
                events: events.into_iter().collect(),
                ..Default::default()
            };
            let mut left = false;
            let mut output = ctx.run_ui(input, |ui| {
                if focus {
                    let id = ui.make_persistent_id("tool-search");
                    ui.memory_mut(|memory| memory.request_focus(id));
                }
                list.ui(ui, &mut untracked, |_| UNUSED, |_, _| {});
                left = ui.input(|input| input.key_pressed(Key::Escape));
            });
            output.textures_delta.clear();
            left
        };
        frame(&mut list, None, true);
        assert!(!frame(&mut list, Some(Key::Escape), false));
        assert_eq!(list.query, "");
        assert!(frame(&mut list, Some(Key::Escape), false));
    }

    #[test]
    fn a_search_lists_every_match_and_the_last_tool_stays_tracked() {
        let folder = tempfile::tempdir().unwrap();
        let mut list = Settings::open(folder.path());
        list.query = "claude code".into();
        let mut untracked: BTreeSet<_> = Tool::ALL.into_iter().collect();
        untracked.remove(&Tool::Codex);
        frame(Some("Track Claude"), |ui| {
            list.ui(ui, &mut untracked, |_| UNUSED, |_, _| {});
        });
        assert!(!untracked.contains(&Tool::Claude));
        untracked.insert(Tool::Claude);
        list.query.clear();
        let refused = std::panic::AssertUnwindSafe(|| {
            frame(Some("Track Codex"), |ui| {
                list.ui(ui, &mut untracked, |_| UNUSED, |_, _| {});
            });
        });
        let message = std::panic::catch_unwind(refused).unwrap_err();
        let message = message.downcast_ref::<String>().unwrap();
        assert!(message.contains("is disabled"), "{message}");
    }

    #[test]
    fn the_arrow_keys_move_a_tool_and_keep_its_focus() {
        let folder = tempfile::tempdir().unwrap();
        let mut list = Settings::open(folder.path());
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut untracked = BTreeSet::new();
        let mut draw = |events| {
            let input = egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(340.0, 900.0))),
                ..Default::default()
            };
            let mut output =
                ctx.run_ui(input, |ui| list.ui(ui, &mut untracked, |_| USED, |_, _| {}));
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update.unwrap();
            let name = |id| {
                let node = tree.nodes.iter().find(|(node, _)| *node == id);
                node.and_then(|(_, node)| node.label().map(str::to_owned))
            };
            (name(tree.focus), list.saved.value.order.clone())
        };
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        draw(Vec::new());
        for _ in 0..80 {
            if draw(vec![key(egui::Key::Tab)]).0.as_deref() == Some("Track Claude") {
                break;
            }
        }
        let (focus, _) = draw(Vec::new());
        assert_eq!(focus.as_deref(), Some("Track Claude"));
        draw(vec![key(egui::Key::ArrowUp)]);
        let (focus, order) = draw(Vec::new());
        assert_eq!(order[..2], [Tool::Claude, Tool::Codex]);
        assert_eq!(focus.as_deref(), Some("Track Claude"));
    }
}
