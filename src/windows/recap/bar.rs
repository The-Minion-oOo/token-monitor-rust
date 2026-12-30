//! The bar of the story: its period, its chapters and the buttons that play it.

use super::page::{BAR, Film, Page, keep_arrows};
use super::story::chapter_name;
use super::video;
use crate::desktop_locale::phrase;
use crate::desktop_look::icons::{self, Icon};
use crate::desktop_look::{Look, font, paint, rows, scaled};
use crate::recap::{Chapter, Range};
use eframe::egui::{
    Align2, Layout, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo,
    pos2, vec2,
};

pub(super) const LABEL: f32 = 11.0;
const TOOL: f32 = 34.0;
pub(super) const HEIGHT: f32 = 31.0;
const GAP: f32 = 5.0;
/// Between the parts at one side.
const APART: f32 = 8.0;
/// The button that stops a video, at least.
const STOP: f32 = 58.0;

/// How far the name of each chapter and of each button has come in.
#[derive(Default)]
pub(super) struct Names {
    chapters: Vec<f32>,
    tools: [f32; 3],
    stop: f32,
}

/// A strip of buttons at `at`, of which at most one was pressed.
pub(super) fn strip(
    ui: &mut Ui,
    film: &mut Film,
    id: &str,
    rect: Rect,
    buttons: &[(String, bool, f32)],
) -> Option<usize> {
    rows::segment_strip(ui, rect);
    let builder = UiBuilder::new().max_rect(rect.shrink(3.0)).id_salt(id);
    let layout = Layout::left_to_right(eframe::egui::Align::Center);
    let mut ui = ui.new_child(builder.layout(layout));
    ui.spacing_mut().item_spacing.x = 2.0;
    let mut pressed = None;
    for (index, (name, on, width)) in buttons.iter().enumerate() {
        let button = rows::segment_button(&mut ui, LABEL, name, *on, *width);
        keep_arrows(&ui, &button, film);
        if button.clicked() {
            pressed = Some(index);
        }
    }
    pressed
}

/// How wide a strip of these buttons is.
fn wide(buttons: &[(String, bool, f32)]) -> f32 {
    let widths = buttons.iter().map(|(.., width)| width + 2.0);
    if buttons.is_empty() {
        0.0
    } else {
        widths.sum::<f32>() + 4.0
    }
}

impl Page {
    pub(super) fn draw_bar(&mut self, ui: &mut Ui, film: &mut Film, area: Rect) {
        let narrow = ui.ctx().viewport_rect().width() <= 860.0;
        let button = |name: String, on: bool| {
            let width = rows::segment_width(ui, LABEL, &name);
            (name, on, width)
        };
        let ranges = film.snap.available.clone();
        let mut periods = Vec::new();
        if ranges.len() > 1 {
            periods.extend(ranges.iter().map(|&range| {
                let name = match range {
                    Range::Year(year) => year.to_string(),
                    Range::Rolling => phrase(ui, "365 days").to_owned(),
                };
                button(name, range == film.snap.range)
            }));
        }
        let chapter = self.chapter();
        let several = film.snap.devices.len() > 1;
        let named = matches!(chapter, Chapter::Peak | Chapter::Projects)
            || chapter == Chapter::Year && several;
        let mut hides = Vec::new();
        if named {
            hides.push(button(phrase(ui, "Hide names").to_owned(), self.hide_names));
        }
        let gap = if narrow { 12.0 } else { 22.0 };
        let (periods_width, hides_width) = (wide(&periods), wide(&hides));
        let both = if periods.is_empty() || hides.is_empty() {
            0.0
        } else {
            APART
        };
        let left = periods_width + both + hides_width;
        let tools = 3.0 * TOOL + 10.0;
        let right = tools + self.video_width(ui, film);
        // The chapters stay in the middle as long as both sides have the room they need.
        let room = area.width() - 2.0 * gap;
        let track = (room - left - right).clamp(0.0, 560.0);
        let start = if narrow {
            left
        } else {
            ((room - track) / 2.0).max(left).min(room - track - right)
        };
        let track = if narrow { room - left - right } else { track };
        let bottom = area.bottom() - BAR;
        let strip_at =
            |x: f32, width: f32| Rect::from_min_size(pos2(x, bottom - HEIGHT), vec2(width, HEIGHT));

        let at = strip_at(area.left(), periods_width);
        if !periods.is_empty()
            && let Some(index) = strip(ui, film, "recap-periods", at, &periods)
        {
            self.range = Some(ranges[index]);
            self.chapter = None;
        }
        let at = strip_at(area.left() + periods_width + both, hides_width);
        if !hides.is_empty() && strip(ui, film, "recap-names", at, &hides).is_some() {
            self.hide_names = !self.hide_names;
            film.since = f64::INFINITY;
            self.tell(ui, film);
        }
        let from = area.left() + start + gap;
        self.draw_chapters(ui, film, strip_at(from, track));
        self.draw_video(ui, film, strip_at(area.right() - right, right - tools));
        let tools = strip_at(area.right() - tools, tools);
        self.draw_tools(ui, film, tools.shrink2(vec2(0.0, 1.0)));
    }

