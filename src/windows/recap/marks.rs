//! Words pinned to places in the picture, and the figure in the middle of the dial and of the
//! eclipse. They follow the camera.

use super::page::{Film, NOON, Page, keep_arrows};
use super::stage::View;
use super::story::{Label, hour};
use crate::desktop_locale::phrase;
use crate::desktop_look::{bold_font, font};
use crate::recap::formations::{Beat, DIAL, DISC, LIT, Mark, Side, Tick};
use crate::recap::{Chapter, LEAST_MONEY};
use eframe::egui::emath::TSTransform;
use eframe::egui::epaint::TextShape;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    Align2, Color32, FontId, Galley, Id, Pos2, Rect, Role, Sense, Shape, Stroke, StrokeKind, Ui,
    Vec2, WidgetInfo, pos2, vec2,
};
use std::sync::Arc;

/// The figures of the disc are laid out for this radius and scaled to the real one. A font size
/// that followed the camera would need new letters in every frame.
const CORE: f32 = 200.0;
/// How far a label stands from what it names.
const AWAY: f32 = 20.0;
/// The shaders keep the picture dim behind this many labels.
const PLATES: usize = 12;

/// Fades things in and out, and knows whether one of them still does.
#[derive(Default)]
pub(super) struct Fades {
    pub dt: f32,
    pub still: bool,
    pub moving: bool,
}

impl Fades {
    /// Moves `value` toward on or off within some seconds, and returns how much shows.
    pub(super) fn step(&mut self, value: &mut f32, on: bool, seconds: f32) -> f32 {
        let goal = f32::from(u8::from(on));
        let step = if self.still { 1.0 } else { self.dt / seconds };
        *value += (goal - *value).clamp(-step, step);
        self.moving |= *value != goal;
        // Slow at both ends, as a page fades.
        *value * *value * (3.0 - 2.0 * *value)
    }
}

pub(super) struct Pin {
    job: LayoutJob,
    /// What it names. An hour or a date beside the picture has none.
    mark: Option<(Mark, Side)>,
    dot: Option<Color32>,
    at: [f64; 3],
    after: f64,
    /// The subject of the chapter.
    main: bool,
    shows: f32,
    /// Where the label was above its place, and when.
    rise: Option<(f64, f32)>,
    /// It had no room once the camera arrived.
    crowded: bool,
}

struct Placed {
    pin: usize,
    rect: Rect,
    on: f32,
}

fn span(job: &mut LayoutJob, words: &str, font: FontId, color: Color32) {
    if !words.is_empty() {
        let gap = if job.text.is_empty() { 0.0 } else { 7.0 };
        job.append(words, gap, TextFormat::simple(font, color));
    }
}

impl Pin {
    /// Makes the labels of the picture that is on. The avenue has none while the days go by.
    pub(super) fn place_all(ui: &Ui, film: &mut Film, live: bool) {
        let was = std::mem::take(&mut film.pins);
        let held = film.since == f64::INFINITY;
        let (theme, compact) = (film.theme, film.compact);
        let Some(shape) = film.stage.shape() else {
            return;
        };
        let find = |mark| film.told.labels.iter().find(|(id, _)| *id == mark);
        let mut pins = Vec::new();
        for anchor in shape.anchors.iter().filter(|_| !live) {
            let Some((mark, label)) = find(anchor.mark) else {
                continue;
            };
            let Label {
                name,
                value,
                cost,
                strong,
            } = label;
            let (name_font, value_font) = if *strong {
                (bold_font(ui, 13.0), bold_font(ui, 13.0))
            } else {
                (bold_font(ui, 11.5), font(ui, 11.5))
            };
            let mut job = LayoutJob::default();
            span(&mut job, name, name_font, theme.text);
            span(&mut job, value, value_font.clone(), theme.quiet);
            span(&mut job, cost, value_font, theme.quiet);
            let dot = match mark {
                Mark::Tool(tool) => film.palette.tools.get(*tool),
                _ => None,
            };
            let main = *strong && !pins.iter().any(|pin: &Self| pin.main);
            pins.push(Self {
                job,
                mark: Some((*mark, anchor.side)),
                dot: dot.map(|&rgb| super::page::color(rgb)),
                at: anchor.at,
                after: anchor.after,
                main,
                shows: 0.0,
                rise: None,
                crowded: false,
            });
        }
        for (tick, at, after) in &shape.ticks {
            let words = match tick {
                Tick::Day(day) => compact.language.named_date(*day, *day),
                Tick::Month(month) => compact.language.short_month(*month).to_owned(),
                Tick::Hour(hour) => format!("{hour:02}"),
            };
            let mut job = LayoutJob::default();
            span(&mut job, &words, font(ui, 10.5), theme.quiet);
            pins.push(Self {
                job,
                mark: None,
                dot: None,
                at: *at,
                after: *after,
                main: false,
                shows: 0.0,
                rise: None,
                crowded: false,
            });
        }
        if held {
            for (pin, was) in pins.iter_mut().zip(was) {
                (pin.shows, pin.rise) = (was.shows, was.rise);
            }
        }
        film.pins = pins;
    }
}

