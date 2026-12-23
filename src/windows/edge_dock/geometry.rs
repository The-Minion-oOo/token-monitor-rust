pub(super) use crate::edge_geometry::Edge;
use crate::windows::surface::{Rect, px};
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// Three rows. A longer rail shrinks them, then scrolls.
pub(super) const RAIL_HEIGHT: i32 = 3 * ROW_HEIGHT;
const ROW_HEIGHT: i32 = 58;
const SMALLEST_ROW: i32 = 46;
const CARD_TOP: i32 = 12;
const CARD_LINE: i32 = 26;
const CARD_HINT: i32 = 29;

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
    pub window: Rect,
    pub rail: Rect,
    pub card: Option<Rect>,
    pub edge_wake: Rect,
    pub near_wake: Rect,
    hit_margin: i32,
    pub scales: Scales,
    /// Rows on the screen. The rest of the items need scrolling.
    pub rows: usize,
    line: i32,
}

impl Geometry {
    /// `card_rows` counts the readouts below the title of an open card and
    /// `items` the rows the rail wants to show.
    pub fn new(
        work: Rect,
        edge: Edge,
        scales: impl Into<Scales>,
        collapsed: bool,
        items: usize,
        card_rows: Option<usize>,
    ) -> Self {
        let scales = scales.into();
        let Scales { dpi, rail, card } = scales;
        let wanted = items.max(1);
        let fitting = (work.height / px(SMALLEST_ROW, rail).max(1)).max(3) as usize;
        let rows = if px(ROW_HEIGHT * wanted as i32, rail) <= work.height {
            wanted
        } else {
            wanted.min(fitting)
        };
        let rail_height = px(ROW_HEIGHT * rows as i32, rail).min(work.height);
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
        let card_width = if card_rows.is_some() {
            px(280, card).min(work.width - rail_width)
        } else {
            0
        };
        let width = rail_width + card_width;
        let (x, rail_x, card_x) = match edge {
            Edge::Left => (work.x, 0, rail_width),
            Edge::Right => (work.x + work.width - width, card_width, 0),
        };
        let margin = px(8, dpi).min((work.height - rail_height) / 2);
        let travel = i64::from(work.height - rail_height - 2 * margin);
        let top = work.y + margin + ((travel * 3 + 5) / 10) as i32;
        // A tall card extends the window. The rail keeps its place on the screen.
        let lines = card_rows.unwrap_or(0) as i32 + 1;
        let padding = px(CARD_TOP, card) + px(CARD_HINT, card);
        let window_height = if card_width > 0 {
            height
                .max(padding + px(CARD_LINE, card) * lines)
                .min(work.height)
        } else {
            height
        };
        let rail_top = top + (rail_height - height + 1) / 2;
        let window_top = rail_top
            .min(work.y + work.height - margin - window_height)
            .max(work.y);
        let wake = |width: i32, height: i32| {
            let width = width.min(work.width);
            Rect {
                x: match edge {
                    Edge::Left => work.x,
                    Edge::Right => work.x + work.width - width,
                },
                y: top + (rail_height - height + 1) / 2,
                width,
                height,
            }
        };
        Self {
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
            near_wake: wake(px(24, dpi), px(88, dpi).min(rail_height)),
            hit_margin: px(4, rail).min(rail_width / 4),
            scales,
            rows,
            line: px(CARD_LINE, card).min((window_height - padding) / lines),
        }
    }

    pub fn full_card(self) -> bool {
        self.card
            .is_none_or(|card| card.height == self.window.height)
    }

