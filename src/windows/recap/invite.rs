//! The invitation to look back on a year. A dialog asks once a season. After "Later", a card at
//! the top of Home keeps the offer open.

use super::particles::Picture;
use crate::desktop_locale::phrase;
use crate::desktop_look::{Look, bold_font, font, icons, outlined, paint, scaled};
use crate::hub::history::dashboard::DeviceHistories;
use crate::profile_json::{self, Stored};
use crate::recap::{MIN_ACTIVE_DAYS, Notes, YearNote};
use crate::scanner_report::{ModelReport, Tool};
use crate::windows::appearance::Palette;
use crate::windows::dashboard_window::DeviceState;
use crate::windows::footer::{menu_frame, shaded};
use crate::windows::motion;
use chrono::{Datelike, NaiveDate};
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Color32, CornerRadius, FontId, Margin, Popup, Rect, RichText, Role, Sense, Shape, Stroke,
    StrokeKind, Ui, WidgetInfo, pos2, vec2,
};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Duration;

/// Lets the window's own numbers arrive before anything covers them, in seconds.
const SETTLE: f64 = 0.6;

/// The colours of the busiest tools, which the recap gives to its particles too.
fn tool_colors(ui: &Ui, usage: Option<&ModelReport>) -> Vec<Color32> {
    let totals = usage.map(ModelReport::tool_totals);
    let totals = totals.into_iter().flatten();
    let mut tools: Vec<_> = totals
        .zip(Tool::ALL)
        .filter(|(tokens, _)| *tokens > 0)
        .collect();
    tools.sort_by_key(|(tokens, _)| Reverse(*tokens));
    let palette = Palette::workspace(ui);
    let colors = tools
        .iter()
        .take(3)
        .map(|(_, tool)| palette.tool_color(*tool));
    colors.collect()
}

