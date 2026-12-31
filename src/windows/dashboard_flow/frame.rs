//! Puts the cards of Live Flow into their columns and draws the links between them.

use super::super::dashboard_details::Item;
use super::graph::{self, Edge, Graph, Key, Kind};
use super::shown::{self, Choice, Shown};
use super::{
    Animation, CREST_PHASE, DIMMED_CARD, DIMMED_LINK, Data, Focus, LayoutEvidence, PULSE_SECONDS,
    Palette, cards, component_phase, motion,
};
use crate::desktop_locale::{self, Text};
use crate::desktop_look::{Look, capitals, icons, scaled};
use crate::session_history::GroupKind;
use crate::usage::Tool;
use eframe::egui::{self, Color32, Id, Pos2, Rect, Response, Stroke, Ui, UiBuilder, pos2, vec2};
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

const LANES: usize = 4;
/// From the top of a column to its first card.
const HEAD: f32 = 24.0;
const GAP: f32 = 6.0;
const SUBAGENT_GAP: f32 = 5.0;
const BRANCH_GAP: f32 = 12.0;
/// How long a card takes to its new place, and when a new one shows up.
const GLIDE: f64 = 0.36;
const APPEAR: [f64; 2] = [0.08, 0.16];

/// A card, by its position in the graph.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Spot {
    Device(usize),
    Hub(usize),
    End(usize),
    /// The sessions or models that aren't shown.
    More,
    /// The session, and which of its subagents.
    Subagent(usize, usize),
    /// The subagents of a session that aren't shown.
    Folded(usize),
}

impl Spot {
    fn lane(self) -> usize {
        match self {
            Self::Device(_) => 0,
            Self::Hub(_) => 1,
            Self::End(_) | Self::More => 2,
            Self::Subagent(..) | Self::Folded(_) => 3,
        }
    }
}

pub(super) enum Action {
    Details(Item, Id),
    Choose(Choice),
    /// Go to the list of all sessions.
    List,
}

/// Where the cards were, so they glide to a new place.
#[derive(Default)]
pub(super) struct Motion {
    cards: HashMap<Id, Move>,
}

#[derive(Clone, Copy)]
struct Move {
    from: f32,
    to: f32,
    start: f64,
    born: f64,
}

impl Move {
    fn at(self, now: f64) -> f32 {
        let part = ((now - self.start) / GLIDE).clamp(0.0, 1.0);
        let part = motion::bezier([0.4, 0.0, 0.2, 1.0], part) as f32;
        egui::lerp(self.from..=self.to, part)
    }
}

/// The moves of one frame. What it doesn't ask for is forgotten.
struct Glide<'a> {
    motion: &'a mut Motion,
    next: HashMap<Id, Move>,
    now: f64,
    animated: bool,
    busy: bool,
}

impl Glide<'_> {
    fn to(&mut self, id: Id, to: f32) -> f32 {
        let known = self.motion.cards.get(&id).copied();
        let still = Move {
            from: to,
            to,
            start: f64::NEG_INFINITY,
            born: f64::NEG_INFINITY,
        };
        let next = match known {
            _ if !self.animated => still,
            Some(known) if (known.to - to).abs() < 0.5 => Move { to, ..known },
            Some(known) => Move {
                from: known.at(self.now),
                to,
                start: self.now,
                ..known
            },
            // The first frame has nothing to come from.
            None if self.motion.cards.is_empty() => still,
            None => Move {
                born: self.now,
                ..still
            },
        };
        let place = next.at(self.now);
        self.busy |= self.now < next.start + GLIDE || self.now < next.born + APPEAR[0] + APPEAR[1];
        self.next.insert(id, next);
        place
    }

    fn opacity(&self, id: Id) -> f32 {
        let born = self.next.get(&id).map_or(f64::NEG_INFINITY, |own| own.born);
        ((self.now - born - APPEAR[0]) / APPEAR[1]).clamp(0.0, 1.0) as f32
    }
}

struct Slot {
    spot: Spot,
    id: Id,
    height: f32,
    /// From the top of the list in its column.
    top: f32,
}

/// The cards of a column from top to bottom, and its height.
struct Column {
    slots: Vec<Slot>,
    height: f32,
}

impl Column {
    fn new(cards: impl Iterator<Item = (Spot, Id, f32)>, gap: f32) -> Self {
        let mut slots = Vec::new();
        let mut end = 0.0;
        for (spot, id, height) in cards {
            let top = if slots.is_empty() { 0.0 } else { end + gap };
            end = top + height;
            slots.push(Slot {
                spot,
                id,
                height,
                top,
            });
        }
        Self { slots, height: end }
    }
}

