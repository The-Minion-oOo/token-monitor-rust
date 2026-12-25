use super::*;
use crate::desktop_locale::Language;
use crate::windows::recap::data::{on_two_devices, year};
use chrono::NaiveDate;
use eframe::egui::{Context, Event, PointerButton, RawInput, Shape, pos2};
use serde_json::json;

const SIZE: egui::Vec2 = vec2(1180.0, 760.0);

struct Window {
    ctx: Context,
    time: f64,
    page: Page,
    frame: Frame,
    /// How long the window may rest after the last frame.
    pause: Duration,
}

impl Window {
    fn new(frame: Frame) -> Self {
        Self {
            ctx: Context::default(),
            time: 0.0,
            page: Page::default(),
            frame,
            pause: Duration::ZERO,
        }
    }

    fn draw(&mut self, seconds: f64, events: Vec<Event>) {
        self.time += seconds;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| {
            let back = ui.painter().add(Shape::Noop);
            self.page.show(ui, &self.frame, back);
        });
        output.textures_delta.clear();
        self.pause = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        if let Some(film) = &self.page.film {
            // Nothing draws the card here.
            film.canvas.refuse();
        }
    }

    /// Draws as often as the page asks for it, until it rests or the time is over. Returns
    /// whether it rests.
    fn run(&mut self, seconds: f64) -> bool {
        let end = self.time + seconds;
        while self.time < end {
            self.draw(self.pause.as_secs_f64().clamp(0.05, 0.25), Vec::new());
            if self.pause == Duration::MAX {
                return true;
            }
        }
        false
    }

    fn key(&mut self, key: Key) {
        let event = Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        self.draw(0.05, vec![event]);
    }

    fn pointer(&mut self, at: Pos2, pressed: Option<bool>) {
        let mut events = vec![Event::PointerMoved(at)];
        events.extend(pressed.map(|pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }));
        self.draw(0.05, events);
    }

    fn click(&mut self, at: Pos2) {
        self.pointer(at, None);
        self.pointer(at, Some(true));
        self.pointer(at, Some(false));
    }

    fn film(&self) -> &Film {
        self.page.film.as_ref().unwrap()
    }
}

#[test]
fn the_story_plays_to_its_end_and_then_rests() {
    let mut window = Window::new(year(1));
    window.page.play_from_start();
    window.draw(0.0, Vec::new());
    assert!(window.page.playing);
    let chapters = window.film().snap.chapters.clone();
    assert_eq!(chapters.len(), 10);
    let mut seen = vec![window.page.chapter()];
    while window.page.playing && window.time < 200.0 {
        window.draw(0.05, Vec::new());
        if seen.last() != Some(&window.page.chapter()) {
            seen.push(window.page.chapter());
        }
    }
    assert_eq!(seen, chapters);
    assert!((60.0..160.0).contains(&window.time), "{}", window.time);
    // The last picture and its card come to rest, and the window with them.
    assert!(window.run(60.0));
    assert!(!window.page.early(window.film()));
    // Playing again starts over.
    window.key(Key::Space);
    assert!(window.page.playing && window.page.chapter() == Chapter::Open);
}

#[test]
fn a_paused_story_draws_nothing_more() {
    let mut window = Window::new(year(1));
    window.page.play_from_start();
    window.draw(0.0, Vec::new());
    assert!(!window.run(12.0));
    window.key(Key::Space);
    assert!(!window.page.playing);
    let paused = window.time;
    let chapter = window.page.chapter();
    assert!(window.run(20.0));
    assert!(window.time - paused < 8.0, "{}", window.time - paused);
    assert!(window.page.chapter() == chapter);
}

#[test]
fn the_keys_finish_a_chapter_before_they_leave_it() {
    let mut window = Window::new(year(1));
    window.draw(0.0, Vec::new());
    window.key(Key::ArrowRight);
    assert_eq!(window.page.chapter(), Chapter::Year);
    assert!(window.page.early(window.film()));
    window.key(Key::PageDown);
    assert_eq!(window.page.chapter(), Chapter::Year);
    assert!(!window.page.early(window.film()));
    while window.page.chapter() != Chapter::Clock {
        window.key(Key::ArrowRight);
    }
    window.key(Key::ArrowRight);
    assert!(window.page.revealed() && window.page.chapter() == Chapter::Clock);
    window.key(Key::ArrowRight);
    assert_eq!(window.page.chapter(), Chapter::Peak);
    window.key(Key::ArrowLeft);
    assert!(window.page.revealed() && window.page.chapter() == Chapter::Clock);
    for _ in 0..12 {
        window.key(Key::PageUp);
    }
    assert_eq!(window.page.chapter(), Chapter::Open);
}

#[test]
fn a_click_on_the_picture_goes_on_and_the_dial_can_be_turned() {
    let mut window = Window::new(year(1));
    window.draw(0.0, Vec::new());
    let empty = pos2(1100.0, 300.0);
    window.click(empty);
    assert_eq!(window.page.chapter(), Chapter::Year);
    while window.page.chapter() != Chapter::Clock {
        window.key(Key::ArrowRight);
    }
    window.run(3.0);
    let (middle, radius) = window.film().core.at.unwrap();
    let knob = middle + vec2(0.0, radius * 1.2);
    window.pointer(knob, None);
    window.pointer(knob, Some(true));
    window.pointer(middle + vec2(radius, 0.0), None);
    window.pointer(middle + vec2(radius, 0.0), Some(false));
    assert_eq!(window.page.guess, Some(6));
    assert!(window.page.chapter() == Chapter::Clock && !window.page.revealed());
    // Further out a click is one on the picture.
    window.click(empty);
    assert!(window.page.revealed());
}

