//! The recap in the Dashboard: one picture behind the page, one caption and one bar. Everything
//! that takes room is made when the page is looked at, and goes when it isn't.

use super::bar;
use super::card;
use super::data::{Data, Frame};
use super::engine::Canvas;
use super::marks::{Core, Fades, Pin};
use super::particles::Mask;
use super::stage::Stage;
use super::story::{self, Story, Told};
use super::video::{self, Reel};
use crate::desktop_locale::phrase;
use crate::desktop_look::{Look, bold_font, scaled};
use crate::desktop_ui::Compact;
use crate::recap::formations::{Beat, Env, Field, Palette, form};
use crate::recap::{Chapter, Options, Range, Snapshot};
use crate::windows::appearance::Palette as Colors;
use crate::windows::detail_tokens;
use eframe::egui::layers::ShapeIdx;
use eframe::egui::{
    self, Align2, Color32, EventFilter, Id, Key, Modifiers, PointerButton, Popup, Pos2, Rect,
    Response, Sense, Ui, vec2,
};
use std::sync::Arc;
use std::time::Duration;

/// How far the caption and the bar are from the bottom.
const CAPTION: f32 = 74.0;
pub(super) const BAR: f32 = 16.0;
/// The hour the hand of the dial starts at.
pub(super) const NOON: usize = 12;

/// The seconds a chapter holds during playback, after its last picture begins.
fn hold(chapter: Chapter) -> f64 {
    match chapter {
        Chapter::Open => 5.0,
        Chapter::Year | Chapter::Clock => 6.5,
        Chapter::Agent | Chapter::Tools => 8.0,
        Chapter::Models => 8.5,
        Chapter::Peak => 9.0,
        Chapter::Projects => 7.5,
        Chapter::Output | Chapter::Value => 7.0,
        Chapter::Finale => f64::INFINITY,
    }
}

/// The seconds a question stays open. Only a dial that someone may turn waits for playback.
fn ask(chapter: Chapter) -> f64 {
    if chapter == Chapter::Clock { 7.0 } else { 3.6 }
}

pub(super) fn rgb(color: Color32) -> [f64; 3] {
    let [red, green, blue, _] = color.to_array();
    [red, green, blue].map(|part| f64::from(part) / 255.0)
}

pub(super) fn color(rgb: [f64; 3]) -> Color32 {
    let [red, green, blue] = rgb.map(|part| (part * 255.0).round() as u8);
    Color32::from_rgb(red, green, blue)
}

fn luma([red, green, blue]: [f64; 3]) -> f64 {
    red * 0.2126 + green * 0.7152 + blue * 0.0722
}

/// A brand colour that still reads on this surface: marks that are nearly black turn to ink on
/// a dark one, and those that are nearly white do on a light one.
pub(super) fn legible(rgb: [f64; 3], light: bool, ink: [f64; 3]) -> [f64; 3] {
    let l = luma(rgb);
    let most = rgb.into_iter().fold(f64::MIN, f64::max);
    let least = rgb.into_iter().fold(f64::MAX, f64::min);
    if most - least < 0.08 {
        return if light && l > 0.55 || !light && l < 0.5 {
            ink
        } else {
            rgb
        };
    }
    if light && l > 0.42 {
        return rgb.map(|v| v * (0.42 / l));
    }
    if !light && l < 0.3 {
        let k = (0.3 - l) / (1.0 - l);
        return rgb.map(|v| v + (1.0 - v) * k);
    }
    rgb
}

/// Places inside big digits, denser along their outline.
fn glyph(ui: &Ui, text: &str) -> Vec<[f32; 2]> {
    const WIDTH: usize = 900;
    const HEIGHT: usize = 400;
    let mask = Mask::new(ui, text, [WIDTH, HEIGHT], 330.0, WIDTH as f32 - 20.0);
    let (mut fill, mut edge) = (Vec::new(), Vec::new());
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let on = |dx: f64, dy: f64| mask.on(x as f64 + dx, y as f64 + dy);
            if !on(0.0, 0.0) {
                continue;
            }
            let inside = on(-2.0, 0.0) && on(2.0, 0.0) && on(0.0, -2.0) && on(0.0, 2.0);
            let place = [
                (x as f32 / WIDTH as f32 - 0.5) * 2.5,
                (0.5 - y as f32 / HEIGHT as f32) * 2.5 * (HEIGHT as f32 / WIDTH as f32),
            ];
            if inside { &mut fill } else { &mut edge }.push(place);
        }
    }
    if !edge.is_empty() {
        let copies = (fill.len() as f64 / edge.len() as f64).round().max(1.0);
        fill.extend(edge.repeat(copies as usize));
    }
    fill
}

