//! The curve of the recent live rates, which the Dashboard and the footer's card share.

use crate::live_rate::HISTORY;
use eframe::egui::{Color32, Pos2, Stroke, epaint::CubicBezierShape, pos2};
use std::time::{Duration, Instant};

/// Where the time axis ends.
pub(super) const WIDTH: f32 = 144.0;
/// The height of the line under the curve.
pub(super) const BASE: f32 = 59.0;
/// The axis covers at least this long, so a few readings in a row stay close together.
const SHORTEST: Duration = Duration::from_secs(60);
const STEPS: u8 = 8;

/// The readings as a curve, oldest first, on a scale up to the largest one. The last reading is at
/// the end of the axis, and the others are as far before it as they were read.
pub(super) fn curve(readings: &[(Instant, f64)]) -> Vec<Pos2> {
    let points = points(readings);
    let Some(&first) = points.first() else {
        return Vec::new();
    };
    let mut curve = vec![first];
    for segment in segments(&points) {
        let end = segment[3];
        let segment = CubicBezierShape::from_points_stroke(
            segment,
            false,
            Color32::TRANSPARENT,
            Stroke::NONE,
        );
        let steps = (1..STEPS).map(|step| segment.sample(f32::from(step) / f32::from(STEPS)));
        curve.extend(steps);
        curve.push(end);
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
        let step = super::curve(&[(start, 1.0), (start, 2.0)]);
        assert!(
            step.iter()
                .all(|point| point.x == WIDTH && point.y.is_finite())
        );
    }
}
