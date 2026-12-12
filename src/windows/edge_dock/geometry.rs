use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Edge {
    Left,
    #[default]
    Right,
}

impl Edge {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Card {
    Usage,
    Sessions,
    Limits,
}

impl Card {
    pub const ALL: [Self; 3] = [Self::Usage, Self::Sessions, Self::Limits];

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
}

pub(super) fn px(points: i32, dpi: u32) -> i32 {
    (points * dpi as i32 + 48) / 96
}

impl Geometry {
    pub fn new(work: Rect, edge: Edge, dpi: u32, auto_hide: bool, opened: bool) -> Self {
        let height = px(174, dpi).min(work.height);
        let rail_width = px(if auto_hide && !opened { 6 } else { 74 }, dpi).min(work.width);
        let card_width = if opened {
            px(276, dpi).min(work.width - rail_width)
        } else {
            0
        };
        let width = rail_width + card_width;
        let (x, rail_x, card_x) = match edge {
            Edge::Left => (work.x, 0, rail_width),
            Edge::Right => (work.x + work.width - width, card_width, 0),
        };
        Self {
            window: Rect {
                x,
                y: work.y + (work.height - height) / 2,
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
        }
    }

    pub fn rail_item(self, screen_x: i32, screen_y: i32) -> Option<Card> {
        let (x, y) = (screen_x - self.window.x, screen_y - self.window.y);
        if !self.rail.contains(x, y) {
            return None;
        }
        Card::ALL
            .get(((y - self.rail.y) * 3 / self.rail.height) as usize)
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let big = Geometry::new(work, edge, 144, true, true);
            assert_eq!(small.window.width, 9);
            assert_eq!(small.window.y, big.window.y);
            let x = if edge == Edge::Left {
                work.x
            } else {
                work.x + work.width - 1
            };
            for geometry in [small, big] {
                assert_eq!(geometry.rail_item(x, geometry.window.y), Some(Card::Usage));
                assert_eq!(
                    geometry.rail_item(x, geometry.window.y + geometry.window.height - 1),
                    Some(Card::Limits)
                );
            }
            assert!(big.window.x >= work.x);
            assert!(big.window.x + big.window.width <= work.x + work.width);
        }
    }
}
