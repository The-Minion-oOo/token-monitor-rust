//! Where the parts of an open card stand, in points from the top of its contents.

use super::cards::{Kind, Line};
use super::items::Cell;

/// The room around the contents.
pub(super) const TOP: i32 = 12;
pub(super) const SIDE: i32 = 14;
pub(super) const BOTTOM: i32 = 10;
/// Taller contents scroll.
pub(super) const MOST: i32 = 520;
/// An open history, and the room above it.
const HISTORY: [f32; 2] = [118.0, 12.0];
/// The room above and below a line between two parts.
const RULE: f32 = 10.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Head {
    /// A caption, and a note at the end.
    Plain,
    /// The switch between tools and models at the end.
    Switch,
    /// The logo and the name of a provider, and its plan.
    Provider,
    /// The mark and the name of a part of the computer.
    System,
}

impl Head {
    pub(super) fn of(cell: &Cell) -> Self {
        match (cell.provider, cell.models.is_empty()) {
            _ if cell.system.is_some() => Self::System,
            (Some(_), _) => Self::Provider,
            (None, false) => Self::Switch,
            (None, true) => Self::Plain,
        }
    }

    pub(super) fn height(self) -> f32 {
        match self {
            Self::Plain => 13.0,
            Self::Switch => 24.0,
            Self::Provider => 14.0,
            Self::System => 18.0,
        }
    }
}

