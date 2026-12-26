//! The curve of the recent live rates, which the Dashboard and the footer's card share.

use super::motion;
use crate::live_rate::HISTORY;
use eframe::egui::{Color32, Id, Pos2, Stroke, Ui, epaint::CubicBezierShape, lerp, pos2};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Where the time axis ends.
pub(super) const WIDTH: f32 = 144.0;
/// The height of the line under the curve.
pub(super) const BASE: f32 = 59.0;
/// The axis covers at least this long, so a few readings in a row stay close together.
const SHORTEST: Duration = Duration::from_secs(60);
const STEPS: u8 = 8;
/// The box of the curve, with room for the line at its bottom.
pub(super) const SIZE: [f32; 2] = [WIDTH, 64.0];
/// How long the curve takes to make room for a new reading.
const SLIDE: f64 = 0.5;
/// How long the dot at its end swells for it.
const PULSE: f64 = 0.48;

/// The curve on a scale up to the largest reading, in a box of [`WIDTH`] by 64.
pub(super) struct Drawn {
    /// The last point is the latest reading.
    pub curve: Vec<Pos2>,
    /// The size of the dot there beside its usual one, and how solid it is.
    pub dot: (f32, f32),
}

/// Draws the readings, oldest first. The last one is at the end of the axis, and the others are as
/// far before it as they were read. With `animated` the curve slides on to a new reading, and the
/// dot swells for it while the rate is `live`. A chart that was not on screen a frame ago starts
/// with everything in its place.
pub(super) fn show(
    ui: &Ui,
    id: Id,
    readings: &[(Instant, f64)],
    unit: crate::live_rate::RateUnit,
    live: bool,
    animated: bool,
) -> Drawn {
    let (time, frame) = (ui.input(|input| input.time), ui.ctx().cumulative_frame_nr());
    let id = id.with(unit.label());
    let known = ui.data(|data| data.get_temp::<Arc<Plot>>(id));
    let known = known.filter(|plot| animated && plot.frame + 1 >= frame);
    let points = points(readings);
    let mut plot = match known {
        Some(plot) if plot.shows(readings, &points) => Arc::unwrap_or_clone(plot),
        Some(plot) => plot.follow(readings, &points, time),
        None => Plot::still(readings, &points),
    };
    plot.frame = frame;
    plot.pulse = plot.pulse.filter(|start| live && time < start + PULSE);
    let drawn = Drawn {
        curve: flatten(&plot.at(time - plot.start)),
        dot: plot
            .pulse
            .map_or((1.0, 1.0), |start| swell((time - start) / PULSE)),
    };
    if plot.pulse.is_some() || (plot.frames.len() > 1 && time < plot.start + SLIDE) {
        ui.ctx().request_repaint();
    }
    ui.data_mut(|data| data.insert_temp(id, Arc::new(plot)));
    drawn
}

/// The curve of the readings without any motion.
pub(super) fn still(readings: &[(Instant, f64)]) -> Vec<Pos2> {
    flatten(&knots(readings, &points(readings)))
}

/// The size and the strength of the dot, `done` of the way through.
fn swell(done: f64) -> (f32, f32) {
    const PEAK: f64 = 0.38;
    let done = motion::ease_in_out(done);
    let far = if done < PEAK {
        done / PEAK
    } else {
        (1.0 - done) / (1.0 - PEAK)
    };
    (
        lerp(1.0..=3.55 / 2.3, far as f32),
        lerp(1.0..=0.78, far as f32),
    )
}

/// A reading on the curve, with the two handles of the part that leads to it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Knot {
    at: Instant,
    place: Pos2,
    handles: [Pos2; 2],
    /// When a reading that is past the axis has left it, from the start of the slide.
    leaves: Option<f64>,
}

impl Knot {
    fn between(self, to: Self, done: f32) -> Self {
        let mix = |a: Pos2, b: Pos2| a + (b - a) * done;
        Self {
            place: mix(self.place, to.place),
            handles: [
                mix(self.handles[0], to.handles[0]),
                mix(self.handles[1], to.handles[1]),
            ],
            ..self
        }
    }
}

