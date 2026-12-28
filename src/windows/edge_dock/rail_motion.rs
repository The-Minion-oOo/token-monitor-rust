//! Transient number motion for the visible rows of the native Edge Dock.

use super::items::Cell;
use crate::desktop_ui::Compact;
use crate::windows::{
    currency,
    display_options::Numbers,
    number_roll::{GLYPH, WAVE, native_frame},
    surface::{Font, text},
};
use eframe::egui::Color32;
use std::time::Instant;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{HDC, IntersectClipRect, RestoreDC, SaveDC};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Unit {
    Tokens,
    Count,
    Rate,
    LabelledRate,
    Percent,
    CachePercent,
    Cost { partial: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Value(pub(super) f64, pub(super) Unit);

impl Value {
    pub(super) fn label(self, compact: Compact, currency: currency::Display) -> String {
        let Self(value, unit) = self;
        match unit {
            Unit::Tokens => compact.tray_count(value.round() as u128),
            Unit::Count => (value.round() as u128).to_string(),
            Unit::Rate => compact.rate(value),
            Unit::LabelledRate => format!("{} tok/s", compact.rate(value)),
            Unit::Percent => format!("{value:.0}%"),
            Unit::CachePercent if value > 0.0 && value < 1.0 => "<1%".into(),
            Unit::CachePercent => format!("{value:.0}%"),
            Unit::Cost { partial } => {
                let amount = currency.short_cost(value, compact);
                if partial {
                    format!("{amount} + ?")
                } else {
                    amount
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Style {
    pub(super) numbers: Numbers,
    pub(super) compact: Compact,
    pub(super) currency: currency::Display,
    pub(super) show_used: bool,
}

struct Change {
    from: Value,
    to: Value,
    earlier: String,
    began: Instant,
}

impl Change {
    fn elapsed(&self, now: Instant) -> f64 {
        now.saturating_duration_since(self.began).as_secs_f64()
    }

    fn value(&self, now: Instant) -> Value {
        let progress = (self.elapsed(now) / GLYPH).min(1.0);
        let progress = 1.0 - (1.0 - progress).powi(3);
        Value(
            self.from.0 + (self.to.0 - self.from.0) * progress,
            self.to.1,
        )
    }

    fn active(&self, now: Instant, mode: Numbers) -> bool {
        let duration = if mode == Numbers::Roll {
            GLYPH + WAVE
        } else {
            GLYPH
        };
        self.elapsed(now) < duration
    }
}

#[derive(Default)]
pub(super) struct Motion {
    style: Option<Style>,
    rows: Vec<[Option<Change>; 2]>,
}

impl Motion {
    pub(super) fn use_style(&mut self, style: Style) -> bool {
        if self.style == Some(style) {
            return false;
        }
        self.style = Some(style);
        self.clear();
        true
    }

    pub(super) fn clear(&mut self) {
        self.rows.clear();
    }

    pub(super) fn record(&mut self, before: &[Cell], after: &[Cell], now: Instant) {
        let Some(style) = self.style else { return };
        self.rows
            .resize_with(before.len().min(after.len()), Default::default);
        for ((slots, before), after) in self.rows.iter_mut().zip(before).zip(after) {
            for (field, slot) in slots.iter_mut().enumerate() {
                let texts = [before, after].map(|cell| {
                    if field == 0 {
                        cell.value.as_str()
                    } else {
                        cell.detail.as_deref().unwrap_or("")
                    }
                });
                let [Some(from), Some(to)] = [before.measures[field], after.measures[field]] else {
                    *slot = None;
                    continue;
                };
                if before.quota_key != after.quota_key
                    || from.1 != to.1
                    || before.stale
                    || after.stale
                {
                    *slot = None;
                } else if texts[0] != texts[1] {
                    let previous = slot
                        .as_ref()
                        .filter(|change| change.active(now, style.numbers));
                    let near_start = previous.filter(|change| change.elapsed(now) < 0.16);
                    let from = match style.numbers {
                        Numbers::Count => previous.map_or(from, |change| change.value(now)),
                        Numbers::Roll => near_start.map_or(from, |change| change.from),
                    };
                    let earlier = near_start.map_or(texts[0], |change| change.earlier.as_str());
                    *slot = Some(Change {
                        from,
                        to,
                        earlier: earlier.to_owned(),
                        began: now,
                    });
                }
            }
        }
    }

    pub(super) fn active(&self, now: Instant) -> bool {
        let Some(style) = self.style else {
            return false;
        };
        self.rows
            .iter()
            .flatten()
            .flatten()
            .any(|roll| roll.active(now, style.numbers))
    }

    pub(super) fn draw(
        &self,
        dc: HDC,
        (row, field): (usize, usize),
        bounds: RECT,
        font: &Font,
        reading: &str,
        [ink, panel]: [Color32; 2],
    ) {
        let change = self.rows.get(row).and_then(|slots| slots[field].as_ref());
        if let Some((style, change)) = self.style.zip(change) {
            let now = Instant::now();
            if change.active(now, style.numbers) {
                if style.numbers == Numbers::Count {
                    let value = change.value(now).label(style.compact, style.currency);
                    text(dc, font, bounds, &value, ink, true);
                    return;
                }
                let canvas = Canvas {
                    dc,
                    font,
                    bounds,
                    ink,
                    panel,
                };
                if canvas.roll(
                    &change.earlier,
                    reading,
                    change.elapsed(now),
                    change.to.0 >= change.from.0,
                ) {
                    return;
                }
            }
        }
        text(dc, font, bounds, reading, ink, true);
    }
}

struct Canvas<'a> {
    dc: HDC,
    font: &'a Font,
    bounds: RECT,
    ink: Color32,
    panel: Color32,
}

impl Canvas<'_> {
    fn roll(&self, earlier: &str, current: &str, seconds: f64, rising: bool) -> bool {
        let glyphs = |label| {
            let widths = self.font.glyph_widths(self.dc, label)?;
            let width: i32 = widths.iter().map(|(_, width)| width).sum();
            let room = self.bounds.right - self.bounds.left;
            if width > room {
                return None;
            }
            let mut left = self.bounds.left + (room - width) / 2;
            Some(
                widths
                    .into_iter()
                    .map(|(glyph, width)| {
                        let range = (left, left + width);
                        left += width;
                        (glyph, range)
                    })
                    .collect::<Vec<_>>(),
            )
        };
        let Some((old, new)) = glyphs(earlier).zip(glyphs(current)) else {
            return false;
        };
        let unchanged = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let spread = old
            .len()
            .max(new.len())
            .saturating_sub(unchanged + 1)
            .max(1);
        let safe = unsafe { SaveDC(self.dc) };
        if safe == 0 {
            return false;
        }
        let b = self.bounds;
        unsafe { IntersectClipRect(self.dc, b.left, b.top, b.right, b.bottom) };
        for &(glyph, range) in new.iter().take(unchanged) {
            self.glyph(glyph, range, 0.0, 1.0);
        }
        for (changes, leaves) in [(&old, true), (&new, false)] {
            for (index, &(glyph, range)) in changes.iter().skip(unchanged).enumerate() {
                let at = seconds - WAVE * index as f64 / spread as f64;
                let (drop, opacity) = native_frame(at, leaves, glyph.is_ascii_digit(), rising);
                if opacity >= 0.01 {
                    self.glyph(glyph, range, drop, opacity);
                }
            }
        }
        unsafe { RestoreDC(self.dc, safe) };
        true
    }

    fn glyph(&self, glyph: char, (left, right): (i32, i32), drop: f32, opacity: f32) {
        let b = self.bounds;
        let offset = (drop * (b.bottom - b.top) as f32 * 0.5).round() as i32;
        let bounds = RECT {
            left,
            top: b.top + offset,
            right: right + 1,
            bottom: b.bottom + offset,
        };
        let ink = self.ink.to_array();
        let panel = self.panel.to_array();
        let [r, g, b, _] = std::array::from_fn(|i| {
            let ink = f32::from(ink[i]);
            let panel = f32::from(panel[i]);
            (panel + (ink - panel) * opacity).round() as u8
        });
        let mut utf8 = [0; 4];
        text(
            self.dc,
            self.font,
            bounds,
            glyph.encode_utf8(&mut utf8),
            Color32::from_rgb(r, g, b),
            false,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::{edge_dock::items, surface_facts::tests::with_facts};
    use chrono::Utc;
    use std::time::Duration;

    #[test]
    fn another_update_counts_from_the_number_already_on_screen() {
        with_facts(None, |facts| {
            let prefs = items::tests::style(false, false);
            let mut motion = Motion::default();
            motion.use_style(Style {
                numbers: Numbers::Count,
                compact: facts.compact,
                currency: prefs.currency,
                show_used: false,
            });
            let cell = |value: u32| {
                let mut cell = items::Item::TODAY.cell(facts, &prefs, Utc::now()).0;
                cell.value = value.to_string();
                cell.measures[0] = Some(Value(f64::from(value), Unit::Tokens));
                cell
            };
            let start = Instant::now();
            motion.record(&[cell(400)], &[cell(500)], start);
            assert!(motion.active(start));
            let next = start + Duration::from_millis(300);
            let visible = motion.rows[0][0].as_ref().unwrap().value(next);
            assert!((400.0..500.0).contains(&visible.0));
            motion.record(&[cell(500)], &[cell(600)], next);
            assert_eq!(motion.rows[0][0].as_ref().unwrap().from, visible);
            assert!(!motion.active(next + Duration::from_secs(1)));
        });
    }

    #[test]
    fn missing_and_unrelated_readings_clear_instead_of_rolling() {
        with_facts(None, |facts| {
            let prefs = items::tests::style(false, false);
            let mut motion = Motion::default();
            let style = Style {
                numbers: Numbers::Roll,
                compact: facts.compact,
                currency: prefs.currency,
                show_used: false,
            };
            motion.use_style(style);
            let now = Instant::now();
            let (first, _) = items::Item::TODAY.cell(facts, &prefs, Utc::now());
            let mut changed = first.clone();
            changed.value = "600".into();
            changed.measures[0] = Some(Value(600.0, Unit::Tokens));
            motion.record(
                std::slice::from_ref(&first),
                std::slice::from_ref(&changed),
                now,
            );
            assert!(motion.active(now));
            let mut missing = changed.clone();
            missing.value = "—".into();
            missing.measures[0] = None;
            motion.record(std::slice::from_ref(&changed), &[missing], now);
            assert!(!motion.active(now));
            changed.quota_key = Some((17, 2));
            motion.record(&[first], &[changed], now);
            assert!(!motion.active(now));
        });
    }
}
