//! Which displays have a dock, and where each one sits. Nothing here reads the screen.

use super::Layout;
use super::geometry::{Edge, OFFSET, Place};
use crate::windows::surface::{Display, Rect, select_display};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;

/// The display a dock belongs to, or `None` for the one dock that follows the chosen display.
pub(super) type Home = Option<String>;

#[derive(Clone, Copy, Debug)]
pub(super) struct Spot<'a> {
    pub display: &'a Display,
    pub place: Place,
}

/// What a drag leaves behind.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::windows) struct Moved {
    home: Home,
    /// The display it was dropped on, when that isn't the one it came from.
    display: Option<String>,
    place: Place,
}

impl Layout {
    /// The edge of a dock that was never dragged.
    pub(super) fn edge(&self) -> Edge {
        self.all_displays_edge
            .filter(|_| self.all_displays)
            .unwrap_or(self.edge)
    }

    /// Whether the single dock hangs on no edge.
    pub(super) fn floats(&self) -> bool {
        !self.all_displays && self.across.is_some()
    }

    /// The single dock and the docks on all displays each keep their own edge. A floating
    /// single dock hangs on it again.
    pub(super) fn set_edge(&mut self, edge: Edge) {
        if !self.all_displays {
            self.across = None;
        }
        if edge == self.edge() {
            return;
        }
        if self.all_displays {
            self.all_displays_edge = Some(edge);
        } else {
            self.edge = edge;
        }
    }

    /// The docks these displays need. `shown` stays while Windows reports no display at all.
    pub(super) fn homes(&self, displays: &[Display], shown: Vec<Home>) -> Vec<Home> {
        if !self.all_displays {
            return vec![None];
        }
        if displays.is_empty() {
            return shown;
        }
        displays
            .iter()
            .map(|display| Some(display.preferred_id().to_owned()))
            .collect()
    }

    /// Where a dock belongs now. A dock whose display is gone has no place.
    pub(super) fn spot<'a>(&self, displays: &'a [Display], home: Option<&str>) -> Option<Spot<'a>> {
        let Some(home) = home else {
            let display = select_display(displays, self.display.as_deref())?;
            let place = Place {
                edge: self.edge,
                offset: self.offset,
                across: self.across,
            };
            return Some(Spot { display, place });
        };
        let display = displays.iter().find(|display| display.matches(home))?;
        // Displays that show the same picture have several names and one dock.
        let saved = display.names().find_map(|name| self.places.get(name));
        let place = saved.copied().unwrap_or(self.edge().into());
        Some(Spot { display, place })
    }

    /// The change to save for a dock that was dropped here.
    pub(super) fn dropped(&self, displays: &[Display], home: &Home, spot: Spot) -> Moved {
        let from = self.spot(displays, home.as_deref());
        let name = spot.display.preferred_id();
        let same = from.is_some_and(|from| from.display.preferred_id() == name);
        Moved {
            home: home.clone(),
            display: (!same).then(|| name.to_owned()),
            place: spot.place,
        }
    }

    pub(super) fn apply(&mut self, moved: &Moved) {
        if let Some(home) = &moved.home {
            self.places.insert(home.clone(), moved.place);
            return;
        }
        self.edge = moved.place.edge;
        self.offset = moved.place.offset;
        self.across = moved.place.across;
        if moved.display.is_some() {
            self.display.clone_from(&moved.display);
        }
    }
}

/// The display under the pointer, or the nearest one when it is between two.
pub(super) fn nearest(displays: &[Display], x: i32, y: i32) -> Option<&Display> {
    let beyond = |at: i32, start: i32, length: i32| {
        let end = start + length - 1;
        i64::from((start - at).max(at - end).max(0))
    };
    displays.iter().min_by_key(|display| {
        let Rect {
            x: left,
            y: top,
            width,
            height,
        } = display.bounds;
        beyond(x, left, width).pow(2) + beyond(y, top, height).pow(2)
    })
}

/// Skips what this version can't read, so that one odd entry doesn't cost the others.
pub(super) fn read_places<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, Place>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let entries = value.as_object().into_iter().flatten();
    Ok(entries
        .filter(|(_, place)| place.is_object())
        .filter_map(|(name, place)| Some((name.clone(), Place::deserialize(place).ok()?)))
        .collect())
}

pub(super) fn read_offset<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u16, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let offset = value.as_u64().and_then(|value| u16::try_from(value).ok());
    Ok(offset.map_or(OFFSET, |offset| offset.min(10_000)))
}

pub(super) fn read_across<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u16>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let across = value.as_u64().and_then(|value| u16::try_from(value).ok());
    Ok(across.map(|across| across.min(10_000)))
}

#[cfg(test)]
mod tests {
    use super::super::geometry::{Geometry, Grab};
    use super::*;

    const LEFT: &str = r"\\?\DISPLAY#LEFT";
    const RIGHT: &str = r"\\?\DISPLAY#RIGHT";

