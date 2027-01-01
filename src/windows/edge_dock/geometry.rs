use super::items::MAX_ITEMS;
use super::stack::{BOTTOM, SIDE, TOP};
pub(super) use crate::edge_geometry::Edge;
use crate::windows::surface::{Rect, px};
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// Where the rail curves into the screen edge, before and after its cells.
const SHOULDER: i32 = 28;
const PADDING: i32 = 4;
const GAP: i32 = 2;
/// A cell with a ring and one with text, then both on a rail that is too long.
const HEIGHTS: [[i32; 2]; 2] = [[70, 56], [54, 48]];
/// Along the top or the bottom a cell keeps its size, so all are as wide as in a side rail.
const WIDTHS: [i32; 2] = [56, 48];
const CARD_GAP: i32 = 4;
const CARD_TAIL: i32 = 12;

/// How long the rail is with these cells, for each of which it says whether it has a ring.
pub(super) fn rail_length(rings: &[bool], edge: Edge) -> i32 {
    length(rings, false, edge.horizontal())
}

fn length(rings: &[bool], compact: bool, turned: bool) -> i32 {
    let cells = rings
        .iter()
        .map(|&ring| cell_length(ring, compact, turned) + GAP);
    2 * (SHOULDER + PADDING) + cells.sum::<i32>().max(HEIGHTS[0][1] + GAP) - GAP
}

/// The free space at the end of a rail in so much room, and how far the rail can go.
fn travel(room: i32, rail: i32, dpi: u32) -> (i32, i64) {
    let margin = px(8, dpi).min((room - rail) / 2);
    (margin, i64::from(room - rail - 2 * margin))
}

/// How far along its way a rail is that starts here, in ten-thousandths.
fn share(start: i32, (margin, travel): (i32, i64)) -> Option<u16> {
    let at = i64::from(start - margin).clamp(0, travel.max(0));
    (travel > 0).then(|| ((at * 10_000 + travel / 2) / travel) as u16)
}

/// So many ten-thousandths of a length.
fn part(length: i64, of: u16) -> i32 {
    ((length * i64::from(of) + 5_000) / 10_000) as i32
}

fn cell_length(ring: bool, compact: bool, turned: bool) -> i32 {
    let compact = usize::from(compact);
    if turned {
        WIDTHS[compact]
    } else {
        HEIGHTS[compact][usize::from(!ring)]
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Card {
    Usage,
    Sessions,
    Limits,
}

impl Card {
    pub const ALL: [Self; 3] = [Self::Usage, Self::Sessions, Self::Limits];
}

/// How far along its edge a dock starts, in ten-thousandths of the way it can go.
pub(super) const OFFSET: u16 = 3_000;

/// A dropped rail sticks to an edge that is no further away than this.
const SNAP: i32 = 24;

/// How much further it can be while the rail goes round a corner.
const CORNER_SLACK: i32 = 64;

/// How close the pointer brings a floating rail to an edge that turns it.
const TURN: i32 = 40;

/// How deep the strip that opens the rail is beside the taskbar, which has uses of its own.
const BESIDE_BAR: i32 = 8;

/// The edge a dock hangs on, and how far along. A floating one keeps the direction of its edge
/// and says how far down it is.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Place {
    #[serde(deserialize_with = "crate::windows::profile_json::read_known")]
    pub edge: Edge,
    #[serde(deserialize_with = "super::places::read_offset")]
    pub offset: u16,
    /// How far across the screen a floating dock is, in ten-thousandths of the way it can go.
    /// Without it the dock hangs on its edge.
    #[serde(
        deserialize_with = "super::places::read_across",
        skip_serializing_if = "Option::is_none"
    )]
    pub across: Option<u16>,
}

impl Default for Place {
    fn default() -> Self {
        Edge::default().into()
    }
}

impl From<Edge> for Place {
    fn from(edge: Edge) -> Self {
        Self {
            edge,
            offset: OFFSET,
            across: None,
        }
    }
}

/// Effective DPI for the screen, the rail and its card. Margins and wake
/// zones follow the screen so that the dock size never changes the reach.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Scales {
    pub dpi: u32,
    pub rail: u32,
    pub card: u32,
}

