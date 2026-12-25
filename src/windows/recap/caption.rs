//! The words of the story, always at the same place like the title of a film.

use super::page::{Film, Page, keep_arrows};
use super::story::{Axis, Row, known_tool};
use crate::desktop_locale::{Language, language, phrase};
use crate::desktop_look::marks::{self, Mark};
use crate::desktop_look::{Look, bold_font, font, scaled};
use crate::recap::Chapter;
use crate::windows::motion;
use eframe::egui::epaint::TextShape;
use eframe::egui::text::{LayoutJob, TextFormat, TextWrapping};
use eframe::egui::{
    Align2, Color32, FontId, Galley, Id, Pos2, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use std::sync::Arc;

/// How long words take to come in.
const ENTER: f64 = 0.72;
const ROW: f32 = 29.0;

/// A line of text and how it is set.
struct Type {
    font: FontId,
    color: Color32,
    /// Shares of the size.
    height: f32,
    spacing: f32,
    width: f32,
}

impl Type {
    fn job(&self, ui: &Ui, words: &str, width: f32) -> LayoutJob {
        let Some(pieces) = pieces(words, language(ui)) else {
            return self.plain(words.to_owned(), width);
        };
        let wide = |words: &str| self.wide(ui, words);
        let (mut lines, mut used) = (String::new(), 0.0);
        for piece in pieces {
            if used > 0.0 && used + wide(piece.trim_end()) > width {
                lines.truncate(lines.trim_end().len());
                lines.push('\n');
                used = 0.0;
            }
            lines.push_str(piece);
            used = if piece.ends_with('\n') {
                0.0
            } else {
                used + wide(piece)
            };
        }
        self.plain(lines, width)
    }

    /// How long the words are on one line.
    fn wide(&self, ui: &Ui, words: &str) -> f32 {
        let words = self.plain(words.to_owned(), f32::INFINITY);
        ui.painter().layout_job(words).size().x
    }

    /// The narrowest lines that break no word. The space after a word has to fit too, or egui
    /// breaks the word at a hyphen.
    fn least(&self, ui: &Ui, words: &str) -> f32 {
        let pieces = pieces(words, language(ui));
        let pieces = pieces.unwrap_or_else(|| words.split_inclusive(char::is_whitespace).collect());
        let wide = pieces.iter().map(|piece| self.wide(ui, piece));
        wide.fold(0.0, f32::max).ceil().min(self.width)
    }

    fn plain(&self, words: String, width: f32) -> LayoutJob {
        let format = TextFormat {
            line_height: Some(self.font.size * self.height),
            extra_letter_spacing: self.font.size * self.spacing,
            ..TextFormat::simple(self.font.clone(), self.color)
        };
        let mut job = LayoutJob::single_section(words, format);
        job.wrap.max_width = width;
        job
    }

    fn set(&self, ui: &Ui, words: &str) -> Arc<Galley> {
        ui.painter().layout_job(self.job(ui, words, self.width))
    }

    /// Lines that don't leave one short word for the last.
    fn pretty(&self, ui: &Ui, words: &str) -> Arc<Galley> {
        let set = self.set(ui, words);
        let last = |set: &Galley| set.rows.last().map_or(0.0, |row| row.size.x);
        let rows = set.rows.len();
        if rows < 2 || last(&set) > self.width / 3.0 {
            return set;
        }
        let least = self.least(ui, words);
        let tried = (1..=12).map(|step| self.width * (1.0 - 0.025 * step as f32));
        let tried = tried.take_while(|width| *width >= least);
        let tried = tried.map(|width| ui.painter().layout_job(self.job(ui, words, width)));
        let mut better = tried.take_while(|tried| tried.rows.len() == rows);
        better
            .find(|tried| last(tried) > last(&set) + 1.0)
            .unwrap_or(set)
    }

    /// Lines about as long as each other.
    fn balanced(&self, ui: &Ui, words: &str) -> Arc<Galley> {
        let set = self.set(ui, words);
        let rows = set.rows.len();
        if rows < 2 {
            return set;
        }
        let least = self.least(ui, words).max(self.width / rows as f32);
        let (mut low, mut high) = (least, self.width);
        while high - low > 4.0 {
            let middle = (low + high) / 2.0;
            let tried = ui.painter().layout_job(self.job(ui, words, middle));
            if tried.rows.len() > rows {
                low = middle;
            } else {
                high = middle;
            }
        }
        ui.painter().layout_job(self.job(ui, words, high))
    }
}

/// Where a line may end in languages that don't put a space between all words: Korean only at its
/// spaces, Japanese between phrases, which mostly end in hiragana, and Chinese anywhere.
fn pieces(words: &str, language: Language) -> Option<Vec<&str>> {
    let hiragana = |c: char| ('\u{3041}'..='\u{309f}').contains(&c);
    let wide = |c: char| c >= '\u{2e80}';
    let ends = |c: char| "、。，．！？：；）」』》】・ー…%°,.!?:;)".contains(c);
    let begins = |c: char| "（「『《【(".contains(c);
    let may_end: &dyn Fn(char, char) -> bool = match language {
        Language::Korean => &|_, _| false,
        Language::Japanese => &|a, b| "、。".contains(a) || hiragana(a) && !hiragana(b),
        Language::TraditionalChinese | Language::SimplifiedChinese => &|a, b| wide(a) || wide(b),
        _ => return None,
    };
    let mut start = 0;
    let mut last = None;
    let mut pieces = Vec::new();
    for (at, next) in words.char_indices() {
        if let Some(before) = last.replace(next)
            && !next.is_whitespace()
            && !ends(next)
            && (before.is_whitespace() || !begins(before) && may_end(before, next))
        {
            pieces.push(&words[start..at]);
            start = at;
        }
    }
    pieces.push(&words[start..]);
    Some(pieces)
}

/// Text on one line, cut short where the room ends.
pub(super) fn cut(ui: &Ui, words: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(words.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}

/// What stands in the caption, from top to bottom.
enum Part {
    /// Lines under each other.
    Words(Vec<Arc<Galley>>),
    Begin,
    Reveal,
    List,
    Axes,
    Card,
}

/// The window's own proportions decide what fits.
#[derive(Clone, Copy)]
pub(super) struct Room {
    pub narrow: bool,
    pub low: bool,
    pub lowest: bool,
    /// Taller than wide: the picture above, the words below.
    pub upright: bool,
}

impl Room {
    pub(super) fn of(ui: &Ui) -> Self {
        let size = ui.ctx().viewport_rect().size();
        Self {
            narrow: size.x <= 860.0,
            low: size.y <= 700.0,
            lowest: size.y <= 600.0,
            upright: size.x / size.y <= 1.1,
        }
    }

    fn small(self) -> bool {
        self.narrow || self.low
    }
}

/// A button of the story.
pub(super) fn button(ui: &mut Ui, rect: Rect, id: Id, words: &str, primary: bool) -> Response {
    let look = Look::of(ui);
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, words));
    let over = response.hovered();
    let (fill, line, ink) = if primary {
        let strength = if over { 0.86 } else { 1.0 };
        let panel = look.panel;
        let ink = Color32::from_rgb(panel.r(), panel.g(), panel.b());
        (
            look.text.gamma_multiply(strength),
            Color32::TRANSPARENT,
            ink,
        )
    } else {
        let fill = look.overlay(if over { 0.12 } else { 0.06 });
        (fill, look.line(0.16), look.text)
    };
    let painter = ui.painter();
    crate::desktop_look::bordered(painter, rect, 9, fill, Stroke::new(1.0, line));
    if response.has_focus() {
        let line = Stroke::new(2.0, look.tint(look.accent, 0.8));
        painter.rect_stroke(rect.expand(3.0), 11, line, StrokeKind::Inside);
    }
    let font = bold_font(ui, 12.0);
    painter.text(rect.center(), Align2::CENTER_CENTER, words, font, ink);
    response
}

