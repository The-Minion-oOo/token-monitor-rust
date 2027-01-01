//! The lines of the monitor. Time runs on between two readings, one second behind them, so that
//! the newest part of a line comes in at the edge instead of jumping there.

use super::{Metric, amount, clock, cut, put, second_ink};
use crate::desktop_locale::{Language, language};
use crate::desktop_look::{Look, font};
use crate::system_monitor::{Field, Reading};
use eframe::egui::{Align2, Color32, Mesh, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};
use std::time::Duration;

/// Two readings further apart than this have a gap between them.
const GAP: i64 = 3500;
const PEER_GAP: i64 = 18_500;
const BEHIND: i64 = 1000;
/// A small line fills its room with at least this much time.
const LEAST: i64 = 10_000;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Line {
    /// In a tile, without numbers.
    Small,
    /// With a scale, the time and a value under the pointer.
    Large,
}

/// A part of a line without a gap.
type Run = Vec<[f32; 2]>;

/// A line of a card in the Edge Dock, from 0 to 1 across and down.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::windows) struct Plot {
    /// The parts of each line with its colour, and whether the room under it is filled.
    pub lines: Vec<(Color32, bool, Vec<Run>)>,
    pub most: String,
    pub start: String,
    pub end: String,
}

/// The readings of a device over the last minutes.
pub(super) struct Chart<'a> {
    pub history: &'a [Reading],
    pub minutes: i64,
    /// It is this device, whose readings come every second.
    pub own: bool,
    pub moves: bool,
    /// How far the newest reading of another device has come in.
    pub glide: f64,
}

