mod cards;
mod frame;
mod graph;
mod shown;

use super::dashboard_work::Rows;
use super::{
    appearance::Palette, dashboard_attribution, dashboard_work, detail_tokens, motion, surface,
};
use crate::desktop_locale::{self, Text};
use crate::usage::WorkReport;
use eframe::egui::{self, Pos2, Ui};
use frame::{Action, Motion, Scene, Spot};
use graph::{Edge, Graph, Kind, Usage};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

const PULSE_SECONDS: f64 = 2.9;
const CREST_PHASE: f64 = 0.22;
/// Cards and links that don't belong to the one under the pointer.
const DIMMED_CARD: f32 = 0.24;
const DIMMED_LINK: f32 = 0.12;
const DIM_SECONDS: f32 = 0.17;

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
    choice: shown::Choice,
    memory: shown::Memory,
    motion: Motion,
    /// The list of sessions was asked for.
    list: bool,
}

impl View {
    pub(super) fn clear(&mut self) {
        self.sessions = None;
        self.phases.clear();
    }

    /// Whether someone asked for the list of all sessions since the last call.
    pub(super) fn wants_list(&mut self) -> bool {
        std::mem::take(&mut self.list)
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
            let shown = shown::shown(graph, self.choice, &mut self.memory);
            // A card that is gone can't be the one under the pointer.
            let focus = focus.filter(|focus| frame::known(&shown, focus.spot));
            let scene = Scene {
                graph,
                shown: &shown,
                choice: self.choice,
                offsets: &self.phases,
                focus,
                data: &data,
            };
            let animate = self.motion_allowed && active_links;
            let drawn = scene.draw(ui, &mut self.motion, animate, benchmark);
            if drawn.hovered != self.hovered {
                self.hovered = drawn.hovered;
                self.focus = drawn.hovered.or(self.focus);
                ui.ctx().request_repaint();
            }
            let details = match drawn.action {
                Some(Action::Details(item, id)) => Some((item, id)),
                Some(Action::Choose(choice)) => {
                    self.choice = choice;
                    ui.ctx().request_repaint();
                    None
                }
                Some(Action::List) => {
                    self.list = true;
                    None
                }
                None => None,
            };
            (details, drawn.layout)
        } else {
            (self.choice, self.motion) = Default::default();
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

fn component_phase(anchor: &str) -> f64 {
    let hash = anchor
        .encode_utf16()
        .fold(2_166_136_261_u32, |hash, value| {
            (hash ^ u32::from(value)).wrapping_mul(16_777_619)
        });
    f64::from(hash % 10_000) / 10_000.0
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
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(1000.0, 400.0),
            )),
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
            assert_eq!(view.hovered, Some(Spot::Hub(0)));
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
            spot: Spot::Hub(0),
            strength: 1.0,
        });
        let shown = shown::shown(&graph, Default::default(), &mut Default::default());
        let opacity = |spot, focus| frame::opacity(&graph, &shown, spot, focus);
        assert_eq!(opacity(Spot::Device(0), focus), 1.0);
        assert_eq!(opacity(Spot::Hub(0), focus), 1.0);
        assert_eq!(opacity(Spot::Hub(1), focus), DIMMED_CARD);
        assert_eq!(opacity(Spot::Hub(1), None), 1.0);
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
    fn a_session_card_shows_its_cost_and_model_and_a_group_its_runs() {
        let report = report();
        let split = report.sessions.iter().find(|row| row.session.id == "split");
        let split = &split.unwrap().session;
        let mut page = Page::new(Some(report.projects.totals));
        page.report = Some(Arc::clone(&report));
        // How full the context is stands in the details.
        for used in [None, Some(76)] {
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
            assert!(has("≈$0.50") && !has("76%"), "{texts:?}");
            assert!(has("2 background runs") && !has("$0.03"), "{texts:?}");
            assert!(has("gpt-5.4-codex · 1 subagents"), "{texts:?}");
        }
    }
}