/// How large such a button is.
pub(super) fn button_size(ui: &Ui, words: &str) -> eframe::egui::Vec2 {
    let words = cut(
        ui,
        words,
        bold_font(ui, 12.0),
        Color32::WHITE,
        f32::INFINITY,
    );
    vec2(words.size().x.ceil() + 32.0, scaled(ui, 12.0) * 1.3 + 16.0)
}

impl Page {
    /// Draws the words, with their last line at the bottom of `area`.
    pub(super) fn caption(&mut self, ui: &mut Ui, film: &mut Film, area: Rect) {
        let chapter = self.chapter();
        let early = self.early(film);
        // The story ends on its picture. The words come after it.
        if chapter == Chapter::Finale && early {
            film.copy = None;
            film.stage.set_quiet(None);
            return;
        }
        let live = chapter == Chapter::Year && early;
        let room = Room::of(ui);
        let window = ui.ctx().viewport_rect();
        let finale = chapter == Chapter::Finale;
        let width = match (room.upright, finale) {
            (true, _) => area.width(),
            (false, true) => (window.width() * 0.4).min(400.0),
            (false, false) => (window.width() * 0.44).min(480.0),
        };
        let left = if finale {
            area.right() - width
        } else {
            area.left()
        };
        let (mut parts, copy_width) = self.words_of(ui, film, room, width, live);
        if live {
            // The count starts at nothing, but the room kept clear is that of the final figure.
        } else if film.told.list.is_some() {
            parts.push((18.0, Part::List));
        }
        match chapter {
            Chapter::Open => parts.push((20.0, Part::Begin)),
            Chapter::Clock if !self.revealed() => parts.push((20.0, Part::Reveal)),
            Chapter::Finale => {
                if !film.snap.axes.is_empty() {
                    parts.push((if room.low { 12.0 } else { 20.0 }, Part::Axes));
                }
                parts.push((16.0, Part::Card));
            }
            _ => (),
        }
        let axes = if finale {
            film.story(self.hide_names).axes()
        } else {
            Vec::new()
        };
        let height = |ui: &Ui, film: &Film, part: &Part| match part {
            Part::Words(words) => words.iter().map(|words| words.size().y).sum(),
            Part::Begin => button_size(ui, phrase(ui, "Begin")).y,
            Part::Reveal => button_size(ui, phrase(ui, "Reveal")).y,
            Part::List => list_height(ui, film, room),
            Part::Axes => axes_height(ui, axes.len(), room),
            Part::Card => self.card.height(ui, film, room, width),
        };
        let heights: Vec<_> = parts
            .iter()
            .map(|(gap, part)| (*gap, height(ui, film, part)))
            .collect();
        let total: f32 = heights.iter().map(|(gap, height)| gap + height).sum();
        let mut top = area.bottom() - total;
        let start = top;
        let mut wide = copy_width;
        for (index, ((_, part), (gap, height))) in parts.into_iter().zip(heights).enumerate() {
            top += gap;
            let rect = Rect::from_min_size(pos2(left, top), vec2(width, height));
            top += height;
            let delay = [0.24, 0.38, 0.54, 0.66][index.min(3)];
            let come = if film.stage.still {
                1.0
            } else {
                motion::bezier(
                    [0.16, 1.0, 0.3, 1.0],
                    ((film.since - film.wait - delay) / ENTER).clamp(0.0, 1.0),
                )
            } as f32;
            wide = wide.max(match &part {
                Part::Words(_) => 0.0,
                Part::Begin | Part::Reveal => 90.0,
                Part::List => width.min(380.0),
                Part::Axes | Part::Card => width,
            });
            if come == 0.0 {
                continue;
            }
            let rect = rect.translate(vec2(0.0, 10.0 * (1.0 - come)));
            let builder = UiBuilder::new().max_rect(rect).id_salt(("part", index));
            ui.scope_builder(builder, |ui| {
                ui.multiply_opacity(come);
                self.part(ui, film, room, &axes, part, rect);
            });
        }
        let copy = Rect::from_min_max(pos2(left, start), pos2(left + wide, area.bottom()));
        film.copy = Some(copy);
        let sides = [copy.left(), copy.top(), copy.right(), copy.bottom()];
        film.stage.set_quiet(Some(sides.map(f64::from)));
    }