impl Chart<'_> {
    fn gap(&self) -> i64 {
        if self.own { GAP } else { PEER_GAP }
    }

    /// The time at the right edge, and whether it runs on.
    fn end(&self, now: i64) -> (i64, bool) {
        let Some(last) = self.history.last() else {
            return (now, false);
        };
        if self.own {
            let runs = self.moves && now - last.at < GAP;
            let end = if self.moves {
                now.min(last.at + GAP) - BEHIND
            } else {
                last.at
            };
            return (end, runs);
        }
        let before = self.history.iter().rev().nth(1).map(|before| before.at);
        let step = before.map_or(0, |before| last.at - before);
        let left = if self.moves && step <= PEER_GAP {
            step as f64 * (1.0 - self.glide)
        } else {
            0.0
        };
        (last.at - left as i64, false)
    }

    /// The value of a field at a time between two readings.
    fn at(&self, field: Field, time: i64) -> Option<f64> {
        let after = self.history.partition_point(|row| row.at < time);
        let next = self.history.get(after);
        let before = after.checked_sub(1).map(|index| &self.history[index]);
        match (before, next) {
            (_, Some(next)) if next.at == time => next.get(field),
            (Some(before), Some(next)) if next.at - before.at <= self.gap() => {
                let (from, to) = (before.get(field)?, next.get(field)?);
                let part = (time - before.at) as f64 / (next.at - before.at) as f64;
                Some(from + (to - from) * part)
            }
            // The newest one counts until the next should have come.
            (Some(last), None) if time - last.at < self.gap() => last.get(field),
            _ => None,
        }
    }

    /// The parts of a line without a gap, as times and values.
    fn runs(&self, field: Field, [start, end]: [i64; 2]) -> Vec<Vec<(i64, f64)>> {
        let mut runs = Vec::new();
        let mut run: Vec<(i64, f64)> = Vec::new();
        if let Some(value) = self.at(field, start) {
            run.push((start, value));
        }
        for row in self.history {
            if row.at <= start || row.at >= end {
                continue;
            }
            let far = run.last().is_some_and(|(at, _)| row.at - at > self.gap());
            let value = row.get(field);
            if far || value.is_none() {
                runs.push(std::mem::take(&mut run));
            }
            run.extend(value.map(|value| (row.at, value)));
        }
        if let Some(value) = self.at(field, end) {
            if run.last().is_some_and(|(at, _)| end - at > self.gap()) {
                runs.push(std::mem::take(&mut run));
            }
            run.push((end, value));
        }
        runs.push(run);
        runs.retain(|run| !run.is_empty());
        runs
    }

    /// The largest value a line has room for.
    fn most(&self, metric: Metric, start: i64) -> f64 {
        let (field, second) = metric.fields();
        match (metric, second) {
            (Metric::Memory, _) => self.history.last().map_or(1.0, |row| row.total),
            (_, None) => 100.0,
            (_, Some((other, _))) => {
                let rows = self.history.iter();
                let rows = rows.filter(|row| row.at >= start - self.gap());
                let values = rows.flat_map(|row| [row.get(field), row.get(other)]);
                values.flatten().fold(1.0, f64::max) * 1.15
            }
        }
    }

    /// The same for the Edge Dock, which draws by other means.
    pub(super) fn plot(&self, metric: Metric, language: Language) -> Plot {
        let (end, _) = self.end(chrono::Utc::now().timestamp_millis());
        let span = self.minutes * 60_000;
        let start = end - span;
        let most = self.most(metric, start);
        let (field, second) = metric.fields();
        let first = Some((field, metric.ink(true)));
        let other = second.map(|(field, _)| (field, second_ink(true)));
        let lines = [first, other].into_iter().flatten().map(|(field, ink)| {
            let runs = self.runs(field, [start, end]).into_iter().map(|run| {
                let point = |(at, value): (i64, f64)| {
                    let across = (at - start) as f32 / span as f32;
                    [across, 1.0 - (value / most) as f32]
                };
                run.into_iter().map(point).collect()
            });
            (ink, second.is_none(), runs.collect())
        });
        Plot {
            lines: lines.collect(),
            most: amount(field, Some(most), false),
            start: clock(language, start),
            end: language.phrase("Now").to_owned(),
        }
    }

    pub(super) fn draw(&self, ui: &mut Ui, rect: Rect, metric: Metric, line: Line) {
        let look = Look::of(ui);
        let dark = ui.visuals().dark_mode;
        let (field, second) = metric.fields();
        let small = line == Line::Small;
        let (end, runs_on) = self.end(chrono::Utc::now().timestamp_millis());
        let range = self.minutes * 60_000;
        let first = self.history.first().map_or(end, |first| first.at);
        let span = if small && self.own {
            (end - first).clamp(LEAST, range)
        } else {
            range
        };
        let start = end - span;
        // The dot at the end and the line keep a little room at the edges.
        let [across, down] = if small {
            [rect.width() * 5.0 / 105.0, rect.height() * 5.0 / 36.0]
        } else {
            [rect.width() * 5.0 / 560.0, rect.height() * 5.0 / 150.0]
        };
        let plot = rect.shrink2(vec2(across, down));
        let fields = [
            Some((field, metric.ink(dark))),
            second.map(|(field, _)| (field, second_ink(dark))),
        ];
        let most = self.most(metric, start);
        let place = |at: i64, value: f64| {
            let across = 1.0 - (end - at) as f32 / span as f32;
            let up = (value / most) as f32;
            pos2(
                plot.left() + plot.width() * across,
                plot.bottom() - plot.height() * up,
            )
        };
        let painter = ui.painter().clone();
        if !small {
            for step in 0..=4 {
                let y = plot.bottom() - plot.height() * step as f32 / 4.0;
                dashes(ui, rect.x_range(), y, look.text.gamma_multiply(0.13));
            }
            let most = cut(
                ui,
                &amount(field, Some(most), false),
                font(ui, 10.0),
                look.readable(),
                200.0,
            );
            put(ui, rect.min - vec2(0.0, 1.0), Align2::LEFT_TOP, most);
        }
        let width = if small { 1.4 } else { 2.0 };
        let mut steep = 0.0_f32;
        for (field, ink) in fields.into_iter().flatten() {
            for run in self.runs(field, [start, end]) {
                let points: Vec<Pos2> = run.iter().map(|(at, value)| place(*at, *value)).collect();
                if second.is_none() {
                    painter.add(area(&points, rect.bottom(), ink.gamma_multiply(0.09)));
                }
                if let [point] = points[..] {
                    painter.circle_filled(point, width / 2.0, ink);
                } else {
                    painter.add(Shape::line(points, Stroke::new(width, ink)));
                }
            }
            if let Some(value) = self.at(field, end) {
                let size = if small { 4.0 } else { 7.0 };
                painter.circle_filled(place(end, value), size / 2.0, ink);
                if let Some(next) = self.at(field, end + 500) {
                    let far = (place(end, next).y - place(end, value).y).abs();
                    steep = steep.max(far * 2.0);
                }
            }
        }
        if runs_on {
            // As many frames as there are steps of a pixel, within bounds.
            let speed = steep.max(plot.width() * 1000.0 / span as f32);
            let frames = if small {
                speed.ceil().clamp(2.0, 10.0)
            } else {
                (speed * ui.pixels_per_point()).ceil().clamp(2.0, 30.0)
            };
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f32(1.0 / frames));
        }
        if line == Line::Large {
            self.point_out(ui, rect, plot, metric, [end, span]);
        }
        if !small {
            let quiet = look.readable();
            let below = rect.bottom() + 7.0;
            let write = |text: &str, at: Pos2, align: Align2| {
                let text = cut(ui, text, font(ui, 10.0), quiet, rect.width() / 2.0);
                put(ui, at, align, text);
            };
            write(
                &clock(language(ui), end - range),
                pos2(rect.left(), below),
                Align2::LEFT_TOP,
            );
            let now = crate::desktop_locale::phrase(ui, "Now");
            let last = if self.own && self.moves {
                now.to_owned()
            } else {
                clock(language(ui), end)
            };
            write(&last, pos2(rect.right(), below), Align2::RIGHT_TOP);
        }
    }

    /// Writes the reading under the pointer.
    fn point_out(
        &self,
        ui: &mut Ui,
        rect: Rect,
        plot: Rect,
        metric: Metric,
        [end, span]: [i64; 2],
    ) {
        let area = ui.interact(rect, ui.scope_id().with(("chart", metric)), Sense::hover());
        let Some(pointer) = area.hover_pos() else {
            return;
        };
        let at = end - ((plot.right() - pointer.x) / plot.width() * span as f32) as i64;
        let Some(near) = self.history.iter().min_by_key(|row| (row.at - at).abs()) else {
            return;
        };
        let reach = (1300 * self.minutes).max(if self.own { 0 } else { 6500 });
        if (near.at - at).abs() > reach {
            return;
        }
        let (field, second) = metric.fields();
        let mut words = format!(
            "{} · {}",
            clock(language(ui), near.at),
            amount(field, near.get(field), false)
        );
        if let Some((second, _)) = second {
            words += &format!(" / {}", amount(second, near.get(second), false));
        }
        tip(ui, rect, pointer.x, &words);
    }
}

