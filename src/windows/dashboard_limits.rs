use super::appearance::Palette;
use super::{BenchmarkEvent, emit_benchmark, home};
use crate::desktop_locale::{self, Text};
use crate::tray_quota::Observation;
use eframe::egui::{self, RichText, Ui};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Warning {
    None,
    Low,
    Exhausted,
}

fn warning(remaining: f64, enabled: bool) -> Warning {
    if !enabled || !remaining.is_finite() {
        Warning::None
    } else if remaining <= 0.0 {
        Warning::Exhausted
    } else if remaining < 20.0 {
        Warning::Low
    } else {
        Warning::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
struct Window {
    minutes: u32,
    remaining: f64,
    warning: Warning,
    untouched: bool,
    pacing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(super) struct Presentation {
    visible: bool,
    highlight: bool,
    stacked: bool,
    windows: [Option<Window>; 2],
}

pub(super) struct Panel {
    rows: [Option<home::LimitRow>; 2],
    appearance: Presentation,
}

impl Panel {
    pub(super) fn new(
        ui: &Ui,
        quota: Option<Observation>,
        visible: bool,
        highlight: bool,
        stacked: bool,
    ) -> Self {
        let rows = home::limit_rows(ui, quota.filter(|_| visible));
        let windows = rows.each_ref().map(|row| {
            row.as_ref().map(|row| Window {
                minutes: row.window_minutes,
                remaining: row.remaining_percent,
                warning: warning(row.remaining_percent, highlight),
                untouched: row.remaining_percent >= 99.5,
                pacing: row.pace.is_some(),
            })
        });
        Self {
            rows,
            appearance: Presentation {
                visible,
                highlight,
                stacked: visible && stacked,
                windows,
            },
        }
    }

    pub(super) fn report(&self, previous: &mut Option<Presentation>) {
        if *previous != Some(self.appearance) {
            *previous = Some(self.appearance);
            emit_benchmark(BenchmarkEvent::DashboardLimits {
                presentation: self.appearance,
            });
        }
    }

    pub(super) fn draw(&self, ui: &mut Ui) {
        let palette = Palette::workspace(ui);
        let font = egui::FontId::monospace(egui::TextStyle::Small.resolve(ui.style()).size);
        let status = if self.rows[0].is_some() {
            Text::DashboardLimitsRemaining
        } else {
            Text::DashboardLimitsEmpty
        };
        ui.horizontal_wrapped(|ui| {
            ui.strong(desktop_locale::text(ui, Text::Limits));
            ui.label(RichText::new(desktop_locale::text(ui, status)).color(palette.secondary));
        });
        if self.rows[0].is_some() {
            let account = ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    let (mark, _) =
                        ui.allocate_exact_size(egui::vec2(10.0, 14.0), egui::Sense::hover());
                    home::tool_mark(ui, mark.center(), crate::usage::Tool::Codex, palette.text);
                    ui.label(RichText::new("Codex").font(font.clone()));
                });
                let low = ui.visuals().warn_fg_color;
                let exhausted = ui.visuals().error_fg_color;
                home::draw_limit_rows(ui, &self.rows, &font, palette, |row| {
                    let untouched = row.remaining_percent >= 99.5;
                    let color = match warning(row.remaining_percent, self.appearance.highlight) {
                        Warning::None if untouched => palette.secondary,
                        Warning::None => palette.text,
                        Warning::Low => low,
                        Warning::Exhausted => exhausted,
                    };
                    home::LimitPaint {
                        color,
                        untouched,
                        pace: row.pace,
                    }
                })
            });
            if account.response.container_contains_pointer()
                || account.inner.iter().flatten().any(|marker| marker.focused)
            {
                for marker in account.inner.into_iter().flatten() {
                    ui.painter()
                        .line_segment(marker.line, egui::Stroke::new(1.0, palette.secondary));
                }
            }
        } else {
            home::quota_placeholders(ui, font.size, palette);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Warning, warning};

    #[test]
    fn warning_uses_the_unrounded_remaining_percentage() {
        assert_eq!(warning(20.0, true), Warning::None);
        assert_eq!(warning(19.999, true), Warning::Low);
        assert_eq!(warning(0.001, true), Warning::Low);
        assert_eq!(warning(0.0, true), Warning::Exhausted);
        assert_eq!(warning(0.0, false), Warning::None);
        assert_eq!(warning(f64::NAN, true), Warning::None);
    }
}
