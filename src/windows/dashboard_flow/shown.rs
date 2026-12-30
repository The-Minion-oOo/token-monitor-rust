//! Which cards Live Flow shows. Its frame keeps one height until it is opened, so a column has
//! room for four cards with two lines, or five with nothing to fold, or seven with one. What runs comes first, and the rest
//! folds into one card.

use super::graph::{Details, Edge, Graph, Kind, Subagent};
use crate::usage::Tool;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

const FULL_CARDS: usize = 4;
const SESSIONS: usize = 7;
/// Workspaces and devices have no fold card, so there is room for more.
const NODES: usize = 8;
/// Heights with their gaps, at the standard text size.
const NODE: f32 = 62.0;
const NODE_LINE: f32 = 34.0;
const FINISHED_SUBAGENTS: usize = 3;
/// The column of subagents gives way beyond the room, and takes a step back only below the
/// return, so one subagent that starts or ends doesn't switch it back and forth.
const SUBAGENT_ROOM: f32 = 284.0;
const SUBAGENT_RETURN: f32 = 230.0;
const SUBAGENT: f32 = 45.0;
const SUBAGENT_LINE: f32 = 29.0;
const SUBAGENT_FOLD: f32 = 34.0;
const BRANCH_GAP: f32 = 7.0;
/// How many subagents an open flow names, so that they don't bury the sessions.
const OPEN_SUBAGENTS: usize = 12;
/// How many idle sessions unfold at a time.
pub(super) const IDLE_BATCH: usize = 12;

#[derive(Clone, Copy, PartialEq)]
enum Finished {
    Shown,
    Folded,
    LeftOut,
}

/// How the column gives way: finished subagents fold, then leave, and the running ones take one
/// line. When that is not enough, the session with the most names folds its last ones, until
/// the rest fit.
const STEPS: [(Finished, bool); 4] = [
    (Finished::Shown, false),
    (Finished::Folded, false),
    (Finished::LeftOut, false),
    (Finished::LeftOut, true),
];

/// What keeps its place while it runs, however much usage it reports.
pub(super) type Place = (Tool, String);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Choice {
    pub(super) open: bool,
    /// How many more idle sessions are unfolded.
    pub(super) idle: usize,
}

