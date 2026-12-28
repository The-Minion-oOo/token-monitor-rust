use std::time::{Duration, Instant};

const HANDLE_DELAY: Duration = Duration::from_millis(60);
const EDGE_DELAY: Duration = Duration::from_millis(140);
const CARD_DELAY: Duration = Duration::from_millis(70);
const HIDE_DELAY: Duration = Duration::from_millis(320);
const GROW_TIME: Duration = Duration::from_millis(150);

#[derive(Default)]
pub(super) struct Handle {
    near: bool,
    from: Option<(f64, Instant)>,
}

impl Handle {
    pub(super) fn value(&self, now: Instant) -> f64 {
        let to = f64::from(u8::from(self.near));
        self.from.map_or(to, |(from, start)| {
            let time = ((now - start).as_secs_f64() / GROW_TIME.as_secs_f64()).min(1.0);
            from + (to - from) * (1.0 - (1.0 - time).powi(3))
        })
    }

    pub(super) fn update(
        &mut self,
        near: bool,
        now: Instant,
        animate: impl FnOnce() -> bool,
    ) -> bool {
        if near != self.near {
            self.from = Some((self.value(now), now));
            self.near = near;
        }
        let Some((_, start)) = self.from else {
            return false;
        };
        if now - start >= GROW_TIME || !animate() {
            self.from = None;
        }
        true
    }

