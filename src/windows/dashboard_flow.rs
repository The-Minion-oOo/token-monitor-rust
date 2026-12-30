mod cards;
mod graph;

use super::dashboard_work::Rows;
use super::scroll_fade::Fade;
use super::{appearance::Palette, dashboard_attribution, dashboard_work, detail_tokens, surface};
use crate::desktop_locale::{self, Text};
use crate::desktop_look::{Look, capitals, scaled};
use crate::usage::WorkReport;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Ui};
use graph::{Edge, Graph, Kind, Node, Usage};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

pub(super) use graph::Key;
const PULSE_SECONDS: f64 = 2.9;
const CREST_PHASE: f64 = 0.22;
/// Cards and links that don't belong to the one under the pointer.
const DIMMED_CARD: f32 = 0.24;
const DIMMED_LINK: f32 = 0.12;
const DIM_SECONDS: f32 = 0.17;

/// A lane and a card in it.
type Spot = (usize, usize);

/// The card whose route stands out, and how far the rest has dimmed.
#[derive(Clone, Copy)]
struct Focus {
    spot: Spot,
    strength: f32,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Animation {
    #[default]
    Sync,
    Stagger,
}

impl Animation {
    pub(super) fn label(self) -> Text {
        match self {
            Self::Sync => Text::DashboardFlowSynchronized,
            Self::Stagger => Text::DashboardFlowStaggered,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub(super) struct Settings {
    pub(super) animation: Animation,
    pub(super) hover_details: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            animation: Animation::Sync,
            hover_details: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Evidence {
    kind: Kind,
    device_tokens: Option<u128>,
    hub_tokens: Vec<Option<u128>>,
    endpoint_tokens: Vec<Option<u128>>,
    workspace_or_tool_edges: Vec<Edge>,
    session_or_model_edges: Vec<Edge>,
    settings: Settings,
    layout: Option<LayoutEvidence>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct LayoutEvidence {
    viewport: [f32; 2],
    pixels_per_point: f32,
    stage: [f32; 2],
    stage_left: f32,
    lane_widths: [f32; 3],
    lane_gap: f32,
    lane_cards: [usize; 3],
    visible_cards: [usize; 3],
    first_visible_card: [Option<[f32; 2]>; 3],
    first_visible_gap: [Option<f32>; 3],
}

pub(super) struct Data<'a> {
    pub(super) page: &'a dashboard_work::Data<'a>,
    pub(super) rows: &'a Rows,
    pub(super) attribution: &'a dashboard_attribution::Frame,
    pub(super) settings: Settings,
}

impl Data<'_> {
    fn has_output_rate(&self) -> bool {
        self.page.rate.is_some_and(|rate| rate > 0.0)
    }
}

pub(super) fn has_session_routes(work: &WorkReport) -> bool {
    !work.sessions.is_empty()
        && work
            .projects
            .rows
            .iter()
            .any(|project| project.session_count() > 0)
}

pub(super) fn shows_current_activity(period: super::Period) -> bool {
    period != super::Period::Yesterday
}

struct SessionGraph {
    /// The rows it was made from.
    version: u64,
    language: desktop_locale::Language,
    device_usage: Usage,
    device_name: &'static str,
    devices: Option<Vec<super::device_work::Device>>,
    current: bool,
    rates_expire: Option<Instant>,
    graph: Graph,
}

#[derive(Default)]
pub(super) struct View {
    sessions: Option<SessionGraph>,
    phases: BTreeMap<Option<String>, f64>,
    next_motion_check: Option<Instant>,
    motion_allowed: bool,
    hovered: Option<Spot>,
    /// The last hovered card, kept while the others fade back in.
    focus: Option<Spot>,
}

impl View {
    pub(super) fn clear(&mut self) {
        self.sessions = None;
        self.phases.clear();
    }

    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        data: Data<'_>,
        benchmark: bool,
    ) -> (
        Option<(super::dashboard_details::Item, egui::Id)>,
        Option<Evidence>,
    ) {
        let language = desktop_locale::language(ui);
        let name = super::devices::computer_name();
        let tokens = data.page.total();
        let price = data.page.range_cost;
        let usage = Usage {
            tokens,
            cost: price.map(|(cost, _, _)| cost),
            unpriced: price.map_or(0, |(_, _, unpriced)| unpriced),
        };
        let now = Instant::now();
        let mut fallback;
        let graph = if let Some(work) = data.page.report.filter(|work| has_session_routes(work)) {
            if self.sessions.as_ref().is_none_or(|cache| {
                cache.version != data.rows.version
                    || cache.language != language
                    || cache.device_usage != usage
                    || cache.device_name != name
                    || cache.devices.as_deref() != data.page.devices
                    || cache.current != data.page.current
                    || cache.rates_expire.is_some_and(|end| now >= end)
            }) {
                let mut graph = Graph::sessions(name, language, usage, work, data.rows);
                if let Some(devices) = data.page.devices {
                    graph.set_devices(devices, Some(work), language, now, data.page.current);
                }
                self.sessions = Some(SessionGraph {
                    version: data.rows.version,
                    language,
                    device_usage: usage,
                    device_name: name,
                    devices: data.page.devices.map(<[_]>::to_vec),
                    current: data.page.current,
                    rates_expire: data
                        .page
                        .devices
                        .into_iter()
                        .flatten()
                        .filter_map(|device| device.rate.map(|(_, end)| end))
                        .filter(|end| now < *end)
                        .min(),
                    graph,
                });
            }
            &self.sessions.as_ref().expect("local flow graph").graph
        } else {
            self.sessions = None;
            fallback = Graph::tools(
                name,
                language.text(Text::DashboardFlowModelUnavailable),
                usage,
                data.attribution,
                data.page.current && data.page.devices.is_none() && data.has_output_rate(),
            );
            if let Some(devices) = data.page.devices {
                fallback.set_devices(devices, None, language, now, data.page.current);
            }
            &fallback
        };
        if data.settings.animation == Animation::Stagger {
            stagger_phases(&mut self.phases, &graph.active_workspaces);
        } else {
            self.phases.clear();
        }
        let known = tokens.is_some()
            || !graph.hubs.is_empty()
            || graph
                .devices()
                .iter()
                .any(|node| node.usage.tokens.is_some() || node.active_count > 0);
        let (action, layout) = if known {
            let app_time = Instant::now();
            let active_links = graph
                .first
                .iter()
                .chain(&graph.second)
                .any(|edge| edge.active);
            if (active_links || self.hovered.is_some())
                && self.next_motion_check.is_none_or(|next| app_time >= next)
            {
                self.motion_allowed = surface::client_animations_enabled();
                self.next_motion_check = Some(app_time + Duration::from_secs(2));
            }
            let seconds = if self.motion_allowed {
                DIM_SECONDS
            } else {
                0.0
            };
            let id = ui.scope_id().with("flow-focus");
            let strength = ui
                .ctx()
                .animate_bool_with_time(id, self.hovered.is_some(), seconds);
            let focus = self
                .focus
                .filter(|_| strength > 0.0)
                .map(|spot| Focus { spot, strength });
            let (action, hovered, layout) = draw_graph(
                ui,
                graph,
                &self.phases,
                self.motion_allowed && active_links,
                focus,
                &data,
                benchmark,
            );
            if hovered != self.hovered {
                self.hovered = hovered;
                self.focus = hovered.or(self.focus);
                ui.ctx().request_repaint();
            }
            (action, layout)
        } else {
            ui.small(language.text(Text::DashboardFlowWaiting));
            (None, None)
        };
        let evidence = benchmark.then(|| Evidence {
            kind: graph.kind,
            device_tokens: graph.device.usage.tokens,
            hub_tokens: graph.hubs.iter().map(|node| node.usage.tokens).collect(),
            endpoint_tokens: graph
                .endpoints
                .iter()
                .map(|node| node.usage.tokens)
                .collect(),
            workspace_or_tool_edges: graph.first.clone(),
            session_or_model_edges: graph.second.clone(),
            settings: data.settings,
            layout,
        });
        (action, evidence)
    }
}

fn stagger_phases(phases: &mut BTreeMap<Option<String>, f64>, active: &BTreeSet<Option<String>>) {
    phases.retain(|key, _| active.contains(key));
    if phases.is_empty() {
        let total = active.len().max(4) as f64;
        phases.extend(
            active
                .iter()
                .cloned()
                .enumerate()
                .map(|(index, key)| (key, index as f64 / total)),
        );
        return;
    }
    for key in active {
        if phases.contains_key(key) {
            continue;
        }
        let mut used: Vec<_> = phases.values().copied().collect();
        used.sort_unstable_by(f64::total_cmp);
        let largest = used
            .iter()
            .copied()
            .zip(
                used.iter()
                    .copied()
                    .skip(1)
                    .chain(std::iter::once(used[0] + 1.0)),
            )
            .max_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0)));
        if let Some((first, next)) = largest {
            phases.insert(key.clone(), ((first + next) * 0.5).rem_euclid(1.0));
        }
    }
}