#[test]
fn a_page_nobody_sees_keeps_only_what_was_chosen() {
    let mut window = Window::new(year(1));
    window.draw(0.0, Vec::new());
    for _ in 0..4 {
        window.key(Key::ArrowRight);
    }
    let chapter = window.page.chapter();
    assert!(chapter != Chapter::Open);
    window.page.rest();
    assert!(window.page.film.is_none());
    window.draw(5.0, Vec::new());
    assert!(window.page.chapter() == chapter && !window.page.playing);
    window.page.play_from_start();
    window.draw(0.1, Vec::new());
    assert!(window.page.chapter() == Chapter::Open && window.page.playing);
}

#[test]
fn the_figures_stay_until_they_would_read_differently() {
    let mut window = Window::new(year(100));
    window.draw(0.0, Vec::new());
    window.key(Key::ArrowRight);
    let tokens = window.film().snap.tokens;
    window.frame = year(101);
    window.draw(0.05, Vec::new());
    assert_eq!(window.film().snap.tokens, tokens);
    window.frame = year(120);
    window.draw(0.05, Vec::new());
    assert_eq!(window.film().snap.tokens, tokens * 1.2);
    assert_eq!(window.page.chapter(), Chapter::Year);
}

/// Usage on each day from November 2026 until `today`.
fn until(today: &str) -> Frame {
    let today: NaiveDate = today.parse().unwrap();
    let days: Vec<_> = NaiveDate::from_ymd_opt(2026, 11, 1)
        .unwrap()
        .iter_days()
        .take_while(|day| *day <= today)
        .map(|day| {
            json!({"date": day, "tokens": 1000, "cost": 1.0,
                "perClient": {"codex": {"tokens": 1000, "cost": 1.0}}})
        })
        .collect();
    let summary = json!({"activeDaysComplete": true});
    let history = json!({"daily": days, "dailyTotals": days, "summary": summary});
    Frame::of(&history, Vec::new(), today)
}

#[test]
fn only_a_picked_year_stays_when_the_default_changes() {
    let [last, this] = [2026, 2027].map(Range::Year);
    let mut window = Window::new(until("2027-01-10"));
    window.draw(0.0, Vec::new());
    window.key(Key::ArrowRight);
    assert_eq!(window.film().snap.range, last);
    // The same year goes on where it was.
    window.page.rest();
    window.frame = until("2027-01-11");
    window.draw(0.1, Vec::new());
    assert_eq!(window.film().snap.range, last);
    assert_eq!(window.page.chapter(), Chapter::Year);
    window.page.rest();
    window.frame = until("2027-02-10");
    window.draw(0.1, Vec::new());
    assert_eq!(window.film().snap.range, this);
    assert_eq!(window.page.chapter(), Chapter::Open);

    window.key(Key::ArrowRight);
    window.page.range = Some(last);
    window.page.chapter = None;
    window.draw(0.1, Vec::new());
    assert_eq!(window.page.chapter(), Chapter::Open);
    window.key(Key::ArrowRight);
    window.page.rest();
    window.frame = until("2027-03-10");
    window.draw(0.1, Vec::new());
    assert_eq!(window.film().snap.range, last);
    assert_eq!(window.page.chapter(), Chapter::Year);
    // The button of the year that is on starts it again.
    window.page.chapter = None;
    window.draw(0.1, Vec::new());
    assert_eq!(window.page.chapter, Some(Chapter::Open));
}

#[test]
fn this_device_is_named_in_the_language_of_the_window() {
    let mut window = Window::new(on_two_devices(Language::English));
    window.draw(0.0, Vec::new());
    window.key(Key::ArrowRight);
    let named = |window: &Window, name: &str| {
        let devices = &window.film().snap.devices;
        devices.iter().any(|(device, _)| device == name)
    };
    assert!(named(&window, "This device"));
    window.frame = on_two_devices(Language::Spanish);
    window.draw(0.1, Vec::new());
    let name = Language::Spanish.text(crate::desktop_locale::Text::DashboardThisDevice);
    assert!(named(&window, name) && !named(&window, "This device"));
    assert_eq!(window.page.chapter(), Chapter::Year);
}

#[test]
fn without_animations_each_chapter_stands_at_once() {
    let mut window = Window::new(year(1));
    window.page.calm = true;
    window.draw(0.0, Vec::new());
    for _ in 0..12 {
        assert!(window.run(1.0), "{:?}", window.page.chapter());
        assert!(!window.page.early(window.film()));
        window.key(Key::ArrowRight);
    }
    assert_eq!(window.page.chapter(), Chapter::Finale);
    // It still plays by itself, with four frames a second.
    window.key(Key::Space);
    window.draw(0.25, Vec::new());
    window.draw(0.25, Vec::new());
    assert_eq!(window.pause, Duration::from_millis(250));
    window.run(6.0);
    assert!(window.page.chapter() != Chapter::Open);
}

#[test]
fn a_page_without_usage_says_so_and_rests() {
    let mut window = Window::new(Frame::of(
        &json!({}),
        Vec::new(),
        NaiveDate::from_ymd_opt(2026, 12, 20).unwrap(),
    ));
    window.page.play_from_start();
    window.draw(0.0, Vec::new());
    assert!(window.page.film.is_none() && !window.page.playing);
    assert!(window.run(1.0));
}

#[test]
fn a_mark_keeps_a_brand_colour_that_can_be_seen() {
    let ink = [0.9; 3];
    assert_eq!(legible([0.05; 3], false, ink), ink);
    assert_eq!(legible([0.95; 3], true, ink), ink);
    assert_eq!(legible([0.8, 0.4, 0.3], false, ink), [0.8, 0.4, 0.3]);
    assert!(luma(legible([0.9, 0.8, 0.1], true, ink)) < 0.43);
    assert!(luma(legible([0.0, 0.1, 0.4], false, ink)) > 0.29);
}