/// How much there is to tell, cheaply.
fn weigh(data: &Data) -> [f64; 5] {
    let days = &data.history().days;
    let sessions = data.sessions();
    [
        days.iter().map(|day| day.tokens).sum(),
        days.iter().map(|day| day.cost).sum(),
        sessions.len() as f64,
        sessions.iter().map(|session| session.tokens).sum(),
        data.values.values().map(|value| value.multiple).sum(),
    ]
}

/// A story on screen keeps its figures until they would read differently.
fn outgrown(next: [f64; 5], last: [f64; 5]) -> bool {
    let grown = |(next, last): (f64, f64)| (next - last).abs() > 0.05 * next.max(last);
    next.into_iter().zip(last).any(grown)
}

/// What the reader chose. It outlasts a visit.
#[derive(Default)]
pub(in crate::windows) struct Page {
    pub(super) range: Option<Range>,
    /// The range that was on, picked or not.
    shown: Option<Range>,
    from_start: bool,
    pub(super) chapter: Option<Chapter>,
    /// The chapters whose question was answered.
    seen: Vec<Chapter>,
    pub(super) guess: Option<usize>,
    pub(super) playing: bool,
    pub(super) hide_names: bool,
    pub(super) card: card::Choice,
    film: Option<Box<Film>>,
    pub(super) video: video::Export,
    /// Set while this page is drawn for a video, which nobody can touch.
    pub(super) reel: Option<Reel>,
    #[cfg(test)]
    calm: bool,
}

/// The colours of the window.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Theme {
    pub light: bool,
    pub text: Color32,
    /// Second lines.
    pub quiet: Color32,
    pub accent: Color32,
    pub panel: Color32,
}

impl Theme {
    fn of(ui: &Ui) -> Self {
        let look = Look::of(ui);
        let light = luma(rgb(look.text)) < 0.5;
        let chart = Colors::workspace(ui).chart;
        let darker = |part: u8, dark: f32| (f32::from(part) * 0.72 + dark * 0.28).round() as u8;
        Self {
            light,
            text: look.text,
            quiet: look.readable(),
            accent: if light {
                Color32::from_rgb(
                    darker(chart.r(), 0.0),
                    darker(chart.g(), 48.0),
                    darker(chart.b(), 92.0),
                )
            } else {
                chart
            },
            panel: Color32::from_rgb(look.panel.r(), look.panel.g(), look.panel.b()),
        }
    }
}

/// The story while it is on.
pub(super) struct Film {
    pub frame: Frame,
    seen_data: Arc<Data>,
    weight: [f64; 5],
    pub compact: Compact,
    pub theme: Theme,
    text_scale: f32,
    pub snap: Snapshot,
    pub field: Field,
    glyph: Vec<[f32; 2]>,
    pub palette: Palette,
    /// The brand colour of each tool, before it is made to fit the window.
    pub brands: Vec<[f64; 3]>,
    pub canvas: Canvas,
    pub stage: Stage,
    beat: usize,
    pub told: Told,
    /// The seconds until the picture comes, and since it was asked for.
    pub wait: f64,
    pub since: f64,
    dwell: f64,
    last: Option<f64>,
    pub pins: Vec<Pin>,
    pub core: Core,
    /// How far the name of the day under the pointer has come in, and which it is.
    pub day: (f32, Option<(usize, Pos2)>),
    pub fades: Fades,
    pub copy: Option<Rect>,
    pub pointer: Option<Pos2>,
    /// The hand of the dial is being turned.
    turning: bool,
    pub names: bar::Names,
    pub export: card::Export,
    /// What had the focus on this page.
    focused: Option<Id>,
}

/// Keeps the arrow keys for the page while one of its controls has the focus.
pub(super) fn keep_arrows(ui: &Ui, response: &Response, film: &mut Film) {
    if response.has_focus() {
        film.focused = Some(response.id);
        let filter = EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            ..EventFilter::default()
        };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, filter));
    }
}

