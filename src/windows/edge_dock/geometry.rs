pub(super) use crate::edge_geometry::Edge;
use crate::windows::surface::{Rect, px};
use serde::{Deserialize, Serialize};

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Geometry {
    pub window: Rect,
    pub rail: Rect,
    pub card: Option<Rect>,
    pub edge_wake: Rect,
    pub near_wake: Rect,
    hit_margin: i32,
}

impl Geometry {
    pub fn new(work: Rect, edge: Edge, dpi: u32, collapsed: bool, opened: bool) -> Self {
        let rail_height = px(174, dpi).min(work.height);
        let height = if collapsed {
            px(72, dpi).min(rail_height)
        } else {
            rail_height
        };
        let rail_width = px(if collapsed { 6 } else { 64 }, dpi).min(work.width);
        let card_width = if opened {
            px(280, dpi).min(work.width - rail_width)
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
                y: top + (rail_height - height + 1) / 2,
                width,
                height,
            },
            rail: Rect {
                x: rail_x,
                y: 0,
                width: rail_width,
                height,
            },
            card: (card_width > 0).then_some(Rect {
                x: card_x,
                y: 0,
                width: card_width,
                height,
            }),
            edge_wake: wake(px(2, dpi), rail_height),
            near_wake: wake(px(24, dpi), px(88, dpi).min(rail_height)),
            hit_margin: px(4, dpi).min(rail_width / 4),
        }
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

    pub fn rail_row(self, index: usize) -> std::ops::Range<i32> {
        let boundary = |index| self.rail.y + self.rail.height * index as i32 / 3;
        boundary(index)..boundary(index + 1)
    }
}

#[cfg(test)]
mod tests {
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
                let dock = Geometry::new(work, edge, dpi, false, true);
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
            let small = Geometry::new(work, edge, 144, true, false);
            let big = Geometry::new(work, edge, 144, false, true);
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
    fn short_work_area_keeps_the_dock_inside_the_display() {
        let work = Rect {
            x: 80,
            y: -40,
            width: 60,
            height: 120,
        };
        let dock = Geometry::new(work, Edge::Right, 96, false, true);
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
        let dock = Geometry::new(work, Edge::Left, 120, false, true);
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