/// How far each packed branch moves down to be closest to its session. Branches that would run
/// into each other share the middle of their ways.
fn align(wanted: &[f32], room: f32) -> Vec<f32> {
    let mut blocks: Vec<(f32, usize)> = Vec::new();
    for &way in wanted {
        let mut block = (way, 1);
        while let Some(&(sum, count)) = blocks.last()
            && sum / count as f32 > block.0 / block.1 as f32
        {
            block = (block.0 + sum, block.1 + count);
            blocks.pop();
        }
        blocks.push(block);
    }
    let ways = blocks.into_iter().flat_map(|(sum, count)| {
        let way = (sum / count as f32).min(room).max(0.0);
        std::iter::repeat_n(way, count)
    });
    ways.collect()
}

/// Whether a route joins two cards.
pub(super) fn related(graph: &Graph, shown: &Shown, a: Spot, b: Spot) -> bool {
    use Spot::{Device, End, Folded, Hub, More, Subagent};
    let link = |edges: &[Edge], from, to| {
        let mut edges = edges.iter();
        edges.any(|edge| (edge.from, edge.to) == (from, to))
    };
    let (a, b) = (a.min(b), a.max(b));
    match (a, b) {
        _ if a == b => true,
        (Device(device), Hub(hub)) => link(&shown.first, device, hub),
        (Device(device), End(end)) => {
            let mut hubs = shown.second.iter().filter(|edge| edge.to == end);
            graph.connects_endpoint(device, end)
                && hubs.any(|edge| link(&shown.first, device, edge.from))
        }
        (Hub(hub), End(end)) => link(&shown.second, hub, end),
        (Device(device), More) => {
            let mut hubs = shown.folds.iter();
            hubs.any(|edge| link(&shown.first, device, edge.from))
        }
        (Hub(hub), More) => shown.folds.iter().any(|edge| edge.from == hub),
        // The others of the same session aren't on this route.
        (Subagent(..) | Folded(_), Subagent(..) | Folded(_)) => false,
        (End(end), Subagent(own, _) | Folded(own)) => end == own,
        (_, Subagent(own, _) | Folded(own)) => related(graph, shown, a, End(own)),
        _ => false,
    }
}

pub(super) fn opacity(graph: &Graph, shown: &Shown, spot: Spot, focus: Option<Focus>) -> f32 {
    focus
        .filter(|focus| !related(graph, shown, spot, focus.spot))
        .map_or(1.0, |focus| egui::lerp(1.0..=DIMMED_CARD, focus.strength))
}

struct Link {
    from: Spot,
    to: Spot,
    /// Compared with the largest one between the same columns.
    share: f32,
    active: bool,
    tool: Option<Tool>,
    /// The workspace whose turn decides when its light passes.
    hub: Option<usize>,
}

fn links(graph: &Graph, shown: &Shown) -> Vec<Link> {
    let share = |edges: &[Edge], edge: &Edge| {
        let most = edges.iter().map(|edge| edge.tokens).max().unwrap_or(1);
        edge.tokens as f32 / most.max(1) as f32
    };
    let first = shown.first.iter().map(|edge| Link {
        from: Spot::Device(edge.from),
        to: Spot::Hub(edge.to),
        share: share(&shown.first, edge),
        active: edge.active,
        tool: edge.tool,
        hub: Some(edge.to),
    });
    let second = shown.second.iter().map(|edge| (edge, Spot::End(edge.to)));
    let second = second.chain(shown.folds.iter().map(|edge| (edge, Spot::More)));
    let second = second.map(|(edge, to)| Link {
        from: Spot::Hub(edge.from),
        to,
        share: share(&shown.second, edge),
        active: edge.active,
        tool: edge.tool,
        hub: Some(edge.from),
    });
    let third = shown.branches.iter().flat_map(|branch| {
        let end = branch.end;
        let from = Spot::End(end);
        let tool = graph.endpoints[end].accent;
        let total = graph.endpoints[end].usage.tokens.unwrap_or(1).max(1);
        let mut hubs = shown.second.iter().filter(move |edge| edge.to == end);
        let hub = hubs.find(|edge| edge.active).map(|edge| edge.from);
        let own = &graph.branches[end].subagents;
        let cards = branch.cards.iter().map(move |card| Link {
            from,
            to: Spot::Subagent(end, card.node),
            share: (own[card.node].tokens as f64 / total as f64).min(1.0) as f32,
            active: own[card.node].active,
            tool: Some(own[card.node].place.0),
            hub,
        });
        cards.chain(branch.folded.map(|folded| Link {
            from,
            to: Spot::Folded(end),
            share: 0.0,
            active: folded.active > 0,
            tool,
            hub,
        }))
    });
    first.chain(second).chain(third).collect()
}

pub(super) struct Drawn {
    pub(super) action: Option<Action>,
    pub(super) hovered: Option<Spot>,
    pub(super) layout: Option<LayoutEvidence>,
}