impl Film {
    pub(super) fn story(&self, hide_names: bool) -> Story<'_> {
        Story {
            snap: &self.snap,
            field: &self.field,
            compact: self.compact,
            currency: self.frame.currency,
            hide_names,
            shared: self.frame.data.shared,
        }
    }

    fn beats(&self, chapter: Chapter) -> &'static [Beat] {
        Beat::of(chapter, &self.snap)
    }

    fn paint_with(&mut self, ui: &Ui, theme: Theme) {
        let colors = Colors::workspace(ui);
        self.theme = theme;
        let brand = |id: &str| {
            let tool = story::known_tool(id);
            rgb(tool.map_or_else(|| colors.vendor(id), |tool| colors.tool_color(tool)))
        };
        self.brands = self
            .snap
            .tools
            .iter()
            .map(|tool| brand(&tool.name))
            .collect();
        let ink = rgb(theme.text);
        let tools = self.brands.iter();
        self.palette = Palette {
            ink,
            accent: rgb(theme.accent),
            tools: tools.map(|&tool| legible(tool, theme.light, ink)).collect(),
        };
        self.stage.light = theme.light;
        self.stage.ink = ink;
    }
}

impl Page {
    /// Plays the default year from its opening, once there is something to tell.
    pub(in crate::windows) fn play_from_start(&mut self) {
        self.range = None;
        self.from_start = true;
    }

    /// Nobody sees the page now. What was chosen stays, and the rest goes.
    pub(in crate::windows) fn rest(&mut self) {
        self.film = None;
    }

    /// Whether Windows shows no animations.
    fn still(&self) -> bool {
        #[cfg(test)]
        return self.calm;
        #[cfg(not(test))]
        !(self.reel.is_some() || crate::windows::motion::allowed())
    }

    pub(super) fn chapter(&self) -> Chapter {
        self.chapter.unwrap_or(Chapter::Open)
    }

    pub(super) fn revealed(&self) -> bool {
        self.seen.contains(&self.chapter())
    }

    /// Whether the chapter still has a picture to come.
    pub(super) fn early(&self, film: &Film) -> bool {
        film.beat + 1 < film.beats(self.chapter()).len()
    }

    /// The room this chapter's longest label takes, in the language and the money it is in.
    fn gutter(&self, ui: &Ui, film: &Film) -> f64 {
        let told = film.story(self.hide_names).tell(self.chapter(), true, None);
        let font = bold_font(ui, 13.0);
        let width = |(_, label): &(_, story::Label)| {
            let text = format!("{} {} {}", label.name, label.value, label.cost);
            let text = ui
                .painter()
                .layout_no_wrap(text, font.clone(), Color32::WHITE);
            f64::from(text.size().x)
        };
        44.0 + told.labels.iter().map(width).fold(0.0, f64::max)
    }

    /// Puts a picture on. `hold` redraws what is already there, `keep` stays with this picture
    /// of the chapter, and `onward` moves on through the story.
    fn roll(&mut self, ui: &Ui, film: &mut Film, [hold, keep, onward]: [bool; 3]) {
        let chapter = self.chapter();
        let beats = film.beats(chapter);
        let still = film.stage.still;
        if !keep && !hold {
            film.beat = if still { beats.len() - 1 } else { 0 };
        }
        if still && chapter == Chapter::Output && !self.revealed() {
            self.seen.push(chapter);
        }
        film.beat = film.beat.min(beats.len() - 1);
        let next = form(
            beats[film.beat],
            &film.field,
            &Env {
                snap: &film.snap,
                palette: &film.palette,
                glyph: &film.glyph,
                size: film.stage.size(),
                gutter: self.gutter(ui, film),
                revealed: self.revealed(),
                still: false,
            },
        );
        let wait = film.stage.show(next, hold, onward);
        if hold {
            film.since = f64::INFINITY;
        } else {
            // The eclipse moves aside before its words come in.
            let aside = chapter == Chapter::Finale && keep && !still;
            film.wait = if wait == 0.0 && aside { 1.1 } else { wait };
            film.since = 0.0;
            film.dwell = -film.wait;
        }
        self.tell(ui, film);
        if !hold {
            film.export.rest();
        }
    }

    /// Finds the words of the picture that is on.
    pub(super) fn tell(&self, ui: &Ui, film: &mut Film) {
        let (chapter, revealed) = (self.chapter(), self.revealed());
        film.told = film
            .story(self.hide_names)
            .tell(chapter, revealed, self.guess);
        let live = chapter == Chapter::Year && self.early(film);
        Pin::place_all(ui, film, live);
    }

