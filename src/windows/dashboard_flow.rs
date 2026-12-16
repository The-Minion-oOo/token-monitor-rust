mod cards;
mod graph;

use super::{appearance::Palette, currency, dashboard_attribution, dashboard_work, detail_tokens};
use crate::desktop_locale::{self, Text};
use crate::session_activity::State;
use crate::usage::{HomeSession, Tool, WorkReport};
use chrono::{DateTime, Utc};
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Stroke, Ui};
use graph::{Edge, Graph, Kind, Node, Usage};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
};

pub(super) use graph::Key;
const PULSE_SECONDS: f64 = 2.9;
const CREST_PHASE: f64 = 0.22;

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
    pub(super) work: Option<&'a Arc<WorkReport>>,
    pub(super) attribution: &'a dashboard_attribution::Frame,
    pub(super) tokens: Option<u128>,
    pub(super) price: Option<(f64, u128, u128)>,
    pub(super) live: &'a [HomeSession],
    pub(super) now: DateTime<Utc>,
    pub(super) rate: Option<crate::live_rate::Reading>,
    pub(super) settings: Settings,
    pub(super) display: currency::Display,
}

impl Data<'_> {
    fn has_output_rate(&self) -> bool {
        self.rate
            .is_some_and(|reading| reading.tokens_per_second > 0.0)
    }
}

type Active = BTreeMap<(Tool, String), State>;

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
    work: Arc<WorkReport>,
    active: Active,
    device_usage: Usage,
    device_name: &'static str,
    graph: Graph,
}