fn draw_graph(
    ui: &mut Ui,
    graph: &Graph,
    offsets: &BTreeMap<Option<String>, f64>,
    animate: bool,
    focus: Option<Focus>,
    data: &Data<'_>,
    benchmark: bool,
) -> (
    Option<(super::dashboard_details::Item, egui::Id)>,
    Option<Spot>,
    Option<LayoutEvidence>,
) {
    let heading = match graph.kind {
        Kind::Sessions => [
            Text::DashboardDevices,
            Text::DashboardWorkspaces,
            Text::Sessions,
        ],
        Kind::Tools => [Text::DashboardDevices, Text::Tools, Text::Models],
    };
    let lists = [graph.devices(), &graph.hubs[..], &graph.endpoints[..]];
    let mut action = None;
    let heights = [cards::HUB_HEIGHT, cards::HUB_HEIGHT, cards::ENDPOINT_HEIGHT]
        .map(|height| scaled(ui, height));
    let lane_height = std::array::from_fn::<_, 3, _>(|index| {
        let count = lists[index].len().max(1) as f32;
        18.0 + (6.0 + count * heights[index] + (count - 1.0) * 8.0).min(292.0)
    });
    let canvas_height = lane_height.into_iter().fold(214.0_f32, f32::max);
    let outer_height = (canvas_height + 6.0).max(296.0);
    let (id, outer) = ui.allocate_space(egui::vec2(ui.available_width(), outer_height));
    let name = desktop_locale::text(ui, Text::DashboardLiveNeuralFlow);
    ui.interact(outer, id, egui::Sense::hover())
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Canvas, true, name));
    let canvas = Rect::from_center_size(
        outer.center() + egui::vec2(0.0, 1.0),
        egui::vec2(outer.width(), canvas_height),
    );
    let painter = ui.painter_at(canvas);
    let slot = painter.add(egui::Shape::Noop);
    let viewport = ui.ctx().viewport_rect();
    let window_width = viewport.width();
    let gap = if window_width <= 960.0 {
        24.0
    } else {
        (window_width * 0.042).clamp(32.0, 60.0)
    };
    let usable = ((canvas.width() - 2.0 * gap) / 3.11).max(0.0);
    let widths = [0.95, 0.98, 1.18].map(|weight| usable * weight);
    let mut left = canvas.left();
    let mut visible = [Vec::new(), Vec::new(), Vec::new()];
    let mut hovered = None;
    let palette = Palette::workspace(ui);
    for (index, title) in heading.into_iter().enumerate() {
        let width = widths[index];
        // A short column is in the middle, a little higher because of its heading.
        let top = canvas.center().y - lane_height[index] * 0.5 - 3.0;
        let bounds = Rect::from_min_size(
            egui::pos2(left, top.max(canvas.top())),
            // Room for the lower edge of the last card.
            egui::vec2(width, lane_height[index] + 6.0),
        );
        let mut column = ui.new_child(
            egui::UiBuilder::new()
                .scope_id(ui.make_persistent_id(("flow-column", index)))
                .max_rect(bounds)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        // The light of an active card reaches beyond its lane.
        column.set_clip_rect(
            ui.clip_rect()
                .intersect(bounds.expand2(egui::vec2(8.0, 0.0))),
        );
        let (ports, hover) = draw_column(
            &mut column,
            graph,
            (index, title, heights[index]),
            focus,
            data,
            &mut action,
        );
        visible[index] = ports;
        if let Some(node) = hover {
            hovered = Some((index, node));
        }
        left += width + gap;
    }

    let time = ui.input(|input| input.time);
    let local_tool_phase = if data.settings.animation == Animation::Stagger {
        component_phase("0:device:local")
    } else {
        0.0
    };
    // Even ten steps a second cost more than 1% of a core, so the links rest behind other windows.
    let animate = animate && ui.input(|input| input.focused);
    let mut until_next = f64::INFINITY;
    let mut shapes = Vec::new();
    for (hop, edges) in [graph.first.as_slice(), graph.second.as_slice()]
        .into_iter()
        .enumerate()
    {
        let max = edges
            .iter()
            .map(|edge| edge.tokens)
            .max()
            .unwrap_or(1)
            .max(1);
        for edge in edges {
            let (Some(a), Some(b)) = (visible[hop][edge.from], visible[hop + 1][edge.to]) else {
                continue;
            };
            let from = a.right_center();
            let to = b.left_center();
            let dx = ((to.x - from.x) * 0.48).max(24.0);
            let points = [
                from,
                from + egui::vec2(dx, 0.0),
                to - egui::vec2(dx, 0.0),
                to,
            ];
            let mut width = 1.15 + 0.85 * edge.tokens as f32 / max as f32;
            let color = edge
                .tool
                .map_or(palette.secondary, |tool| palette.tool_color(tool));
            let mut opacity = if edge.active { 0.22 } else { 0.17 };
            if let Some(focus) = focus {
                if lineage(graph, hop, edge, focus.spot) {
                    opacity = egui::lerp(opacity..=0.86, focus.strength);
                    width = egui::lerp(width..=2.1, focus.strength);
                } else {
                    opacity *= egui::lerp(1.0..=DIMMED_LINK, focus.strength);
                }
            }
            shapes.push(egui::Shape::CubicBezier(
                egui::epaint::CubicBezierShape::from_points_stroke(
                    points,
                    false,
                    Color32::TRANSPARENT,
                    Stroke::new(width, color.gamma_multiply(opacity)),
                ),
            ));
            if animate && edge.active {
                let hub = if hop == 0 { edge.to } else { edge.from };
                let offset = match &graph.hubs[hub].key {
                    Key::Workspace(key) => offsets.get(key).copied().unwrap_or_default(),
                    Key::Tool(_) => local_tool_phase,
                    _ => 0.0,
                };
                let phase = (time / PULSE_SECONDS - offset - [0.16, 0.62][hop]).rem_euclid(1.0);
                if phase < CREST_PHASE {
                    let head = (phase / CREST_PHASE) as f32;
                    let tail = (head - 0.23).max(0.0);
                    let samples = (0..=10)
                        .map(|index| bezier(points, tail + (head - tail) * index as f32 / 10.0))
                        .collect();
                    shapes.push(egui::Shape::line(samples, Stroke::new(width * 1.45, color)));
                    until_next = until_next.min(0.033);
                } else {
                    until_next = until_next.min((1.0 - phase) * PULSE_SECONDS);
                }
            }
        }
    }
    painter.set(slot, egui::Shape::Vec(shapes));
    let look = Look::of(ui);
    for (lane, ports) in visible.iter().enumerate() {
        for (node, port) in ports.iter().enumerate() {
            let Some(rect) = port else { continue };
            let active =
                lists[lane][node].active_count > 0 || (lane == 0 && data.has_output_rate());
            let (line, fill) = if active {
                let color = lists[lane][node]
                    .accent
                    .map_or(palette.accent, |tool| palette.tool_color(tool));
                (color, color)
            } else {
                (look.line(0.28), look.line(0.14))
            };
            let opacity = card_opacity(graph, (lane, node), focus);
            let stroke = Stroke::new(1.0, line.gamma_multiply(opacity));
            let fill = palette.card.blend(fill).gamma_multiply(opacity);
            if lane != 0 {
                painter.circle(rect.left_center(), 2.25, fill, stroke);
            }
            if lane != 2 {
                painter.circle(rect.right_center(), 2.25, fill, stroke);
            }
        }
    }
    if until_next.is_finite() {
        ui.ctx()
            .request_repaint_after(Duration::from_secs_f64(until_next.max(0.001)));
    }
    let layout = benchmark.then(|| LayoutEvidence {
        viewport: [viewport.width(), viewport.height()],
        pixels_per_point: ui.ctx().pixels_per_point(),
        stage: [canvas.width(), canvas.height()],
        stage_left: canvas.left() - viewport.left(),
        lane_widths: widths,
        lane_gap: gap,
        lane_cards: lists.map(<[Node]>::len),
        visible_cards: std::array::from_fn(|lane| visible[lane].iter().flatten().count()),
        first_visible_card: std::array::from_fn(|lane| {
            visible[lane]
                .iter()
                .flatten()
                .next()
                .map(|card| [card.width(), card.height()])
        }),
        first_visible_gap: std::array::from_fn(|lane| {
            let mut cards = visible[lane].iter().flatten();
            let first = cards.next()?;
            cards.next().map(|second| second.top() - first.bottom())
        }),
    });
    (action, hovered, layout)
}