    /// The headline, the cost and the notes, and how wide they get.
    fn words_of(
        &self,
        ui: &Ui,
        film: &Film,
        room: Room,
        width: f32,
        live: bool,
    ) -> (Vec<(f32, Part)>, f32) {
        let theme = film.theme;
        let window = ui.ctx().viewport_rect().width();
        let story = film.story(self.hide_names);
        let asian = matches!(
            film.compact.language,
            Language::TraditionalChinese
                | Language::SimplifiedChinese
                | Language::Japanese
                | Language::Korean
        );
        let bold = |size: f32| FontId::new(size, bold_font(ui, 1.0).family);
        let title = Type {
            font: bold(match (live, room.narrow) {
                (true, _) => (window * 0.046).clamp(30.0, 64.0),
                (false, true) => 23.0,
                _ => (window * 0.0275).clamp(23.0, 38.0),
            }),
            color: theme.text,
            height: if asian { 1.24 } else { 1.16 },
            spacing: match (live, asian) {
                (true, _) => -0.035,
                (false, true) => -0.005,
                _ => -0.022,
            },
            width: if live { f32::INFINITY } else { width },
        };
        let cost = Type {
            font: bold(if live {
                (window * 0.023).clamp(18.0, 32.0)
            } else {
                (window * 0.0165).clamp(15.0, 23.0)
            }),
            color: theme.text.gamma_multiply(0.84),
            height: 1.3,
            spacing: 0.0,
            width: title.width,
        };
        let mut note = Type {
            font: font(ui, if live { 15.0 } else { 13.5 }),
            color: theme.quiet,
            height: 1.6,
            spacing: 0.0,
            width,
        };
        let digit = note.set(ui, "0").size().x;
        note.width = width.min(46.0 * digit);
        let mut parts = Vec::new();
        if live {
            let shape = film.stage.shape();
            let p = shape.map_or(0.0, |shape| shape.progress(film.stage.time()));
            let (tokens, usd, day) = film.field.so_far(&film.snap, p);
            parts.push((0.0, Part::Words(vec![title.set(ui, &story.count(tokens))])));
            if let Some(spent) = &film.snap.cost {
                let spent = story.currency.recap_cost_in_full(usd, spent.total);
                parts.push((6.0, Part::Words(vec![cost.set(ui, &spent)])));
            }
            parts.push((12.0, Part::Words(vec![note.set(ui, &story.day(day))])));
            // The room kept clear is that of the final figure.
            let last = title.set(ui, &story.count(film.snap.tokens));
            return (parts, last.size().x);
        }
        let told = &film.told;
        parts.push((0.0, Part::Words(vec![title.balanced(ui, &told.headline)])));
        if !told.cost.is_empty() {
            parts.push((6.0, Part::Words(vec![cost.set(ui, &told.cost)])));
        }
        if !told.notes.is_empty() {
            let notes = told.notes.iter().map(|words| note.pretty(ui, words));
            parts.push((12.0, Part::Words(notes.collect())));
        }
        let widths = parts.iter().flat_map(|(_, part)| match part {
            Part::Words(words) => &words[..],
            _ => &[],
        });
        let wide = widths.map(|words| words.size().x).fold(0.0, f32::max);
        (parts, wide)
    }

