use super::items::MAX_ITEMS;
pub(super) use crate::edge_geometry::Edge;
use crate::windows::surface::{Rect, px};
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// Where the rail curves into the screen edge, above and below its cells.
const SHOULDER: i32 = 28;
const PADDING: i32 = 4;
const GAP: i32 = 2;
/// A cell with a ring and one with text, then both on a rail that is too long.
const HEIGHTS: [[i32; 2]; 2] = [[70, 56], [54, 48]];
const CARD_GAP: i32 = 4;
const CARD_TAIL: i32 = 12;
const CARD_TOP: i32 = 12;
const CARD_LINE: i32 = 26;
const CARD_HINT: i32 = 29;
/// The lines an open history takes in a card.
pub(super) const HISTORY_LINES: usize = 5;

/// The cells of a rail: whether each one has a ring.
pub(super) fn rail_length(rings: &[bool]) -> i32 {
    length(rings, false)
}

fn length(rings: &[bool], compact: bool) -> i32 {
    let cells = rings.iter().map(|&ring| cell_height(ring, compact) + GAP);
    2 * (SHOULDER + PADDING) + cells.sum::<i32>().max(HEIGHTS[0][1] + GAP) - GAP
}

/// The free space above and below a rail at its ends.
fn margin(work: Rect, dpi: u32, rail: i32) -> i32 {
    px(8, dpi).min((work.height - rail) / 2)
}

/// Where a floating rail can start, and how far it can go from there.
fn across_travel(work: Rect, dpi: u32, rail: i32) -> (i32, i64) {
    let margin = px(8, dpi).min((work.width - rail) / 2);
    (margin, i64::from(work.width - rail - 2 * margin))
}

/// So many ten-thousandths of a length.
fn part(length: i64, of: u16) -> i32 {
    ((length * i64::from(of) + 5_000) / 10_000) as i32
}

fn cell_height(ring: bool, compact: bool) -> i32 {
    HEIGHTS[usize::from(compact)][usize::from(!ring)]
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

/// How far down the screen a dock starts, in ten-thousandths of the way it can go.
pub(super) const OFFSET: u16 = 3_000;

/// A dropped rail sticks to an edge that is no further away than this.
const SNAP: i32 = 24;

/// The edge a dock hangs on, and how far down.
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
    /// Where each row starts on the rail, and where the last one ends.
    tops: [i32; MAX_ITEMS + 1],
    /// The cells are smaller because the rail would not fit.
    pub compact: bool,
    pub collapsed: bool,
    pub shoulder: i32,
    /// How far the card points towards the rail.
    pub tail: i32,
    /// The height of a card with everything it can show.
    most: i32,
    line: i32,
}