fn component_phase(anchor: &str) -> f64 {
    let hash = anchor
        .encode_utf16()
        .fold(2_166_136_261_u32, |hash, value| {
            (hash ^ u32::from(value)).wrapping_mul(16_777_619)
        });
    f64::from(hash % 10_000) / 10_000.0
}

fn draw_column(
    ui: &mut Ui,
    graph: &Graph,
    (lane, title, row_height): (usize, Text, f32),
    focus: Option<Focus>,
    data: &Data<'_>,
    action: &mut Option<(super::dashboard_details::Item, egui::Id)>,
) -> (Vec<Option<Rect>>, Option<usize>) {
    let nodes = match lane {
        0 => graph.devices(),
        1 => &graph.hubs[..],
        _ => &graph.endpoints[..],
    };
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    let mut ports = vec![None; nodes.len()];
    let mut hover = None;
    ui.style_mut().interaction.tooltip_delay = 0.35;
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.spacing_mut().interact_size.y = 12.0;
    let header = ui.available_width();
    ui.horizontal(|ui| {
        ui.set_width(header);
        let color = palette.secondary.gamma_multiply(0.72);
        let heading = |ui: &Ui, text: &str| capitals(ui, text, 9.5, 0.08).color(color);
        ui.add_space(3.0);
        ui.label(heading(ui, language.text(title)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(3.0);
            let count = graph.conversations.filter(|_| lane == 2);
            ui.label(heading(ui, &language.count(count.unwrap_or(nodes.len()))));
        });
    });
    ui.add_space(13.0);
    ui.spacing_mut().item_spacing.y = 8.0;
    if nodes.is_empty() && graph.is_blank() {
        cards::ghost(ui, row_height);
    }
    let limit = nodes
        .iter()
        .filter_map(|node| node.usage.tokens)
        .max()
        .unwrap_or(1);
    let fade = Fade::begin(ui);
    let list = egui::ScrollArea::vertical()
        .id_salt(("live-flow-lane", title as u32))
        .auto_shrink([false, true])
        .max_height(280.0)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show_rows(ui, row_height, nodes.len(), |ui, rows| {
            for index in rows {
                let node = &nodes[index];
                let opacity = ui.opacity();
                ui.set_opacity(opacity * card_opacity(graph, (lane, index), focus));
                let workspace = graph.device_workspace.as_deref();
                let button = cards::draw(ui, node, row_height, limit, workspace, data);
                ui.set_opacity(opacity);
                if button.gained_focus() {
                    button.scroll_to_me(None);
                }
                if ui.clip_rect().contains(button.rect.center()) {
                    ports[index] = Some(button.rect);
                }
                if button.hovered() || button.has_focus() {
                    hover = Some(index);
                }
                if button.clicked() {
                    use super::dashboard_details::Item;
                    let item = match &node.key {
                        Key::Device => Some(Item::Device),
                        Key::ScopedDevice(owner) => Some(Item::ScopedDevice(owner.clone())),
                        Key::Workspace(key) => Some(Item::Workspace(key.clone())),
                        Key::Tool(tool) => Some(Item::Tool(*tool)),
                        Key::Model(model) => Some(Item::Model(model.clone())),
                        Key::Session(..) | Key::Group(..) => match &node.details {
                            graph::Details::Session { entry, .. } => {
                                data.page.report.and_then(|report| {
                                    Some(Item::entry(report, report.entries.get(*entry)?))
                                })
                            }
                            _ => None,
                        },
                        Key::Unclassified => None,
                    };
                    if let Some(item) = item {
                        *action = Some((item, button.id));
                    }
                }
                if data.settings.hover_details {
                    let tooltip = |ui: &mut Ui| cards::details(ui, graph, node, data);
                    if button.has_focus() && !button.hovered() {
                        egui::Tooltip::for_widget(&button).show(tooltip);
                    } else {
                        button.on_hover_ui(tooltip);
                    }
                }
            }
        });
    fade.ends(ui, &list);
    (ports, hover)
}