    fn part(
        &mut self,
        ui: &mut Ui,
        film: &mut Film,
        room: Room,
        axes: &[Axis],
        part: Part,
        rect: Rect,
    ) {
        match part {
            Part::Words(words) => {
                let mut at = rect.min;
                for (line, words) in words.into_iter().enumerate() {
                    let id = ui.scope_id().with(("words", line));
                    let label =
                        ui.interact(Rect::from_min_size(at, words.size()), id, Sense::empty());
                    label.widget_info(|| WidgetInfo::labeled(Role::Label, true, words.text()));
                    let next = at + vec2(0.0, words.size().y);
                    // They come into focus as they appear.
                    draw_soft(ui, at, words, film.theme.text, 5.0 * (1.0 - ui.opacity()));
                    at = next;
                }
            }
            Part::Begin | Part::Reveal => {
                let begins = matches!(part, Part::Begin);
                let words = phrase(ui, if begins { "Begin" } else { "Reveal" });
                let place = Rect::from_min_size(rect.min, button_size(ui, words));
                let pressed = button(ui, place, ui.scope_id().with(words), words, true);
                keep_arrows(ui, &pressed, film);
                if pressed.clicked() && begins {
                    self.play(ui, film, true);
                    self.go(ui, film, 1);
                } else if pressed.clicked() {
                    self.reveal(ui, film);
                }
            }
            Part::List => draw_list(ui, film, room, rect),
            Part::Axes => draw_axes(ui, film, room, axes, rect),
            Part::Card => super::card::controls(self, ui, film, room, rect),
        }
    }
}

/// Draws words out of focus by `blur` points, as many faint copies around their place.
fn draw_soft(ui: &Ui, at: Pos2, words: Arc<Galley>, color: Color32, blur: f32) {
    const COPIES: u8 = 13;
    if blur < 0.4 {
        ui.painter().galley(at, words, color);
        return;
    }
    for copy in 0..COPIES {
        let part = (f32::from(copy) + 0.5) / f32::from(COPIES);
        let away = blur * (-2.0 * (1.0 - part).ln()).sqrt();
        // Each copy is a golden angle further around.
        let offset = Vec2::angled(f32::from(copy) * 2.4) * away;
        let shape = TextShape::new(at + offset, words.clone(), color);
        ui.painter().add(shape.with_opacity_factor(0.1));
    }
}

