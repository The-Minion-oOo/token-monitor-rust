pub(super) use crate::edge_geometry::Edge;
use crate::windows::surface::{Rect, px};
use serde::{Deserialize, Serialize};
use std::ops::Range;

pub(super) const RAIL_HEIGHT: i32 = 174;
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

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Usage => "Today",
            Self::Sessions => "Sessions",
            Self::Limits => "Quota",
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
    pub window: Rect,
    pub rail: Rect,
    pub card: Option<Rect>,
    pub edge_wake: Rect,
    pub near_wake: Rect,
    hit_margin: i32,
    pub scales: Scales,
    line: i32,
}

impl Geometry {
    /// `card_rows` counts the readouts below the title of an open card.
    pub fn new(
        work: Rect,
        edge: Edge,
        scales: impl Into<Scales>,
        collapsed: bool,
        card_rows: Option<usize>,
    ) -> Self {
        let scales = scales.into();
        let Scales { dpi, rail, card } = scales;
        let rail_height = px(RAIL_HEIGHT, rail).min(work.height);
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
            line: px(CARD_LINE, card).min((window_height - padding) / lines),
        }
    }

    /// The title is row 0 and the readouts follow it.
    pub fn card_row(self, index: usize) -> Range<i32> {
        let top = px(CARD_TOP, self.scales.card) + self.line * index as i32;
        top..top + self.line
    }

    pub fn card_hint(self) -> Range<i32> {
        let bottom = self.window.height;
        bottom - px(CARD_HINT, self.scales.card)..bottom - px(5, self.scales.card)
    }

    pub fn rail_item(self, screen_x: i32, screen_y: i32, order: [Card; 3]) -> Option<Card> {
        let (x, y) = (screen_x - self.window.x, screen_y - self.window.y);
        if !self.rail.contains(x, y)
            || x < self.rail.x + self.hit_margin
            || x >= self.rail.x + self.rail.width - self.hit_margin
        {
            return None;
        }
        order
            .into_iter()
            .enumerate()
            .find_map(|(index, card)| self.rail_row(index).contains(&y).then_some(card))
    }

    pub fn rail_row(self, index: usize) -> Range<i32> {
        let boundary = |index| self.rail.y + self.rail.height * index as i32 / 3;
        boundary(index)..boundary(index + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::super::MAX_CARD_ROWS;
    use super::*;

    #[test]
    fn each_saved_rail_order_hit_tests_the_painted_rows() {
        use Card::{Limits, Sessions, Usage};
        let orders = [
            [Usage, Sessions, Limits],
            [Usage, Limits, Sessions],
            [Sessions, Usage, Limits],
            [Sessions, Limits, Usage],
            [Limits, Usage, Sessions],
            [Limits, Sessions, Usage],
        ];
        let work = Rect {
            x: -1600,
            y: -60,
            width: 1600,
            height: 940,
        };
        for edge in [Edge::Left, Edge::Right] {
            for dpi in [96, 120, 144] {
                let dock = Geometry::new(work, edge, dpi, false, Some(4));
                let x = dock.window.x + dock.rail.x + dock.rail.width / 2;
                for order in orders {
                    for (index, card) in order.into_iter().enumerate() {
                        let row = dock.rail_row(index);
                        for y in [row.start, row.end - 1] {
                            assert_eq!(dock.rail_item(x, dock.window.y + y, order), Some(card));
                        }
                    }
                }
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
            let small = Geometry::new(work, edge, 144, true, None);
            let big = Geometry::new(work, edge, 144, false, Some(4));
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
            assert!(big.rail_item(x, big.window.y, Card::ALL).is_none());
            let center = big.window.x + big.rail.x + big.rail.width / 2;
            assert_eq!(
                big.rail_item(center, big.window.y, Card::ALL),
                Some(Card::Usage)
            );
            assert_eq!(
                big.rail_item(center, big.window.y + big.window.height - 1, Card::ALL),
                Some(Card::Limits)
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
                    let rail = Geometry::new(work, edge, dpi, false, None);
                    for rows in 0..=MAX_CARD_ROWS {
                        let dock = Geometry::new(work, edge, dpi, false, Some(rows));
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
        let dock = Geometry::new(work, Edge::Right, 96, false, Some(4));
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
        let dock = Geometry::new(work, Edge::Left, 120, false, Some(4));
        assert_eq!(dock.rail.height, 218);
        assert_eq!(dock.rail_row(1).start, 72);
        let center = dock.window.x + dock.rail.width / 2;
        for (index, card) in Card::ALL.into_iter().enumerate() {
            let row = dock.rail_row(index);
            for y in [row.start, row.end - 1] {
                assert_eq!(
                    dock.rail_item(center, dock.window.y + y, Card::ALL),
                    Some(card)
                );
            }
        }
    }
}