    /// Beside a rail longer than three rows, the card is only as tall as its
    /// readouts and sits next to its own row.
    pub fn beside(mut self, row: usize, card_rows: usize) -> Self {
        let Some(card) = &mut self.card else {
            return self;
        };
        let scale = |points| px(points, self.scales.card);
        let lines = scale(CARD_TOP) + self.line * (card_rows as i32 + 1) + scale(CARD_HINT);
        let least = px(RAIL_HEIGHT, self.scales.rail);
        if self.rows > 3 && lines.max(least) < card.height {
            card.height = lines.max(least);
            let middle =
                self.rail.y + self.rail.height * (2 * row as i32 + 1) / (2 * self.rows as i32);
            card.y = (middle - card.height / 2).clamp(0, self.window.height - card.height);
        }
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
        let boundary = |index| self.rail.y + self.rail.height * index as i32 / self.rows as i32;
        boundary(index)..boundary(index + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::super::items::MAX_CARD_ROWS;
    use super::*;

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
                    let dock = Geometry::new(work, edge, dpi, false, items, Some(4));
                    let case = (edge, dpi, items);
                    assert!(dock.rows <= items.max(1), "{case:?}");
                    assert!(dock.rail.height <= work.height, "{case:?}");
                    assert!(dock.window.y >= work.y, "{case:?}");
                    let x = dock.window.x + dock.rail.x + dock.rail.width / 2;
                    let mut end = dock.rail.y;
                    for index in 0..dock.rows {
                        let row = dock.rail_row(index);
                        assert_eq!(row.start, end, "{case:?}");
                        end = row.end;
                        for y in [row.start, row.end - 1] {
                            assert_eq!(dock.rail_item(x, dock.window.y + y), Some(index));
                        }
                        assert!(row.len() as i32 >= px(SMALLEST_ROW, dpi) - 1, "{case:?}");
                    }
                    assert_eq!(end, dock.rail.y + dock.rail.height, "{case:?}");
                }
                for (row, lines) in [(0, 2), (4, 1), (4, MAX_CARD_ROWS)] {
                    let dock = Geometry::new(work, edge, dpi, false, 5, Some(lines));
                    let dock = dock.beside(row, lines);
                    let card = dock.card.unwrap();
                    assert!(card.y >= 0 && card.y + card.height <= dock.window.height);
                    let row = dock.rail_row(row);
                    assert!(card.y < row.end && card.y + card.height > row.start);
                    assert!(dock.card_row(lines).end <= dock.card_hint().start);
                }
                let tall = Geometry::new(work, edge, dpi, false, 24, None);
                assert_eq!(tall.rows, (940 / px(46, dpi)).min(24) as usize);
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
            let small = Geometry::new(work, edge, 144, true, 3, None);
            let big = Geometry::new(work, edge, 144, false, 3, Some(4));
            assert_eq!(small.window.width, 9);
            assert_eq!(big.rail.width, 96);
            assert_eq!(big.card.unwrap().width, 420);
            assert_eq!(small.window.height, 108);
            assert_eq!(big.window.y, 39);
            assert_eq!(small.window.y, 116);
            let x = if edge == Edge::Left {
                work.x
            } else {
                work.x + work.width - 1
            };
            assert!(small.window.contains(x, small.window.y));
            assert!(big.edge_wake.contains(x, big.window.y));
            assert!(big.rail_item(x, big.window.y).is_none());
            let center = big.window.x + big.rail.x + big.rail.width / 2;
            assert_eq!(big.rail_item(center, big.window.y), Some(0));
            assert_eq!(
                big.rail_item(center, big.window.y + big.window.height - 1),
                Some(2)
            );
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
                    let rail = Geometry::new(work, edge, dpi, false, 3, None);
                    for rows in 0..=MAX_CARD_ROWS {
                        let dock = Geometry::new(work, edge, dpi, false, 3, Some(rows));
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
                        if rows <= 4 && rail.rail.height == px(174, dpi) {
                            assert_eq!(dock.window.height, rail.window.height, "{case:?}");
                        }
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
        let dock = Geometry::new(work, Edge::Right, 96, false, 3, Some(4));
        assert_eq!(dock.window, work);
        assert!(dock.card.is_none());
    }

    #[test]
    fn hit_testing_respects_the_painted_row_boundaries_at_125_percent() {
        let work = Rect {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1040,
        };
        let dock = Geometry::new(work, Edge::Left, 120, false, 3, Some(4));
        assert_eq!(dock.rail.height, 218);
        assert_eq!(dock.rail_row(1).start, 72);
        let center = dock.window.x + dock.rail.width / 2;
        for index in 0..3 {
            let row = dock.rail_row(index);
            for y in [row.start, row.end - 1] {
                assert_eq!(dock.rail_item(center, dock.window.y + y), Some(index));
            }
        }
    }
}