/// What stays the same for every card of a frame.
pub(super) struct Scene<'a> {
    pub(super) graph: &'a Graph,
    pub(super) shown: &'a Shown,
    pub(super) choice: Choice,
    pub(super) offsets: &'a BTreeMap<Option<String>, f64>,
    pub(super) focus: Option<Focus>,
    pub(super) data: &'a Data<'a>,
}

impl Scene<'_> {
    fn columns(&self, ui: &Ui) -> [Column; LANES] {
        let (graph, shown) = (self.graph, self.shown);
        let id = |key: &Key| ui.make_persistent_id(("flow-card", key.display_id()));
        let line = scaled(ui, cards::LINE_HEIGHT);
        let height = |compact, full: f32| if compact { line } else { scaled(ui, full) };
        let devices = shown.devices.iter().map(|card| {
            let id = id(&graph.devices()[card.node].key);
            let height = height(card.compact, cards::HUB_HEIGHT);
            (Spot::Device(card.node), id, height)
        });
        let hubs = shown.hubs.iter().map(|card| {
            let id = id(&graph.hubs[card.node].key);
            (
                Spot::Hub(card.node),
                id,
                height(card.compact, cards::HUB_HEIGHT),
            )
        });
        let ends = shown.ends.iter().map(|card| {
            // Its key changes with the first subagent, but it is still the same card.
            let place = graph.branches.get(card.node).map(|branch| &branch.place);
            let id = place.map_or_else(
                || id(&graph.endpoints[card.node].key),
                |place| ui.make_persistent_id(("flow-session", place)),
            );
            let height = height(card.compact, cards::ENDPOINT_HEIGHT);
            (Spot::End(card.node), id, height)
        });
        let more = shown.more.map(|_| {
            let height = scaled(ui, cards::FOLD_HEIGHT) + cards::PEEK;
            (Spot::More, ui.make_persistent_id("flow-more"), height)
        });
        let blank = graph.is_blank();
        let ghost = |own: bool, place: usize, height: f32| {
            let id = ui.make_persistent_id(("flow-ghost", place));
            (own && blank).then(|| (Spot::Hub(usize::MAX - place), id, scaled(ui, height)))
        };
        [
            Column::new(devices, GAP),
            Column::new(
                hubs.chain(ghost(shown.hubs.is_empty(), 0, cards::HUB_HEIGHT)),
                GAP,
            ),
            Column::new(
                ends.chain(more)
                    .chain(ghost(shown.ends.is_empty(), 1, cards::ENDPOINT_HEIGHT)),
                GAP,
            ),
            self.branches(ui),
        ]
    }

    /// Every branch packed from the top.
    fn branches(&self, ui: &Ui) -> Column {
        let mut column = Column {
            slots: Vec::new(),
            height: 0.0,
        };
        for branch in &self.shown.branches {
            let own = &self.graph.branches[branch.end];
            let cards = branch.cards.iter().map(|card| {
                let id = ui.make_persistent_id(("flow-own", &own.subagents[card.node].place));
                let height = if card.compact {
                    cards::SUBAGENT_LINE
                } else {
                    cards::SUBAGENT_HEIGHT
                };
                (
                    Spot::Subagent(branch.end, card.node),
                    id,
                    scaled(ui, height),
                )
            });
            let fold = branch.folded.map(|_| {
                let id = ui.make_persistent_id(("flow-rest", &own.place));
                let height = scaled(ui, cards::SUBAGENT_FOLD) + cards::PEEK;
                (Spot::Folded(branch.end), id, height)
            });
            let part = Column::new(cards.chain(fold), SUBAGENT_GAP);
            let top = if column.slots.is_empty() {
                0.0
            } else {
                column.height + BRANCH_GAP
            };
            column.height = top + part.height;
            let slots = part.slots.into_iter();
            column.slots.extend(slots.map(|slot| Slot {
                top: slot.top + top,
                ..slot
            }));
        }
        column
    }

    /// Moves the branches next to their sessions. `ends` is where the middle of each one is.
    fn align(&self, column: &mut Column, ends: &BTreeMap<Spot, f32>, room: f32) {
        let end_of = |slot: &Slot| match slot.spot {
            Spot::Subagent(end, _) | Spot::Folded(end) => end,
            _ => usize::MAX,
        };
        let parts: Vec<_> = column
            .slots
            .chunk_by(|a, b| end_of(a) == end_of(b))
            .map(|part| {
                let last = &part[part.len() - 1];
                let middle = (part[0].top + last.top + last.height) * 0.5;
                let end = ends.get(&Spot::End(end_of(&part[0]))).copied();
                (part.len(), end.unwrap_or(middle) - middle)
            })
            .collect();
        let wanted: Vec<_> = parts.iter().map(|(_, way)| *way).collect();
        let ways = align(&wanted, room);
        let ways = parts.iter().zip(ways);
        let ways = ways.flat_map(|((count, _), way)| std::iter::repeat_n(way, *count));
        for (slot, way) in column.slots.iter_mut().zip(ways) {
            slot.top += way;
        }
    }

    fn heading(&self, lane: usize) -> (Text, String, String) {
        let (graph, shown) = (self.graph, self.shown);
        let sessions = graph.kind == Kind::Sessions;
        let text = match lane {
            0 => Text::DashboardDevices,
            1 if sessions => Text::DashboardWorkspaces,
            1 => Text::Tools,
            2 if sessions => Text::Sessions,
            2 => Text::Models,
            _ => Text::DashboardFlowSubagents,
        };
        let (own, all) = match lane {
            0 => (shown.devices.len(), graph.devices().len()),
            1 => (shown.hubs.len(), graph.hubs.len()),
            2 => (
                self.conversations().unwrap_or(shown.ends.len()),
                graph.conversations.unwrap_or(graph.total_endpoints),
            ),
            _ => (shown.subagents, shown.subagents),
        };
        let part = if own < all {
            own.to_string()
        } else {
            String::new()
        };
        (text, part, all.to_string())
    }

    /// How many conversations are shown. Background reviews aren't one.
    fn conversations(&self) -> Option<usize> {
        self.graph.conversations?;
        let ends = self.shown.ends.iter();
        let own = ends.filter(|card| {
            let key = &self.graph.endpoints[card.node].key;
            !matches!(key, Key::Group(kind, ..) if *kind != GroupKind::Subagents)
        });
        Some(own.count())
    }

    /// Whether something runs in a card, and its tool.
    fn light(&self, spot: Spot) -> (bool, Option<Tool>) {
        let graph = self.graph;
        match spot {
            Spot::Device(node) => {
                let own = &graph.devices()[node];
                let active = own.active_count > 0 || self.data.has_output_rate();
                (active, own.accent)
            }
            Spot::Hub(node) => graph
                .hubs
                .get(node)
                .map_or((false, None), |own| (own.active_count > 0, own.accent)),
            Spot::End(node) => {
                let own = &graph.endpoints[node];
                (own.active_count > 0, own.accent)
            }
            Spot::More => {
                let edge = self.shown.folds.iter().find(|edge| edge.active);
                (edge.is_some(), edge.and_then(|edge| edge.tool))
            }
            Spot::Subagent(end, row) => {
                let own = &graph.branches[end].subagents[row];
                (own.active, Some(own.place.0))
            }
            Spot::Folded(end) => {
                let mut branches = self.shown.branches.iter();
                let own = branches.find(|branch| branch.end == end);
                let folded = own.and_then(|branch| branch.folded);
                let active = folded.is_some_and(|folded| folded.active > 0);
                (active, graph.endpoints[end].accent)
            }
        }
    }

    fn item(&self, node: &graph::Node) -> Option<Item> {
        Some(match &node.key {
            Key::Device => Item::Device,
            // A click chooses the device, and another one all of them again.
            Key::ScopedDevice(owner) if self.graph.devices().len() > 1 => {
                Item::OnlyDevice(owner.clone())
            }
            Key::ScopedDevice(_) => Item::EveryDevice,
            Key::Workspace(key) => Item::Workspace(key.clone()),
            Key::Tool(tool) => Item::Tool(*tool),
            Key::Model(model) => Item::Model(model.clone()),
            Key::Session(..) | Key::Group(..) => {
                let graph::Details::Session { entry, .. } = &node.details else {
                    return None;
                };
                let report = self.data.page.report?;
                Item::entry(report, report.entries.get(*entry)?)
            }
            Key::Unclassified => return None,
        })
    }

    /// Draws a card into the room it has, and returns what a click on it does.
    fn card(&self, ui: &mut Ui, spot: Spot, narrow: bool) -> Option<(Response, Option<Action>)> {
        let (graph, shown, data) = (self.graph, self.shown, self.data);
        let height = ui.available_height();
        let node = |ui: &mut Ui, node: &graph::Node, compact: bool, all: &[graph::Node]| {
            let limit = all.iter().filter_map(|node| node.usage.tokens).max();
            let branches = matches!(spot, Spot::End(end)
                if shown.branches.iter().any(|branch| branch.end == end));
            let shape = cards::Shape {
                height,
                compact,
                narrow,
                branches,
            };
            let place = node.place.as_deref().or(graph.device_workspace.as_deref());
            let card = ui.scope(|ui| {
                if node.stale {
                    ui.multiply_opacity(0.56);
                }
                cards::draw(ui, node, shape, limit.unwrap_or(1), place, data)
            });
            let card = card.inner;
            if data.settings.hover_details {
                let tooltip = |ui: &mut Ui| cards::details(ui, graph, node, data);
                if card.has_focus() && !card.hovered() {
                    egui::Tooltip::for_widget(&card).show(tooltip);
                } else {
                    card.clone().on_hover_ui(tooltip);
                }
            }
            let action = self.item(node).map(|item| Action::Details(item, card.id));
            Some((card, action))
        };
        let compact = |cards: &[shown::Card], own: usize| {
            let mut cards = cards.iter();
            cards.any(|card| card.node == own && card.compact)
        };
        match spot {
            Spot::Device(own) => {
                let all = graph.devices();
                node(ui, &all[own], compact(&shown.devices, own), all)
            }
            Spot::Hub(own) => {
                let Some(hub) = graph.hubs.get(own) else {
                    cards::ghost(ui, height);
                    return None;
                };
                node(ui, hub, compact(&shown.hubs, own), &graph.hubs)
            }
            Spot::End(own) => {
                let all = &graph.endpoints;
                node(ui, &all[own], compact(&shown.ends, own), all)
            }
            Spot::More => {
                let idle = graph.conversations.zip(self.conversations());
                let idle = idle.map(|(all, own)| all.saturating_sub(own));
                let card = cards::more(ui, shown.more?, idle, self.light(spot).1);
                let action = match shown.more? {
                    shown::More::Running(_) => Action::Choose(Choice {
                        open: true,
                        ..self.choice
                    }),
                    shown::More::Idle(_) => Action::Choose(Choice {
                        open: true,
                        idle: self.choice.idle + shown::IDLE_BATCH,
                    }),
                    shown::More::Listed(_) => Action::List,
                };
                Some((card, Some(action)))
            }
            Spot::Subagent(end, row) => {
                let report = data.page.report?;
                let own = &graph.branches[end].subagents[row];
                let branch = shown.branches.iter().find(|branch| branch.end == end)?;
                let card = cards::subagent(ui, own, compact(&branch.cards, row), report, data);
                if data.settings.hover_details {
                    card.clone()
                        .on_hover_ui(|ui| cards::subagent_details(ui, own, report, data));
                }
                let item = Item::session(&report.sessions[own.session]);
                let action = Action::Details(item, card.id);
                Some((card, Some(action)))
            }
            Spot::Folded(end) => {
                let branch = shown.branches.iter().find(|branch| branch.end == end)?;
                let node = &graph.endpoints[end];
                let card = cards::folded(ui, node, branch.folded?, branch.cards.is_empty());
                // The details of the session list every subagent.
                let action = self.item(node).map(|item| Action::Details(item, card.id));
                Some((card, action))
            }
        }
    }

    pub(super) fn draw(
        &self,
        ui: &mut Ui,
        motion: &mut Motion,
        animate: bool,
        benchmark: bool,
    ) -> Drawn {
        let (graph, shown) = (self.graph, self.shown);
        let mut glide = Glide {
            now: ui.input(|input| input.time),
            animated: motion::watched(ui),
            next: HashMap::new(),
            busy: false,
            motion,
        };
        let part = |name: &str| ui.make_persistent_id(("flow-frame", name));
        let [height_id, column_id] = ["height", "columns"].map(part);
        let heads = ["first", "second", "third", "fourth"].map(part);
        let columns = self.columns(ui);
        let lanes = columns.each_ref().map(|own| HEAD + own.height + GAP);
        let canvas_height = lanes.into_iter().fold(214.0_f32, f32::max);
        // The 3D view has the same height.
        let height = (172.0 + scaled(ui, 140.0)).max(canvas_height + 8.0);
        let height = glide.to(height_id, height);
        let branched = !shown.branches.is_empty();
        // The fourth column grows from nothing.
        let fourth = glide.to(column_id, f32::from(u8::from(branched)) * 100.0) / 100.0;
        let (id, outer) = ui.allocate_space(vec2(ui.available_width(), height));
        let name = desktop_locale::text(ui, Text::DashboardLiveNeuralFlow);
        ui.interact(outer, id, egui::Sense::hover())
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Canvas, true, name));
        let clip = outer.expand2(vec2(8.0, 0.0)).with_max_y(outer.bottom());
        let clip = ui.clip_rect().intersect(clip);
        let painter = ui.painter().with_clip_rect(clip);
        let behind = painter.add(egui::Shape::Noop);
        let viewport = ui.ctx().viewport_rect();
        let window = viewport.width();
        let gaps = [
            if window <= 960.0 {
                24.0
            } else {
                (window * 0.042).clamp(32.0, 60.0)
            },
            if window <= 1100.0 {
                22.0
            } else {
                (window * 0.03).clamp(26.0, 48.0)
            },
        ];
        let gap = egui::lerp(gaps[0]..=gaps[1], fourth);
        let weights = [(0.95, 0.82), (0.98, 0.84), (1.18, 1.24), (0.0, 1.0)]
            .map(|(three, four)| egui::lerp(three..=four, fourth));
        let sum: f32 = weights.iter().sum();
        let usable = ((outer.width() - gap * (2.0 + fourth)) / sum).max(0.0);
        let widths = weights.map(|weight| usable * weight);
        let mut lefts = [outer.left(); LANES];
        for lane in 1..LANES {
            lefts[lane] = lefts[lane - 1] + widths[lane - 1] + gap;
        }

        // A short column is in the middle. The one of the subagents follows the sessions.
        let free = (height - canvas_height).max(0.0) * 0.5;
        let mut columns = columns;
        let mut middles = BTreeMap::new();
        let top = |lane: usize| free + (canvas_height - lanes[lane]).max(0.0) * 0.5 - 1.0;
        for slot in &columns[2].slots {
            middles.insert(slot.spot, top(2) - free + slot.top + slot.height * 0.5);
        }
        let room = canvas_height - lanes[3];
        self.align(&mut columns[3], &middles, room.max(0.0));
        let palette = Palette::workspace(ui);
        let language = desktop_locale::language(ui);
        let mut ports = BTreeMap::new();
        let mut action = None;
        let mut hovered = None;
        ui.style_mut().interaction.tooltip_delay = 0.35;
        for (lane, column) in columns.iter().enumerate() {
            if lane == 3 && !branched {
                continue;
            }
            let shift = column.slots.first().map_or(0.0, |slot| slot.top);
            let start = if lane == 3 { free + shift } else { top(lane) };
            let start = outer.top() + glide.to(heads[lane], start);
            let (title, own, all) = self.heading(lane);
            let color = palette.secondary.gamma_multiply(0.72);
            let line = Rect::from_min_size(
                pos2(lefts[lane] + 3.0, start),
                vec2((widths[lane] - 6.0).max(0.0), scaled(ui, 12.0)),
            );
            let mut head = ui.new_child(
                UiBuilder::new()
                    .id_salt(("flow-head", lane))
                    .max_rect(line)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            head.set_clip_rect(clip);
            head.multiply_opacity(if lane == 3 { fourth } else { 1.0 });
            let number = |text: &str| language.count(text.parse::<u128>().unwrap_or(0));
            let count = if own.is_empty() {
                number(&all)
            } else {
                format!("{}/{}", number(&own), number(&all))
            };
            let count = capitals(&head, &count, 9.5, 0.08).color(color);
            head.label(count);
            head.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let title = capitals(ui, language.text(title), 9.5, 0.08).color(color);
                ui.add(egui::Label::new(title).truncate());
            });
            let list = if lane == 3 { free } else { top(lane) } + HEAD;
            for slot in &column.slots {
                let place = outer.top() + glide.to(slot.id, list + slot.top);
                let rect =
                    Rect::from_min_size(pos2(lefts[lane], place), vec2(widths[lane], slot.height));
                if rect.width() < 24.0 || !clip.intersects(rect) {
                    continue;
                }
                let mut card = ui.new_child(UiBuilder::new().scope_id(slot.id).max_rect(rect));
                card.set_clip_rect(clip);
                let dimmed = opacity(graph, shown, slot.spot, self.focus);
                let strength = dimmed * glide.opacity(slot.id);
                card.multiply_opacity(if lane == 3 {
                    strength * fourth
                } else {
                    strength
                });
                let narrow = branched && lane < 3;
                let Some((button, click)) = self.card(&mut card, slot.spot, narrow) else {
                    continue;
                };
                if button.gained_focus() {
                    button.scroll_to_me(None);
                }
                if button.hovered() || button.has_focus() {
                    hovered = Some(slot.spot);
                }
                if button.clicked() {
                    action = click;
                }
                ports.insert(slot.spot, (button.rect, strength));
            }
        }
        let phases = self.phases();
        self.links(ui, &painter, behind, &ports, animate, &phases);
        self.dots(ui, &painter, &ports);
        if shown.squeezed || shown.expanded {
            action = self.toggle(ui, outer).or(action);
        }
        let layout = benchmark.then(|| {
            let cards = |lane: usize| {
                let own = ports.iter().filter(move |(spot, _)| spot.lane() == lane);
                own.map(|(_, (rect, _))| *rect)
            };
            LayoutEvidence {
                viewport: [viewport.width(), viewport.height()],
                pixels_per_point: ui.ctx().pixels_per_point(),
                stage: [outer.width(), canvas_height],
                stage_left: outer.left() - viewport.left(),
                lane_widths: [widths[0], widths[1], widths[2]],
                lane_gap: gap,
                lane_cards: [
                    graph.devices().len(),
                    graph.hubs.len(),
                    graph.endpoints.len(),
                ],
                visible_cards: std::array::from_fn(|lane| cards(lane).count()),
                first_visible_card: std::array::from_fn(|lane| {
                    cards(lane).next().map(|card| [card.width(), card.height()])
                }),
                first_visible_gap: std::array::from_fn(|lane| {
                    let mut own: Vec<_> = cards(lane).collect();
                    own.sort_by(|a, b| a.top().total_cmp(&b.top()));
                    Some(own.get(1)?.top() - own[0].bottom())
                }),
            }
        });
        if glide.busy {
            ui.ctx().request_repaint();
        }
        let next = glide.next;
        motion.cards = next;
        Drawn {
            action,
            hovered,
            layout,
        }
    }

    /// When the light of each workspace starts, as a part of the whole round.
    fn phases(&self) -> Vec<f64> {
        let tools = if self.data.settings.animation == Animation::Stagger {
            component_phase("0:device:local")
        } else {
            0.0
        };
        let hubs = self.graph.hubs.iter();
        hubs.map(|hub| match &hub.key {
            Key::Workspace(key) => self.offsets.get(key).copied().unwrap_or_default(),
            Key::Tool(_) => tools,
            _ => 0.0,
        })
        .collect()
    }

    fn links(
        &self,
        ui: &Ui,
        painter: &egui::Painter,
        behind: egui::layers::ShapeIdx,
        ports: &BTreeMap<Spot, (Rect, f32)>,
        animate: bool,
        phases: &[f64],
    ) {
        let palette = Palette::workspace(ui);
        let time = ui.input(|input| input.time);
        // Even ten steps a second cost more than 1% of a core, so the links rest behind other
        // windows.
        let animate = animate && ui.input(|input| input.focused);
        let mut until_next = f64::INFINITY;
        let mut shapes = Vec::new();
        for link in links(self.graph, self.shown) {
            let (Some((a, _)), Some((b, _))) = (ports.get(&link.from), ports.get(&link.to)) else {
                continue;
            };
            let (from, to) = (a.right_center(), b.left_center());
            let bend = vec2(((to.x - from.x) * 0.48).max(24.0), 0.0);
            let points = [from, from + bend, to - bend, to];
            let mut width = 1.15 + 0.85 * link.share;
            let color = link
                .tool
                .map_or(palette.secondary, |tool| palette.tool_color(tool));
            let mut strength = if link.active { 0.22 } else { 0.17 };
            if let Some(focus) = self.focus {
                let own = |spot| related(self.graph, self.shown, spot, focus.spot);
                if own(link.from) && own(link.to) {
                    strength = egui::lerp(strength..=0.86, focus.strength);
                    width = egui::lerp(width..=2.1, focus.strength);
                } else {
                    strength *= egui::lerp(1.0..=DIMMED_LINK, focus.strength);
                }
            }
            shapes.push(egui::Shape::CubicBezier(
                egui::epaint::CubicBezierShape::from_points_stroke(
                    points,
                    false,
                    Color32::TRANSPARENT,
                    Stroke::new(width, color.gamma_multiply(strength)),
                ),
            ));
            if !animate || !link.active {
                continue;
            }
            // It follows the light through the cards, and reaches the subagents in the next round.
            let delay = [0.16, 0.62, 1.08][link.from.lane()];
            let offset = link.hub.and_then(|hub| phases.get(hub)).unwrap_or(&0.0);
            let phase = (time / PULSE_SECONDS - offset - delay).rem_euclid(1.0);
            if phase < CREST_PHASE {
                let head = (phase / CREST_PHASE) as f32;
                let tail = (head - 0.23).max(0.0);
                let samples = (0..=10)
                    .map(|index| {
                        super::bezier(points, egui::lerp(tail..=head, index as f32 / 10.0))
                    })
                    .collect();
                shapes.push(egui::Shape::line(samples, Stroke::new(width * 1.45, color)));
                until_next = until_next.min(0.033);
            } else {
                until_next = until_next.min((1.0 - phase) * PULSE_SECONDS);
            }
        }
        painter.set(behind, egui::Shape::Vec(shapes));
        if until_next.is_finite() {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(until_next.max(0.001)));
        }
    }

    /// The points where the links meet the cards.
    fn dots(&self, ui: &Ui, painter: &egui::Painter, ports: &BTreeMap<Spot, (Rect, f32)>) {
        let palette = Palette::workspace(ui);
        let look = Look::of(ui);
        for (&spot, &(rect, strength)) in ports {
            let (active, tool) = self.light(spot);
            let (line, fill) = if active {
                let color = tool.map_or(palette.accent, |tool| palette.tool_color(tool));
                (color, color)
            } else {
                (look.line(0.28), look.line(0.14))
            };
            let stroke = Stroke::new(1.0, line.gamma_multiply(strength));
            let fill = palette.card.blend(fill).gamma_multiply(strength);
            let dot = |at: Pos2| painter.circle(at, 2.25, fill, stroke);
            if spot.lane() != 0 {
                dot(rect.left_center());
            }
            let goes_on = match spot {
                Spot::Device(_) | Spot::Hub(_) => true,
                Spot::End(end) => self.shown.branches.iter().any(|branch| branch.end == end),
                _ => false,
            };
            if goes_on {
                dot(rect.right_center());
            }
        }
    }

    /// The button on the lower edge, which is the one that moves.
    fn toggle(&self, ui: &Ui, outer: Rect) -> Option<Action> {
        let open = self.shown.expanded;
        let rect = Rect::from_min_size(
            pos2(outer.center().x - 28.0, outer.bottom() - 4.0),
            vec2(56.0, 18.0),
        );
        let id = ui.make_persistent_id("flow-toggle");
        let button = ui.interact(rect, id, egui::Sense::click());
        let text = if open {
            Text::DashboardFlowShowLess
        } else {
            Text::DashboardFlowShowMore
        };
        let text = desktop_locale::text(ui, text);
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
        let button = button.on_hover_cursor(egui::CursorIcon::PointingHand);
        let look = Look::of(ui);
        let lit = button.hovered() || button.has_focus();
        if lit {
            ui.painter().rect_filled(rect, 7, look.overlay(0.06));
        }
        if button.has_focus() {
            let ring = Stroke::new(1.0, look.accent);
            let inside = egui::StrokeKind::Inside;
            ui.painter().rect_stroke(rect, 7, ring, inside);
        }
        let icon = if open {
            icons::CHEVRON_UP
        } else {
            icons::CHEVRON_DOWN
        };
        let color = if lit {
            look.text
        } else {
            look.muted.gamma_multiply(0.45)
        };
        let place = Rect::from_center_size(rect.center(), vec2(14.0, 14.0));
        icons::paint(ui.painter(), icon, place, color);
        let next = if open {
            Choice::default()
        } else {
            Choice {
                open: true,
                ..self.choice
            }
        };
        button.clicked().then_some(Action::Choose(next))
    }
}