    /// Moves to another chapter.
    pub(super) fn go(&mut self, ui: &Ui, film: &mut Film, index: usize) {
        let chapters = &film.snap.chapters;
        let next = chapters[index.min(chapters.len() - 1)];
        let now = self.chapter();
        if next == now {
            return;
        }
        self.chapter = Some(next);
        // Playback ends where the story does. A video shows the end for a while.
        if next == Chapter::Finale && self.reel.is_none() {
            self.playing = false;
        }
        if next == Chapter::Clock && self.reel.is_some() {
            self.seen.push(next);
        }
        if next == Chapter::Output {
            self.seen.retain(|chapter| *chapter != Chapter::Output);
        }
        self.roll(ui, film, [false, false, next > now]);
    }

    pub(super) fn index(&self, film: &Film) -> usize {
        let chapters = &film.snap.chapters;
        let at = chapters.iter().position(|&id| id == self.chapter());
        at.unwrap_or(0)
    }

    pub(super) fn reveal(&mut self, ui: &Ui, film: &mut Film) {
        if !self.revealed() {
            self.seen.push(self.chapter());
            self.roll(ui, film, [false, true, false]);
        }
    }

    /// Goes one step on: what this chapter is doing is finished before it is left.
    pub(super) fn advance(&mut self, ui: &Ui, film: &mut Film) {
        if self.chapter() == Chapter::Clock && !self.revealed() {
            self.reveal(ui, film);
        } else if self.early(film) {
            film.beat = film.beats(self.chapter()).len() - 1;
            self.roll(ui, film, [false, true, false]);
        } else {
            self.go(ui, film, self.index(film) + 1);
        }
    }

    pub(super) fn back(&mut self, ui: &Ui, film: &mut Film) {
        self.playing = false;
        self.go(ui, film, self.index(film).saturating_sub(1));
    }

    /// Shows a chapter from its beginning.
    pub(super) fn replay(&mut self, ui: &Ui, film: &mut Film, index: usize) {
        self.playing = false;
        if index == self.index(film) {
            self.roll(ui, film, [false; 3]);
        } else {
            self.go(ui, film, index);
        }
    }

    pub(super) fn play(&mut self, ui: &Ui, film: &mut Film, on: bool) {
        if on && self.chapter() == Chapter::Finale {
            self.chapter = Some(Chapter::Open);
            self.seen.clear();
            self.guess = None;
            self.roll(ui, film, [false; 3]);
        }
        self.playing = on;
        film.dwell = 0.0;
        film.stage.pause(!on);
    }

    pub(super) fn set_guess(&mut self, hour: usize) {
        self.guess = Some(hour % 24);
        self.playing = false;
    }

    /// Lets the story move on by itself.
    fn clockwork(&mut self, ui: &Ui, film: &mut Film, dt: f64) {
        let chapter = self.chapter();
        film.dwell += dt;
        let (ask, hold) = if self.reel.is_some() {
            (video::ASK, video::hold(chapter))
        } else {
            (ask(chapter), hold(chapter))
        };
        self.follow_reel(film, hold);
        if self.early(film) {
            let late = film.stage.view().map_or(0.0, |view| view.late);
            let seconds = film.stage.shape().map_or(5.0, |shape| shape.seconds);
            if film.stage.time() - late >= seconds {
                film.beat += 1;
                self.roll(ui, film, [false, true, false]);
            }
            return;
        }
        let asks = !self.revealed() && film.dwell > ask;
        if chapter == Chapter::Output && asks {
            self.reveal(ui, film);
        } else if !self.playing {
        } else if chapter == Chapter::Clock && !self.revealed() {
            if asks {
                self.reveal(ui, film);
            }
        } else if film.dwell > hold {
            self.go(ui, film, self.index(film) + 1);
        }
    }

    /// Notes how much of a video is there.
    fn follow_reel(&mut self, film: &Film, hold: f64) {
        let beats = film.beats(self.chapter()).len() as f64;
        let share = if self.early(film) {
            let late = film.stage.view().map_or(0.0, |view| view.late);
            let seconds = film.stage.shape().map_or(5.0, |shape| shape.seconds);
            (film.stage.time() - late) / seconds.max(0.5)
        } else {
            film.dwell / hold.max(0.5)
        };
        let told = self.index(film) as f64 + (film.beat as f64 + share.clamp(0.0, 1.0)) / beats;
        let ends = self.chapter() == Chapter::Finale && !self.early(film) && film.dwell > hold;
        if let Some(reel) = &mut self.reel {
            reel.told = reel.told.max(told / film.snap.chapters.len() as f64);
            reel.over |= ends;
        }
    }