    fn display(name: &str, ids: &[&str], primary: bool, x: i32, dpi: u32) -> Display {
        let bounds = Rect {
            x,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let work = Rect {
            height: 1040,
            ..bounds
        };
        Display::fixture(name, ids, primary, bounds, work, dpi)
    }

    fn two() -> Vec<Display> {
        vec![
            display("DISPLAY1", &[LEFT], true, 0, 96),
            display("DISPLAY2", &[RIGHT], false, 1920, 144),
        ]
    }

    fn everywhere() -> Layout {
        Layout {
            enabled: true,
            all_displays: true,
            ..Layout::default()
        }
    }

    fn place(edge: Edge, offset: u16) -> Place {
        Place {
            edge,
            offset,
            across: None,
        }
    }

    fn drag(layout: &mut Layout, displays: &[Display], home: Option<&str>, on: usize, to: Place) {
        let spot = Spot {
            display: &displays[on],
            place: to,
        };
        let moved = layout.dropped(displays, &home.map(str::to_owned), spot);
        layout.apply(&moved);
    }

    #[test]
    fn every_display_keeps_its_own_place_while_it_is_away() {
        let displays = two();
        let mut layout = everywhere();
        let both = vec![Some(LEFT.to_owned()), Some(RIGHT.to_owned())];
        assert_eq!(layout.homes(&displays, Vec::new()), both);
        drag(
            &mut layout,
            &displays,
            Some(RIGHT),
            1,
            place(Edge::Left, 9_000),
        );
        let at = |displays: &[Display], home| {
            let layout: Layout =
                serde_json::from_value(serde_json::to_value(&layout).unwrap()).unwrap();
            layout.spot(displays, Some(home)).map(|spot| spot.place)
        };
        assert_eq!(at(&displays, LEFT), Some(place(Edge::Right, OFFSET)));
        assert_eq!(at(&displays, RIGHT), Some(place(Edge::Left, 9_000)));

        // Only the other dock stays when one display goes.
        let one = &displays[..1];
        assert_eq!(
            layout.homes(one, both.clone()),
            [Some(LEFT.to_owned())].as_slice()
        );
        assert_eq!(at(one, RIGHT), None);
        // Windows can report none for a moment. The docks wait for the next report.
        assert_eq!(layout.homes(&[], both.clone()), both);

        // It comes back as the main display, with another number and another scale.
        let back = [
            display("DISPLAY5", &[RIGHT], true, 0, 192),
            display("DISPLAY1", &[LEFT], false, -1920, 96),
        ];
        assert_eq!(at(&back, RIGHT), Some(place(Edge::Left, 9_000)));
        assert_eq!(at(&back, LEFT), Some(place(Edge::Right, OFFSET)));
    }

    #[test]
    fn a_floating_dock_is_kept_until_an_edge_is_chosen() {
        let displays = two();
        let mut layout = Layout::default();
        let floating = Place {
            across: Some(4_000),
            ..place(Edge::Left, 2_000)
        };
        drag(&mut layout, &displays, None, 1, floating);
        let mut reopened: Layout =
            serde_json::from_value(serde_json::to_value(&layout).unwrap()).unwrap();
        assert!(reopened.floats());
        assert_eq!(reopened.spot(&displays, None).unwrap().place, floating);
        reopened.set_edge(Edge::Left);
        let place = reopened.spot(&displays, None).unwrap().place;
        assert_eq!(
            place,
            super::Place {
                across: None,
                ..floating
            }
        );
    }

    #[test]
    fn the_screen_edge_moves_only_docks_that_were_never_dragged() {
        let displays = two();
        let mut layout = everywhere();
        drag(
            &mut layout,
            &displays,
            Some(LEFT),
            0,
            place(Edge::Right, 100),
        );
        layout.set_edge(Edge::Left);
        let edges = [LEFT, RIGHT].map(|home| layout.spot(&displays, Some(home)).unwrap().place);
        assert_eq!(edges, [place(Edge::Right, 100), place(Edge::Left, OFFSET)]);

        // The single dock is where it was, and changing it leaves the others alone.
        layout.all_displays = false;
        assert_eq!(layout.homes(&displays, Vec::new()), [None]);
        let spot = layout.spot(&displays, None).unwrap();
        assert_eq!(spot.place, place(Edge::Right, OFFSET));
        assert!(spot.display.primary);
        layout.set_edge(Edge::Left);
        layout.set_edge(Edge::Right);
        layout.all_displays = true;
        assert_eq!(layout.edge(), Edge::Left);
    }

    #[test]
    fn the_single_dock_follows_the_main_display_until_it_is_dropped_on_another() {
        let mut displays = two();
        let mut layout = Layout::default();
        drag(&mut layout, &displays, None, 0, place(Edge::Left, 5_000));
        assert_eq!(layout.display, None);
        displays[0].primary = false;
        displays[1].primary = true;
        let on = |layout: &Layout, displays: &[Display]| {
            let spot = layout.spot(displays, None).unwrap();
            (spot.display.preferred_id().to_owned(), spot.place.offset)
        };
        assert_eq!(on(&layout, &displays), (RIGHT.into(), 5_000));

        drag(&mut layout, &displays, None, 0, place(Edge::Left, 2_000));
        assert_eq!(on(&layout, &displays), (LEFT.into(), 2_000));
        // Without its display it uses the main one, and a drag there keeps the choice.
        assert_eq!(on(&layout, &displays[1..]), (RIGHT.into(), 2_000));
        drag(
            &mut layout,
            &displays[1..],
            None,
            0,
            place(Edge::Left, 3_000),
        );
        assert_eq!(on(&layout, &displays), (LEFT.into(), 3_000));
    }

    #[test]
    fn mirrored_displays_share_one_dock_and_part_with_the_place_they_had() {
        let mut layout = everywhere();
        let mirrored = [display("DISPLAY1", &[LEFT, RIGHT], true, 0, 96)];
        let homes = layout.homes(&mirrored, Vec::new());
        assert_eq!(homes, [Some(LEFT.to_owned())]);
        layout.places.insert(RIGHT.into(), place(Edge::Left, 1_000));
        let spot = |layout: &Layout| layout.spot(&mirrored, Some(LEFT)).unwrap().place;
        assert_eq!(spot(&layout), place(Edge::Left, 1_000));
        drag(&mut layout, &mirrored, Some(LEFT), 0, place(Edge::Right, 7));
        assert_eq!(spot(&layout), place(Edge::Right, 7));
        assert_eq!(layout.places[RIGHT], place(Edge::Left, 1_000));
    }

    #[test]
    fn a_drop_reads_back_the_same_place_at_every_scale() {
        let rings = [false, false, true];
        for display in [
            display("DISPLAY1", &[LEFT], true, 0, 96),
            display("DISPLAY2", &[RIGHT], false, -1920, 120),
            display("DISPLAY3", &[], false, 1920, 144),
        ] {
            let work = display.work;
            let rail = |place: Place| Geometry::new(work, place, display.dpi, false, &rings, None);
            let rails = [Edge::Left, Edge::Top].map(|edge| rail(edge.into()));
            let hold = |dock: Geometry, along: i32| {
                let (x, y) = (dock.window.width / 2, dock.window.height / 2);
                let (x, y) = if dock.edge.horizontal() {
                    (along, y)
                } else {
                    (x, along)
                };
                Grab::new(dock, x, y).carry(work, rails, (dock.window.x + x, dock.window.y + y))
            };
            for edge in Edge::ALL {
                for offset in [0, 1, 3_000, 6_543, 10_000] {
                    let dock = rail(place(edge, offset));
                    let length = dock.turned().window.height;
                    for along in [40, length / 2, length - 40] {
                        let dropped = hold(dock, along);
                        assert_eq!((dropped.edge, dropped.across), (edge, None));
                        assert_eq!(rail(dropped).window, dock.window, "{edge:?} {offset}");
                    }
                }
            }
            // Past the ends it stops at the margin.
            let hung = rail(Edge::Left.into());
            for (end, held, offset) in [
                (work.y - 500, 0, 0),
                (work.y + work.height + 500, hung.window.height, 10_000),
            ] {
                let dropped = Grab::new(hung, 0, held).carry(work, rails, (work.x, end));
                assert_eq!(dropped, place(Edge::Left, offset));
            }
        }
        // A rail that fills the screen can't move, so it keeps the usual place.
        let short = Rect {
            height: 120,
            ..Rect::default()
        };
        let rails =
            [Edge::Left, Edge::Top].map(|edge| Geometry::new(short, edge, 96, false, &rings, None));
        let dropped = Grab::new(rails[0], 0, 60).carry(short, rails, (0, 60));
        assert_eq!(dropped.offset, OFFSET);
    }

    #[test]
    fn the_nearest_display_takes_a_dock_dropped_between_two() {
        let mut displays = two();
        displays[1].bounds.x = 2_000;
        let on = |x, y| nearest(&displays, x, y).unwrap().preferred_id().to_owned();
        assert_eq!(on(1_919, 5), LEFT);
        assert_eq!(on(1_950, 5), LEFT);
        assert_eq!(on(1_990, 5), RIGHT);
        assert_eq!(on(2_000, 5_000), RIGHT);
        assert!(nearest(&[], 0, 0).is_none());
    }

    #[test]
    fn odd_places_are_skipped_and_the_rest_stay() {
        let layout: Layout = serde_json::from_value(serde_json::json!({
            "allDisplays": true,
            "allDisplaysEdge": "corner",
            "offset": -4,
            "places": {
                "a": {"edge": "left", "offset": 20_000},
                "b": {"edge": "corner"},
                "c": 7,
                "d": {"edge": "bottom", "offset": 8_500}
            }
        }))
        .unwrap();
        assert_eq!((layout.offset, layout.edge()), (OFFSET, Edge::Right));
        let places = BTreeMap::from([
            ("a".into(), place(Edge::Left, 10_000)),
            ("b".into(), place(Edge::Right, OFFSET)),
            ("d".into(), place(Edge::Bottom, 8_500)),
        ]);
        assert_eq!(layout.places, places);
        // A layout from before this version has one dock at the usual height.
        let older: Layout = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert!(!older.all_displays && older.places.is_empty());
        assert_eq!(older.offset, OFFSET);
    }
}