/// What a chart shows, and how it gets there.
#[derive(Clone, Default)]
struct Plot {
    readings: Vec<(Instant, f64)>,
    points: Vec<Pos2>,
    /// The curve at some moments of the slide. A single one stands still.
    frames: Vec<(f64, Vec<Knot>)>,
    start: f64,
    pulse: Option<f64>,
    /// When it was drawn last.
    frame: u64,
}

impl Plot {
    fn still(readings: &[(Instant, f64)], points: &[Pos2]) -> Self {
        Self {
            readings: readings.to_vec(),
            points: points.to_vec(),
            frames: vec![(0.0, knots(readings, points))],
            ..Self::default()
        }
    }

    fn shows(&self, readings: &[(Instant, f64)], points: &[Pos2]) -> bool {
        let heights = |points: &[Pos2]| points.iter().map(|point| point.y).collect::<Vec<_>>();
        let times = |readings: &[(Instant, f64)]| -> Vec<_> {
            readings.iter().map(|(at, _)| *at).collect()
        };
        times(&self.readings) == times(readings) && heights(&self.points) == heights(points)
    }

    /// The same chart with other readings. It goes on from the curve it shows now.
    fn follow(&self, readings: &[(Instant, f64)], points: &[Pos2], now: f64) -> Self {
        let mut next = Self::still(readings, points);
        let (Some(&(before, _)), Some(&(latest, _))) = (self.readings.last(), readings.last())
        else {
            return next;
        };
        next.start = now;
        next.pulse = (latest > before).then_some(now);
        if readings.len() < 2 || readings.iter().all(|(at, _)| *at != before) {
            return next;
        }
        let shown = self.shown(now - self.start);
        // What came before the first reading only leaves with the slide. It shrinks into that
        // reading, so the line and the shade below it stay in one piece.
        let first = readings[0].0;
        let mut leaving: Vec<_> = shown
            .iter()
            .filter(|knot| knot.at < first && shown.iter().any(|knot| knot.at == first))
            .copied()
            .collect();
        for knot in &mut leaving {
            knot.leaves.get_or_insert(SLIDE);
        }
        let height = shown.last().map_or(BASE, |knot| knot.place.y);
        let series: Vec<_> = leaving
            .iter()
            .map(|knot| (knot.at, 0.0))
            .chain(readings.iter().copied())
            .collect();
        // New readings start at the end of the axis, at the height of the one before them.
        let place = |at: Instant| {
            let old = shown.iter().find(|knot| knot.at == at);
            old.map_or(pos2(WIDTH, height), |knot| knot.place)
        };
        let starts: Vec<_> = series.iter().map(|(at, _)| place(*at)).collect();
        let mut from = knots(&series, &starts);
        for (knot, old) in from.iter_mut().zip(&series) {
            if let Some(old) = shown.iter().find(|shown| shown.at == old.0) {
                knot.handles = old.handles;
            }
        }
        let ends: Vec<_> = std::iter::repeat_n(points[0], leaving.len())
            .chain(points.iter().copied())
            .collect();
        let mut to = knots(&series, &ends);
        for knots in [&mut from, &mut to] {
            for (knot, leaving) in knots.iter_mut().zip(&leaving) {
                knot.leaves = leaving.leaves;
            }
        }
        let mut frames = vec![(0.0, from.clone())];
        // A reading that was already leaving goes at the moment it would have gone.
        let mut moments: Vec<_> = leaving.iter().filter_map(|knot| knot.leaves).collect();
        moments.sort_by(f64::total_cmp);
        moments.dedup();
        for moment in moments.into_iter().filter(|moment| *moment < SLIDE) {
            let mut knots = between(&from, &to, moment / SLIDE);
            for index in (0..leaving.len()).rev() {
                if leaving[index].leaves.is_some_and(|leaves| leaves <= moment) {
                    let after = knots[index + 1].place;
                    knots[index].place = after;
                    knots[index + 1].handles = [after; 2];
                }
            }
            frames.push((moment, knots));
        }
        frames.push((SLIDE, to));
        next.frames = frames;
        next
    }

    /// The curve `time` after the slide began.
    fn at(&self, time: f64) -> Vec<Knot> {
        let next = self.frames.iter().position(|(moment, _)| *moment > time);
        match next {
            Some(next) if next > 0 => {
                let ((start, from), (end, to)) = (&self.frames[next - 1], &self.frames[next]);
                between(from, to, (time - start) / (end - start))
            }
            _ => {
                let last = self.frames.last().map_or(&[][..], |(_, knots)| knots);
                last[last.len() - self.points.len()..].to_vec()
            }
        }
    }