fn faded(at: Pos2, galley: Arc<Galley>, shows: f32) -> TextShape {
    TextShape::new(at, galley, Color32::PLACEHOLDER).with_opacity_factor(shows)
}

fn point(at: [f64; 3]) -> Pos2 {
    pos2(at[0] as f32, at[1] as f32)
}

/// Moves the labels with the camera. Returns where the picture has to be dim behind them.
pub(super) fn draw(ui: &Ui, film: &mut Film, view: &View, top: f32) -> Vec<([f32; 4], f32)> {
    let size = vec2(view.size[0] as f32, view.size[1] as f32);
    let copy = film.copy;
    let time = view.t - view.late;
    // Until the camera arrives a tick can still slide under the words, faster than it fades.
    let room = if view.t < 2.5 { 90.0 } else { 14.0 };
    let pins = &mut film.pins;
    let galleys: Vec<_> = pins
        .iter()
        .map(|pin| ui.painter().layout_job(pin.job.clone()))
        .collect();
    let dot = |pin: &Pin| if pin.dot.is_some() { 14.0 } else { 0.0 };
    let mut on = Vec::with_capacity(pins.len());
    let mut places = Vec::with_capacity(pins.len());
    for pin in pins.iter() {
        let at = view.project(pin.at);
        let place = point(at);
        let under = copy.is_some_and(|copy| copy.expand(room).contains(place));
        on.push(time > pin.after && at[2] > 0.1 && !(pin.mark.is_none() && under));
        places.push(place);
    }
    let measure = |pin: usize, pins: &[Pin]| galleys[pin].size() + vec2(dot(&pins[pin]), 0.0);
    let meets = |other: Rect, rect: Rect, slack: f32| {
        rect.min.x < other.max.x + 12.0
            && rect.max.x + 12.0 > other.min.x
            && rect.min.y < other.max.y + 5.0 + slack
            && rect.max.y + 5.0 + slack > other.min.y
    };
    let mut placed: Vec<Placed> = Vec::new();
    let mut lines = Vec::new();
    // The lowest settle first, so a crowd stacks upward.
    let mut order: Vec<_> = (0..pins.len())
        .filter(|&at| pins[at].mark.is_some())
        .collect();
    order.sort_by(|&a, &b| places[b].y.total_cmp(&places[a].y));
    for index in order {
        let words = measure(index, pins);
        let at = places[index];
        let pin = &pins[index];
        let Some((_, side)) = pin.mark else {
            continue;
        };
        let left = if side == Side::Right {
            at.x + 34.0
        } else {
            at.x - words.x / 2.0
        };
        let left = left.min(size.x - words.x - 10.0).max(10.0);
        // One without room comes back only when there is plenty.
        let slack = if pin.crowded { 14.0 } else { 0.0 };
        // Where the label fits beside its place, stacked away from it.
        let seat = |down: bool, mut y: f32| {
            for _ in 0..9 {
                let rect = Rect::from_min_size(pos2(left, y), words);
                let covers = copy.is_some_and(|copy| {
                    rect.min.x < copy.max.x + 12.0
                        && rect.max.x + 12.0 > copy.min.x
                        && rect.min.y < copy.max.y
                        && rect.max.y + 8.0 + slack > copy.min.y
                });
                if y < top + slack || covers {
                    return None;
                }
                let Some(hit) = placed.iter().find(|other| meets(other.rect, rect, slack)) else {
                    return Some(y);
                };
                y = if down {
                    hit.rect.max.y + 6.0 + slack
                } else {
                    hit.rect.min.y - words.y - 6.0 - slack
                };
            }
            None
        };
        let above = at.y - AWAY - words.y;
        let beside = at.y - words.y / 2.0;
        let mut side = side;
        let mut found = match side {
            Side::Bottom => seat(true, at.y + AWAY),
            Side::Top => seat(false, above),
            Side::Right => seat(false, beside),
        };
        if found.is_none() && side == Side::Bottom {
            side = Side::Top;
            found = seat(false, above);
        }
        let late = view.t > 3.0;
        if found.is_none() && !pin.main {
            (pins[index].crowded, on[index]) = (late, false);
            continue;
        }
        let y = found.unwrap_or(if side == Side::Right { beside } else { above }.max(top));
        if found.is_none() {
            // The subject keeps its name. What is in the way loses its own.
            let rect = Rect::from_min_size(pos2(left, y), words);
            placed.retain(|other| {
                let stays = !meets(other.rect, rect, 0.0);
                if !stays {
                    (pins[other.pin].crowded, on[other.pin]) = (late, false);
                }
                stays
            });
        }
        let pin = &mut pins[index];
        pin.crowded = false;
        // Labels slide to a new row instead of jumping there.
        let rise = match pin.rise {
            Some((when, rise)) if (0.0..0.2).contains(&(view.t - when)) => {
                rise + (y - at.y - rise) * 0.2
            }
            _ => y - at.y,
        };
        pin.rise = Some((view.t, rise));
        let rect = Rect::from_min_size(pos2(left, at.y + rise), words);
        let come = if on[index] {
            ((time - pin.after) / 0.42).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        if side == Side::Right {
            let from = vec2(4.0, 0.0);
            lines.push((index, [at + from, pos2(left - 7.0, rect.center().y)], None));
        } else {
            let (from, to) = if side == Side::Bottom {
                (at.y + 3.0, rect.min.y - 2.0)
            } else {
                (rect.max.y + 2.0, at.y - 3.0)
            };
            let to = to.max(from);
            // A line that climbs past other labels breaks off behind their words.
            let passed = placed.iter().map(|other| other.rect).filter(|other| {
                at.x > other.min.x - 5.0
                    && at.x < other.max.x + 5.0
                    && other.max.y > from
                    && other.min.y < to
            });
            let gap = passed.reduce(Rect::union);
            let gap = gap.map(|gap| (gap.min.y - 1.0, gap.max.y + 1.0));
            lines.push((index, [pos2(at.x, from), pos2(at.x, to)], gap));
        }
        placed.push(Placed {
            pin: index,
            rect,
            on: come,
        });
    }
    let shows: Vec<_> = pins
        .iter_mut()
        .zip(&on)
        .map(|(pin, &on)| film.fades.step(&mut pin.shows, on, 0.42))
        .collect();
    let painter = ui.painter();
    for (pin, [from, to], gap) in lines {
        let ink = film.theme.text.gamma_multiply(0.42 * shows[pin]);
        let line = Stroke::new(1.0, ink);
        if let Some((above, below)) = gap {
            painter.line_segment([from, pos2(from.x, above.clamp(from.y, to.y))], line);
            painter.line_segment([pos2(from.x, below.clamp(from.y, to.y)), to], line);
        } else {
            painter.line_segment([from, to], line);
        }
    }
    let write = |pin: usize, mut at: Pos2| {
        let shows = shows[pin];
        if shows == 0.0 {
            return;
        }
        let galley = Arc::clone(&galleys[pin]);
        if let Some(dot) = pins[pin].dot {
            let middle = at + vec2(3.5, galley.size().y / 2.0);
            painter.circle_filled(middle, 3.5, dot.gamma_multiply(shows));
            at.x += 14.0;
        }
        if pins[pin].mark.is_some() {
            let id = ui.scope_id().with(("mark", pin));
            let label = ui.interact(Rect::from_min_size(at, galley.size()), id, Sense::hover());
            label.widget_info(|| WidgetInfo::labeled(Role::Label, true, galley.text()));
        }
        painter.add(faded(at, galley, shows));
    };
    for (pin, &at) in places.iter().enumerate() {
        if pins[pin].mark.is_none() {
            write(pin, at - galleys[pin].size() / 2.0);
        }
    }
    let mut plates = Vec::new();
    for Placed { pin, rect, on } in placed {
        write(pin, rect.min);
        if on > 0.0 && plates.len() < PLATES {
            let (middle, half) = (rect.center().to_vec2() / size, rect.size() / size / 2.0);
            plates.push(([middle.x, 1.0 - middle.y, half.x, half.y], on));
        }
    }
    plates
}

/// Names the tower under the pointer.
pub(super) fn draw_day(ui: &Ui, film: &mut Film, hide_names: bool, view: &View) {
    let pointer = film.pointer.filter(|_| view.t >= 1.5);
    let towers = film.stage.shape().map_or(&[][..], |shape| &shape.towers);
    let mut near = 15.0;
    let mut best = None;
    for (day, tower) in towers.iter().enumerate().filter(|_| pointer.is_some()) {
        let head = view.project(*tower);
        let foot = view.project([tower[0], 0.0, tower[2]]);
        let at = pointer.unwrap_or_default();
        let (x, y) = (f64::from(at.x), f64::from(at.y));
        let across = (x - (head[0] + foot[0]) / 2.0).abs();
        let along = (head[1] - y).max(y - foot[1]).max(0.0);
        let far = across.hypot(along) + foot[2] * 0.6;
        if across < 9.0 && far < near {
            near = far;
            best = Some((day, point(head)));
        }
    }
    let shows = film.fades.step(&mut film.day.0, best.is_some(), 0.12);
    film.day.1 = best.or(film.day.1);
    let Some((day, head)) = film.day.1.filter(|_| shows > 0.0) else {
        film.day.1 = None;
        return;
    };
    let Some(row) = film.snap.days.get(day) else {
        return;
    };
    let story = film.story(hide_names);
    let theme = film.theme;
    let mut job = LayoutJob::default();
    let size = || font(ui, 11.5);
    span(&mut job, &story.day(row.date), size(), theme.text);
    span(&mut job, &story.tokens(row.tokens), size(), theme.quiet);
    if row.cost >= LEAST_MONEY {
        span(&mut job, &story.cost(row.cost), size(), theme.quiet);
    }
    let galley = ui.painter().layout_job(job);
    let rect = galley.size() + vec2(20.0, 12.0);
    let rect = Align2::CENTER_BOTTOM.anchor_size(head - vec2(0.0, 10.0), rect);
    let look = crate::desktop_look::Look::of(ui);
    let line = Stroke::new(1.0, look.line(0.14).gamma_multiply(shows));
    let fill = theme.panel.gamma_multiply(shows);
    ui.painter().rect(rect, 8, fill, line, StrokeKind::Inside);
    let at = rect.min + vec2(10.0, 6.0);
    ui.painter().add(faded(at, galley, shows));
}

/// The figure in the disc.
#[derive(Default)]
pub(super) struct Core {
    /// Where the disc is, and its radius.
    pub at: Option<(Pos2, f32)>,
    of: Option<Chapter>,
    shows: f32,
    lit: f32,
    hand: f32,
}

pub(super) fn dial() -> Id {
    Id::unique("recap-dial")
}

impl Page {
    pub(super) fn draw_core(&mut self, ui: &Ui, film: &mut Film, view: &View) {
        let chapter = self.chapter();
        if film.core.of != Some(chapter) {
            // Another chapter's figure must not be seen fading out of this one.
            film.core = Core {
                of: Some(chapter),
                ..Core::default()
            };
        }
        let rim = match chapter {
            Chapter::Clock => DIAL,
            Chapter::Finale => DISC,
            _ => return,
        };
        let middle = point(view.project([0.0; 3]));
        let radius = middle.distance(point(view.project([0.0, rim, 0.0])));
        film.core.at = Some((middle, radius));
        let time = view.t - view.late;
        let theme = film.theme;
        let painter = ui.painter();
        // A line of the figure: its size and its height for a radius of one, and its light.
        let line = |words: &str, font: FontId, spacing: f32, color: Color32| {
            let format = TextFormat {
                extra_letter_spacing: spacing * font.size,
                ..TextFormat::simple(font, color)
            };
            painter.layout_job(LayoutJob::single_section(words.to_owned(), format))
        };
        let strong = |size: f32| FontId::new(size * CORE, bold_font(ui, 1.0).family);
        let plain = |size: f32| FontId::new(size * CORE, font(ui, 1.0).family);
        let put = |galley: Arc<Galley>, above: f32, shows: f32| {
            // `above` is how far its middle is over the middle of the disc.
            let scale = radius / CORE;
            let at = middle - vec2(0.0, above * radius) - galley.size() * scale / 2.0;
            let mut shape = Shape::from(faded(Pos2::ZERO, galley, shows));
            shape.transform(TSTransform::new(at.to_vec2(), scale));
            painter.add(shape);
        };
        if chapter == Chapter::Clock {
            let revealed = self.revealed();
            let peak = film.snap.clock.as_ref().map_or(0, |clock| clock.peak_hour);
            let shown = if revealed {
                peak
            } else {
                self.guess.unwrap_or(NOON)
            };
            let shows = film.fades.step(&mut film.core.shows, time > 0.9, 0.6);
            put(
                line(&hour(shown), strong(0.5), -0.035, theme.text),
                0.0,
                shows,
            );
            let hand = film
                .fades
                .step(&mut film.core.hand, time > 0.9 && !revealed, 0.4);
            if revealed {
                film.core.hand = 0.0;
                return;
            }
            let turn = shown as f32 / 24.0 * std::f32::consts::TAU;
            let away = vec2(turn.sin(), -turn.cos());
            let ink = theme.accent.gamma_multiply(hand);
            let ends = [1.04, 1.54].map(|far| middle + away * far * radius);
            painter.line_segment(ends, Stroke::new(2.0, ink));
            painter.circle_filled(ends[1] + away * 7.0, 8.0, ink);
            let disc = Rect::from_center_size(middle, Vec2::splat(radius * 1.4));
            let dial = ui.interact(disc, dial(), Sense::focusable_noninteractive());
            let name = phrase(ui, "Your guess");
            dial.widget_info(|| {
                let mut info = WidgetInfo::slider(true, shown as f64, name);
                info.current_text_value = Some(hour(shown));
                info
            });
            keep_arrows(ui, &dial, film);
            if dial.has_focus() {
                let half = vec2(radius * 0.62, radius * 0.24);
                let line = Stroke::new(2.0, theme.text);
                ui.painter()
                    .line_segment([middle + vec2(-half.x, half.y), middle + half], line);
            }
            return;
        }
        let Some(shape) = film.stage.shape() else {
            return;
        };
        let last = !self.early(film);
        let tally = shape.tally(view.t);
        let eclipse = shape.beat == Beat::Eclipse;
        let story = film.story(false);
        let so_far = tally.filter(|p| *p < 1.0);
        let tokens = so_far.map_or(film.snap.tokens, |p| film.field.so_far(&film.snap, p).0);
        let (words, total) = (story.tokens(tokens), story.total());
        let spent = film.snap.cost.as_ref();
        let spent = spent.map(|cost| story.money(cost.total));
        // The figure is as large as fits inside the disc.
        let width = line(&total, strong(0.5), 0.0, theme.text).size().x;
        let size = (140.0 / (width * 100.0 / (0.5 * CORE))).min(0.56);
        let fades = &mut film.fades;
        let shows = last || eclipse && view.t > 0.35;
        let lit = last || eclipse && view.t >= LIT;
        let shows = fades.step(&mut film.core.shows, shows, 0.6);
        let lit = fades.step(&mut film.core.lit, lit, 0.7);
        let figure = line(&words, strong(size), -0.035, theme.text);
        let unit = line(phrase(ui, "Tokens"), plain(0.12), 0.0, theme.quiet);
        let beside = size / 2.0 + 0.12;
        let raise = if spent.is_some() { 0.0 } else { 0.12 };
        put(figure, raise, shows * (0.62 + 0.38 * lit));
        put(
            unit,
            if spent.is_some() {
                beside
            } else {
                raise - beside
            },
            shows,
        );
        if let Some(spent) = spent {
            let ink = theme.text.gamma_multiply(0.84);
            put(line(&spent, strong(0.17), 0.0, ink), -beside, shows * lit);
        }
    }
}