#[derive(Default)]
pub(super) struct View {
    sessions: Option<SessionGraph>,
    phases: BTreeMap<Option<String>, f64>,
    next_motion_check: Option<Instant>,
    motion_allowed: bool,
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
    ) -> (Option<(Key, egui::Id)>, Option<Evidence>) {
        let language = desktop_locale::language(ui);
        let name = language.text(Text::DashboardThisDevice);
        let usage = Usage {
            tokens: data.tokens,
            cost: data.price.map(|(cost, _, _)| cost),
            unpriced: data.price.map_or(0, |(_, _, unpriced)| unpriced),
        };
        let fallback;
        let graph = if let Some(work) = data.work.filter(|work| has_session_routes(work)) {
            let active: Active = data
                .live
                .iter()
                .filter_map(|row| {
                    let state = row.state(data.now);
                    (state != State::Idle).then(|| (row.key.clone(), state))
                })
                .collect();
            if self.sessions.as_ref().is_none_or(|cache| {
                !Arc::ptr_eq(&cache.work, work)
                    || cache.active != active
                    || cache.device_usage != usage
                    || cache.device_name != name
            }) {
                let (rows, _) =
                    dashboard_work::ranked(work, data.live, data.now, false, usize::MAX);
                self.sessions = Some(SessionGraph {
                    work: Arc::clone(work),
                    active,
                    device_usage: usage,
                    device_name: name,
                    graph: Graph::sessions(name, usage, &work.projects.rows, &rows),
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
                data.has_output_rate(),
            );
            &fallback
        };
        if data.settings.animation == Animation::Stagger {
            stagger_phases(&mut self.phases, &graph.active_workspaces);
        } else {
            self.phases.clear();
        }
        let has_usage = graph.device.usage.tokens.is_some_and(|amount| amount > 0)
            || !graph.hubs.is_empty()
            || graph.device.active_count > 0;
        if !has_usage {
            ui.small(language.text(if data.tokens.is_none() {
                Text::CollectingUsage
            } else {
                Text::DashboardActivityMissing
            }));
        }
        let (action, layout) = if has_usage {
            let app_time = Instant::now();
            let active_links = graph
                .first
                .iter()
                .chain(&graph.second)
                .any(|edge| edge.active);
            if active_links && self.next_motion_check.is_none_or(|next| app_time >= next) {
                let mut enabled = 1_i32;
                unsafe {
                    SystemParametersInfoW(
                        SPI_GETCLIENTAREAANIMATION,
                        0,
                        std::ptr::from_mut(&mut enabled).cast(),
                        0,
                    );
                }
                self.motion_allowed = enabled != 0;
                self.next_motion_check = Some(app_time + Duration::from_secs(2));
            }
            draw_graph(
                ui,
                graph,
                &self.phases,
                self.motion_allowed && active_links,
                &data,
                benchmark,
            )
        } else {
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
    data: &Data<'_>,
    benchmark: bool,
) -> (Option<(Key, egui::Id)>, Option<LayoutEvidence>) {
    let heading = match graph.kind {
        Kind::Sessions => [
            Text::DashboardDevices,
            Text::DashboardWorkspaces,
            Text::Sessions,
        ],
        Kind::Tools => [Text::DashboardDevices, Text::Tools, Text::Models],
    };
    let lists = [
        std::slice::from_ref(&graph.device),
        &graph.hubs[..],
        &graph.endpoints[..],
    ];
    let mut action = None;
    let heights = [cards::HUB_HEIGHT, cards::HUB_HEIGHT, cards::ENDPOINT_HEIGHT];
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
    let mut highlighted = None;
    let palette = Palette::workspace(ui);
    let workspace = graph.device_workspace.as_deref();
    for (index, (nodes, title)) in lists.into_iter().zip(heading).enumerate() {
        let width = widths[index];
        let bounds = Rect::from_min_size(
            egui::pos2(left, canvas.center().y - lane_height[index] * 0.5),
            egui::vec2(width, lane_height[index]),
        );
        let mut column = ui.new_child(
            egui::UiBuilder::new()
                .scope_id(ui.make_persistent_id(("flow-column", index)))
                .max_rect(bounds)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        column.set_clip_rect(ui.clip_rect().intersect(bounds));
        let (ports, hover) = draw_column(
            &mut column,
            nodes,
            (title, heights[index]),
            workspace,
            data,
            &mut action,
        );
        visible[index] = ports;
        if let Some(node) = hover {
            highlighted = Some((index, node));
        }
        left += width + gap;
    }

    let time = ui.input(|input| input.time);
    let local_tool_phase = if data.settings.animation == Animation::Stagger {
        component_phase("0:device:local")
    } else {
        0.0
    };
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
            let width = 1.15 + 0.85 * edge.tokens as f32 / max as f32;
            let lit = highlighted.is_some_and(|node| lineage(graph, hop, edge, node));
            let color = edge
                .tool
                .map_or(palette.secondary, |tool| palette.tool_color(tool));
            let opacity = if lit {
                0.92
            } else if highlighted.is_some() {
                0.20
            } else {
                0.46
            };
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
    for (lane, ports) in visible.iter().enumerate() {
        for (node, port) in ports.iter().enumerate() {
            let Some(rect) = port else { continue };
            let active =
                lists[lane][node].active_count > 0 || (lane == 0 && data.has_output_rate());
            let stroke = Stroke::new(
                1.0,
                if active {
                    lists[lane][node]
                        .accent
                        .map_or(palette.accent, |tool| palette.tool_color(tool))
                } else {
                    palette.secondary.gamma_multiply(0.54)
                },
            );
            if lane != 0 {
                painter.circle(rect.left_center(), 2.75, palette.card, stroke);
            }
            if lane != 2 {
                painter.circle(rect.right_center(), 2.75, palette.card, stroke);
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
    (action, layout)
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
    nodes: &[Node],
    heading: (Text, f32),
    workspace: Option<&str>,
    data: &Data<'_>,
    action: &mut Option<(Key, egui::Id)>,
) -> (Vec<Option<Rect>>, Option<usize>) {
    let (title, row_height) = heading;
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    let units = detail_tokens::Mode::read(ui);
    let mut ports = vec![None; nodes.len()];
    let mut hover = None;
    ui.style_mut().interaction.tooltip_delay = 0.35;
    let header = ui.available_width();
    ui.horizontal(|ui| {
        ui.set_width(header);
        ui.small(
            RichText::new(language.text(title).to_uppercase())
                .strong()
                .color(palette.secondary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.small(RichText::new(language.count(nodes.len())).color(palette.secondary));
        });
    });
    ui.add_space(4.0);
    ui.spacing_mut().item_spacing.y = 8.0;
    let limit = nodes
        .iter()
        .filter_map(|node| node.usage.tokens)
        .max()
        .unwrap_or(1);
    egui::ScrollArea::vertical()
        .id_salt(("live-flow-lane", title as u32))
        .auto_shrink([false, true])
        .max_height(286.0)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show_rows(ui, row_height, nodes.len(), |ui, rows| {
            for index in rows {
                let node = &nodes[index];
                let button = cards::draw(ui, node, row_height, limit, workspace, data);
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
                    *action = Some((node.key.clone(), button.id));
                }
                if data.settings.hover_details {
                    let tooltip = |ui: &mut Ui| {
                        ui.strong(&node.label);
                        let total = node.usage.tokens.map_or_else(
                            || "—".to_owned(),
                            |tokens| units.compact_count(tokens, language),
                        );
                        let priced = node.usage.priced();
                        let cost = priced.map_or_else(
                            || language.text(Text::CostUnavailable).to_owned(),
                            |usd| data.display.dashboard_cost(language, usd),
                        );
                        ui.label(format!("{total} {} · {cost}", language.text(Text::Tokens)));
                        if node.usage.unpriced > 0 && priced.is_some() {
                            ui.small(language.text(Text::DashboardActivityPartial));
                        }
                        for (source, tokens) in &node.sources {
                            ui.small(format!(
                                "{source} · {}",
                                units.compact_count(*tokens, language)
                            ));
                        }
                    };
                    if button.has_focus() && !button.hovered() {
                        egui::Tooltip::for_widget(&button).show(tooltip);
                    } else {
                        button.on_hover_ui(tooltip);
                    }
                }
            }
        });
    (ports, hover)
}

fn lineage(graph: &Graph, hop: usize, edge: &Edge, (lane, index): (usize, usize)) -> bool {
    match (hop, lane) {
        (_, 0) => true,
        (0, 1) => edge.to == index,
        (1, 1) => edge.from == index,
        (0, 2) => graph
            .second
            .iter()
            .any(|other| other.to == index && other.from == edge.to),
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
    use super::*;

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
}