/// Whether a route joins the two cards.
fn related(graph: &Graph, a: Spot, b: Spot) -> bool {
    let (a, b) = (a.min(b), a.max(b));
    match (a.0, b.0) {
        (0, 1) => graph
            .first
            .iter()
            .any(|edge| (edge.from, edge.to) == (a.1, b.1)),
        (0, 2) => graph
            .second
            .iter()
            .any(|edge| edge.to == b.1 && lineage(graph, 1, edge, a)),
        (1, 2) => graph
            .second
            .iter()
            .any(|edge| (edge.from, edge.to) == (a.1, b.1)),
        _ => a == b,
    }
}

fn card_opacity(graph: &Graph, spot: Spot, focus: Option<Focus>) -> f32 {
    focus
        .filter(|focus| !related(graph, spot, focus.spot))
        .map_or(1.0, |focus| egui::lerp(1.0..=DIMMED_CARD, focus.strength))
}

fn lineage(graph: &Graph, hop: usize, edge: &Edge, (lane, index): Spot) -> bool {
    match (hop, lane) {
        (0, 0) => edge.from == index,
        (1, 0) => {
            graph.connects_endpoint(index, edge.to)
                && graph
                    .first
                    .iter()
                    .any(|other| other.from == index && other.to == edge.from)
        }
        (0, 1) => edge.to == index,
        (1, 1) => edge.from == index,
        (0, 2) => graph.second.iter().any(|other| {
            other.to == index && other.from == edge.to && graph.connects_endpoint(edge.from, index)
        }),
        (1, 2) => edge.to == index,
        _ => false,
    }
}