/// What the last frame showed, which decides where the next one puts it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Memory {
    places: Vec<Place>,
    /// The sessions whose last turn ended a moment ago, in the order they were shown.
    ended: Vec<Place>,
    step: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Card {
    /// Its position in the graph.
    pub(super) node: usize,
    /// Only its title and tokens.
    pub(super) compact: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Branch {
    /// The session's position in the graph.
    pub(super) end: usize,
    /// Positions among the subagents of the session.
    pub(super) cards: Vec<Card>,
    pub(super) folded: Option<Folded>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Folded {
    pub(super) count: usize,
    pub(super) active: usize,
    pub(super) tokens: u64,
}

/// What the last card of the sessions stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum More {
    /// This many more run.
    Running(usize),
    /// Idle ones that can unfold.
    Idle(usize),
    /// They are only in the list of sessions.
    Listed(usize),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Shown {
    pub(super) devices: Vec<Card>,
    pub(super) hubs: Vec<Card>,
    pub(super) ends: Vec<Card>,
    pub(super) branches: Vec<Branch>,
    /// How many subagents the shown sessions have.
    pub(super) subagents: usize,
    pub(super) first: Vec<Edge>,
    pub(super) second: Vec<Edge>,
    /// From workspaces to the fold card.
    pub(super) folds: Vec<Edge>,
    pub(super) more: Option<More>,
    pub(super) expanded: bool,
    /// The height holds something back that opening the flow would show.
    pub(super) squeezed: bool,
}

/// One session's subagents: the running ones, then finished ones in the rows left over.
/// Folding a single one would save nothing.
fn split(rows: &[usize], own: &[Subagent], live: usize, finished: usize) -> [Vec<usize>; 2] {
    let (active, idle): (Vec<_>, Vec<_>) = rows.iter().partition(|&&row| own[row].active);
    let named = if active.len() == live.saturating_add(1) {
        active.len()
    } else {
        live.min(active.len())
    };
    let spare = finished
        .min(FINISHED_SUBAGENTS.saturating_sub(active.len()))
        .min(idle.len());
    let folded = [&active[named..], &idle[spare..]].concat();
    if folded.len() == 1 {
        [[active, idle].concat(), Vec::new()]
    } else {
        [[&active[..named], &idle[..spare]].concat(), folded]
    }
}

/// The same in a closed flow. Once finished subagents give way, a session with nothing else to
/// show has no branch.
fn closed(rows: &[usize], own: &[Subagent], finished: Finished) -> [Vec<usize>; 2] {
    let active = rows.iter().copied().filter(|&row| own[row].active);
    let active: Vec<_> = active.collect();
    match finished {
        Finished::Shown => split(rows, own, usize::MAX, usize::MAX),
        Finished::Folded if !active.is_empty() => split(rows, own, usize::MAX, 0),
        _ => [active, Vec::new()],
    }
}

/// Running cards by their place, then the others as they came.
fn in_place<'a>(
    rows: usize,
    places: &[Place],
    card: impl Fn(usize) -> Option<&'a Place>,
) -> Vec<usize> {
    let mut rows: Vec<_> = (0..rows).collect();
    rows.sort_by_cached_key(|&row| {
        let found = card(row).and_then(|key| places.iter().position(|place| place == key));
        found.unwrap_or(places.len())
    });
    rows
}

impl Memory {
    /// What still runs stays where it is, and what started since goes on top. One that isn't
    /// listed, such as on a device that was filtered out, has not stopped.
    fn update(&mut self, graph: &Graph) {
        let mut listed = BTreeSet::new();
        let mut running = Vec::new();
        for (end, branch) in graph.endpoints.iter().zip(&graph.branches) {
            let own = branch.subagents.iter().map(|own| (&own.place, own.active));
            for (place, active) in [(&branch.place, end.active_count > 0)]
                .into_iter()
                .chain(own)
            {
                listed.insert(place);
                if active && !running.contains(&place) {
                    running.push(place);
                }
            }
        }
        let started = running.iter().filter(|place| !self.places.contains(place));
        let mut places: Vec<_> = started.map(|&place| place.clone()).collect();
        let kept = self.places.iter();
        let kept = kept.filter(|place| running.contains(place) || !listed.contains(place));
        places.extend(kept.cloned());
        self.places = places;
    }

    /// Usage that arrives late makes an ended session look newer. Those that stay ended keep
    /// their order in the places they have, and others enter as they came.
    fn keep_ended<'a>(&mut self, ends: &mut [usize], ended: impl Fn(usize) -> Option<&'a Place>) {
        let slots = (0..ends.len()).filter(|&slot| {
            let place = ended(ends[slot]);
            place.is_some_and(|place| self.ended.contains(place))
        });
        let slots: Vec<_> = slots.collect();
        let mut kept: Vec<_> = slots.iter().map(|&slot| ends[slot]).collect();
        kept.sort_by_key(|&end| {
            self.ended
                .iter()
                .position(|place| Some(place) == ended(end))
        });
        for (slot, end) in slots.into_iter().zip(kept) {
            ends[slot] = end;
        }
        self.ended = ends.iter().filter_map(|&end| ended(end)).cloned().collect();
    }
}

/// One line for each card once a column has more than four: the idle ones first, and the
/// running ones as well when that isn't enough.
fn compact(nodes: Vec<usize>, active: impl Fn(usize) -> bool, open: bool) -> Vec<Card> {
    let count = nodes.iter().filter(|&&node| active(node)).count();
    let crowded = !open && nodes.len() > FULL_CARDS;
    let height = count as f32 * NODE + (nodes.len() - count) as f32 * NODE_LINE;
    let dense = height > FULL_CARDS as f32 * NODE + NODE_LINE;
    let card = |node| Card {
        node,
        compact: crowded && (dense || !active(node)),
    };
    nodes.into_iter().map(card).collect()
}