/// A text over a chart, near the pointer but never at the edges.
pub(super) fn tip(ui: &Ui, rect: Rect, x: f32, words: &str) {
    let text = cut(ui, words, font(ui, 13.0), Look::of(ui).text, rect.width());
    let quarter = rect.width() / 4.0;
    let x = x.clamp(rect.left() + quarter, rect.right() - quarter);
    let at = pos2(x, rect.top() + rect.height() / 4.0);
    put(ui, at, Align2::CENTER_TOP, text);
}

pub(super) fn dashes(ui: &Ui, across: eframe::egui::Rangef, y: f32, color: Color32) {
    let line = [pos2(across.min, y), pos2(across.max, y)];
    ui.painter()
        .extend(Shape::dashed_line(&line, Stroke::new(1.0, color), 4.0, 5.0));
}

/// What lies under a line.
fn area(points: &[Pos2], bottom: f32, color: Color32) -> Mesh {
    let mut mesh = Mesh::default();
    for point in points {
        mesh.colored_vertex(*point, color);
        mesh.colored_vertex(pos2(point.x, bottom), color);
    }
    for left in 0..points.len().saturating_sub(1) as u32 {
        let at = left * 2;
        mesh.add_triangle(at, at + 1, at + 2);
        mesh.add_triangle(at + 1, at + 2, at + 3);
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(at: i64, cpu: Option<f64>) -> Reading {
        Reading {
            at,
            cpu,
            ..Reading::default()
        }
    }

    fn chart(history: &[Reading]) -> Chart<'_> {
        Chart {
            history,
            minutes: 1,
            own: true,
            moves: true,
            glide: 1.0,
        }
    }

    #[test]
    fn the_end_runs_a_second_behind_and_then_rests() {
        let history = [reading(10_000, Some(1.0)), reading(11_000, Some(3.0))];
        let mut chart = chart(&history);
        assert_eq!(chart.end(11_400), (10_400, true));
        assert_eq!(chart.end(90_000), (13_500, false));
        chart.moves = false;
        assert_eq!(chart.end(11_400), (11_000, false));
        (chart.own, chart.moves, chart.glide) = (false, true, 0.25);
        assert_eq!(chart.end(90_000), (10_250, false));
    }

    #[test]
    fn a_line_has_a_gap_where_a_reading_is_missing() {
        let history = [
            reading(0, Some(10.0)),
            reading(1000, Some(20.0)),
            reading(2000, None),
            reading(3000, Some(30.0)),
            reading(9000, Some(40.0)),
            reading(10_000, Some(60.0)),
        ];
        let chart = chart(&history);
        assert_eq!(chart.at(Field::Cpu, 500), Some(15.0));
        assert_eq!(chart.at(Field::Cpu, 1500), None);
        assert_eq!(chart.at(Field::Cpu, 5000), None);
        let runs = chart.runs(Field::Cpu, [500, 9500]);
        let expected = [
            vec![(500, 15.0), (1000, 20.0)],
            vec![(3000, 30.0)],
            vec![(9000, 40.0), (9500, 50.0)],
        ];
        assert_eq!(runs, expected);
        // Past the newest reading its value stays for a moment.
        assert_eq!(chart.at(Field::Cpu, 12_000), Some(60.0));
        assert_eq!(chart.at(Field::Cpu, 14_000), None);
    }
}