fn bezier([a, b, c, d]: [Pos2; 4], t: f32) -> Pos2 {
    let u = 1.0 - t;
    (a.to_vec2() * u.powi(3)
        + b.to_vec2() * (3.0 * u.powi(2) * t)
        + c.to_vec2() * (3.0 * u * t.powi(2))
        + d.to_vec2() * t.powi(3))
    .to_pos2()
}

#[cfg(test)]
mod tests {
    use super::super::currency;
    use super::*;
    use crate::session_activity::{Context, Live, State};
    use crate::usage::dashboard_work_fixture::{NOW_MS, report};
    use crate::usage::{ByTool, HomeSession, Tool};
    use std::sync::Arc;

    #[test]
    fn existing_workspace_phase_survives_a_join_and_leave() {
        let workspace = |name: &str| Some(name.to_owned());
        let a = workspace("A");
        let b = workspace("B");
        let c = workspace("C");
        let mut phases = BTreeMap::new();
        stagger_phases(&mut phases, &[a.clone(), b.clone()].into());
        let first = phases[&a];
        let second = phases[&b];
        stagger_phases(&mut phases, &[a.clone(), b.clone(), c.clone()].into());
        assert_eq!(phases[&a], first);
        assert_eq!(phases[&b], second);
        assert_ne!(phases[&c], first);
        let newcomer = phases[&c];
        stagger_phases(&mut phases, &[a.clone(), c.clone()].into());
        assert!(!phases.contains_key(&b));
        assert_eq!(phases[&a], first);
        assert_eq!(phases[&c], newcomer);
    }