    /// Makes the story out of the data, or `None` when there is nothing to tell.
    fn build(&mut self, ui: &Ui, frame: &Frame, compact: Compact, theme: Theme) -> Option<Film> {
        let data = &frame.data;
        let mut snap = Snapshot::new(
            data.history(),
            &Options {
                today: data.key.today,
                range: self.range,
                sessions: data.sessions(),
                values: &|year| data.values.get(&year).copied(),
                notes: &data.notes,
            },
        )?;
        if self.reel.as_ref().is_some_and(|reel| reel.hide_cost) {
            snap.cost = None;
            snap.value = None;
            snap.chapters.retain(|chapter| *chapter != Chapter::Value);
        }
        let field = Field::new(&snap);
        let text = match snap.range {
            Range::Year(year) => year.to_string(),
            Range::Rolling => "365".to_owned(),
        };
        let mut stage = Stage::new();
        stage.set_field(field.seed.clone());
        if self.reel.is_some() {
            stage.edge = video::STAGE_EDGE;
            stage.steady = true;
        }
        Some(Film {
            frame: frame.clone(),
            seen_data: Arc::clone(data),
            weight: weigh(data),
            compact,
            theme,
            text_scale: scaled(ui, 1.0),
            glyph: glyph(ui, &text),
            palette: Palette {
                ink: [0.0; 3],
                accent: [0.0; 3],
                tools: Vec::new(),
            },
            brands: Vec::new(),
            canvas: Canvas::default(),
            stage,
            beat: 0,
            told: Told::default(),
            wait: 0.0,
            since: 0.0,
            dwell: 0.0,
            last: None,
            pins: Vec::new(),
            core: Core::default(),
            day: (0.0, None),
            fades: Fades::default(),
            copy: None,
            pointer: None,
            turning: false,
            names: bar::Names::default(),
            export: card::Export::default(),
            focused: None,
            snap,
            field,
        })
    }

    /// Starts the story, or goes on with it when the same one was on before.
    fn start(&mut self, ui: &Ui, frame: &Frame, compact: Compact, theme: Theme, size: [f64; 2]) {
        let was = self.film.take();
        let Some(mut film) = self.build(ui, frame, compact, theme) else {
            self.playing = false;
            return;
        };
        if let Some(was) = &was {
            // The graphics card keeps its programs.
            film.canvas = was.canvas.clone();
        }
        film.stage.still = self.still();
        film.stage.resize(size);
        film.paint_with(ui, theme);
        let range = Some(film.snap.range);
        let same_range = self.shown == range;
        self.shown = range;
        // Only a pick is kept, so that the default can change with the calendar.
        if self.range != range {
            self.range = None;
        }
        let at = self.chapter.filter(|at| film.snap.chapters.contains(at));
        let same = at.is_some() && same_range && !self.from_start;
        if !same {
            self.seen.clear();
            self.guess = None;
            self.chapter = Some(Chapter::Open);
        }
        if same {
            film.beat = was.map_or(usize::MAX, |was| was.beat);
        }
        self.roll(ui, &mut film, [same, false, false]);
        if std::mem::take(&mut self.from_start) {
            self.play(ui, &mut film, true);
        }
        self.film = Some(Box::new(film));
    }