fn rows_of(film: &Film, room: Room) -> &[Row] {
    let rows = film.told.list.as_ref().map_or(&[][..], |(_, rows)| rows);
    &rows[..rows.len().min(if room.small() { 3 } else { 4 })]
}

fn list_height(ui: &Ui, film: &Film, room: Room) -> f32 {
    scaled(ui, 16.0) + 6.0 + scaled(ui, ROW) * rows_of(film, room).len() as f32
}

/// The sessions behind the busiest day.
fn draw_list(ui: &mut Ui, film: &Film, room: Room, mut rect: Rect) {
    // Clicks on the list don't go on with the story.
    ui.interact(rect, ui.scope_id().with("list"), Sense::click());
    rect.set_width(rect.width().min(380.0));
    let (look, theme) = (Look::of(ui), film.theme);
    let title = film.told.list.as_ref().map_or("", |(title, _)| title);
    let painter = ui.painter().clone();
    let head = cut(ui, title, bold_font(ui, 12.0), theme.text, rect.width());
    let mut spoken = title.to_owned();
    painter.galley(rect.min, head, theme.text);
    let mut top = rect.top() + scaled(ui, 16.0) + 6.0;
    for row in rows_of(film, room) {
        let line = Stroke::new(1.0, look.line(0.08));
        painter.hline(rect.x_range(), top + 0.5, line);
        let middle = top + scaled(ui, ROW) / 2.0 + 0.5;
        if let Some(tool) = known_tool(&row.tool) {
            let at = pos2(rect.left() + 5.0, middle);
            marks::paint(
                ui,
                Mark::Tool(tool),
                at,
                10.0,
                theme.text.gamma_multiply(0.78),
            );
        }
        let mut right = rect.right();
        for value in [&row.cost, &row.value]
            .into_iter()
            .filter(|text| !text.is_empty())
        {
            let value = cut(ui, value, font(ui, 12.0), theme.quiet, f32::INFINITY);
            let at = pos2(right - value.size().x, middle - value.size().y / 2.0);
            right = at.x - 9.0;
            painter.galley(at, value, theme.quiet);
        }
        let left = rect.left() + 25.0;
        let name = cut(ui, &row.name, font(ui, 12.0), theme.text, right - left);
        let at = pos2(left, middle - name.size().y / 2.0);
        painter.galley(at, name, theme.text);
        spoken += &format!("\n{}, {} {}", row.name, row.value, row.cost);
        top += scaled(ui, ROW);
    }
    let list = ui.interact(rect, ui.scope_id().with("rows"), Sense::hover());
    list.widget_info(|| WidgetInfo::labeled(Role::Label, true, &spoken));
}

fn axis_height(ui: &Ui, room: Room) -> f32 {
    let padding = if room.low { 12.0 } else { 18.0 };
    let basis = if room.small() { 0.0 } else { scaled(ui, 15.0) };
    padding + scaled(ui, 17.0) + 14.0 + basis
}

fn axes_height(ui: &Ui, count: usize, room: Room) -> f32 {
    let rows = if room.upright {
        count.div_ceil(2)
    } else {
        count
    };
    axis_height(ui, room) * rows as f32
}