    /// The words about a video, while the card with its button isn't there.
    fn video_words(&self, ui: &Ui, film: &Film) -> [Option<String>; 2] {
        if self.chapter() == Chapter::Finale && !self.early(film) {
            return [None, None];
        }
        let failed = self.video.failed();
        let percent = self.video.percent();
        [
            failed.then(|| phrase(ui, video::FAILURE).to_owned()),
            percent.map(|percent| format!("{percent}%")),
        ]
    }

    fn video_width(&self, ui: &Ui, film: &Film) -> f32 {
        let wide = |words: String, size| {
            let font = font(ui, size);
            let words = ui.painter().layout_no_wrap(words, font, film.theme.text);
            words.size().x
        };
        let [failure, percent] = self.video_words(ui, film);
        failure.map_or(0.0, |words| wide(words, 12.0) + APART)
            + percent.map_or(0.0, |words| {
                (wide(words, LABEL) + 38.0).max(STOP) + 6.0 + APART
            })
    }

    fn draw_video(&mut self, ui: &mut Ui, film: &mut Film, mut rect: Rect) {
        let theme = film.theme;
        let [failure, percent] = self.video_words(ui, film);
        if let Some(words) = failure {
            let size = font(ui, 12.0);
            let at = rect.left_center();
            let label = ui
                .painter()
                .text(at, Align2::LEFT_CENTER, &words, size, theme.quiet);
            let status = ui.interact(label, ui.scope_id().with("video-status"), Sense::hover());
            status.widget_info(|| WidgetInfo::labeled(Role::Label, true, &words));
            rect.min.x = label.right() + APART;
        }
        let Some(percent) = percent else {
            return;
        };
        rect.max.x -= APART;
        rows::segment_strip(ui, rect);
        let place = rect.shrink(3.0);
        let stop = ui.interact(place, ui.scope_id().with("video-stop"), Sense::click());
        let name = phrase(ui, "Cancel");
        stop.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        keep_arrows(ui, &stop, film);
        let over = stop.hovered() || stop.has_focus();
        let ink = theme.text.gamma_multiply(if over { 0.92 } else { 0.62 });
        let words = ui.painter().layout_no_wrap(percent, font(ui, LABEL), ink);
        let left = place.center().x - (15.0 + GAP + words.size().x) / 2.0;
        let icon = pos2(left + 7.5, place.center().y);
        let icon = Rect::from_center_size(icon, vec2(15.0, 15.0));
        paint(ui.painter(), icons::RECAP_STOP, icon, ink);
        let at = pos2(icon.right() + GAP, place.center().y - words.size().y / 2.0);
        ui.painter().galley(at, words, ink);
        if stop.has_focus() {
            focus(ui, Look::of(ui), place);
        }
        let shows = film.fades.step(&mut film.names.stop, over, 0.16);
        let ink = theme.text.gamma_multiply(shows);
        let at = pos2(place.center().x, place.top() - 9.0);
        let size = font(ui, 10.5);
        ui.painter()
            .text(at, Align2::CENTER_BOTTOM, name, size, ink);
        if stop.clicked() {
            self.video.cancel();
        }
    }