impl From<u32> for Scales {
    fn from(dpi: u32) -> Self {
        Self {
            dpi,
            rail: dpi,
            card: dpi,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Geometry {
    /// The side of the screen that the card points away from.
    pub edge: Edge,
    pub floating: bool,
    pub window: Rect,
    pub rail: Rect,
    pub card: Option<Rect>,
    pub edge_wake: Rect,
    pub near_wake: Rect,
    pub approach: Rect,
    /// Where the collapsed handle takes the pointer, even as it grows.
    pub resting_handle: Rect,
    hit_margin: i32,
    pub scales: Scales,
    /// Rows on the screen. The rest of the items need scrolling.
    pub rows: usize,
    /// Where each cell starts on the rail, and where the last one ends.
    tops: [i32; MAX_ITEMS + 1],
    /// The cells are smaller because the rail would not fit.
    pub compact: bool,
    pub collapsed: bool,
    pub shoulder: i32,
    /// How far the card points towards the rail.
    pub tail: i32,
    /// The height of a card with everything it can show.
    most: i32,
}

impl Geometry {
    /// `card` is the height of what an open card shows, in points, and `rings` has the cells
    /// the rail wants to show.
    pub fn new(
        work: Rect,
        place: impl Into<Place>,
        scales: impl Into<Scales>,
        collapsed: bool,
        rings: &[bool],
        contents: Option<i32>,
    ) -> Self {
        let Place {
            mut edge,
            mut offset,
            mut across,
        } = place.into();
        let floating = across.is_some();
        // A rail along the top or the bottom is one at the side, turned with the screen.
        let turned = edge.horizontal();
        let work = if turned { work.turned() } else { work };
        if let Some(down) = across.filter(|_| turned) {
            across = Some(offset);
            offset = down;
        }
        // Without an edge there is no handle to open it with.
        let collapsed = collapsed && !floating;
        let scales = scales.into();
        let Scales { dpi, rail, card } = scales;
        let fits = |points| px(points, rail) <= work.height;
        let compact = !fits(length(rings, false, turned) + 16);
        let count = rings.len().clamp(1, MAX_ITEMS);
        // A rail that scrolls has equal cells, so it doesn't change its length.
        let equal = compact && !fits(length(rings, true, turned) + 16);
        let row = cell_length(true, true, turned) + GAP;
        let rows = if equal {
            let room = work.height - px(2 * (SHOULDER + PADDING) + 16, rail);
            ((room / px(row, rail).max(1)).max(1) as usize).min(count)
        } else {
            count
        };
        let mut tops = [0; MAX_ITEMS + 1];
        let mut top = SHOULDER + PADDING;
        for (index, start) in tops.iter_mut().enumerate().take(rows + 1) {
            let end = if index == rows { GAP } else { 0 };
            *start = px(top - end, rail);
            let ring = rings.get(index).copied().unwrap_or_default();
            top += if equal {
                row
            } else {
                cell_length(ring, compact, turned) + GAP
            };
        }
        let rail_height = (tops[rows] + px(SHOULDER + PADDING, rail)).min(work.height);
        let height = if collapsed {
            px(72, rail).min(rail_height)
        } else {
            rail_height
        };
        let rail_width = if collapsed {
            px(6, rail).max(px(5, dpi))
        } else if turned {
            px(HEIGHTS[usize::from(compact)][0] + 2 * PADDING, rail)
        } else {
            px(64, rail)
        }
        .min(work.width);
        let across = across.map(|across| {
            let (first, travel) = travel(work.width, rail_width, dpi);
            work.x + first + part(travel, across)
        });
        if let Some(x) = across {
            edge = Edge::closer(turned, x + rail_width / 2 < work.x + work.width / 2);
        }
        // Between the rail and the far side of the screen.
        let free = match (across, edge.first()) {
            (Some(x), true) => work.x + work.width - x - rail_width,
            (Some(x), false) => x - work.x,
            (None, _) => work.width - rail_width,
        };
        let [tail, space] = [CARD_TAIL, CARD_TAIL + CARD_GAP].map(|points| px(points, card));
        let most = px(contents.unwrap_or(0) + TOP + BOTTOM, card);
        let wide = px(280, card);
        let card_width = if contents.is_some() {
            let width = if turned { most } else { wide };
            width.min(free - space).max(0)
        } else {
            0
        };
        let space = if card_width > 0 { space } else { 0 };
        let width = rail_width + space + card_width;
        let (rail_x, card_x) = if edge.first() {
            (0, rail_width + space)
        } else {
            (card_width + space, 0)
        };
        let x = match across {
            Some(x) => x - rail_x,
            None if edge.first() => work.x,
            None => work.x + work.width - width,
        };
        let (margin, travel) = travel(work.height, rail_height, dpi);
        let top = work.y + margin + part(travel, offset);
        // A tall card extends the window. The rail keeps its place on the screen.
        let card_height = if turned { wide } else { height.max(most) };
        let card_height = card_height.min(work.height);
        let rail_top = top + (rail_height - height + 1) / 2;
        let (window_top, window_height) = if card_width == 0 {
            let last = work.y + work.height - margin - height;
            (rail_top.min(last).max(work.y), height)
        } else if turned {
            // Room for the card at each cell, so the window stays while the card moves.
            let reach = (card_height / 2 - px(SHOULDER + PADDING, rail)).max(0);
            let start = (rail_top - reach).max(work.y);
            let end = (rail_top + height + reach).min(work.y + work.height);
            let height = (end - start).max(card_height);
            (start.min(work.y + work.height - height), height)
        } else {
            let last = work.y + work.height - margin - card_height;
            (rail_top.min(last).max(work.y), card_height)
        };
        let wake = |width: i32, height: i32| {
            let width = width.min(work.width);
            let top = top + (rail_height - height + 1) / 2;
            let y = top.max(work.y);
            Rect {
                x: if edge.first() {
                    work.x
                } else {
                    work.x + work.width - width
                },
                y,
                width,
                height: ((top + height).min(work.y + work.height) - y).max(0),
            }
        };
        let window = Rect {
            x,
            y: window_top,
            width,
            height: window_height,
        };
        Self {
            edge,
            floating,
            window,
            rail: Rect {
                x: rail_x,
                y: rail_top - window_top,
                width: rail_width,
                height,
            },
            card: (card_width > 0).then_some(Rect {
                x: card_x,
                y: 0,
                width: card_width,
                height: card_height,
            }),
            edge_wake: wake(px(2, dpi), rail_height),
            near_wake: wake(px(24, dpi), px(88, rail)),
            approach: wake(px(48, dpi), px(88, rail) + px(48, dpi)),
            resting_handle: window,
            hit_margin: px(4, rail).min(rail_width / 4),
            scales,
            rows,
            tops,
            compact,
            collapsed,
            shoulder: px(SHOULDER, rail),
            tail,
            most,
        }
        .turned()
    }

    /// The same on the screen that is turned with the rail, so that the rail runs down it. A
    /// rail at the side stays as it is, and doing it twice changes nothing.
    pub fn turned(mut self) -> Self {
        if self.edge.horizontal() {
            let Self {
                window,
                rail,
                edge_wake,
                near_wake,
                approach,
                resting_handle,
                card,
                ..
            } = &mut self;
            let areas = [window, rail, edge_wake, near_wake, approach, resting_handle];
            for area in areas.into_iter().chain(card) {
                *area = area.turned();
            }
        }
        self
    }

    /// Leaves the taskbar alone: beside it the pointer passes the edge without stopping, so the
    /// strip that opens the rail is a little deeper there.
    pub fn beside_bar(mut self, work: Rect, screen: Rect) -> Self {
        let ends = |area: Rect| area.y + area.height;
        let reserved = match self.edge {
            Edge::Top => work.y > screen.y,
            Edge::Bottom => ends(work) < ends(screen),
            Edge::Left | Edge::Right => false,
        };
        if reserved {
            let end = ends(self.edge_wake);
            self.edge_wake.height = px(BESIDE_BAR, self.scales.dpi).min(work.height);
            if self.edge == Edge::Bottom {
                self.edge_wake.y = end - self.edge_wake.height;
            }
        }
        self
    }

    /// The handle stays centred on the rail and against the same physical edge.
    pub fn grown(self, work: Rect, growth: f64) -> Self {
        if !self.collapsed {
            return self;
        }
        let first = self.edge.first();
        let work = if self.edge.horizontal() {
            work.turned()
        } else {
            work
        };
        let mut dock = self.turned();
        let scaled = |rest: i32, change: i32| {
            let dips = f64::from(rest) + f64::from(change) * growth;
            let quarter = (dips * 4.0).round() / 4.0;
            (quarter * f64::from(self.scales.rail) / 96.0).round() as i32
        };
        let width = scaled(6, 2).max(px(5, self.scales.dpi)).min(work.width);
        let height = scaled(72, 8).min(dock.edge_wake.height);
        let x = if first {
            work.x
        } else {
            work.x + work.width - width
        };
        let y = (dock.edge_wake.y + (dock.edge_wake.height - height + 1) / 2)
            .min(work.y + work.height - height)
            .max(work.y);
        dock.window = Rect {
            x,
            y,
            width,
            height,
        };
        dock.rail = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        dock.turned()
    }

    /// Leaves the card only as tall as what it shows now, in points, beside its row. The place
    /// comes from the most it can show, so an opened history doesn't move the lines above.
    pub fn beside(mut self, row: usize, contents: i32) -> Self {
        let row = self.rail_row(row);
        let height = px(contents + TOP + BOTTOM, self.scales.card);
        let Some(card) = &mut self.card else {
            return self;
        };
        let middle = |length: i32, room: i32| {
            let start = (row.start + row.end - length) / 2;
            start.clamp(0, (room - length).max(0))
        };
        if self.edge.horizontal() {
            card.x = middle(card.width, self.window.width);
            let left = (card.height - height).max(0);
            card.height -= left;
            // Its end stays at a rail below it.
            if self.edge == Edge::Bottom {
                card.y += left;
            }
        } else {
            card.y = middle(self.most.min(card.height), self.window.height);
            card.height = height.min(card.height);
        }
        self
    }

    /// How much of its contents the card has room for, in points.
    pub fn card_room(self) -> i32 {
        let height = self.card.map_or(0, |card| card.height);
        (height * 96 / self.scales.card.max(1) as i32 - TOP - BOTTOM).max(0)
    }

    /// Where a place in the window is in the contents of the card, in points.
    pub fn card_point(self, x: i32, y: i32) -> [f32; 2] {
        let card = self.card.unwrap_or_default();
        let points = |at: i32| at as f32 * 96.0 / self.scales.card.max(1) as f32;
        [
            points(x - card.x) - SIDE as f32,
            points(y - card.y) - TOP as f32,
        ]
    }

    /// The cell under the pointer.
    pub fn rail_item(self, screen_x: i32, screen_y: i32) -> Option<usize> {
        let (x, y) = (screen_x - self.window.x, screen_y - self.window.y);
        let (across, along, rail) = if self.edge.horizontal() {
            (y, x, self.rail.turned())
        } else {
            (x, y, self.rail)
        };
        if !self.rail.contains(x, y)
            || across < rail.x + self.hit_margin
            || across >= rail.x + rail.width - self.hit_margin
        {
            return None;
        }
        (0..self.rows).find(|&index| self.rail_row(index).contains(&along))
    }

    /// Where a cell is along the rail in the window.
    pub fn rail_row(self, index: usize) -> Range<i32> {
        let start = if self.edge.horizontal() {
            self.rail.x
        } else {
            self.rail.y
        };
        start + self.tops[index]..start + self.tops[index + 1]
    }

    /// The room for what a cell shows.
    pub fn cell(self, index: usize) -> Rect {
        let Range { start, end } = self.rail_row(index);
        let padding = px(PADDING, self.scales.rail);
        if self.edge.horizontal() {
            Rect {
                x: start,
                y: self.rail.y + padding,
                width: end - start,
                height: self.rail.height - 2 * padding,
            }
        } else {
            Rect {
                x: self.rail.x + padding,
                y: start,
                width: self.rail.width - 2 * padding,
                height: end - start,
            }
        }
    }

    /// Whether this place in the window is level with the open card, so the way to it stays open.
    pub fn beside_card(self, x: i32, y: i32) -> bool {
        self.card.is_some_and(|card| {
            if self.edge.horizontal() {
                (card.x..card.x + card.width).contains(&x)
            } else {
                (card.y..card.y + card.height).contains(&y)
            }
        })
    }
}

/// Where the pointer holds a rail, and which way that takes the rail.
#[derive(Clone, Copy, Debug)]
pub(super) struct Grab {
    /// The edge the rail hangs on now, or the direction it floats in.
    edge: Edge,
    floats: bool,
    /// The edge it came from while it goes round a corner.
    entry: Edge,
    corner: bool,
    /// The part of the rail before the pointer, as the rail reads on `entry`.
    along: f32,
    /// How deep the pointer is in the rail, in points, and whether that is from above.
    across: (f32, bool),
}

impl Grab {
    /// Holds this rail at a place in its window.
    pub fn new(dock: Geometry, x: i32, y: i32) -> Self {
        let turned = dock.edge.horizontal();
        let (x, y) = (x - dock.rail.x, y - dock.rail.y);
        let (along, across, length) = if turned {
            (x, y, dock.rail.width)
        } else {
            (y, x, dock.rail.height)
        };
        Self {
            edge: dock.edge,
            floats: dock.floating,
            entry: dock.edge,
            corner: false,
            along: along as f32 / length.max(1) as f32,
            across: (
                across as f32 * 96.0 / dock.scales.rail.max(1) as f32,
                turned,
            ),
        }
    }

    /// The same part of the rail on another edge. Round two of the corners the rail reads the
    /// other way, so its other end leads.
    fn along(&self, edge: Edge) -> f32 {
        let clockwise = |edge| matches!(edge, Edge::Top | Edge::Right);
        let turns = edge.horizontal() != self.entry.horizontal();
        if turns && clockwise(edge) != clockwise(self.entry) {
            1.0 - self.along
        } else {
            self.along
        }
    }

    /// Where the rail goes with the pointer. `rails` are the open ones at the side and along the
    /// top. Close to an edge the rail hangs on it, and anywhere else it floats.
    pub fn carry(&mut self, work: Rect, rails: [Geometry; 2], (x, y): (i32, i32)) -> Place {
        let scales = rails[0].scales;
        // The length of a rail and how deep it is.
        let size = |edge: Edge| {
            let Rect { width, height, .. } = rails[usize::from(edge.horizontal())].turned().rail;
            (height, width)
        };
        let from = |edge| match edge {
            Edge::Left => x - work.x,
            Edge::Right => work.x + work.width - x,
            Edge::Top => y - work.y,
            Edge::Bottom => work.y + work.height - y,
        };
        let room = |horizontal| if horizontal { work.width } else { work.height };
        let held = |edge: Edge| {
            let (points, turned) = self.across;
            if turned == edge.horizontal() {
                (points * rails[usize::from(turned)].scales.rail as f32 / 96.0).round() as i32
            } else {
                size(edge).1 / 2
            }
        };
        let direction = self.edge.horizontal();
        let across = travel(room(!direction), size(self.edge).1, scales.dpi);
        let snap = SNAP + if self.corner { CORNER_SLACK } else { 0 };
        let near = |edge: &Edge| {
            let beyond = match edge.first() {
                true => held(*edge),
                false => size(*edge).1 - held(*edge),
            };
            let parallel = edge.horizontal() == direction;
            (parallel || !self.floats) && from(*edge) - beyond <= px(snap, scales.dpi)
                || (parallel && across.1 <= 0)
        };
        let mut edges = [Edge::Top, Edge::Right, Edge::Bottom, Edge::Left];
        edges.sort_by_key(|&edge| from(edge));
        let hangs = |grab: &Self, edge: Edge| {
            let (length, horizontal) = (size(edge).0, edge.horizontal());
            let at = if horizontal { x - work.x } else { y - work.y };
            let start = at - (grab.along(edge) * length as f32).round() as i32;
            let travel = travel(room(horizontal), length, scales.dpi);
            Place {
                edge,
                offset: share(start, travel).unwrap_or(OFFSET),
                across: None,
            }
        };
        let close = edges.into_iter().filter(near).collect::<Vec<_>>();
        let Some(&nearest) = close.first() else {
            if !self.floats {
                self.along = self.along(self.edge);
                (self.floats, self.corner, self.entry) = (true, false, self.edge);
            }
            let turns =
                |edge: &Edge| edge.horizontal() != direction && from(*edge) <= px(TURN, scales.dpi);
            if let Some(edge) = edges.into_iter().find(turns) {
                return hangs(self, edge);
            }
            let length = size(self.edge).0;
            let start = (self.along * length as f32).round() as i32;
            let along = travel(room(direction), length, scales.dpi);
            let [x, y] = if direction {
                [(x - start, along), (y - held(self.edge), across)]
            } else {
                [(x - held(self.edge), across), (y - start, along)]
            };
            let share = |(start, travel), corner: i32| share(start - corner, travel);
            let first = 2 * from(Edge::closer(direction, true)) < room(!direction);
            return Place {
                edge: Edge::closer(direction, first),
                offset: share(y, work.y).unwrap_or(OFFSET),
                across: Some(share(x, work.x).unwrap_or(0)),
            };
        };
        let on = if !self.floats && close.contains(&self.edge) {
            self.edge
        } else {
            nearest
        };
        let turns = |edge: &Edge| edge.horizontal() != on.horizontal();
        let other = edges.into_iter().find(turns).unwrap_or(on);
        if self.floats || ![on, other].contains(&self.entry) {
            self.along = self.along(on);
            self.entry = on;
        }
        self.floats = false;
        let next = if self.entry == on { other } else { on };
        // How much of the rail is past the corner. The pointer counts along the edge it is
        // closer to, and the other edge gives way with the distance.
        let [before, after] = [next, self.entry].map(|edge| from(edge).max(0) as f32);
        let less = before.min(after);
        let less = less * (less / before.max(after).max(1.0)).powi(2);
        let reading = if before > after {
            before - less
        } else {
            less - after
        };
        let [(length, depth), (then, _)] = [self.entry, next].map(size);
        let lead = if next.first() {
            self.along
        } else {
            1.0 - self.along
        };
        let past = lead * length as f32 - reading;
        let whole = (length + then) as f32 / 2.0;
        let margin = px(8, scales.dpi) as f32;
        self.corner = past > -margin && past < whole + margin;
        let over = if self.corner {
            past > whole / 2.0 || reading < -depth as f32
        } else {
            past > 0.0
        };
        self.edge = if over { next } else { self.entry };
        if over && !self.corner {
            self.along = self.along(next);
            self.entry = next;
        }
        hangs(self, self.edge)
    }
}

#[cfg(test)]
mod tests {
    use super::super::stack::MOST;
    use super::*;

    const THREE: [bool; 3] = [false, false, true];

    /// The screen as a rail on this edge sees it, or back.
    fn as_side(work: Rect, edge: Edge) -> Rect {
        if edge.horizontal() {
            work.turned()
        } else {
            work
        }
    }

    fn open_rails(work: Rect, dpi: u32) -> [Geometry; 2] {
        [Edge::Left, Edge::Top].map(|edge| Geometry::new(work, edge, dpi, false, &THREE, None))
    }

    #[test]
    fn every_rail_length_hit_tests_its_painted_rows_from_100_to_300_percent() {
        let work = Rect {
            x: -1600,
            y: -60,
            width: 1600,
            height: 940,
        };
        for edge in Edge::ALL {
            let work = as_side(work, edge);
            for dpi in [96, 120, 144, 192, 240, 288] {
                for items in 0..=super::super::items::MAX_ITEMS {
                    let rings: Vec<_> = (0..items).map(|index| index % 2 == 0).collect();
                    let screen = Geometry::new(work, edge, dpi, false, &rings, Some(130));
                    let (dock, work) = (screen.turned(), as_side(work, edge));
                    let case = (edge, dpi, items);
                    assert!(dock.rows <= items.max(1), "{case:?}");
                    assert!(dock.rail.height <= work.height, "{case:?}");
                    assert!(dock.window.y >= work.y, "{case:?}");
                    let x = dock.window.x + dock.rail.x + dock.rail.width / 2;
                    let margin = px(SHOULDER + PADDING, dpi);
                    let mut end = dock.rail.y + margin;
                    for index in 0..dock.rows {
                        let row = screen.rail_row(index);
                        assert_eq!(row.start, end, "{case:?}");
                        end = row.end;
                        for y in [row.start, row.end - 1] {
                            let at = (x, dock.window.y + y);
                            let (x, y) = if edge.horizontal() { (at.1, at.0) } else { at };
                            assert_eq!(screen.rail_item(x, y), Some(index));
                        }
                        assert!(row.len() as i32 >= px(HEIGHTS[1][1], dpi) - 1, "{case:?}");
                    }
                    assert_eq!(end + margin, dock.rail.y + dock.rail.height, "{case:?}");
                }
                for (row, tall) in [(0, 60), (4, 30), (4, MOST)] {
                    let dock = Geometry::new(work, edge, dpi, false, &[true; 5], Some(tall));
                    let row = row.min(dock.rows - 1);
                    let dock = dock.beside(row, tall);
                    assert!(dock.card_room() <= tall);
                    let row = dock.rail_row(row);
                    let dock = dock.turned();
                    let card = dock.card.unwrap();
                    assert!(card.y >= 0 && card.y + card.height <= dock.window.height);
                    assert!(card.y < row.end && card.y + card.height > row.start);
                    // The card is next to the rail, with the tail between them.
                    let gap = if edge.first() {
                        card.x - dock.rail.x - dock.rail.width
                    } else {
                        dock.rail.x - card.x - card.width
                    };
                    assert_eq!(gap, px(CARD_TAIL + CARD_GAP, dpi), "{edge:?} {dpi}");
                }
                let tall = Geometry::new(work, edge, dpi, false, &[true; 24], None);
                assert!(tall.compact && tall.rows < 24, "{edge:?} {dpi}");
                assert!(tall.turned().rail.height + px(74, dpi) > as_side(work, edge).height);
            }
        }
    }

    #[test]
    fn a_rail_dropped_away_from_the_edges_floats_with_its_card_inside() {
        let work = Rect {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1040,
        };
        for (dpi, from) in [96, 144]
            .into_iter()
            .flat_map(|dpi| Edge::ALL.map(|edge| (dpi, edge)))
        {
            let rail = |place: Place, rows| Geometry::new(work, place, dpi, true, &THREE, rows);
            let turned = from.horizontal();
            let open = Geometry::new(work, from, dpi, false, &THREE, None);
            // Along the rail and away from its first edge.
            let point = |along: i32, away: i32| if turned { (along, away) } else { (away, along) };
            let (x, y) = point(40, 10);
            let grab = Grab::new(open, open.rail.x + x, open.rail.y + y);
            let side = as_side(work, from);
            let drop = |away: i32| {
                let (x, y) = point(side.y + 360, side.x + away + 10);
                let place = grab.clone().carry(work, open_rails(work, dpi), (x, y));
                assert_eq!(place.edge.horizontal(), turned);
                place
            };
            let snap = px(24, dpi);
            let far = side.width - open.turned().rail.width;
            assert_eq!([drop(snap).across, drop(far - snap).across], [None; 2]);
            for away in [snap + 1, 400, far - snap - 1] {
                let place = drop(away);
                assert!(place.across.is_some());
                let shut = rail(place, None);
                assert!(shut.floating && !shut.collapsed);
                let at = shut.turned().window;
                assert!((at.x - side.x - away).abs() <= 1, "{from:?} {away}");
                assert!((at.y - side.y - 320).abs() <= 1, "{from:?} {away}");
                let dock = rail(place, Some(130));
                assert_eq!(dock.card.unwrap().width, px(280, dpi));
                assert_eq!(dock.window.x + dock.rail.x, shut.window.x);
                assert_eq!(dock.window.y + dock.rail.y, shut.window.y);
                let end = (
                    dock.window.x + dock.window.width - 1,
                    dock.window.y + dock.window.height - 1,
                );
                assert!(work.contains(dock.window.x, dock.window.y) && work.contains(end.0, end.1));
                let middle = away + open.turned().rail.width / 2;
                assert_eq!(
                    dock.edge.first(),
                    middle < side.width / 2,
                    "{from:?} {away}"
                );
            }
        }
    }

    #[test]
    fn a_rail_goes_round_a_corner_and_back_in_the_hand() {
        let work = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        };
        let rails = open_rails(work, 96);
        // Held in the middle, it goes round when half of it is past the corner.
        for (from, to, corner) in [
            (Edge::Right, Edge::Top, (1920, 0)),
            (Edge::Left, Edge::Top, (0, 0)),
            (Edge::Left, Edge::Bottom, (0, 1040)),
            (Edge::Right, Edge::Bottom, (1920, 1040)),
        ] {
            let dock = Geometry::new(work, from, 96, false, &THREE, None);
            let middle = (dock.rail.x + 32, dock.rail.y + dock.rail.height / 2);
            let mut grab = Grab::new(dock, middle.0, middle.1);
            let at = |along: i32, away: i32| {
                let inwards = |end: i32, by: i32| if end == 0 { by } else { end - by };
                (inwards(corner.0, along), inwards(corner.1, away))
            };
            let mut carry = |at| grab.carry(work, rails, at).edge;
            let way = [(32, 300), (32, 60), (60, 32), (300, 32)].map(|(x, y)| at(x, y));
            let edges = way.map(&mut carry);
            assert_eq!(edges, [from, from, to, to], "{from:?} to {to:?}");
            let edges: Vec<_> = way.into_iter().rev().map(&mut carry).collect();
            assert_eq!(edges, [to, to, from, from], "{to:?} to {from:?}");
        }
        // Held at its end, a rail that rests in a corner stays on its edge.
        let place = Place {
            offset: 0,
            ..Edge::Right.into()
        };
        let dock = Geometry::new(work, place, 96, false, &THREE, None);
        let mut grab = Grab::new(dock, 32, 10);
        let at = (dock.window.x + 32, dock.window.y + 10);
        assert_eq!(grab.carry(work, rails, at), place);
    }

    #[test]
    fn a_floating_rail_turns_only_while_it_is_close_to_the_other_edge() {
        let work = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        };
        let rails = open_rails(work, 96);
        let place = Place {
            edge: Edge::Left,
            offset: 5_000,
            across: Some(5_000),
        };
        let dock = Geometry::new(work, place, 96, false, &THREE, None);
        let mut grab = Grab::new(dock, 32, 100);
        let mut carry = |x, y| {
            let place = grab.carry(work, rails, (x, y));
            (place.edge, place.across.is_some())
        };
        assert_eq!(carry(900, 500), (Edge::Left, true));
        assert_eq!(carry(900, 30), (Edge::Top, false));
        assert_eq!(carry(1_100, 200), (Edge::Right, true));
        assert_eq!(carry(1_100, 1_010), (Edge::Bottom, false));
        assert_eq!(carry(1_900, 500), (Edge::Right, false));
    }

    #[test]
    fn the_strip_that_opens_the_rail_stays_clear_of_the_taskbar() {
        let screen = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let work = Rect {
            height: 1040,
            ..screen
        };
        for (edge, strip) in [
            (Edge::Right, None),
            (Edge::Top, Some([0, 2])),
            (Edge::Bottom, Some([1_032, 8])),
        ] {
            let dock = Geometry::new(work, edge, 96, true, &THREE, None);
            let wake = dock.beside_bar(work, screen).edge_wake;
            match strip {
                Some(strip) => assert_eq!([wake.y, wake.height], strip),
                None => assert_eq!(wake, dock.edge_wake),
            }
        }
    }

    #[test]
    fn each_rail_keeps_its_edge_when_the_card_opens() {
        let work = Rect {
            x: -1920,
            y: -200,
            width: 1920,
            height: 1040,
        };
        for edge in [Edge::Left, Edge::Right] {
            let small = Geometry::new(work, edge, 144, true, &THREE, None);
            let big = Geometry::new(work, edge, 144, false, &THREE, Some(130));
            assert_eq!(small.window.width, 9);
            assert_eq!(big.rail.width, 96);
            assert_eq!(big.card.unwrap().width, 420);
            assert_eq!(small.window.height, 108);
            let middle = |dock: Geometry| 2 * (dock.window.y + dock.rail.y) + dock.rail.height;
            assert!((middle(small) - middle(big)).abs() <= 1);
            let x = if edge == Edge::Left {
                work.x
            } else {
                work.x + work.width - 1
            };
            assert!(small.window.contains(x, small.window.y));
            assert!(big.edge_wake.contains(x, big.window.y));
            assert!(big.rail_item(x, big.window.y).is_none());
            let center = big.window.x + big.rail.x + big.rail.width / 2;
            // The curved ends belong to no cell.
            assert_eq!(big.rail_item(center, big.window.y + big.rail.y), None);
            for index in 0..3 {
                let y = big.window.y + big.rail_row(index).start;
                assert_eq!(big.rail_item(center, y), Some(index));
            }
            assert!(big.window.x >= work.x);
            assert!(big.window.x + big.window.width <= work.x + work.width);
        }
    }

    #[test]
    fn a_card_fits_the_screen_without_moving_the_rail() {
        for (width, height) in [(1920, 1040), (1366, 728), (2560, 1392), (1024, 480)] {
            let work = Rect {
                x: -width,
                y: -40,
                width,
                height,
            };
            for edge in [Edge::Left, Edge::Right] {
                for dpi in [96, 120, 144, 168, 192, 216, 240, 288] {
                    let rail = Geometry::new(work, edge, dpi, false, &THREE, None);
                    for tall in (0..=MOST).step_by(20) {
                        let dock = Geometry::new(work, edge, dpi, false, &THREE, Some(tall));
                        let case = (width, height, edge, dpi, tall);
                        let card = dock.card.unwrap();
                        assert_eq!(card.height, dock.window.height, "{case:?}");
                        assert!(dock.window.y >= work.y, "{case:?}");
                        assert!(
                            dock.window.y + dock.window.height <= work.y + work.height,
                            "{case:?}"
                        );
                        assert_eq!(dock.window.y + dock.rail.y, rail.window.y, "{case:?}");
                        assert_eq!(dock.rail.height, rail.rail.height, "{case:?}");
                        if dock.window.height < work.height {
                            assert!(dock.card_room() >= tall - 1, "{case:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn short_work_area_keeps_the_dock_inside_the_display() {
        let work = Rect {
            x: 80,
            y: -40,
            width: 60,
            height: 120,
        };
        let dock = Geometry::new(work, Edge::Right, 96, false, &THREE, Some(130));
        assert_eq!((dock.window.x, dock.window.width), (work.x, work.width));
        assert!(dock.window.y >= work.y && dock.window.height <= work.height);
        assert!(dock.card.is_none());
    }

    #[test]
    fn an_opened_history_leaves_the_lines_above_it_in_place() {
        let work = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        };
        let (shut, open) = (90, 220);
        for row in 0..3 {
            let dock = Geometry::new(work, Edge::Left, 120, false, &THREE, Some(open));
            let [shut, open] = [shut, open].map(|tall| dock.beside(row, tall));
            let [card, taller] = [shut, open].map(|dock| dock.card.unwrap());
            assert_eq!(card.y, taller.y);
            assert!(card.height < taller.height);
            let [x, y] = open.card_point(taller.x + px(24, 120), taller.y + px(112, 120));
            assert_eq!([x, y], [10.0, 100.0]);
            let below = card.y + card.height + 4;
            assert!(open.beside_card(0, below) && !shut.beside_card(0, below));
        }
    }

    #[test]
    fn hit_testing_respects_the_painted_row_boundaries_at_125_percent() {
        let work = Rect {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1040,
        };
        let dock = Geometry::new(work, Edge::Left, 120, false, &THREE, Some(130));
        assert_eq!(dock.rail.height, px(rail_length(&THREE, Edge::Left), 120));
        assert_eq!(dock.rail_row(1).start, dock.rail.y + px(90, 120));
        let center = dock.window.x + dock.rail.width / 2;
        for index in 0..3 {
            let row = dock.rail_row(index);
            for y in [row.start, row.end - 1] {
                assert_eq!(dock.rail_item(center, dock.window.y + y), Some(index));
            }
        }
    }
}
#[test]
fn only_the_collapsed_handle_grows_and_its_wake_area_stays_still() {
    let work = Rect {
        x: -1200,
        y: 10,
        width: 1200,
        height: 900,
    };
    for dpi in [96, 120, 192] {
        for edge in Edge::ALL {
            let closed = Geometry::new(work, edge, dpi, true, &[true, true], None);
            let grown = closed.grown(work, 1.0);
            let size = |dock: Geometry| {
                let window = dock.turned().window;
                (window.width, window.height)
            };
            assert_eq!(size(closed), (px(6, dpi), px(72, dpi)));
            assert_eq!(size(grown), (px(8, dpi), px(80, dpi)));
            assert_eq!(grown.resting_handle, closed.window);
            assert_eq!(grown.near_wake, closed.near_wake);
            assert_eq!(grown.approach, closed.approach);
            let middle = (
                grown.window.x + grown.window.width / 2,
                grown.window.y + grown.window.height / 2,
            );
            let away = px(40, dpi);
            let far = match edge {
                Edge::Left => (work.x + away, middle.1),
                Edge::Right => (work.x + work.width - away, middle.1),
                Edge::Top => (middle.0, work.y + away),
                Edge::Bottom => (middle.0, work.y + work.height - away),
            };
            assert!(grown.approach.contains(far.0, far.1));
            assert!(!grown.near_wake.contains(far.0, far.1));
            assert_eq!(grown.grown(work, 0.0), closed);
            let open = Geometry::new(work, edge, dpi, false, &[true, true], None);
            assert_eq!(open.grown(work, 1.0), open);
        }
    }
}