    /// Follows the data, the settings and the size of the window.
    fn follow(&mut self, ui: &Ui, frame: &Frame, size: [f64; 2]) {
        let compact = detail_tokens::compact(ui);
        let theme = (self.reel.as_ref()).map_or_else(|| Theme::of(ui), |reel| reel.theme);
        let current = self.film.as_deref().is_some_and(|film| {
            film.frame.data.key.scope == frame.data.key.scope
                && film.frame.data.key.today == frame.data.key.today
                && film.frame.data.key.language == frame.data.key.language
                && self.range.is_none_or(|range| range == film.snap.range)
                // Picking a range starts it, even the one that is on.
                && self.chapter.is_some()
                && !self.from_start
                && (Arc::ptr_eq(&film.seen_data, &frame.data)
                    || !outgrown(weigh(&frame.data), film.weight))
        });
        if !current {
            let moved = self
                .film
                .as_deref()
                .is_some_and(|film| film.frame.data.key.scope != frame.data.key.scope);
            if moved {
                self.range = None;
                self.chapter = None;
            }
            self.start(ui, frame, compact, theme, size);
            return;
        }
        let Some(mut film) = self.film.take() else {
            return;
        };
        film.seen_data = Arc::clone(&frame.data);
        let text_scale = scaled(ui, 1.0);
        let still = self.still();
        let mut again = film.stage.resize(size);
        if film.theme != theme || std::mem::replace(&mut film.text_scale, text_scale) != text_scale
        {
            film.paint_with(ui, theme);
            again = true;
        }
        if film.compact != compact || film.frame.currency != frame.currency {
            film.compact = compact;
            film.frame.currency = frame.currency;
            film.export.version += 1;
            again = true;
        }
        if film.stage.still != still {
            film.stage.still = still;
            if still {
                film.beat = usize::MAX;
            }
            again = true;
        }
        if again {
            self.roll(ui, &mut film, [true, false, false]);
        }
        self.film = Some(film);
    }

    /// Draws the page. The picture goes to `back`, behind all of the window.
    pub(in crate::windows) fn show(&mut self, ui: &mut Ui, frame: &Frame, back: ShapeIdx) {
        let window = ui.ctx().viewport_rect();
        let side = if self.reel.is_some() {
            video::SIDE
        } else {
            22.0 + (window.width() - 1380.0).max(0.0) * 0.5
        };
        let mut stage = window;
        stage.min.y = ui.available_rect_before_wrap().top();
        self.follow(ui, frame, [window.width(), window.height()].map(f64::from));
        let Some(mut film) = self.film.take() else {
            nothing_yet(ui, stage);
            return;
        };
        ui.scope_builder(egui::UiBuilder::new().max_rect(stage), |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            if film.canvas.needs_scene() {
                let since = film.since;
                film.stage.set_field(film.field.seed.clone());
                self.roll(ui, &mut film, [true, false, false]);
                film.since = since;
            }
            self.touch(ui, &mut film, stage);
            self.keys(ui, &mut film);
            let now = ui.input(|input| input.time);
            let elapsed = now - film.last.replace(now).unwrap_or(now);
            let moves = moves_once(ui) && {
                let still = film.stage.still;
                let dt = elapsed.min(if still { 0.3 } else { 0.1 });
                self.clockwork(ui, &mut film, dt);
                film.since += dt;
                film.stage.tick(elapsed)
            };
            film.focused = None;
            let area = Rect::from_min_max(stage.min, stage.max).shrink2(vec2(side, 0.0));
            film.fades = Fades {
                dt: if moves_once(ui) { elapsed as f32 } else { 0.0 },
                still: film.stage.still,
                moving: false,
            };
            let plates = self.words(ui, &mut film, area);
            let scale = f64::from(ui.pixels_per_point());
            if let Some(shot) = film.stage.frame(scale, plates) {
                let Film { canvas, stage, .. } = &mut *film;
                let picture = canvas.paint(ui.ctx(), window, &mut stage.orders, shot);
                ui.painter().set(back, picture);
            }
            let mut export = std::mem::take(&mut film.export);
            if self.chapter() == Chapter::Finale && self.reel.is_none() {
                export.follow(ui, self.card, &film_of(&film, self));
            }
            film.export = export;
            self.wake(ui, &film, moves);
        });
        self.film = Some(film);
    }

    /// Asks for the next frame, when there is something to move in it.
    fn wake(&self, ui: &Ui, film: &Film, moves: bool) {
        if ui.input(|input| input.viewport().visible() == Some(false)) {
            return;
        }
        let coming = !film.stage.still && film.since < film.wait + 1.5;
        let asks = self.chapter() == Chapter::Output && !self.revealed();
        if moves || coming || film.fades.moving || film.export.waits() {
            ui.ctx().request_repaint();
        } else if self.playing || asks || self.early(film) {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
    }

    fn words(&mut self, ui: &mut Ui, film: &mut Film, area: Rect) -> Vec<([f32; 4], f32)> {
        let Some(view) = film.stage.view() else {
            return Vec::new();
        };
        let mut below = area;
        let (under, over) = if self.reel.is_some() {
            (video::CAPTION, video::TOP)
        } else {
            (CAPTION, 4.0)
        };
        below.max.y -= under;
        self.caption(ui, film, below);
        let plates = super::marks::draw(ui, film, &view, area.top() + over);
        self.draw_core(ui, film, &view);
        if self.reel.is_some() {
            video::draw_brand(ui, film.theme.quiet, area);
        } else {
            super::marks::draw_day(ui, film, self.hide_names, &view);
            self.draw_bar(ui, film, area);
        }
        plates
    }

    /// The pointer over the picture: a click goes on, dragging turns the camera or the dial.
    fn touch(&mut self, ui: &mut Ui, film: &mut Film, stage: Rect) {
        let id = ui.scope_id().with("stage");
        let area = ui.interact(stage, id, Sense::click_and_drag());
        film.pointer = area.hover_pos().filter(|_| area.contains_pointer());
        let over = ui.input(|input| input.pointer.latest_pos());
        let over = over.filter(|at| stage.contains(*at) || area.is_pointer_button_down_on());
        let point = |at: Pos2| [at.x, at.y].map(f64::from);
        film.stage.point(over.map(point));
        let pressed = area.is_pointer_button_down_on()
            && ui.input(|input| input.pointer.button_down(PointerButton::Primary));
        let Some(at) = over.filter(|_| pressed) else {
            film.stage.hold(false);
            let turned = std::mem::take(&mut film.turning);
            if area.clicked() && !turned {
                self.playing = false;
                self.advance(ui, film);
            }
            return;
        };
        let asks = self.chapter() == Chapter::Clock && !self.revealed();
        if let Some((middle, radius)) = film.core.at.filter(|_| asks) {
            let begins = ui.input(|input| input.pointer.primary_pressed());
            film.turning |= begins && at.distance(middle) < radius * 1.5;
            if film.turning {
                let away = at - middle;
                let round = away.x.atan2(-away.y) / std::f32::consts::TAU;
                self.set_guess((round.rem_euclid(1.0) * 24.0).round() as usize);
                return;
            }
        }
        if area.dragged() {
            let (by, dt) = (area.drag_delta(), ui.input(|input| input.stable_dt));
            film.stage.drag([by.x, by.y].map(f64::from), f64::from(dt));
        }
        film.stage.hold(true);
    }

    fn keys(&mut self, ui: &Ui, film: &mut Film) {
        let ctx = ui.ctx();
        let focused = ctx.memory(|memory| memory.focused());
        let covered =
            Popup::is_any_open(ctx) || ctx.memory(|memory| memory.top_modal_layer().is_some());
        if covered || focused != film.focused {
            return;
        }
        let pressed = |key| ui.input_mut(|input| input.consume_key(Modifiers::NONE, key));
        if pressed(Key::ArrowRight) || pressed(Key::PageDown) {
            self.playing = false;
            self.advance(ui, film);
        } else if pressed(Key::ArrowLeft) || pressed(Key::PageUp) {
            self.back(ui, film);
        } else if focused.is_none() && pressed(Key::Space) {
            self.play(ui, film, !self.playing);
        }
    }
}