/// Workspaces or devices in the order of the sessions they lead to, so they only move when a
/// session does.
fn by_session(
    nodes: usize,
    ends: &[usize],
    edges: &[Edge],
    active: impl Fn(usize) -> bool,
    node: impl Fn(&Edge) -> Option<usize>,
) -> Vec<usize> {
    let [mut running, mut recent] = [BTreeMap::new(), BTreeMap::new()];
    for (rank, &end) in ends.iter().enumerate() {
        for edge in edges.iter().filter(|edge| edge.current && edge.to == end) {
            if let Some(node) = node(edge) {
                let known = if edge.active {
                    &mut running
                } else {
                    &mut recent
                };
                known.entry(node).or_insert(rank);
            }
        }
    }
    let past = ends.len();
    let mut nodes: Vec<_> = (0..nodes).collect();
    nodes.sort_by_key(|node| {
        let idle = || past + 1 + recent.get(node).copied().unwrap_or(past);
        let known = running.get(node).copied();
        known.unwrap_or_else(|| if active(*node) { past } else { idle() })
    });
    nodes
}

/// The link that stands for a card: a running one, else a current one, else any.
fn main_edge<'a>(edges: impl Iterator<Item = &'a Edge>) -> Option<&'a Edge> {
    edges.min_by_key(|edge| (!edge.active, !edge.current))
}

/// Adds nodes while a closed flow has room for them. Returns whether one had to stay out.
fn fill(set: &mut BTreeSet<usize>, wanted: impl Iterator<Item = usize>, open: bool) -> bool {
    let mut left_out = false;
    for node in wanted {
        if open || set.len() < NODES {
            set.insert(node);
        }
        left_out |= !set.contains(&node);
    }
    left_out
}