    /// The readings on the curve then, with the time that the leaving ones still have.
    fn shown(&self, time: f64) -> Vec<Knot> {
        let mut knots = self.at(time);
        knots.retain(|knot| knot.leaves.is_none_or(|leaves| leaves > time));
        for knot in &mut knots {
            knot.leaves = knot.leaves.map(|leaves| leaves - time);
        }
        knots
    }
}

fn between(from: &[Knot], to: &[Knot], done: f64) -> Vec<Knot> {
    let pairs = from.iter().zip(to);
    pairs
        .map(|(from, to)| from.between(*to, done as f32))
        .collect()
}

fn knots(readings: &[(Instant, f64)], points: &[Pos2]) -> Vec<Knot> {
    let handles = segments(points).into_iter().map(|[_, a, b, _]| [a, b]);
    let first = points.first().map(|point| [*point; 2]);
    let rows = readings
        .iter()
        .zip(points)
        .zip(first.into_iter().chain(handles));
    rows.map(|(((at, _), place), handles)| Knot {
        at: *at,
        place: *place,
        handles,
        leaves: None,
    })
    .collect()
}

fn flatten(knots: &[Knot]) -> Vec<Pos2> {
    let mut curve: Vec<_> = knots.first().map(|knot| knot.place).into_iter().collect();
    for pair in knots.windows(2) {
        let [a, b] = pair[1].handles;
        let segment = CubicBezierShape::from_points_stroke(
            [pair[0].place, a, b, pair[1].place],
            false,
            Color32::TRANSPARENT,
            Stroke::NONE,
        );
        let steps = (1..STEPS).map(|step| segment.sample(f32::from(step) / f32::from(STEPS)));
        curve.extend(steps);
        curve.push(pair[1].place);
    }
    curve
}

fn points(readings: &[(Instant, f64)]) -> Vec<Pos2> {
    let (Some((first, _)), Some((last, _))) = (readings.first(), readings.last()) else {
        return Vec::new();
    };
    let span = last.duration_since(*first).clamp(SHORTEST, HISTORY);
    let peak = readings.iter().map(|(_, rate)| *rate).fold(1.0, f64::max);
    let place = |(at, rate): &(Instant, f64)| {
        let before = last.duration_since(*at).as_secs_f32() / span.as_secs_f32();
        pos2(WIDTH * (1.0 - before), (58.0 - rate / peak * 48.0) as f32)
    };
    readings.iter().map(place).collect()
}