/// Where the year lies between two poles.
fn draw_axes(ui: &Ui, film: &Film, room: Room, axes: &[Axis], rect: Rect) {
    let (look, theme) = (Look::of(ui), film.theme);
    let painter = ui.painter();
    let height = axis_height(ui, room);
    let columns = if room.upright { 2 } else { 1 };
    let width = (rect.width() - 24.0 * (columns - 1) as f32) / columns as f32;
    for (index, axis) in axes.iter().enumerate() {
        let (column, row) = (index % columns, index / columns);
        let at = vec2((width + 24.0) * column as f32, height * row as f32);
        let mut top = rect.top() + at.y + if room.low { 6.0 } else { 9.0 };
        let (left, right) = (rect.left() + at.x, rect.left() + at.x + width);
        let first = axis.position < 0.5;
        for (pole, side, on) in [(0, Align2::LEFT_TOP, first), (1, Align2::RIGHT_TOP, !first)] {
            let at = pos2(if pole == 0 { left } else { right }, top);
            let (font, ink) = if on {
                (bold_font(ui, 12.5), theme.text)
            } else {
                (font(ui, 12.5), theme.quiet)
            };
            painter.text(at, side, axis.poles[pole], font, ink);
        }
        top += scaled(ui, 17.0) + 7.0;
        let line = Stroke::new(1.0, look.line(0.24));
        painter.hline(left..=right, top + 0.5, line);
        let dot = pos2(left + width * axis.position as f32, top + 0.5);
        painter.circle_filled(dot, 4.0, theme.accent);
        if !room.small() {
            let at = pos2(left, top + 7.0);
            painter.text(
                at,
                Align2::LEFT_TOP,
                &axis.basis,
                font(ui, 11.0),
                theme.quiet,
            );
        }
        let id = ui.scope_id().with(("axis", index));
        let place = Rect::from_min_size(rect.min + at, vec2(width, height));
        let label = ui.interact(place, id, Sense::hover());
        let spoken = format!("{}. {}", axis.poles[usize::from(!first)], axis.basis);
        label.widget_info(|| WidgetInfo::labeled(Role::Label, true, &spoken));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, RawInput};

    #[test]
    fn a_line_ends_between_words_in_every_language() {
        for (language, words) in [
            (Language::Japanese, "全セッションの|稼働は|合計 |24 |時間"),
            (
                Language::Japanese,
                "1Mトークンの|平均価格は、|10月が |$0.45、|2月が |$0.35。",
            ),
            (
                Language::Japanese,
                "書いたのは |25.4M、|読んだのは |609.5M。|うち|90%は|キャッシュから。",
            ),
            (Language::Korean, "모든 |세션은 |24시간 |동안"),
            (
                Language::SimplifiedChinese,
                "最|贵|的|是 |$2.99，|共 |3 |天|（一|天）。",
            ),
        ] {
            let whole = words.replace('|', "");
            let found = pieces(&whole, language).unwrap();
            assert_eq!(found, words.split('|').collect::<Vec<_>>());
        }
        assert_eq!(pieces("Two words", Language::English), None);
    }

    #[test]
    fn headings_are_even_and_notes_leave_no_word_alone() {
        let ctx = Context::default();
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            let of = |width: f32| Type {
                font: FontId::proportional(20.0),
                color: Color32::WHITE,
                height: 1.2,
                spacing: 0.0,
                width,
            };
            let words = "Your sessions were active for quite a few more hours";
            let whole = of(f32::INFINITY).set(ui, words).size().x;
            let kind = of(whole * 0.9);
            let even = kind.balanced(ui, words);
            assert_eq!(even.rows.len(), 2);
            let apart = even.rows[0].size.x - even.rows[1].size.x;
            assert!(apart.abs() < whole * 0.2, "{apart}");
            // A long name isn't broken to make the lines even.
            let named = of(whole).wide(ui, "a-rather-long-project-name");
            let even = of(named * 1.2).balanced(ui, "a-rather-long-project-name took 69% of it");
            assert_eq!(even.rows.len(), 2);
            assert!((even.rows[0].size.x - named).abs() < 12.0);
            let last = |set: &Galley| set.rows.last().unwrap().size.x;
            let (set, pretty) = (kind.set(ui, words), kind.pretty(ui, words));
            assert_eq!(set.rows.len(), pretty.rows.len());
            assert!(last(&pretty) > last(&set));
        });
        output.textures_delta.clear();
    }

    #[test]
    fn a_line_that_ends_in_the_text_is_counted_anew() {
        let (root, ctx) = (tempfile::tempdir().unwrap(), Context::default());
        crate::desktop_locale::Settings::open(root.path(), &ctx, true)
            .choose(Language::Japanese, &ctx);
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            let mut kind = Type {
                font: FontId::proportional(20.0),
                color: Color32::WHITE,
                height: 1.2,
                spacing: 0.0,
                width: 0.0,
            };
            kind.width = kind.wide(ui, "同じ粒子の並べ替え") + 1.0;
            let set = kind.set(ui, "粒子の数。\n同じ粒子の並べ替え");
            assert_eq!(set.rows.len(), 2);
        });
        output.textures_delta.clear();
    }
}