pub(super) fn shown(graph: &Graph, choice: Choice, memory: &mut Memory) -> Shown {
    let sessions = graph.kind == Kind::Sessions;
    if sessions {
        memory.update(graph);
    }
    let open = choice.open || choice.idle > 0;
    let active = |end: usize| graph.endpoints[end].active_count > 0;
    let mut ends = in_place(graph.endpoints.len(), &memory.places, |end| {
        (sessions && active(end)).then(|| &graph.branches[end].place)
    });
    if sessions {
        memory.keep_ended(&mut ends, |end| {
            let details = &graph.endpoints[end].details;
            let ended = matches!(details, Details::Session { finished: true, .. });
            (ended && !active(end)).then(|| &graph.branches[end].place)
        });
    }
    let running: Vec<_> = ends.iter().copied().filter(|&end| active(end)).collect();
    let room = if open { running.len() } else { SESSIONS };
    let mut primary: BTreeSet<_> = running.iter().copied().take(room).collect();
    for &end in &ends {
        if primary.len() < FULL_CARDS {
            primary.insert(end);
        }
    }
    let (mut shown_ends, rest): (Vec<_>, Vec<_>) =
        ends.iter().partition(|end| primary.contains(end));
    // Folding a single one saves nothing, except a running one with subagents of its own.
    let single = rest.len() == choice.idle + 1 && !active(rest[choice.idle]);
    let extra = if single { rest.len() } else { choice.idle };
    shown_ends.extend(rest.iter().take(extra));
    // The room of the fold card fits a fifth one in full when there is nothing to fold.
    let total = graph.endpoints.len().max(graph.total_endpoints);
    let full = if total > FULL_CARDS + 1 {
        FULL_CARDS
    } else {
        FULL_CARDS + 1
    };
    let dense = !open && running.len() > full;

    let (branches, subagents) = branches(graph, &shown_ends, open, dense, memory);

    let end_set: BTreeSet<_> = shown_ends.iter().copied().collect();
    let owner = |end: usize| match &graph.endpoint_devices {
        Some(owners) => owners.get(end).copied().flatten(),
        None => Some(0),
    };
    let hub_active = |hub: usize| graph.hubs[hub].active_count > 0;
    let device_active = |device: usize| {
        let links = |edge: &Edge| edge.from == device && edge.active;
        graph.devices()[device].active_count > 0 || graph.first.iter().any(links)
    };
    // Without sessions every rank is the same, and the order stays.
    let edges = if sessions { &graph.second[..] } else { &[] };
    let order: &[usize] = if sessions { &ends } else { &[] };
    let all_hubs = by_session(
        graph.hubs.len(),
        order,
        edges,
        |hub| sessions && hub_active(hub),
        |edge| Some(edge.from),
    );
    let all_devices = by_session(
        graph.devices().len(),
        order,
        edges,
        |device| sessions && device_active(device),
        |edge| owner(edge.to),
    );

    let second = graph
        .second
        .iter()
        .filter(|edge| end_set.contains(&edge.to));
    let second: Vec<_> = second.copied().collect();
    // Every session keeps a link to a workspace, whatever else has to go.
    let main_hub =
        |&end: &usize| Some(main_edge(second.iter().filter(|edge| edge.to == end))?.from);
    let mut hub_set: BTreeSet<_> = shown_ends.iter().filter_map(main_hub).collect();
    let linked = second
        .iter()
        .filter(|edge| if sessions { edge.current } else { open })
        .map(|edge| edge.from);
    let wanted = all_hubs.iter().copied().filter(|&hub| hub_active(hub));
    let hubs_left_out = fill(&mut hub_set, wanted.chain(linked), open);
    // One in which only subagents worked has no session to link to.
    let mut spare: Vec<_> = all_hubs
        .iter()
        .copied()
        .filter(|hub| !hub_set.contains(hub) && (!sessions || graph.recent[*hub].is_some()))
        .collect();
    if sessions {
        spare.sort_by_key(|&hub| graph.recent[hub]);
    }
    let floor = if !sessions && open {
        usize::MAX
    } else {
        FULL_CARDS
    };
    let spare = spare.into_iter().take(floor.saturating_sub(hub_set.len()));
    let filled: BTreeSet<_> = spare.collect();
    hub_set.extend(&filled);

    let hidden = graph.total_endpoints.saturating_sub(shown_ends.len());
    let left = running.iter().filter(|end| !end_set.contains(end)).count();
    let more = if left > 0 {
        Some(More::Running(left))
    } else if graph.endpoints.len() > shown_ends.len() {
        Some(More::Idle(hidden))
    } else {
        (hidden > 0 && sessions).then_some(More::Listed(hidden))
    };
    let mut folds = BTreeMap::<usize, Edge>::new();
    for edge in &graph.second {
        if more.is_none() || end_set.contains(&edge.to) || !hub_set.contains(&edge.from) {
            continue;
        }
        let fold = folds.entry(edge.from).or_insert(Edge {
            tokens: 0,
            active: false,
            ..*edge
        });
        if edge.active && !fold.active {
            (fold.active, fold.tool) = (true, edge.tool);
        }
    }

    let routes = second
        .iter()
        .filter_map(|edge| Some((owner(edge.to)?, edge.from)));
    let routes: BTreeSet<_> = routes.collect();
    let current = |edge: &&Edge| {
        !sessions
            || shown_ends.is_empty()
            || edge.active
            || routes.contains(&(edge.from, edge.to))
            || filled.contains(&edge.to)
    };
    let routed = graph.first.iter().filter(|edge| hub_set.contains(&edge.to));
    let routed: Vec<_> = routed.collect();
    let current_routes = || routed.iter().copied().filter(current);
    // Every workspace keeps a device as well.
    let main_device =
        |&hub: &usize| Some(main_edge(current_routes().filter(|edge| edge.to == hub))?.from);
    let mut device_set: BTreeSet<_> = hub_set.iter().filter_map(main_device).collect();
    let wanted = all_devices
        .iter()
        .copied()
        .filter(|&device| device_active(device))
        .chain(shown_ends.iter().filter_map(|&end| owner(end)))
        .chain(current_routes().map(|edge| edge.from));
    let mut devices_left_out = fill(&mut device_set, wanted, open);
    let quiet = all_devices
        .iter()
        .copied()
        .filter(|device| !device_set.contains(device));
    let quiet: Vec<_> = quiet.collect();
    let room = if open {
        quiet.len()
    } else {
        FULL_CARDS.saturating_sub(device_set.len())
    };
    devices_left_out |= quiet.len() > room;
    let added: BTreeSet<_> = quiet.into_iter().take(room).collect();
    device_set.extend(&added);
    let first = routed
        .iter()
        .filter(|edge| device_set.contains(&edge.from))
        .filter(|edge| current(edge) || added.contains(&edge.from))
        .map(|edge| **edge)
        .collect();

    let keep = |all: Vec<usize>, set: &BTreeSet<usize>| -> Vec<usize> {
        all.into_iter().filter(|node| set.contains(node)).collect()
    };
    let devices = compact(keep(all_devices, &device_set), device_active, open);
    let hubs = compact(keep(all_hubs, &hub_set), hub_active, open);
    let squeezed = dense
        || devices.iter().chain(&hubs).any(|card| card.compact)
        || hubs_left_out
        || devices_left_out
        || !sessions && hubs.len() < graph.hubs.len()
        || memory.step > 0;
    let card = |node| Card {
        node,
        compact: dense || !primary.contains(&node),
    };
    Shown {
        devices,
        hubs,
        ends: shown_ends.into_iter().map(card).collect(),
        branches,
        subagents,
        first,
        second,
        folds: folds.into_values().collect(),
        more,
        expanded: open,
        squeezed,
    }
}