    fn texts(output: &egui::FullOutput) -> Vec<String> {
        fn walk(shape: &egui::Shape, found: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => found.push(text.galley.text().to_owned()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, found)),
                _ => (),
            }
        }
        let mut found = Vec::new();
        for shape in &output.shapes {
            walk(&shape.shape, &mut found);
        }
        found
    }

    /// The parts of the page that Live Flow draws from.
    struct Page {
        report: Option<Arc<WorkReport>>,
        totals: Option<ByTool<u128>>,
        attribution: dashboard_attribution::Frame,
        live: Arc<[HomeSession]>,
        rows: Rows,
        display: currency::Display,
    }

    impl Page {
        fn new(totals: Option<ByTool<u128>>) -> Self {
            let folder = tempfile::tempdir().unwrap();
            Self {
                report: None,
                totals,
                attribution: dashboard_attribution::Frame::new(totals, None, &Default::default()),
                live: Arc::default(),
                rows: Rows::default(),
                display: currency::Settings::open(folder.path()).display(),
            }
        }

        fn draw(&mut self, ui: &mut Ui, view: &mut View) {
            let page = dashboard_work::Data {
                report: self.report.as_ref(),
                error: false,
                totals: self.totals,
                range_total: self.totals.map(|counts| counts.into_iter().sum()),
                range_cost: Some((2.0, 0, 0)),
                parts: None,
                attribution: Some(&self.attribution),
                live: &self.live,
                current: true,
                rate: None,
                aliases: &Default::default(),
                devices: None,
                display: self.display,
                now: chrono::DateTime::from_timestamp_millis(NOW_MS).unwrap(),
            };
            self.rows.update(&page, ui.ctx());
            let data = Data {
                page: &page,
                rows: &self.rows,
                attribution: &self.attribution,
                settings: Settings::default(),
            };
            view.draw(ui, data, false);
        }
    }

    fn input(time: f64, events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 400.0))),
            time: Some(time),
            events,
            ..Default::default()
        }
    }

    #[test]
    fn larger_text_fits_the_flow() {
        let counts = Tool::ALL.map(|tool| match tool {
            Tool::Codex => 70,
            Tool::Claude => 30,
            _ => 0,
        });
        let mut page = Page::new(Some(counts));
        let mut view = View::default();
        let size = egui::vec2(1000.0, 500.0);
        let (fixed, overlaps) =
            crate::windows::appearance::text_that_does_not_fit(size, |ui| page.draw(ui, &mut view));
        assert!(fixed.is_empty(), "{fixed:?}");
        assert!(overlaps.is_empty(), "{overlaps:#?}");
    }

    #[test]
    fn hovering_dims_unrelated_cards_and_reduced_motion_skips_the_fade() {
        let counts = Tool::ALL.map(|tool| match tool {
            Tool::Codex => 70,
            Tool::Claude => 30,
            _ => 0,
        });
        let mut page = Page::new(Some(counts));
        let mut frames = Vec::new();
        for motion_allowed in [false, true] {
            let ctx = egui::Context::default();
            let mut view = View {
                motion_allowed,
                next_motion_check: Some(Instant::now() + Duration::from_secs(600)),
                ..Default::default()
            };
            let mut time = 0.0;
            let mut draw = |view: &mut View, events| {
                time += 1.0 / 60.0;
                let mut output = ctx.run_ui(input(time, events), |ui| {
                    page.draw(ui, view);
                });
                output.textures_delta.clear();
                let causes = ctx.repaint_causes();
                causes.iter().any(|cause| cause.file.ends_with(file!()))
            };
            for _ in 0..5 {
                draw(&mut view, Vec::new());
            }
            // The first of the two tools.
            let pointer = egui::Event::PointerMoved(egui::pos2(480.0, 120.0));
            draw(&mut view, vec![pointer]);
            draw(&mut view, Vec::new());
            assert_eq!(view.hovered, Some((1, 0)));
            let fading = (0..60).filter(|_| draw(&mut view, Vec::new())).count();
            frames.push(fading);
        }
        assert_eq!(frames[0], 0);
        assert!((8..20).contains(&frames[1]), "{frames:?}");

        let graph = Graph::tools(
            "Desk",
            "Unknown",
            Usage::default(),
            &page.attribution,
            false,
        );
        let focus = Some(Focus {
            spot: (1, 0),
            strength: 1.0,
        });
        assert_eq!(card_opacity(&graph, (0, 0), focus), 1.0);
        assert_eq!(card_opacity(&graph, (1, 0), focus), 1.0);
        assert_eq!(card_opacity(&graph, (1, 1), focus), DIMMED_CARD);
        assert_eq!(card_opacity(&graph, (1, 1), None), 1.0);
    }

    #[test]
    fn active_links_move_only_while_the_window_has_focus() {
        let report = report();
        let main = report.sessions.iter().find(|row| row.session.id == "main");
        let main = &main.unwrap().session;
        let mut page = Page::new(Some(report.projects.totals));
        page.report = Some(Arc::clone(&report));
        // Unlike a running session, a waiting one has no spinner that asks for frames.
        let live = Live {
            state: State::Waiting,
            ..Default::default()
        };
        let mut live = HomeSession::fixture(main, Default::default(), live);
        live.last_active_ms = Some(NOW_MS);
        page.live = Arc::new([live]);
        for focused in [true, false] {
            let ctx = egui::Context::default();
            let mut view = View {
                motion_allowed: true,
                next_motion_check: Some(Instant::now() + Duration::from_secs(600)),
                ..Default::default()
            };
            let mut wait = Duration::ZERO;
            for frame in 0..10 {
                let mut input = input(f64::from(frame) / 60.0, Vec::new());
                input.focused = focused;
                let mut output = ctx.run_ui(input, |ui| page.draw(ui, &mut view));
                output.textures_delta.clear();
                wait = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            }
            let moving = wait < Duration::from_secs_f64(PULSE_SECONDS);
            assert_eq!(moving, focused, "{wait:?}");
        }
    }

    #[test]
    fn an_empty_device_shows_outlines_and_an_unknown_one_waits() {
        let shown = |totals| {
            let mut view = View::default();
            let mut output = egui::Context::default().run_ui(input(0.0, Vec::new()), |ui| {
                Page::new(totals).draw(ui, &mut view);
            });
            output.textures_delta.clear();
            texts(&output)
        };
        let waiting = "Waiting for live device activity";
        assert_eq!(shown(None), [waiting]);
        let empty = shown(Some(Tool::ALL.map(|_| 0)));
        assert!(!empty.iter().any(|text| text == waiting));
        assert!(empty.contains(&"TOOLS".to_owned()) && empty.contains(&"0".to_owned()));
        let attribution = Default::default();
        let graph = Graph::tools("Desk", "", Usage::default(), &attribution, false);
        assert!(!graph.is_blank());
    }

    #[test]
    fn a_session_card_shows_its_context_and_a_group_its_runs() {
        let report = report();
        let split = report.sessions.iter().find(|row| row.session.id == "split");
        let split = &split.unwrap().session;
        let mut page = Page::new(Some(report.projects.totals));
        page.report = Some(Arc::clone(&report));
        for (used, shown, hidden) in [(None, "≈$0.50", "76%"), (Some(76), "76%", "≈$0.50")] {
            let live = Live {
                state: State::Waiting,
                context: used.map(|tokens| Context {
                    tokens,
                    window: 100,
                }),
                ..Default::default()
            };
            let mut live = HomeSession::fixture(split, Default::default(), live);
            live.last_active_ms = Some(NOW_MS);
            page.live = Arc::new([live]);
            let mut view = View::default();
            let mut output = egui::Context::default().run_ui(input(0.0, Vec::new()), |ui| {
                page.draw(ui, &mut view);
            });
            output.textures_delta.clear();
            let texts = texts(&output);
            let has = |value: &str| texts.iter().any(|text| text == value);
            assert!(has(shown) && !has(hidden), "{texts:?}");
            assert!(has("2 background runs") && !has("$0.03"), "{texts:?}");
            assert!(has("gpt-5.4-codex · 1 subagents"), "{texts:?}");
        }
    }
}