impl Geometry {
    /// `card_rows` counts the lines below the title of an open card and `rings` has the
    /// cells the rail wants to show.
    pub fn new(
        work: Rect,
        place: impl Into<Place>,
        scales: impl Into<Scales>,
        collapsed: bool,
        rings: &[bool],
        card_rows: Option<usize>,
    ) -> Self {
        let Place {
            mut edge,
            offset,
            across,
        } = place.into();
        let floating = across.is_some();
        // Without an edge there is no handle to open it with.
        let collapsed = collapsed && !floating;
        let scales = scales.into();
        let Scales { dpi, rail, card } = scales;
        let fits = |points| px(points, rail) <= work.height;
        let compact = !fits(length(rings, false) + 16);
        let count = rings.len().clamp(1, MAX_ITEMS);
        // A rail that scrolls has equal rows, so it doesn't change its length.
        let equal = compact && !fits(length(rings, true) + 16);
        let row = HEIGHTS[1][0] + GAP;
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
                cell_height(ring, compact) + GAP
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
        } else {
            px(64, rail)
        }
        .min(work.width);
        let across = across.map(|across| {
            let (first, travel) = across_travel(work, dpi, rail_width);
            work.x + first + part(travel, across)
        });
        if let Some(x) = across {
            edge = if x + rail_width / 2 < work.x + work.width / 2 {
                Edge::Left
            } else {
                Edge::Right
            };
        }
        // Between the rail and the far side of the screen.
        let free = match (across, edge) {
            (Some(x), Edge::Left) => work.x + work.width - x - rail_width,
            (Some(x), Edge::Right) => x - work.x,
            (None, _) => work.width - rail_width,
        };
        let [tail, space] = [CARD_TAIL, CARD_TAIL + CARD_GAP].map(|points| px(points, card));
        let card_width = if card_rows.is_some() {
            px(280, card).min(free - space).max(0)
        } else {
            0
        };
        let space = if card_width > 0 { space } else { 0 };
        let width = rail_width + space + card_width;
        let (rail_x, card_x) = match edge {
            Edge::Left => (0, rail_width + space),
            Edge::Right => (card_width + space, 0),
        };
        let x = match (across, edge) {
            (Some(x), _) => x - rail_x,
            (None, Edge::Left) => work.x,
            (None, Edge::Right) => work.x + work.width - width,
        };
        let margin = margin(work, dpi, rail_height);
        let travel = i64::from(work.height - rail_height - 2 * margin);
        let top = work.y + margin + part(travel, offset);
        // A tall card extends the window. The rail keeps its place on the screen.
        let lines = card_rows.unwrap_or(0) as i32 + 1;
        let padding = px(CARD_TOP, card) + px(CARD_HINT, card);
        let most = padding + px(CARD_LINE, card) * lines;
        let window_height = if card_width > 0 {
            height.max(most).min(work.height)
        } else {
            height
        };
        let rail_top = top + (rail_height - height + 1) / 2;
        let window_top = rail_top
            .min(work.y + work.height - margin - window_height)
            .max(work.y);
        let wake = |width: i32, height: i32| {
            let width = width.min(work.width);
            let top = top + (rail_height - height + 1) / 2;
            let y = top.max(work.y);
            Rect {
                x: match edge {
                    Edge::Left => work.x,
                    Edge::Right => work.x + work.width - width,
                },
                y,
                width,
                height: ((top + height).min(work.y + work.height) - y).max(0),
            }
        };
        Self {
            edge,
            floating,
            window: Rect {
                x,
                y: window_top,
                width,
                height: window_height,
            },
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
                height: window_height,
            }),
            edge_wake: wake(px(2, dpi), rail_height),
            near_wake: wake(px(24, dpi), px(88, rail)),
            approach: wake(px(48, dpi), px(88, rail) + px(48, dpi)),
            resting_handle: Rect {
                x,
                y: window_top,
                width,
                height: window_height,
            },
            hit_margin: px(4, rail).min(rail_width / 4),
            scales,
            rows,
            tops,
            compact,
            collapsed,
            shoulder: px(SHOULDER, rail),
            tail,
            most,
            line: px(CARD_LINE, card).min((window_height - padding) / lines),
        }
    }

    /// The handle stays centred on the rail and against the same physical edge.
    pub fn grown(mut self, work: Rect, growth: f64) -> Self {
        if !self.collapsed {
            return self;
        }
        let scaled = |rest: i32, change: i32| {
            let dips = f64::from(rest) + f64::from(change) * growth;
            let quarter = (dips * 4.0).round() / 4.0;
            (quarter * f64::from(self.scales.rail) / 96.0).round() as i32
        };
        let width = scaled(6, 2).max(px(5, self.scales.dpi)).min(work.width);
        let height = scaled(72, 8).min(self.edge_wake.height);
        let x = match self.edge {
            Edge::Left => work.x,
            Edge::Right => work.x + work.width - width,
        };
        let y = (self.edge_wake.y + (self.edge_wake.height - height + 1) / 2)
            .min(work.y + work.height - height)
            .max(work.y);
        self.window = Rect {
            x,
            y,
            width,
            height,
        };
        self.rail = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        self
    }

    /// The place of this open rail after a drop. `grab` is how far from its corner the pointer
    /// holds it. Close to an edge it hangs on that, and anywhere else it floats.
    pub fn dropped(self, work: Rect, (x, y): (i32, i32), grab: (i32, i32)) -> Place {
        let margin = margin(work, self.scales.dpi, self.rail.height);
        let travel = i64::from(work.height - self.rail.height - 2 * margin);
        let down = i64::from(y - grab.1 - work.y - margin).clamp(0, travel.max(0));
        let left = x - grab.0 - work.x;
        let right = work.width - self.rail.width - left;
        let snap = px(SNAP, self.scales.dpi);
        let (first, across) = across_travel(work, self.scales.dpi, self.rail.width);
        let floats = left > snap && right > snap && across > 0;
        Place {
            across: floats.then(|| {
                let at = i64::from(left - first).clamp(0, across);
                ((at * 10_000 + across / 2) / across) as u16
            }),
            edge: if x < work.x + work.width / 2 {
                Edge::Left
            } else {
                Edge::Right
            },
            offset: if travel > 0 {
                ((down * 10_000 + travel / 2) / travel) as u16
            } else {
                OFFSET
            },
        }
    }

    /// Leaves the card only as tall as the lines it shows now, beside its row. The place
    /// comes from the most it can show, so an opened history doesn't move the lines above.
    pub fn beside(mut self, row: usize, card_rows: usize) -> Self {
        let row = self.rail_row(row);
        let scale = |points| px(points, self.scales.card);
        let lines = self.line * (card_rows as i32 + 1);
        let height = scale(CARD_TOP) + lines + scale(CARD_HINT);
        let Some(card) = &mut self.card else {
            return self;
        };
        let most = self.most.min(card.height);
        let lowest = self.window.height - most;
        card.y = ((row.start + row.end - most) / 2).clamp(0, lowest.max(0));
        card.height = height.min(card.height);
        self
    }

    /// The title is row 0 and the readouts follow it.
    pub fn card_row(self, index: usize) -> Range<i32> {
        let start = self.card.map_or(0, |card| card.y);
        let top = start + px(CARD_TOP, self.scales.card) + self.line * index as i32;
        top..top + self.line
    }

    pub fn card_hint(self) -> Range<i32> {
        let bottom = self
            .card
            .map_or(self.window.height, |card| card.y + card.height);
        bottom - px(CARD_HINT, self.scales.card)..bottom - px(5, self.scales.card)
    }

    /// The row under the pointer.
    pub fn rail_item(self, screen_x: i32, screen_y: i32) -> Option<usize> {
        let (x, y) = (screen_x - self.window.x, screen_y - self.window.y);
        if !self.rail.contains(x, y)
            || x < self.rail.x + self.hit_margin
            || x >= self.rail.x + self.rail.width - self.hit_margin
        {
            return None;
        }
        (0..self.rows).find(|&index| self.rail_row(index).contains(&y))
    }

    pub fn rail_row(self, index: usize) -> Range<i32> {
        self.rail.y + self.tops[index]..self.rail.y + self.tops[index + 1]
    }

    /// Whether this height is level with the open card, so the way to it stays open.
    pub fn beside_card(self, y: i32) -> bool {
        self.card
            .is_some_and(|card| (card.y..card.y + card.height).contains(&y))
    }

    /// The line of the open card under the pointer. The title is line 0.
    pub fn card_line(self, y: i32) -> Option<usize> {
        let line = (y - self.card_row(0).start).div_euclid(self.line.max(1));
        usize::try_from(line).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::super::items::MAX_CARD_ROWS;
    use super::*;

    const THREE: [bool; 3] = [false, false, true];

    #[test]
    fn every_rail_length_hit_tests_its_painted_rows_from_100_to_300_percent() {
        let work = Rect {
            x: -1600,
            y: -60,
            width: 1600,
            height: 940,
        };
        for edge in [Edge::Left, Edge::Right] {
            for dpi in [96, 120, 144, 192, 240, 288] {
                for items in 0..=super::super::items::MAX_ITEMS {
                    let rings: Vec<_> = (0..items).map(|index| index % 2 == 0).collect();
                    let dock = Geometry::new(work, edge, dpi, false, &rings, Some(4));
                    let case = (edge, dpi, items);
                    assert!(dock.rows <= items.max(1), "{case:?}");
                    assert!(dock.rail.height <= work.height, "{case:?}");
                    assert!(dock.window.y >= work.y, "{case:?}");
                    let x = dock.window.x + dock.rail.x + dock.rail.width / 2;
                    let margin = px(SHOULDER + PADDING, dpi);
                    let mut end = dock.rail.y + margin;
                    for index in 0..dock.rows {
                        let row = dock.rail_row(index);
                        assert_eq!(row.start, end, "{case:?}");
                        end = row.end;
                        for y in [row.start, row.end - 1] {
                            assert_eq!(dock.rail_item(x, dock.window.y + y), Some(index));
                        }
                        assert!(row.len() as i32 >= px(HEIGHTS[1][1], dpi) - 1, "{case:?}");
                    }
                    assert_eq!(end + margin, dock.rail.y + dock.rail.height, "{case:?}");
                }
                for (row, lines) in [(0, 2), (4, 1), (4, MAX_CARD_ROWS)] {
                    let dock = Geometry::new(work, edge, dpi, false, &[true; 5], Some(lines));
                    let row = row.min(dock.rows - 1);
                    let dock = dock.beside(row, lines);
                    let card = dock.card.unwrap();
                    assert!(card.y >= 0 && card.y + card.height <= dock.window.height);
                    let row = dock.rail_row(row);
                    assert!(card.y < row.end && card.y + card.height > row.start);
                    assert!(dock.card_row(lines).end <= dock.card_hint().start);
                }
                let tall = Geometry::new(work, edge, dpi, false, &[true; 24], None);
                assert!(tall.compact && tall.rows < 24, "{edge:?} {dpi}");
                assert!(tall.rail.height + px(74, dpi) > work.height);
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
        for dpi in [96, 144] {
            let rail = |place: Place, rows| Geometry::new(work, place, dpi, true, &THREE, rows);
            let open = Geometry::new(work, Edge::Left, dpi, false, &THREE, None);
            let drop = |left: i32| open.dropped(work, (work.x + left + 10, 200), (10, 40));
            let snap = px(24, dpi);
            let far = work.width - open.rail.width;
            assert_eq!([drop(snap).across, drop(far - snap).across], [None; 2]);
            for left in [snap + 1, 400, 1_200, far - snap - 1] {
                let place = drop(left);
                assert!(place.across.is_some());
                let shut = rail(place, None);
                assert!(shut.floating && !shut.collapsed);
                assert!((shut.window.x - work.x - left).abs() <= 1, "{left}");
                let dock = rail(place, Some(4));
                let card = dock.card.unwrap();
                assert_eq!(card.width, px(280, dpi));
                assert_eq!(dock.window.x + dock.rail.x, shut.window.x);
                assert!(dock.window.x >= work.x);
                assert!(dock.window.x + dock.window.width <= work.x + work.width);
                assert_eq!(dock.edge == Edge::Left, left < work.width / 2);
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
            let big = Geometry::new(work, edge, 144, false, &THREE, Some(4));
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
    fn every_card_row_fits_above_the_hint_without_moving_the_rail() {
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
                    for rows in 0..=MAX_CARD_ROWS {
                        let dock = Geometry::new(work, edge, dpi, false, &THREE, Some(rows));
                        let case = (width, height, edge, dpi, rows);
                        let mut end = 0;
                        for index in 0..=rows {
                            let row = dock.card_row(index);
                            assert!(row.start >= end && !row.is_empty(), "{case:?}");
                            end = row.end;
                        }
                        let hint = dock.card_hint();
                        assert!(end <= hint.start && !hint.is_empty(), "{case:?}");
                        let card = dock.card.unwrap();
                        assert!(hint.end <= card.height, "{case:?}");
                        assert_eq!(card.height, dock.window.height, "{case:?}");

                        assert!(dock.window.y >= work.y, "{case:?}");
                        assert!(
                            dock.window.y + dock.window.height <= work.y + work.height,
                            "{case:?}"
                        );
                        assert_eq!(dock.window.y + dock.rail.y, rail.window.y, "{case:?}");
                        assert_eq!(dock.rail.height, rail.rail.height, "{case:?}");
                        if dock.window.height < work.height {
                            assert_eq!(dock.card_row(0).len(), px(26, dpi) as usize, "{case:?}");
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
        let dock = Geometry::new(work, Edge::Right, 96, false, &THREE, Some(4));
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
        let (shut, open) = (3, 3 + HISTORY_LINES);
        for row in 0..3 {
            let dock = Geometry::new(work, Edge::Left, 120, false, &THREE, Some(open));
            let [shut, open] = [shut, open].map(|rows| dock.beside(row, rows));
            assert_eq!(shut.card_row(3), open.card_row(3));
            assert!(shut.card.unwrap().height < open.card.unwrap().height);
            let y = open.card_row(5).start;
            assert_eq!(open.card_line(y), Some(5));
            assert_eq!(open.card_line(open.card_row(0).start - 1), None);
            assert!(open.beside_card(y) && !shut.beside_card(shut.card_hint().end + 40));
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
        let dock = Geometry::new(work, Edge::Left, 120, false, &THREE, Some(4));
        assert_eq!(dock.rail.height, px(rail_length(&THREE), 120));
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
        for edge in [Edge::Left, Edge::Right] {
            let closed = Geometry::new(work, edge, dpi, true, &[true, true], None);
            let grown = closed.grown(work, 1.0);
            assert_eq!(
                (closed.window.width, closed.window.height),
                (px(6, dpi), px(72, dpi))
            );
            assert_eq!(
                (grown.window.width, grown.window.height),
                (px(8, dpi), px(80, dpi))
            );
            assert_eq!(grown.resting_handle, closed.window);
            assert_eq!(grown.near_wake, closed.near_wake);
            assert_eq!(grown.approach, closed.approach);
            let far = if edge == Edge::Left {
                work.x + px(40, dpi)
            } else {
                work.x + work.width - px(40, dpi)
            };
            assert!(
                grown
                    .approach
                    .contains(far, grown.window.y + grown.window.height / 2)
            );
            assert!(
                !grown
                    .near_wake
                    .contains(far, grown.window.y + grown.window.height / 2)
            );
            assert_eq!(grown.grown(work, 0.0), closed);
            let open = Geometry::new(work, edge, dpi, false, &[true, true], None);
            assert_eq!(open.grown(work, 1.0), open);
        }
    }
}