/// The subagents of the shown sessions, and how many there are.
fn branches(
    graph: &Graph,
    ends: &[usize],
    open: bool,
    dense: bool,
    memory: &mut Memory,
) -> (Vec<Branch>, usize) {
    if open {
        memory.step = 0;
    }
    let live = |end: usize| {
        let node = &graph.endpoints[end];
        let ended = matches!(node.details, Details::Session { finished: true, .. });
        graph.kind == Kind::Sessions && (node.active_count > 0 || ended)
    };
    let own = |end: usize| &graph.branches[end].subagents[..];
    let ends: Vec<_> = ends
        .iter()
        .copied()
        .filter(|&end| live(end) && !own(end).is_empty())
        .map(|end| {
            let own = own(end);
            let rows = in_place(own.len(), &memory.places, |row| {
                own[row].active.then_some(&own[row].place)
            });
            (end, own, rows)
        })
        .collect();
    let (mut lined, before) = (false, memory.step);
    let mut parts = Vec::new();
    if open {
        // Every session's running subagents come before anyone's finished ones.
        let mut room = OPEN_SUBAGENTS;
        let mut rooms = Vec::new();
        for (_, own, _) in &ends {
            let named = own.iter().filter(|own| own.active).count().min(room);
            room -= named;
            rooms.push(named);
        }
        for ((_, own, rows), named) in ends.iter().zip(rooms) {
            let part = split(rows, own, named, room);
            let finished = part[0].iter().filter(|&&row| !own[row].active).count();
            room = room.saturating_sub(finished);
            parts.push(part);
        }
    } else {
        let height = |parts: &[[Vec<usize>; 2]], lined: bool| -> f32 {
            let part =
                |([cards, folded], (_, own, _)): (&[Vec<usize>; 2], &(_, &[Subagent], _))| {
                    if cards.is_empty() && folded.is_empty() {
                        return 0.0;
                    }
                    let two_lines = |row: &&usize| own[**row].active && !lined;
                    let tall = cards.iter().filter(two_lines).count();
                    let fold = if folded.is_empty() {
                        0.0
                    } else {
                        SUBAGENT_FOLD
                    };
                    let lines = (cards.len() - tall) as f32 * SUBAGENT_LINE;
                    tall as f32 * SUBAGENT + lines + fold + BRANCH_GAP
                };
            parts.iter().zip(&ends).map(part).sum()
        };
        // Sessions of one line don't get subagents of two.
        for (index, &(finished, compact)) in STEPS.iter().enumerate().skip(usize::from(dense)) {
            let part = |(_, own, rows): &(_, &[Subagent], Vec<_>)| closed(rows, own, finished);
            parts = ends.iter().map(part).collect();
            (lined, memory.step) = (dense || compact, index);
            let limit = if index < before {
                SUBAGENT_RETURN
            } else {
                SUBAGENT_ROOM
            };
            if height(&parts, lined) <= limit {
                break;
            }
        }
        // Folding just one saves nothing, so the fold of a session starts at two.
        let named = |own: &[Subagent]| own.iter().filter(|own| own.active).count();
        let mut names: Vec<_> = ends.iter().map(|(_, own, _)| named(own)).collect();
        let mut next: Vec<_> = names.iter().map(|named| named.checked_sub(2)).collect();
        while height(&parts, lined) > SUBAGENT_ROOM {
            let foldable = (0..ends.len()).filter(|&end| next[end].is_some() && names[end] > 0);
            // The first of those with the most.
            let Some(most) = foldable.min_by_key(|&end| Reverse(names[end])) else {
                break;
            };
            names[most] = next[most].unwrap_or(0);
            next[most] = Some(names[most].saturating_sub(1));
            let (_, own, rows) = &ends[most];
            parts[most] = split(rows, own, names[most], 0);
        }
        // Folding another session can leave room to undo a fold of two, whose card goes with it.
        for (end, (_, own, rows)) in ends.iter().enumerate() {
            if !parts[end][1].iter().any(|&row| own[row].active) || named(own) < 2 {
                continue;
            }
            let whole = closed(rows, own, Finished::LeftOut);
            let folded = std::mem::replace(&mut parts[end], whole);
            if height(&parts, lined) > SUBAGENT_ROOM {
                parts[end] = folded;
            }
        }
    }
    let count = ends.iter().map(|(_, own, _)| own.len()).sum();
    let branch = |((end, own, _), [cards, folded]): (&(usize, &[Subagent], _), [Vec<usize>; 2])| {
        let card = |row: usize| Card {
            node: row,
            compact: lined || !own[row].active,
        };
        let fold = Folded {
            count: folded.len(),
            active: folded.iter().filter(|&&row| own[row].active).count(),
            tokens: folded.iter().map(|&row| own[row].tokens).sum(),
        };
        (!cards.is_empty() || fold.count > 0).then(|| Branch {
            end: *end,
            cards: cards.into_iter().map(card).collect(),
            folded: (fold.count > 0).then_some(fold),
        })
    };
    (ends.iter().zip(parts).filter_map(branch).collect(), count)
}