/// Whether a card is still among the shown ones.
pub(super) fn known(shown: &Shown, spot: Spot) -> bool {
    let among = |cards: &[shown::Card], own: usize| cards.iter().any(|card| card.node == own);
    let branch = |end: usize| shown.branches.iter().find(|branch| branch.end == end);
    match spot {
        Spot::Device(own) => among(&shown.devices, own),
        Spot::Hub(own) => among(&shown.hubs, own),
        Spot::End(own) => among(&shown.ends, own),
        Spot::More => shown.more.is_some(),
        Spot::Subagent(end, own) => branch(end).is_some_and(|branch| among(&branch.cards, own)),
        Spot::Folded(end) => branch(end).is_some_and(|branch| branch.folded.is_some()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_stay_in_order_next_to_their_sessions() {
        assert_eq!(align(&[10.0, 40.0], 100.0), [10.0, 40.0]);
        // They would run into each other, so both give a little.
        assert_eq!(align(&[40.0, 20.0], 100.0), [30.0, 30.0]);
        assert_eq!(
            align(&[5.0, 60.0, 20.0, 10.0], 100.0),
            [5.0, 30.0, 30.0, 30.0]
        );
        assert_eq!(align(&[-20.0, 90.0], 50.0), [0.0, 50.0]);
    }

    #[test]
    fn a_card_glides_to_its_place_and_a_new_one_appears() {
        let mut motion = Motion::default();
        let [known, new] = ["known", "new"].map(Id::unique);
        let mut frame = |now: f64, places: &[(Id, f32)]| {
            let mut glide = Glide {
                motion: &mut motion,
                next: HashMap::new(),
                now,
                animated: true,
                busy: false,
            };
            let places: Vec<_> = places
                .iter()
                .map(|&(id, to)| (glide.to(id, to), glide.opacity(id)))
                .collect();
            let (next, busy) = (glide.next, glide.busy);
            motion.cards = next;
            (places, busy)
        };
        assert_eq!(frame(0.0, &[(known, 10.0)]), (vec![(10.0, 1.0)], false));
        let (places, busy) = frame(1.0, &[(known, 50.0), (new, 10.0)]);
        assert_eq!((places, busy), (vec![(10.0, 1.0), (10.0, 0.0)], true));
        let (places, _) = frame(1.18, &[(known, 50.0), (new, 10.0)]);
        assert!((20.0..45.0).contains(&places[0].0) && places[1].1 > 0.5);
        let (places, busy) = frame(1.4, &[(known, 50.0), (new, 10.0)]);
        assert_eq!((places, busy), (vec![(50.0, 1.0), (10.0, 1.0)], false));
    }
}