    pub(super) fn growing(&self) -> bool {
        self.from.is_some()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum View {
    Peek,
    Rail,
    /// The card of the item at this place in the list.
    Card(usize),
}

impl View {
    pub(super) fn card(self) -> Option<usize> {
        match self {
            Self::Card(card) => Some(card),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Pointer {
    Away,
    Handle,
    WakeZone,
    Rail,
    Cell(usize),
    Card,
}

pub(super) enum Change {
    Reveal(Instant),
    FirstCard(Instant),
    SwitchCard,
    Hide(Instant),
}

pub(super) struct Hover {
    pub(super) view: View,
    idle: View,
    dwell: Option<(Pointer, Instant)>,
    away: Option<Instant>,
}

impl Hover {
    pub(super) fn new(auto_hide: bool) -> Self {
        let idle = if auto_hide { View::Peek } else { View::Rail };
        Self {
            view: idle,
            idle,
            dwell: None,
            away: None,
        }
    }

    pub(super) fn auto_hides(&self) -> bool {
        self.idle == View::Peek
    }

    /// Returns whether the rail has to open now. It collapses on its own once
    /// the pointer is away.
    pub(super) fn set_auto_hide(&mut self, auto_hide: bool) -> bool {
        self.idle = if auto_hide { View::Peek } else { View::Rail };
        let opens = !auto_hide && self.view == View::Peek;
        if opens {
            self.set_view(View::Rail);
        }
        opens
    }

    fn set_view(&mut self, view: View) {
        self.view = view;
        self.dwell = None;
        self.away = None;
    }

    pub(super) fn wait(&self, now: Instant) -> Option<Duration> {
        if let Some(start) = self.away {
            return Some(HIDE_DELAY.saturating_sub(now - start));
        }
        let (pointer, start) = self.dwell?;
        let delay = match pointer {
            Pointer::Handle => HANDLE_DELAY,
            Pointer::WakeZone => EDGE_DELAY,
            Pointer::Cell(_) => CARD_DELAY,
            _ => return None,
        };
        Some(delay.saturating_sub(now - start))
    }

    pub(super) fn update(&mut self, pointer: Pointer, now: Instant) -> Option<Change> {
        if pointer == Pointer::Away {
            self.dwell = None;
            if self.view != self.idle {
                let start = *self.away.get_or_insert(now);
                if now - start >= HIDE_DELAY {
                    self.set_view(self.idle);
                    return Some(Change::Hide(start));
                }
            }
            return None;
        }
        self.away = None;
        let next = match (self.view, pointer) {
            (View::Peek, Pointer::Handle | Pointer::WakeZone) => View::Rail,
            (View::Rail, Pointer::Cell(card)) => View::Card(card),
            (View::Card(current), Pointer::Cell(card)) if current != card => {
                self.set_view(View::Card(card));
                return Some(Change::SwitchCard);
            }
            _ => {
                self.dwell = None;
                return None;
            }
        };
        let wake = |pointer| matches!(pointer, Pointer::Handle | Pointer::WakeZone);
        let start = match self.dwell {
            Some((candidate, start))
                if candidate == pointer || (wake(candidate) && wake(pointer)) =>
            {
                start
            }
            _ => now,
        };
        self.dwell = Some((pointer, start));
        if self.wait(now).is_some_and(|waiting| waiting.is_zero()) {
            self.set_view(next);
            return Some(if next == View::Rail {
                Change::Reveal(start)
            } else {
                Change::FirstCard(start)
            });
        }
        None
    }

    pub(super) fn click(&mut self, pointer: Pointer) -> Option<usize> {
        match (self.view, pointer) {
            (View::Peek, Pointer::Handle) => self.set_view(View::Rail),
            (View::Rail | View::Card(_), Pointer::Cell(card)) => self.set_view(View::Card(card)),
            (View::Card(card), Pointer::Card) => return Some(card),
            _ => {}
        }
        None
    }

    /// Keeps the rail open without a card, for a drag.
    pub(super) fn hold(&mut self) {
        self.set_view(View::Rail);
    }

    pub(super) fn reset(&mut self) {
        self.set_view(self.idle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_and_edge_reveal_without_opening_a_card() {
        let t = Instant::now();
        for (pointer, delay) in [(Pointer::Handle, 60), (Pointer::WakeZone, 140)] {
            let mut hover = Hover::new(true);
            hover.update(pointer, t);
            assert!(
                hover
                    .update(pointer, t + Duration::from_millis(delay - 1))
                    .is_none()
            );
            assert_eq!(hover.view, View::Peek);
            assert!(matches!(
                hover.update(pointer, t + Duration::from_millis(delay)),
                Some(Change::Reveal(_))
            ));
            hover.update(Pointer::Rail, t + Duration::from_millis(delay + 100));
            assert_eq!(hover.view, View::Rail);
        }
    }

    #[test]
    fn first_card_waits_for_a_stable_cell_then_switches_immediately() {
        let t = Instant::now();
        let mut hover = Hover::new(false);
        hover.update(Pointer::Cell(0), t);
        hover.update(Pointer::Cell(1), t + Duration::from_millis(68));
        assert!(
            hover
                .update(Pointer::Cell(1), t + Duration::from_millis(137))
                .is_none()
        );
        assert!(matches!(
            hover.update(Pointer::Cell(1), t + Duration::from_millis(138)),
            Some(Change::FirstCard(_))
        ));
        assert_eq!(hover.view, View::Card(1));
        assert!(matches!(
            hover.update(Pointer::Cell(2), t + Duration::from_millis(139)),
            Some(Change::SwitchCard)
        ));
        assert_eq!(hover.view, View::Card(2));
    }

    #[test]
    fn moving_onto_the_handle_keeps_wake_dwell_but_leaving_resets_it() {
        let t = Instant::now();
        let mut hover = Hover::new(true);
        hover.update(Pointer::WakeZone, t);
        assert!(matches!(
            hover.update(Pointer::Handle, t + Duration::from_millis(80)),
            Some(Change::Reveal(_))
        ));
        hover.reset();
        hover.update(Pointer::WakeZone, t);
        hover.update(Pointer::Away, t + Duration::from_millis(60));
        assert!(
            hover
                .update(Pointer::WakeZone, t + Duration::from_millis(90))
                .is_none()
        );
        assert!(
            hover
                .update(Pointer::WakeZone, t + Duration::from_millis(140))
                .is_none()
        );
        assert!(matches!(
            hover.update(Pointer::WakeZone, t + Duration::from_millis(230)),
            Some(Change::Reveal(_))
        ));
    }

    #[test]
    fn a_fixed_rail_collapses_for_fullscreen_and_opens_again_afterwards() {
        let t = Instant::now();
        let mut hover = Hover::new(false);
        assert!(!hover.set_auto_hide(true));
        hover.update(Pointer::Away, t);
        assert!(matches!(
            hover.update(Pointer::Away, t + HIDE_DELAY),
            Some(Change::Hide(_))
        ));
        assert_eq!(hover.view, View::Peek);
        assert!(hover.set_auto_hide(false) && !hover.auto_hides());
        assert_eq!(hover.view, View::Rail);
        assert!(!hover.set_auto_hide(false));
    }

    #[test]
    fn clicking_and_dismissal_respect_the_current_view_and_mode() {
        let t = Instant::now();
        for auto_hide in [true, false] {
            let mut hover = Hover::new(auto_hide);
            if auto_hide {
                hover.update(Pointer::Handle, t);
                assert_eq!(hover.click(Pointer::Handle), None);
                assert_eq!(hover.view, View::Rail);
            }
            assert_eq!(hover.click(Pointer::Cell(0)), None);
            assert_eq!(hover.click(Pointer::Card), Some(0));
            hover.update(Pointer::Away, t);
            hover.update(Pointer::Card, t + Duration::from_millis(319));
            hover.update(Pointer::Away, t + Duration::from_millis(320));
            assert!(
                hover
                    .update(Pointer::Away, t + Duration::from_millis(639))
                    .is_none()
            );
            assert!(matches!(
                hover.update(Pointer::Away, t + Duration::from_millis(640)),
                Some(Change::Hide(_))
            ));
            assert_eq!(hover.view, if auto_hide { View::Peek } else { View::Rail });
            hover.reset();
            assert!(hover.wait(t).is_none());
        }
    }
}
#[test]
fn the_handle_reverses_from_its_current_size_and_settles_without_a_timer() {
    let mut handle = Handle::default();
    let begin = Instant::now();
    assert!(handle.update(true, begin, || true));
    assert_eq!(handle.value(begin), 0.0);
    let turn = begin + GROW_TIME / 2;
    let drawn = handle.value(turn);
    assert!((0.0..1.0).contains(&drawn));
    assert!(handle.update(false, turn, || true));
    assert_eq!(handle.value(turn), drawn);
    assert!(handle.update(false, turn + GROW_TIME, || true));
    assert_eq!(handle.value(turn + GROW_TIME), 0.0);
    assert!(!handle.growing());
    assert!(!handle.update(false, turn + GROW_TIME, || panic!("The handle is at rest")));
    assert!(handle.update(true, turn + GROW_TIME, || false));
    assert_eq!(handle.value(turn + GROW_TIME), 1.0);
    assert!(!handle.growing());
}