#[cfg(test)]
mod tests {
    use super::super::graph::fixture::{Work, graph};
    use super::*;

    const OPEN: Choice = Choice {
        open: true,
        idle: 0,
    };

    fn nodes(cards: &[Card]) -> Vec<usize> {
        cards.iter().map(|card| card.node).collect()
    }

    fn view(work: &[Work<'_>], choice: Choice, memory: &mut Memory) -> Shown {
        shown(&graph(work), choice, memory)
    }

    fn work<'a>(id: &'a str, running: bool, subagents: &[bool]) -> Work<'a> {
        Work {
            id,
            running,
            hub: 0,
            subagents: subagents.to_vec(),
        }
    }

    #[test]
    fn a_closed_flow_shows_four_cards_or_seven_running_ones_in_a_line() {
        let ids: Vec<_> = (0..12).map(|index| format!("s{index}")).collect();
        let list = |running: usize| -> Vec<_> {
            let rows = ids.iter().enumerate();
            rows.map(|(index, id)| work(id, index < running, &[]))
                .collect()
        };
        for (running, cards, dense, more) in [
            (0, 4, false, More::Idle(8)),
            (2, 4, false, More::Idle(8)),
            (5, 5, true, More::Idle(7)),
            (9, 7, true, More::Running(2)),
        ] {
            let shown = view(&list(running), Choice::default(), &mut Memory::default());
            assert_eq!(shown.ends.len(), cards, "{running}");
            assert!(shown.ends.iter().all(|card| card.compact == dense));
            assert_eq!(shown.more, Some(more));
            assert!(!shown.expanded);
        }
        // An open flow shows everything that runs with two lines, and idle ones with one.
        let shown = view(&list(9), OPEN, &mut Memory::default());
        assert_eq!(shown.ends.len(), 9);
        assert!(shown.expanded && shown.ends.iter().all(|card| !card.compact));
        let idle = Choice {
            idle: IDLE_BATCH,
            ..OPEN
        };
        let shown = view(&list(2), idle, &mut Memory::default());
        assert_eq!(shown.ends.iter().filter(|card| card.compact).count(), 8);
        assert_eq!(shown.more, None);
        // A single one that is left is shown rather than folded.
        let shown = view(&list(0)[..5], Choice::default(), &mut Memory::default());
        assert_eq!((shown.ends.len(), shown.more), (5, None));
    }

    #[test]
    fn a_running_card_keeps_its_place_until_it_stops() {
        let mut memory = Memory::default();
        let mut order = |rows: &[(&str, bool)]| -> Vec<String> {
            let list: Vec<_> = rows.iter().map(|(id, on)| work(id, *on, &[])).collect();
            let shown = view(&list, Choice::default(), &mut memory);
            let ids = shown.ends.iter().map(|card| rows[card.node].0.to_owned());
            ids.collect()
        };
        assert_eq!(order(&[("a", true), ("b", true)]), ["a", "b"]);
        // The other one reported usage last.
        assert_eq!(order(&[("b", true), ("a", true)]), ["a", "b"]);
        let three = [("b", true), ("c", true), ("a", true)];
        assert_eq!(order(&three), ["c", "a", "b"]);
        let stopped = [("b", true), ("a", false), ("c", true)];
        assert_eq!(order(&stopped), ["c", "b", "a"]);
    }

    #[test]
    fn subagents_give_way_in_steps_and_return_late() {
        let mut memory = Memory::default();
        let mut parts = |active: usize, finished: usize| {
            let own = [vec![true; active], vec![false; finished]].concat();
            let list = [work("main", true, &own)];
            let shown = view(&list, Choice::default(), &mut memory);
            let branch = shown.branches.first();
            let cards = branch.map_or(&[][..], |branch| &branch.cards);
            let lines = cards.iter().filter(|card| card.compact).count();
            let folded = branch.and_then(|branch| branch.folded);
            let folded = folded.map(|fold| (fold.active, fold.count));
            (cards.len(), lines, folded, shown.squeezed)
        };
        assert_eq!(parts(1, 2), (3, 2, None, false));
        // Finished ones only fill the rows that are left, and a single one isn't folded.
        assert_eq!(parts(2, 5), (3, 1, Some((0, 4)), false));
        assert_eq!(parts(2, 2), (4, 2, None, false));
        assert_eq!(parts(6, 0), (6, 0, None, false));
        // Finished ones leave before the running ones take one line.
        assert_eq!(parts(8, 3), (8, 8, None, true));
        // Only the last ones fold when even the lines don't fit.
        assert_eq!(parts(12, 0), (8, 8, Some((4, 4)), true));
        // Two lines would fit again, but only just.
        assert_eq!(parts(6, 0), (6, 6, None, true));
        assert_eq!(parts(4, 0), (4, 0, None, false));
    }

    #[test]
    fn the_session_with_the_most_subagents_folds_first() {
        let own = |counts: &[usize]| -> Vec<(usize, usize)> {
            let ids = ["a", "b", "c", "d"];
            let rows = ids.iter().zip(counts);
            let rows: Vec<_> = rows
                .map(|(id, &count)| work(id, true, &vec![true; count]))
                .collect();
            let shown = view(&rows, Choice::default(), &mut Memory::default());
            let folded = |branch: &Branch| branch.folded.map_or(0, |fold| fold.active);
            let branches = shown.branches.iter();
            branches
                .map(|branch| (branch.cards.len(), folded(branch)))
                .collect()
        };
        assert_eq!(own(&[2, 9, 1]), [(2, 0), (4, 5), (1, 0)]);
        assert_eq!(own(&[4, 4]), [(4, 0), (4, 0)]);
        // A lone one is never folded.
        assert_eq!(own(&[1, 1, 1, 12]), [(1, 0), (1, 0), (1, 0), (4, 8)]);
    }

    #[test]
    fn five_running_sessions_have_two_lines_when_nothing_folds() {
        let ids = ["a", "b", "c", "d", "e"];
        let rows = ids.map(|id| work(id, true, &[]));
        let shown = view(&rows, Choice::default(), &mut Memory::default());
        assert!(shown.ends.len() == 5 && shown.ends.iter().all(|card| !card.compact));
    }

    #[test]
    fn ended_sessions_keep_their_order_when_usage_arrives_late() {
        let mut memory = Memory::default();
        let mut order = |rows: &[(&str, bool)]| -> Vec<String> {
            let list: Vec<_> = rows.iter().map(|(id, _)| work(id, false, &[])).collect();
            let mut graph = graph(&list);
            for (node, (_, ended)) in graph.endpoints.iter_mut().zip(rows) {
                if let Details::Session { finished, .. } = &mut node.details {
                    *finished = *ended;
                }
            }
            let shown = shown(&graph, Choice::default(), &mut memory);
            let ids = shown.ends.iter().map(|card| rows[card.node].0.to_owned());
            ids.collect()
        };
        assert_eq!(
            order(&[("a", true), ("b", true), ("c", false)]),
            ["a", "b", "c"]
        );
        // The late usage of b makes it the newest.
        let late = [("b", true), ("c", false), ("a", true)];
        assert_eq!(order(&late), ["a", "c", "b"]);
        // One that ended since comes in by its time, and one that is quiet follows the time.
        let next = [("d", true), ("b", true), ("a", false)];
        assert_eq!(order(&next), ["d", "b", "a"]);
    }

    #[test]
    fn an_open_flow_names_twelve_subagents_and_running_ones_first() {
        let own = [vec![true; 2], vec![false; 9]].concat();
        let rows = [
            work("a", true, &own),
            work("b", true, &[true; 7]),
            work("c", false, &[true]),
        ];
        let shown = view(&rows, OPEN, &mut Memory::default());
        let cards: Vec<_> = shown
            .branches
            .iter()
            .map(|branch| (branch.cards.len(), branch.folded.map(|fold| fold.count)))
            .collect();
        assert_eq!(cards, [(3, Some(8)), (7, None)]);
        // An idle session has no branch.
        assert_eq!(shown.subagents, 18);
    }

    #[test]
    fn workspaces_follow_their_sessions_and_the_rest_folds_into_one_card() {
        let hubs = [3, 0, 3, 1, 2, 2, 4];
        let ids = ["a", "b", "c", "d", "e", "f", "g"];
        let list: Vec<_> = ids
            .iter()
            .zip(hubs)
            .map(|(id, hub)| Work {
                hub,
                ..work(id, *id == "d", &[])
            })
            .collect();
        let shown = view(&list, Choice::default(), &mut Memory::default());
        assert_eq!(nodes(&shown.ends), [3, 0, 1, 2]);
        // The running one first, then those of the most recent sessions.
        assert_eq!(nodes(&shown.hubs), [1, 3, 0, 2]);
        assert_eq!(shown.more, Some(More::Idle(3)));
        let folds: Vec<_> = shown.folds.iter().map(|edge| edge.from).collect();
        assert_eq!(folds, [2]);
        assert_eq!(nodes(&shown.devices), [0]);
        assert_eq!(shown.first.len(), 4);
    }
}