/// The year to look back on: from December 15 the one that is ending, and in January the one
/// that just did.
pub(in crate::windows) fn season(today: NaiveDate) -> Option<i32> {
    match (today.month(), today.day()) {
        (12, 15..) => Some(today.year()),
        (1, _) => Some(today.year() - 1),
        _ => None,
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Saved {
    /// The last year that was watched or turned down.
    seen_year: Option<i32>,
    later_year: Option<i32>,
    /// What a year's recap can only learn during that year, by device.
    years: BTreeMap<String, Notes>,
}

pub(in crate::windows) struct Invite {
    saved: Stored<Saved>,
    /// The active days of the devices on a Hub, once the Dashboard has read them.
    shared: BTreeSet<NaiveDate>,
    noted: Weak<DeviceHistories>,
    /// The year on offer.
    year: Option<i32>,
    /// Since when nothing covers the window.
    clear_since: Option<f64>,
    dialog: Option<Picture>,
    card: Picture,
}

impl Invite {
    pub(in crate::windows) fn open(root: &Path) -> Self {
        Self {
            saved: Stored::open(root.join("recap.json"), profile_json::read),
            shared: BTreeSet::new(),
            noted: Weak::new(),
            year: None,
            clear_since: None,
            dialog: None,
            card: Picture::default(),
        }
    }

    /// Keeps what a year can only learn during it.
    pub(in crate::windows) fn note(
        &mut self,
        notes: impl Iterator<Item = (String, (i32, YearNote))>,
    ) {
        let mut next = self.saved.value.clone();
        for (device, (year, note)) in notes {
            next.years.entry(device).or_default().insert(year, note);
        }
        if next != self.saved.value {
            self.record(next);
        }
    }

    /// The same for the devices on a Hub, whenever the Dashboard has read them anew.
    pub(in crate::windows) fn note_devices(
        &mut self,
        devices: &DeviceState,
        histories: &Arc<DeviceHistories>,
    ) {
        if std::ptr::eq(self.noted.as_ptr(), Arc::as_ptr(histories)) {
            return;
        }
        self.noted = Arc::downgrade(histories);
        let days = histories
            .devices()
            .flat_map(|(_, device)| &device.recap.days);
        let used = days.filter(|day| day.tokens > 0.0);
        self.shared = used.map(|day| day.date).collect();
        let notes = histories.devices();
        self.note(
            notes.filter_map(|(id, device)| Some((devices.note_key(id), device.recap.note()?))),
        );
    }

    pub(super) fn notes(&self, device: &str) -> Notes {
        let notes = self.saved.value.years.get(device);
        notes.cloned().unwrap_or_default()
    }

    /// Offers the season's year once it has enough of the `active` days.
    /// Without them, as during a new scan, an offer stays.
    pub(in crate::windows) fn consider(&mut self, today: NaiveDate, active: Option<&[NaiveDate]>) {
        let year = season(today).filter(|&year| self.saved.value.seen_year != Some(year));
        self.year = match (year, active) {
            (Some(year), Some(active)) => {
                let days: BTreeSet<_> = active
                    .iter()
                    .chain(&self.shared)
                    .filter(|day| day.year() == year && **day <= today)
                    .collect();
                (days.len() >= MIN_ACTIVE_DAYS).then_some(year)
            }
            (year, _) => year.filter(|_| self.year == year),
        };
        if self.year.is_none() {
            self.dialog = None;
            self.card = Picture::default();
        }
    }

    #[cfg(test)]
    pub(super) fn offered(&self) -> Option<i32> {
        self.year
    }

    fn record(&mut self, next: Saved) {
        // A choice that can't be saved still holds until the app closes.
        if !self.saved.save(next.clone(), profile_json::read) {
            self.saved.value = next;
        }
    }

    /// The season's recap was opened or turned down, so nothing offers it any more.
    pub(in crate::windows) fn settle(&mut self, today: NaiveDate) {
        let Some(year) = season(today) else {
            return;
        };
        self.record(Saved {
            seen_year: Some(year),
            ..self.saved.value.clone()
        });
        self.consider(today, None);
    }

    fn later(&mut self) {
        self.dialog = None;
        self.record(Saved {
            later_year: self.year,
            ..self.saved.value.clone()
        });
    }

    /// Asks in a dialog, once nothing else covers the window. Returns whether to play the recap.
    pub(in crate::windows) fn ask(&mut self, ui: &Ui, usage: Option<&ModelReport>) -> bool {
        let asks = self
            .year
            .filter(|year| self.saved.value.later_year != Some(*year));
        let Some(year) = asks else {
            return false;
        };
        let now = ui.input(|input| input.time);
        if self.dialog.is_none() {
            let covered = Popup::is_any_open(ui.ctx())
                || ui.memory(|memory| memory.top_modal_layer().is_some());
            if covered {
                self.clear_since = None;
                return false;
            }
            let wait = *self.clear_since.get_or_insert(now) + SETTLE - now;
            if wait > 0.0 {
                ui.ctx()
                    .request_repaint_after(Duration::from_secs_f64(wait));
                return false;
            }
            self.clear_since = None;
        }
        let opened = self.dialog.is_none();
        let picture = self.dialog.get_or_insert_default();
        let look = Look::of(ui);
        let view = ui.ctx().content_rect();
        let modal = egui::Modal::new(egui::Id::unique("recap-invite"))
            .frame(menu_frame(ui))
            .backdrop_color(Color32::TRANSPARENT)
            .show(ui.ctx(), |inside| {
                inside.set_style(ui.style().clone());
                // The frame keeps 4 of the 14 points around the text.
                inside.set_width((view.width() - 32.0).min(300.0) - 8.0);
                inside.spacing_mut().item_spacing.y = 0.0;
                shaded(inside, |ui| {
                    if view.height() > 320.0 {
                        let (rect, image) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 144.0), Sense::hover());
                        let year = year.to_string();
                        image.widget_info(|| WidgetInfo::labeled(Role::Image, true, &year));
                        let rect = Rect::from_min_max(rect.min - vec2(4.0, 4.0), rect.max + vec2(4.0, 0.0));
                        let tints = || tool_colors(ui, usage);
                        picture.paint(ui, rect, &year, tints, motion::allowed());
                    } else {
                        ui.add_space(10.0);
                    }
                    let margin = Margin { left: 10, right: 10, top: 0, bottom: 10 };
                    egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                        let title = phrase(ui, "Your yearly recap is ready");
                        let title = RichText::new(title).font(bold_font(ui, 14.0)).color(look.text);
                        ui.label(title.line_height(Some(scaled(ui, 21.0))));
                        ui.add_space(4.0);
                        let copy = phrase(
                            ui,
                            "Watch your year in one short animation.\nAlso in the Dashboard, under Recap.",
                        );
                        let copy = RichText::new(copy).font(font(ui, 11.0)).color(look.muted);
                        ui.label(copy.line_height(Some(scaled(ui, 16.5))));
                        ui.add_space(14.0);
                        let row = egui::Layout::right_to_left(egui::Align::Center);
                        ui.allocate_ui_with_layout(vec2(ui.available_width(), 30.0), row, |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let mut button = |text, color, fill, line| {
                                let text = RichText::new(phrase(ui, text)).font(font(ui, 11.0));
                                let button = egui::Button::new(text.color(color))
                                    .fill(fill)
                                    .stroke(Stroke::new(1.0, line))
                                    .corner_radius(6)
                                    .min_size(vec2(0.0, 30.0));
                                ui.add(button)
                            };
                            let accent = |strength| look.tint(look.accent, strength);
                            let play = button("Play", look.accent, accent(0.12), accent(0.35));
                            if opened {
                                play.request_focus();
                            }
                            let later = button("Later", look.text, look.overlay(0.049), look.line(0.14));
                            (play.clicked(), later.clicked())
                        })
                        .inner
                    })
                    .inner
                })
            });
        let (play, later) = modal.inner;
        if play {
            return true;
        }
        // Escape counts as "later" too. A click beside the dialog does nothing.
        if later || modal.should_close() && !modal.backdrop_response.clicked() {
            self.later();
            ui.ctx().request_repaint();
        }
        false
    }

    /// The card at the top of Home. Returns whether to play the recap.
    pub(in crate::windows) fn card(
        &mut self,
        ui: &mut Ui,
        today: NaiveDate,
        usage: Option<&ModelReport>,
    ) -> bool {
        let kept = self
            .year
            .filter(|year| self.saved.value.later_year == Some(*year));
        let Some(year) = kept else {
            return false;
        };
        let look = Look::of(ui);
        let wide = ui.available_width();
        // A narrow window has no room for the picture.
        let pictured = ui.ctx().content_rect().width() > 270.0;
        let column = wide - 38.0 - if pictured { 126.0 } else { 0.0 };
        let line = |text: &str, font: FontId, color, height: f32| {
            let format = TextFormat {
                line_height: Some(font.size * height),
                ..TextFormat::simple(font, color)
            };
            let mut job = LayoutJob::single_section(text.to_owned(), format);
            job.wrap.max_width = column;
            ui.painter().layout_job(job)
        };
        let name = phrase(ui, "Your yearly recap");
        let title = line(name, bold_font(ui, 13.0), look.text, 1.3);
        let play = line(phrase(ui, "Play"), font(ui, 11.0), look.muted, 1.35);
        let text = title.size().y + 3.0 + play.size().y;
        let size = vec2(wide, (text + 12.0).max(64.0));
        let (rect, card) = ui.allocate_exact_size(size, Sense::click());
        let spoken = format!("{name}, {}", phrase(ui, "Play"));
        card.widget_info(|| WidgetInfo::labeled(Role::Button, true, &spoken));
        let painter = ui.painter();
        if card.hovered() {
            painter.rect_filled(rect, 12, look.overlay(0.04));
        }
        let (width, line) = if outlined(&card) {
            (2.0, look.tint(look.accent, 0.32))
        } else {
            (1.0, look.line(0.22))
        };
        painter.rect_stroke(rect, 12, Stroke::new(width, line), StrokeKind::Inside);
        if pictured {
            let middle = pos2(rect.right() - 26.0 - 75.0, rect.center().y);
            let picture = Rect::from_center_size(middle, vec2(150.0, 64.0));
            let tints = || tool_colors(ui, usage);
            self.card
                .paint(ui, picture, &year.to_string(), tints, motion::allowed());
        }
        let at = pos2(rect.left() + 12.0, rect.center().y - text / 2.0);
        let below = at.y + title.size().y + 3.0;
        painter.galley(at, title, look.text);
        let middle = below + play.size().y / 2.0;
        let arrow = [(0.0, -4.0), (6.0, 0.0), (0.0, 4.0)].map(|(x, y)| pos2(at.x + x, middle + y));
        painter.add(Shape::convex_polygon(
            arrow.into(),
            look.muted,
            Stroke::NONE,
        ));
        painter.galley(pos2(at.x + 11.0, below), play, look.muted);

        let corner = Rect::from_min_size(rect.right_top() + vec2(-26.0, 4.0), vec2(22.0, 22.0));
        let dismiss = ui.interact(corner, card.id.with("dismiss"), Sense::click());
        let name = phrase(ui, "Don't show again");
        dismiss.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        let color = if dismiss.hovered() {
            ui.painter()
                .rect_filled(corner, CornerRadius::same(5), look.overlay(0.07));
            look.text
        } else {
            look.muted
        };
        if outlined(&dismiss) {
            let ring = Stroke::new(1.0, look.accent);
            ui.painter()
                .rect_stroke(corner, 5, ring, StrokeKind::Inside);
        }
        let mark = Rect::from_center_size(corner.center(), vec2(12.0, 12.0));
        paint(ui.painter(), icons::CLOSE, mark, color);
        if dismiss.clicked() {
            self.settle(today);
            ui.ctx().request_repaint();
        }
        ui.add_space(12.0 - ui.spacing().item_spacing.y);
        card.clicked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput};

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    /// Days in a row from `from`.
    fn days(from: &str, count: usize) -> Vec<NaiveDate> {
        day(from).iter_days().take(count).collect()
    }

    #[test]
    fn a_season_runs_from_the_middle_of_december_through_january() {
        for (today, year) in [
            ("2026-12-14", None),
            ("2026-12-15", Some(2026)),
            ("2026-12-31", Some(2026)),
            ("2027-01-01", Some(2026)),
            ("2027-01-31", Some(2026)),
            ("2027-02-01", None),
        ] {
            assert_eq!(season(day(today)), year, "{today}");
        }
    }

    #[test]
    fn a_year_is_offered_once_seven_of_its_days_were_active() {
        let root = tempfile::tempdir().unwrap();
        let mut invite = Invite::open(root.path());
        let mut offered = |today: &str, active: Option<&[NaiveDate]>| {
            invite.consider(day(today), active);
            invite.year
        };
        let few = days("2026-03-01", 6);
        let enough = days("2026-03-01", 7);
        assert_eq!(offered("2026-12-20", None), None);
        assert_eq!(offered("2026-12-20", Some(&few)), None);
        assert_eq!(offered("2026-12-20", Some(&enough)), Some(2026));
        // The usage is read again.
        assert_eq!(offered("2026-12-20", None), Some(2026));
        assert_eq!(offered("2027-01-31", Some(&enough)), Some(2026));
        assert_eq!(offered("2027-02-01", Some(&enough)), None);
        // Another year's days don't count.
        assert_eq!(offered("2026-12-20", Some(&days("2025-12-28", 10))), None);
        assert_eq!(
            offered("2026-01-20", Some(&days("2025-12-20", 7))),
            Some(2025)
        );
        assert_eq!(offered("2026-12-14", Some(&enough)), None);
    }

    struct Window {
        ctx: Context,
        time: f64,
        invite: Invite,
    }

    impl Window {
        fn new(root: &Path) -> Self {
            let mut invite = Invite::open(root);
            invite.consider(day("2026-12-20"), Some(&days("2026-03-01", 9)));
            Self {
                ctx: Context::default(),
                time: 0.0,
                invite,
            }
        }

        /// Draws one frame, and returns whether the dialog or the card asked to play.
        fn frame(&mut self, seconds: f64, events: Vec<Event>, covered: bool) -> [bool; 2] {
            self.time += seconds;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360.0, 600.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut plays = [false; 2];
            let mut output = self.ctx.run_ui(input, |ui| {
                if covered {
                    egui::Modal::new(egui::Id::unique("other")).show(ui.ctx(), |ui| {
                        ui.label("Something else");
                    });
                }
                plays[0] = self.invite.ask(ui, None);
                plays[1] = self.invite.card(ui, day("2026-12-20"), None);
            });
            output.textures_delta.clear();
            plays
        }

        fn key(&mut self, key: Key) -> [bool; 2] {
            self.frame(
                0.1,
                vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                false,
            )
        }

        fn click(&mut self, x: f32, y: f32) -> [bool; 2] {
            let button = |pressed| Event::PointerButton {
                pos: pos2(x, y),
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(0.1, vec![Event::PointerMoved(pos2(x, y))], false);
            self.frame(0.1, vec![button(true)], false);
            self.frame(0.1, vec![button(false)], false)
        }

        fn asks(&self) -> bool {
            self.invite.dialog.is_some()
        }

        fn saved(&self) -> Saved {
            profile_json::read(&self.invite.saved.path).unwrap()
        }
    }

    #[test]
    fn the_dialog_waits_until_nothing_else_covers_the_window() {
        let root = tempfile::tempdir().unwrap();
        let mut window = Window::new(root.path());
        for _ in 0..5 {
            window.frame(0.5, vec![], true);
            assert!(!window.asks());
        }
        // The other dialog is gone from the frame after its last one.
        window.frame(0.1, vec![], false);
        window.frame(0.1, vec![], false);
        window.frame(0.5, vec![], false);
        assert!(!window.asks());
        window.frame(0.2, vec![], false);
        assert!(window.asks());
        // It stays, also after a click beside it.
        assert_eq!(window.click(5.0, 5.0), [false; 2]);
        assert!(window.asks());
        assert_eq!(window.saved(), Saved::default());
    }

    #[test]
    fn escape_leaves_a_card_and_its_button_ends_the_offer() {
        let root = tempfile::tempdir().unwrap();
        let mut window = Window::new(root.path());
        window.frame(0.1, vec![], false);
        window.frame(1.0, vec![], false);
        assert!(window.asks());
        window.frame(0.1, vec![], false);
        assert_eq!(window.key(Key::Escape), [false; 2]);
        assert!(!window.asks());
        assert_eq!(window.saved().later_year, Some(2026));

        // The next start shows the card only.
        let mut window = Window::new(root.path());
        for _ in 0..4 {
            assert_eq!(window.frame(1.0, vec![], false), [false; 2]);
        }
        assert!(!window.asks());
        assert_eq!(window.click(60.0, 40.0), [false, true]);
        assert_eq!(window.saved().seen_year, None);
        assert_eq!(window.click(337.0, 23.0), [false; 2]);
        assert_eq!(window.saved().seen_year, Some(2026));
        assert_eq!(window.click(60.0, 40.0), [false; 2]);
        assert_eq!(Window::new(root.path()).invite.year, None);
    }

    #[test]
    fn enter_plays_and_opening_the_recap_settles_it() {
        let root = tempfile::tempdir().unwrap();
        let mut window = Window::new(root.path());
        window.frame(0.1, vec![], false);
        window.frame(1.0, vec![], false);
        window.frame(0.1, vec![], false);
        assert_eq!(window.key(Key::Enter), [true, false]);
        window.invite.settle(day("2026-12-20"));
        assert!(!window.asks());
        assert_eq!(window.saved().seen_year, Some(2026));
        assert_eq!(window.frame(1.0, vec![], false), [false; 2]);
        // Opened in summer, the recap settles nothing.
        window.invite.settle(day("2027-06-01"));
        assert_eq!(window.saved().seen_year, Some(2026));
    }
}