/// The part of the width that a row takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Side {
    Whole,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Spot {
    pub(super) top: f32,
    pub(super) height: f32,
    pub(super) side: Side,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Stack {
    pub(super) head: Head,
    /// One for each row.
    pub(super) spots: Vec<Spot>,
    pub(super) rules: Vec<f32>,
    /// The top and the height of the open history.
    pub(super) history: Option<[f32; 2]>,
    pub(super) height: f32,
    /// The size of the text, which the heights follow.
    pub(super) zoom: f32,
}

fn height(line: &Line) -> f32 {
    match line.kind {
        Kind::Rate => 52.0,
        Kind::Reading => 30.0,
        Kind::Plot => 92.0,
        Kind::Strip => 34.0,
        Kind::Task | Kind::Quiet => 15.0,
        Kind::Amounts => 27.0,
        Kind::Stats => 32.0,
        Kind::Bar => 5.0,
        Kind::Device => 20.0,
        Kind::Total if line.note.is_empty() => 31.5,
        Kind::Total => 50.7,
        Kind::Part => 25.2,
        Kind::Window if line.resets.is_none() => 23.0,
        Kind::Window => 39.0,
        Kind::Tile => 54.0,
        Kind::Section | Kind::Caption => 12.0,
        Kind::Below => 10.0,
        Kind::Plain => 13.0,
        Kind::Figure if line.meter.is_some() => 48.5,
        Kind::Figure => 31.5,
    }
}

/// The room between two rows, or between the head and the first one, and whether a line is in it.
fn gap(head: Head, above: Option<&Line>, line: &Line) -> (f32, bool) {
    let session = line.state.is_some();
    let Some(above) = above else {
        return match head {
            Head::Switch => (8.0, false),
            Head::Plain if line.kind == Kind::Figure => (8.0, false),
            Head::Provider if line.moment.is_some() => (2.0, false),
            Head::Plain if session => (2.0 * RULE, true),
            Head::System if line.kind == Kind::Device => (12.0, false),
            Head::System => (9.0, false),
            _ => (10.0, false),
        };
    };
    match (above.kind, line.kind) {
        (_, Kind::Section) => (2.0 * RULE, true),
        (_, Kind::Stats) => (18.0, true),
        (_, Kind::Strip) => (6.0, false),
        (Kind::Bar, _) => (10.0, false),
        (Kind::Amounts, Kind::Plot) | (Kind::Task | Kind::Quiet, _) => (9.0, false),
        (Kind::Stats, _) => (10.0, false),
        (Kind::Strip, _) => (12.0, false),
        (_, Kind::Below) => (2.0, false),
        (Kind::Total, _) | (Kind::Part, Kind::Part) => (12.0, false),
        (Kind::Rate, _) => (12.0, false),
        (_, Kind::Tile) | (_, Kind::Window) if above.kind != line.kind => (10.0, false),
        (Kind::Window, Kind::Window) => (9.0, false),
        (_, Kind::Caption) if line.mark.is_some() => (12.0, false),
        (Kind::Figure, _) => (10.0, false),
        _ => (8.0, false),
    }
}

/// Two short rows of a kind can stand side by side.
fn pairs(line: &Line) -> bool {
    matches!(line.kind, Kind::Window | Kind::Tile | Kind::Reading)
}

impl Stack {
    pub(super) fn new(head: Head, rows: &[&Line], open: Option<usize>, zoom: f32) -> Self {
        let mut top = head.height();
        let mut spots: Vec<Spot> = Vec::with_capacity(rows.len());
        let (mut rules, mut history) = (Vec::new(), None);
        for (index, line) in rows.iter().enumerate() {
            let above = index.checked_sub(1);
            let left = above.map(|above| spots[above]);
            if let Some(left) = left.filter(|spot| spot.side == Side::Left) {
                let side = Side::Right;
                let height = height(line);
                top = top.max(left.top + height);
                spots.push(Spot {
                    side,
                    height,
                    ..left
                });
            } else {
                let (gap, rule) = gap(head, above.map(|above| rows[above]), line);
                if rule {
                    rules.push((top + gap / 2.0) * zoom);
                }
                top += gap;
                let next = rows.get(index + 1);
                let pair = pairs(line) && next.is_some_and(|next| next.kind == line.kind);
                let height = height(line);
                spots.push(Spot {
                    top,
                    height,
                    side: if pair { Side::Left } else { Side::Whole },
                });
                top += height;
            }
            // A history opens below both windows of its line.
            let last = spots[index].side != Side::Left;
            let opens = open.is_some_and(|open| {
                open == index || (open + 1 == index && spots[index].side == Side::Right)
            });
            if last && opens {
                let [tall, above] = HISTORY;
                history = Some([(top + above) * zoom, tall * zoom]);
                top += above + tall;
            }
        }
        for spot in &mut spots {
            spot.top *= zoom;
            spot.height *= zoom;
        }
        Self {
            head,
            spots,
            rules,
            history,
            height: top * zoom,
            zoom,
        }
    }

    /// The contents in whole points.
    pub(super) fn tall(&self) -> i32 {
        self.height.ceil() as i32
    }

    /// The row at this height, in the right half of the card or not. The open history belongs
    /// to its row `open`.
    pub(super) fn row_at(&self, y: f32, right: bool, open: Option<usize>) -> Option<usize> {
        let inside = |[top, height]: [f32; 2]| (top - 4.0..top + height + 4.0).contains(&y);
        if self.history.is_some_and(inside) {
            return open;
        }
        self.spots.iter().position(|spot| {
            inside([spot.top, spot.height])
                && match spot.side {
                    Side::Whole => true,
                    Side::Left => !right,
                    Side::Right => right,
                }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: Kind) -> Line {
        Line {
            kind,
            ..Line::from("x".to_owned())
        }
    }

    #[test]
    fn windows_and_tiles_stand_in_pairs_and_a_history_opens_below_them() {
        let rows = [Kind::Window, Kind::Window, Kind::Window, Kind::Tile].map(line);
        let rows: Vec<_> = rows.iter().collect();
        let shut = Stack::new(Head::Provider, &rows, None, 1.0);
        let sides = shut.spots.iter().map(|spot| spot.side);
        let expected = [Side::Left, Side::Right, Side::Whole, Side::Whole];
        assert_eq!(sides.collect::<Vec<_>>(), expected);
        assert_eq!(shut.spots[0].top, shut.spots[1].top);
        for open in [0, 1] {
            let stack = Stack::new(Head::Provider, &rows, Some(open), 1.0);
            assert_eq!(stack.spots[..2], shut.spots[..2]);
            assert_eq!(stack.height - shut.height, 130.0);
            let [top, height] = stack.history.unwrap();
            assert_eq!(
                stack.row_at(top + height / 2.0, false, Some(open)),
                Some(open)
            );
            assert!(stack.spots[2].top > top + height);
        }
        let middle = shut.spots[0].top + 5.0;
        assert_eq!(shut.row_at(middle, false, None), Some(0));
        assert_eq!(shut.row_at(middle, true, None), Some(1));
    }
}
