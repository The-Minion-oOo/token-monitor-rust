pub(super) mod claude_source;

use super::appearance::Palette;
use super::codex_limits::claude::DashboardQuota;
use super::{BenchmarkEvent, emit_benchmark, home, limit_settings};
use crate::desktop_locale::{self, Text};
use crate::desktop_look::bold;
use crate::tray_quota::Observation;
use crate::usage::Tool;
use chrono::Utc;
use eframe::egui::{self, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Provider {
    Claude,
    Codex,
}

impl Provider {
    pub(super) const fn order(first: Option<Self>) -> [Self; 2] {
        match first {
            Some(Self::Codex) => [Self::Codex, Self::Claude],
            _ => [Self::Claude, Self::Codex],
        }
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
        }
    }

    const fn tool(self) -> Tool {
        match self {
            Self::Claude => Tool::Claude,
            Self::Codex => Tool::Codex,
        }
    }
}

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
struct ProviderRows {
    provider: Provider,
    windows: [Option<Window>; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(super) struct Presentation {
    visible: bool,
    highlight: bool,
    stacked: bool,
    windows: [Option<Window>; 2],
    providers: [Option<ProviderRows>; 2],
    preferred: Option<Provider>,
}

struct Group {
    provider: Provider,
    rows: [Option<home::LimitRow>; 2],
}

impl Group {
    fn populated(&self) -> bool {
        self.rows[0].is_some()
    }

    fn remaining(&self) -> f64 {
        self.rows
            .iter()
            .flatten()
            .map(|row| row.remaining_percent)
            .fold(f64::INFINITY, f64::min)
    }

    fn observed(&self, highlight: bool) -> [Option<Window>; 2] {
        self.rows.each_ref().map(|row| {
            row.as_ref().map(|row| Window {
                minutes: row.window_minutes,
                remaining: row.remaining_percent,
                warning: warning(row.remaining_percent, highlight),
                untouched: row.remaining_percent >= 99.5,
                pacing: row.pace.is_some(),
            })
        })
    }

    fn draw(&self, ui: &mut Ui, font: &egui::FontId, palette: Palette, highlight: bool) {
        let scope = egui::UiBuilder::new()
            .scope_id(ui.make_persistent_id(("dashboard-limits-provider", self.provider)));
        let account = ui.scope_builder(scope, |ui| {
            ui.horizontal(|ui| {
                let (mark, _) =
                    ui.allocate_exact_size(egui::vec2(10.0, 14.0), egui::Sense::hover());
                home::tool_mark(ui, mark.center(), self.provider.tool(), palette.text);
                ui.label(RichText::new(self.provider.label()).font(font.clone()));
            });
            let low = ui.visuals().warn_fg_color;
            let exhausted = ui.visuals().error_fg_color;
            home::draw_limit_rows(ui, &self.rows, font, palette, |row| {
                let untouched = row.remaining_percent >= 99.5;
                let color = match warning(row.remaining_percent, highlight) {
                    Warning::None if untouched => palette.secondary,
                    Warning::None => palette.text,
                    Warning::Low => low,
                    Warning::Exhausted => exhausted,
                };
                home::LimitPaint {
                    color,
                    untouched,
                    display: home::LimitDisplay::Default,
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
    }
}

fn automatic_first(claude: f64, codex: f64) -> Provider {
    if codex < claude {
        Provider::Codex
    } else {
        Provider::Claude
    }
}

pub(super) struct Panel {
    groups: [Group; 2],
    visible: bool,
    highlight: bool,
    stacked: bool,
    preferred: Option<Provider>,
}

impl Panel {
    pub(super) fn new(
        ui: &Ui,
        codex: Option<Observation>,
        claude: Option<DashboardQuota>,
        preferences: super::dashboard_window::Preferences,
        stacked: bool,
    ) -> Self {
        let visible = preferences.show_limits;
        let claude_rows = claude.filter(|_| visible).map_or([None, None], |quota| {
            let now = Utc::now();
            let show_used = limit_settings::show_used(ui.ctx());
            let (windows, next) = quota.current(now);
            if let Some(wait) = next {
                ui.ctx()
                    .request_repaint_after(wait.min(Duration::from_secs(30)));
            }
            windows.map(|window| {
                window.map(|row| {
                    home::LimitRow::from_window(
                        row.minutes,
                        row.used,
                        Some(row.reset),
                        show_used,
                        now,
                    )
                })
            })
        });
        let claude = Group {
            provider: Provider::Claude,
            rows: claude_rows,
        };
        let codex = Group {
            provider: Provider::Codex,
            rows: home::limit_rows(ui, codex.filter(|_| visible)),
        };
        let preferred = preferences.preferred_limit_provider;
        let first =
            preferred.unwrap_or_else(|| automatic_first(claude.remaining(), codex.remaining()));
        let groups = if first == Provider::Claude {
            [claude, codex]
        } else {
            [codex, claude]
        };
        Self {
            groups,
            visible,
            highlight: preferences.highlight_low_limits,
            stacked: visible && stacked,
            preferred,
        }
    }

    pub(super) fn report(&self, previous: &mut Option<Presentation>) {
        let providers = self.groups.each_ref().map(|group| {
            group.populated().then(|| ProviderRows {
                provider: group.provider,
                windows: group.observed(self.highlight),
            })
        });
        let mut populated = providers.into_iter().flatten();
        let presentation = Presentation {
            visible: self.visible,
            highlight: self.highlight,
            stacked: self.stacked,
            windows: providers
                .into_iter()
                .flatten()
                .find(|group| group.provider == Provider::Codex)
                .map_or([None; 2], |group| group.windows),
            providers: [populated.next(), populated.next()],
            preferred: self.preferred,
        };
        if *previous != Some(presentation) {
            *previous = Some(presentation);
            emit_benchmark(BenchmarkEvent::DashboardLimits { presentation });
        }
    }

    pub(super) fn draw(&self, ui: &mut Ui) {
        let palette = Palette::workspace(ui);
        let font = egui::TextStyle::Small.resolve(ui.style());
        let has_limits = self.groups.iter().any(Group::populated);
        let status = if has_limits {
            home::limits_heading(ui)
        } else {
            Text::DashboardLimitsEmpty
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(bold(ui, desktop_locale::text(ui, Text::Limits)).size(12.0));
            let status = RichText::new(desktop_locale::text(ui, status)).size(11.0);
            ui.label(status.color(palette.secondary));
        });
        ui.scope(|ui| {
            ui.set_max_width(ui.available_width() - 8.0);
            if has_limits {
                for group in self.groups.iter().filter(|group| group.populated()) {
                    group.draw(ui, &font, palette, self.highlight);
                }
            } else {
                home::quota_placeholders(ui, font.size, palette);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Provider, Warning, automatic_first, warning};

    #[test]
    fn warning_uses_the_unrounded_remaining_percentage() {
        assert_eq!(warning(20.0, true), Warning::None);
        assert_eq!(warning(19.999, true), Warning::Low);
        assert_eq!(warning(0.001, true), Warning::Low);
        assert_eq!(warning(0.0, true), Warning::Exhausted);
        assert_eq!(warning(0.0, false), Warning::None);
        assert_eq!(warning(f64::NAN, true), Warning::None);
    }

    #[test]
    fn automatic_order_follows_the_lowest_remaining_and_breaks_ties_by_provider() {
        use Provider::{Claude, Codex};
        assert_eq!(automatic_first(20.0, 19.9), Codex);
        assert_eq!(automatic_first(19.9, 20.0), Claude);
        assert_eq!(automatic_first(20.0, 20.0), Claude);
        assert_eq!(automatic_first(f64::INFINITY, 20.0), Codex);
        assert_eq!(Provider::order(None), [Claude, Codex]);
        assert_eq!(Provider::order(Some(Codex)), [Codex, Claude]);
    }
}