/// A frame that is laid out twice still moves on once.
fn moves_once(ui: &Ui) -> bool {
    ui.ctx().current_pass_index() == 0
}

fn film_of<'a>(film: &'a Film, page: &Page) -> card::Source<'a> {
    card::Source {
        story: film.story(page.hide_names),
        brands: &film.brands,
        light: film.theme.light,
        ready: page.chapter() == Chapter::Finale
            && !page.early(film)
            && (film.stage.still || film.since > film.wait + 1.9 || film.stage.time() > 2.0),
        canvas: &film.canvas,
    }
}

fn nothing_yet(ui: &Ui, mut stage: Rect) {
    stage.max.y -= 60.0;
    let theme = Theme::of(ui);
    let size = (stage.width() * 0.0275).clamp(23.0, 38.0);
    let at = stage.center();
    let painter = ui.painter();
    let mut font = bold_font(ui, 1.0);
    font.size = size;
    let title = phrase(ui, "Nothing to look back on yet");
    painter.text(at, Align2::CENTER_BOTTOM, title, font, theme.text);
    let body = "Use any tracked AI tool and your year starts taking shape here.";
    let font = crate::desktop_look::font(ui, 13.5);
    let at = at + vec2(0.0, 12.0);
    painter.text(at, Align2::CENTER_TOP, phrase(ui, body), font, theme.quiet);
}

#[cfg(test)]
mod tests;