    fn draw_chapters(&mut self, ui: &mut Ui, film: &mut Film, track: Rect) {
        let (look, theme) = (Look::of(ui), film.theme);
        let chapters = film.snap.chapters.clone();
        let current = self.index(film);
        let width = (track.width() + GAP) / chapters.len() as f32;
        let stops: Vec<Response> = chapters
            .iter()
            .enumerate()
            .map(|(index, &chapter)| {
                let at = track.left_top() + vec2(width * index as f32, 0.5);
                let rect = Rect::from_min_size(at, vec2((width - GAP).max(1.0), 30.0));
                let stop =
                    ui.interact(rect, ui.scope_id().with(("chapter", index)), Sense::click());
                let name = chapter_name(chapter).say(film.compact.language);
                let on = index == current;
                stop.widget_info(|| WidgetInfo::selected(Role::Button, true, on, name));
                stop
            })
            .collect();
        for stop in &stops {
            keep_arrows(ui, stop, film);
        }
        let over = |stop: &Response| stop.hovered() || stop.has_focus();
        let other = stops.iter().any(over);
        film.names.chapters.resize(stops.len(), 0.0);
        for (index, (stop, chapter)) in stops.iter().zip(chapters).enumerate() {
            let on = index == current;
            let line = Rect::from_min_size(
                stop.rect.min + vec2(0.0, 14.0),
                vec2(stop.rect.width(), 2.0),
            );
            let ink = if stop.hovered() {
                theme.text.gamma_multiply(0.7)
            } else if on {
                theme.text
            } else {
                look.line(if index < current { 0.5 } else { 0.2 })
            };
            ui.painter().rect_filled(line, 1, ink);
            if stop.has_focus() {
                focus(ui, look, stop.rect);
            }
            let shown = over(stop) || on && !other;
            let shows = film
                .fades
                .step(&mut film.names.chapters[index], shown, 0.16);
            let ink = if on { theme.text } else { theme.quiet };
            let at = pos2(stop.rect.center().x, stop.rect.bottom() - 21.0);
            let name = chapter_name(chapter).say(film.compact.language);
            let font = font(ui, 10.5);
            let ink = ink.gamma_multiply(shows);
            ui.painter()
                .text(at, Align2::CENTER_BOTTOM, name, font, ink);
        }
        if let Some(index) = stops.iter().position(Response::clicked) {
            self.replay(ui, film, index);
        }
    }

    fn draw_tools(&mut self, ui: &mut Ui, film: &mut Film, rect: Rect) {
        rows::segment_strip(ui, rect);
        let (look, theme) = (Look::of(ui), film.theme);
        let index = self.index(film);
        let end = index + 1 == film.snap.chapters.len();
        let play = match (self.playing, end) {
            (true, _) => (icons::RECAP_PAUSE, "Pause", true),
            (false, true) => (icons::REPLAY, "Replay", true),
            (false, false) => (icons::RECAP_PLAY, "Autoplay", true),
        };
        let tools: [(Icon, &str, bool); 3] = [
            (icons::PREVIOUS, "Previous", index > 0),
            play,
            (icons::NEXT, "Next", !end || self.early(film)),
        ];
        let mut pressed = None;
        for (at, (icon, name, enabled)) in tools.into_iter().enumerate() {
            let corner = rect.min + vec2(3.0 + (TOOL + 2.0) * at as f32, 3.0);
            let place = Rect::from_min_size(corner, vec2(TOOL, rect.height() - 6.0));
            let id = ui.scope_id().with(("tool", at));
            let sense = if enabled {
                Sense::click()
            } else {
                Sense::hover()
            };
            let tool = ui.interact(place, id, sense);
            let name = phrase(ui, name);
            tool.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
            keep_arrows(ui, &tool, film);
            let over = enabled && (tool.hovered() || tool.has_focus());
            let strength = match (enabled, over) {
                (false, _) => 0.25,
                (true, true) => 0.92,
                _ => 0.62,
            };
            let middle = Rect::from_center_size(place.center(), vec2(15.0, 15.0));
            paint(
                ui.painter(),
                icon,
                middle,
                theme.text.gamma_multiply(strength),
            );
            if tool.has_focus() {
                focus(ui, look, place);
            }
            let shows = film.fades.step(&mut film.names.tools[at], over, 0.16);
            let ink = theme.text.gamma_multiply(shows);
            let label = pos2(place.center().x, place.top() - 9.0);
            let half = ui
                .painter()
                .layout_no_wrap(name.to_owned(), font(ui, 10.5), ink);
            let most = ui.ctx().viewport_rect().right() - 4.0 - half.size().x;
            let left = (label.x - half.size().x / 2.0).min(most);
            let top = label.y - half.size().y.max(scaled(ui, 10.5));
            ui.painter().galley(pos2(left, top), half, ink);
            if tool.clicked() {
                pressed = Some(at);
            }
        }
        match pressed {
            Some(0) => self.back(ui, film),
            Some(1) => self.play(ui, film, !self.playing),
            Some(_) => {
                self.playing = false;
                self.advance(ui, film);
            }
            None => (),
        }
    }
}

fn focus(ui: &Ui, look: Look, rect: Rect) {
    let line = Stroke::new(2.0, look.tint(look.accent, 0.8));
    ui.painter()
        .rect_stroke(rect.expand(2.0), 7, line, StrokeKind::Inside);
}