/// Follows a rise or a fall, and is flat at a peak and in a valley, so the curve never passes the
/// readings.
fn segments(points: &[Pos2]) -> Vec<[Pos2; 4]> {
    let slope = |a: Pos2, b: Pos2| {
        if a.x == b.x {
            0.0
        } else {
            (b.y - a.y) / (b.x - a.x)
        }
    };
    let slopes: Vec<_> = points
        .windows(2)
        .map(|pair| slope(pair[0], pair[1]))
        .collect();
    let tangent = |index: usize| {
        let before = index.checked_sub(1).map_or(0.0, |index| slopes[index]);
        let after = slopes.get(index).copied().unwrap_or_default();
        if before * after > 0.0 {
            before.signum() * before.abs().min(after.abs())
        } else {
            0.0
        }
    };
    let segment = |(index, pair): (usize, &[Pos2])| {
        let [a, b] = [pair[0], pair[1]];
        let inset = (b.x - a.x) * 0.14;
        [
            a,
            pos2(a.x + inset, a.y + tangent(index) * inset),
            pos2(b.x - inset, b.y - tangent(index + 1) * inset),
            b,
        ]
    };
    points.windows(2).enumerate().map(segment).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn readings(rows: &[(u64, f64)]) -> Vec<(Instant, f64)> {
        let start = Instant::now();
        let at = |&(seconds, rate): &(u64, f64)| (start + Duration::from_secs(seconds), rate);
        rows.iter().map(at).collect()
    }

    /// The numbers come from the chart of Javis v0.113.0 with the same readings.
    #[test]
    fn readings_stand_where_they_were_read() {
        let close = |found: &[[Pos2; 4]], wanted: &[[[f32; 2]; 3]]| {
            assert_eq!(found.len(), wanted.len());
            for (found, wanted) in found.iter().zip(wanted) {
                for (found, [x, y]) in found[1..].iter().zip(wanted) {
                    let near = (found.x - x).abs() < 0.02 && (found.y - y).abs() < 0.02;
                    assert!(near, "{found:?} is not {x},{y}");
                }
            }
        };
        let busy = points(&readings(&[
            (0, 20.0),
            (4, 60.0),
            (10, 60.0),
            (40, 30.0),
            (90, 45.0),
            (120, 90.0),
        ]));
        assert_eq!(busy[0].x, 0.0);
        close(
            &segments(&busy),
            &[
                [[0.67, 47.33], [4.13, 26.0], [4.8, 26.0]],
                [[5.81, 26.0], [10.99, 26.0], [12.0, 26.0]],
                [[17.04, 26.0], [42.96, 42.0], [48.0, 42.0]],
                [[56.4, 42.0], [99.6, 35.12], [108.0, 34.0]],
                [[113.04, 33.33], [138.96, 10.0], [144.0, 10.0]],
            ],
        );
        // Two readings within a minute don't fill the axis.
        let quick = points(&readings(&[(0, 5.0), (3, 10.0)]));
        assert!((quick[0].x - 136.8).abs() < 0.02);
        close(
            &segments(&quick),
            &[[[137.81, 34.0], [142.99, 10.0], [144.0, 10.0]]],
        );
        let long = points(&readings(&[(0, 10.0), (290, 20.0), (300, 40.0)]));
        close(
            &segments(&long),
            &[
                [[19.49, 46.0], [119.71, 35.68], [139.2, 34.0]],
                [[139.87, 33.94], [143.33, 10.0], [144.0, 10.0]],
            ],
        );
    }

    fn curve(readings: &[(Instant, f64)]) -> Vec<Pos2> {
        flatten(&knots(readings, &points(readings)))
    }

    #[test]
    fn the_curve_ends_at_the_last_reading() {
        assert!(curve(&[]).is_empty());
        assert_eq!(curve(&readings(&[(0, 8.0)])), [pos2(WIDTH, 10.0)]);
        let curve = curve(&readings(&[(0, 0.0), (30, 10.0), (60, 5.0)]));
        assert_eq!(curve.first(), Some(&pos2(0.0, 58.0)));
        assert_eq!(curve.last(), Some(&pos2(WIDTH, 34.0)));
        assert!(curve.is_sorted_by(|a, b| a.x < b.x));
        assert!(curve.iter().all(|point| (10.0..=58.0).contains(&point.y)));
        // Readings at the same moment make a step, not a gap.
        let start = Instant::now();
        let step = self::curve(&[(start, 1.0), (start, 2.0)]);
        assert!(
            step.iter()
                .all(|point| point.x == WIDTH && point.y.is_finite())
        );
    }

    /// Draws the chart at `time` and returns it with the wait for the next frame.
    fn frame(
        ctx: &eframe::egui::Context,
        time: f64,
        readings: &[(Instant, f64)],
        [live, animated]: [bool; 2],
    ) -> (Drawn, Duration) {
        let input = eframe::egui::RawInput {
            time: Some(time),
            ..Default::default()
        };
        let mut drawn = None;
        let mut output = ctx.run_ui(input, |ui| {
            let unit = crate::live_rate::RateUnit::TokensPerSecond;
            drawn = Some(show(
                ui,
                Id::unique("rates"),
                readings,
                unit,
                live,
                animated,
            ));
        });
        output.textures_delta.clear();
        let delay = output.viewport_output[&eframe::egui::ViewportId::ROOT].repaint_delay;
        (drawn.unwrap(), delay)
    }

    #[test]
    fn a_new_reading_slides_in_once() {
        let rows = readings(&[(0, 10.0), (10, 5.0), (40, 20.0), (46, 40.0)]);
        let (old, new) = (&rows[..3], &rows[..]);
        let ctx = eframe::egui::Context::default();
        for index in 0..5 {
            frame(&ctx, f64::from(index) * 0.01, old, [true, true]);
        }
        assert_eq!(frame(&ctx, 1.0, old, [true, true]).1, Duration::MAX);
        let still = frame(&ctx, 1.1, old, [true, true]).0;

        // It starts as it was, with the new reading at the end.
        let (first, wait) = frame(&ctx, 2.0, new, [true, true]);
        assert_eq!(first.curve[..still.curve.len()], still.curve);
        assert_eq!(first.curve.last(), still.curve.last());
        assert_eq!((first.dot, wait), ((1.0, 1.0), Duration::ZERO));
        let (half, _) = frame(&ctx, 2.25, new, [true, true]);
        let ends = [still.curve[0], half.curve[0], curve(new)[0]];
        assert!((ends[1].x - (ends[0].x + ends[2].x) / 2.0).abs() < 0.01);
        assert!((ends[1].y - (ends[0].y + ends[2].y) / 2.0).abs() < 0.01);
        assert!(half.dot.0 > 1.2 && half.dot.1 < 0.9);
        // Without new readings it stands still again.
        let (end, _) = frame(&ctx, 2.51, new, [true, true]);
        let wait = frame(&ctx, 2.52, new, [true, true]).1;
        assert_eq!(end.curve, curve(new));
        assert_eq!((end.dot, wait), ((1.0, 1.0), Duration::MAX));
    }

    #[test]
    fn nothing_moves_without_animations_or_a_chart_on_screen() {
        let rows = readings(&[(0, 10.0), (10, 5.0), (40, 20.0), (46, 40.0)]);
        let ctx = eframe::egui::Context::default();
        for index in 0..5 {
            frame(&ctx, f64::from(index) * 0.01, &rows[..3], [true, false]);
        }
        let (drawn, wait) = frame(&ctx, 1.0, &rows, [true, false]);
        assert_eq!(drawn.curve, curve(&rows));
        assert_eq!((drawn.dot, wait), ((1.0, 1.0), Duration::MAX));

        // Turning them off ends a slide at once.
        frame(&ctx, 2.0, &rows[..3], [true, true]);
        assert_eq!(frame(&ctx, 2.1, &rows, [true, true]).1, Duration::ZERO);
        let (drawn, _) = frame(&ctx, 2.2, &rows, [true, false]);
        let wait = frame(&ctx, 2.21, &rows, [true, false]).1;
        assert_eq!((drawn.curve, wait), (curve(&rows), Duration::MAX));

        // Another view was open while the reading arrived.
        frame(&ctx, 3.0, &rows[..3], [true, true]);
        for time in [3.1, 3.2] {
            let input = eframe::egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            ctx.run_ui(input, |_| ()).textures_delta.clear();
        }
        let (drawn, wait) = frame(&ctx, 3.3, &rows, [true, true]);
        assert_eq!(drawn.curve, curve(&rows));
        assert_eq!((drawn.dot, wait), ((1.0, 1.0), Duration::MAX));

        // An ended rate keeps its dot still.
        frame(&ctx, 4.0, &rows[..3], [true, true]);
        assert_eq!(frame(&ctx, 4.1, &rows, [false, true]).0.dot, (1.0, 1.0));
        assert_eq!(frame(&ctx, 4.2, &rows, [false, true]).0.dot, (1.0, 1.0));
    }

    #[test]
    fn a_slide_goes_on_from_where_the_last_one_was() {
        let rows: Vec<_> = (0..200)
            .map(|index| (index * 3, 10.0 + (index % 7) as f64))
            .collect();
        let rows = readings(&rows);
        let window = |from: usize| rows[from..from + 60].to_vec();
        let mut plot = Plot::still(&window(0), &points(&window(0)));
        plot = plot.follow(&window(1), &points(&window(1)), 0.0);
        let before = plot.at(0.25);
        plot = plot.follow(&window(2), &points(&window(2)), 0.25);
        // The first reading of all is on its way out, and so is the second one now.
        assert_eq!(plot.frames[0].1.len(), 62);
        for (old, new) in before.iter().zip(&plot.frames[0].1) {
            assert_eq!((old.place, old.at), (new.place, new.at));
        }
        for index in 3..100 {
            let now = (index - 1) as f64 * 0.25;
            plot = plot.follow(&window(index), &points(&window(index)), now);
            assert_eq!(plot.frames[0].1.len(), 62, "each one leaves in time");
        }
        let last = window(99);
        assert_eq!(plot.at(SLIDE), knots(&last, &points(&last)));
    }
}
