use crate::desktop_locale::{self, Language};
use crate::desktop_ui::{Compact, Units, format_tokens, usage_row};
use eframe::egui::{self, Context, Id, RichText, Ui};

#[derive(Clone, Copy, Default)]
pub(super) struct Mode {
    enabled: bool,
    exact: bool,
    toggle_requested: bool,
    units: Units,
}

fn state_id() -> Id {
    Id::unique("windows-detail-token-display")
}

pub(super) fn configure(ctx: &Context, enabled: bool, units: Units) {
    ctx.data_mut(|data| {
        let state = data.get_temp_mut_or_default::<Mode>(state_id());
        state.enabled = enabled;
        state.units = units;
        if !enabled {
            state.exact = false;
            state.toggle_requested = false;
        }
    });
}

/// How short counts are written with the current settings.
pub(super) fn compact(ctx: &Context) -> Compact {
    let mode = ctx.data(|data| data.get_temp::<Mode>(state_id()));
    mode.unwrap_or_default()
        .compact(desktop_locale::language_of(ctx))
}

pub(super) fn finish_frame(ctx: &Context) {
    let changed = ctx.data_mut(|data| {
        let Some(mut state) = data.get_temp::<Mode>(state_id()) else {
            return false;
        };
        if !std::mem::take(&mut state.toggle_requested) {
            return false;
        }
        state.exact = !state.exact;
        data.insert_temp(state_id(), state);
        true
    });
    if changed {
        ctx.request_repaint();
        ctx.request_repaint_of(super::dashboard_window::id());
    }
}

impl Mode {
    pub(super) fn read(ui: &Ui) -> Self {
        ui.data(|data| data.get_temp(state_id()))
            .unwrap_or_default()
    }

    pub(super) fn enabled(self) -> bool {
        self.enabled
    }

    pub(super) fn count(self, tokens: impl Into<u128>, language: Language) -> String {
        self.display(tokens, language, format_tokens)
    }

    pub(super) fn compact_count(self, tokens: u128, language: Language) -> String {
        self.compact(language).count(tokens)
    }

    pub(super) fn compact(self, language: Language) -> Compact {
        Compact {
            units: self.units,
            language,
        }
    }

    /// A rate with one decimal, which it also keeps in a short form such as 5.0K.
    pub(super) fn rate(self, rate: f64, language: Language) -> String {
        if rate <= 0.0 {
            "0".to_owned()
        } else if rate < 0.1 {
            "<0.1".to_owned()
        } else if rate < 1.0 {
            let text = format!("{rate:.1}");
            language.decimal(text.trim_end_matches(".0").to_owned())
        } else {
            self.compact(language).tray_count(rate.round() as u128)
        }
    }

    pub(super) fn localized_count(self, tokens: impl Into<u128>, language: Language) -> String {
        if self.enabled {
            self.count(tokens, language)
        } else {
            language.count(tokens.into())
        }
    }

    fn display(
        self,
        tokens: impl Into<u128>,
        language: Language,
        exact: impl FnOnce(u128) -> String,
    ) -> String {
        let tokens = tokens.into();
        if self.enabled && !self.exact {
            self.compact_count(tokens, language)
        } else {
            exact(tokens)
        }
    }

    pub(super) fn label(
        self,
        ui: &mut Ui,
        text: RichText,
        exact: impl FnOnce() -> String,
    ) -> egui::Response {
        if !self.enabled {
            return ui.label(text);
        }
        let response = ui.add(
            egui::Label::new(text)
                .selectable(false)
                .sense(egui::Sense::click()),
        );
        self.decorate(ui, response, exact)
            .on_hover_text(self.hint(ui))
    }

    pub(super) fn decorate(
        self,
        ui: &Ui,
        response: egui::Response,
        exact: impl FnOnce() -> String,
    ) -> egui::Response {
        if !self.enabled {
            return response;
        }
        let exact = exact();
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), self.exact, &exact)
        });
        if response.has_focus() {
            ui.painter().rect_stroke(
                response.rect.expand(2.0),
                3,
                ui.visuals().selection.stroke,
                egui::StrokeKind::Inside,
            );
        }
        if response.clicked() {
            ui.data_mut(|data| {
                let state = data.get_temp_mut_or_default::<Mode>(state_id());
                state.toggle_requested = true;
            });
        }
        response
    }

    pub(super) fn hint(self, ui: &Ui) -> &'static str {
        desktop_locale::phrase(
            ui,
            if self.exact {
                "Click for compact units"
            } else {
                "Click for exact count"
            },
        )
    }
}

pub(super) fn metric(ui: &mut Ui, name: &str, tokens: impl Into<u128>) {
    let mode = Mode::read(ui);
    let tokens = tokens.into();
    if !mode.enabled() {
        usage_row(ui, name, tokens);
        return;
    }
    ui.horizontal(|ui| {
        ui.label(name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let text = mode.count(tokens, desktop_locale::language(ui));
            mode.label(ui, RichText::new(text).monospace(), || {
                format_tokens(tokens)
            });
        });
    });
}

pub(super) fn range_total(ui: &mut Ui, tokens: impl Into<u128>, caption: &str, small: bool) {
    let mode = Mode::read(ui);
    let tokens = tokens.into();
    let count = mode.count(tokens, desktop_locale::language(ui));
    let mut text = RichText::new(format!("{count} {caption}"));
    if small {
        text = text.small();
    }
    mode.label(ui, text, || format!("{} {caption}", format_tokens(tokens)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_keep_one_decimal_when_they_are_short() {
        let mode = Mode::default();
        for (rate, text) in [
            (0.0, "0"),
            (0.04, "<0.1"),
            (0.44, "0.4"),
            (0.97, "1"),
            (62.4, "62"),
            (999.6, "1.0K"),
            (5_000.0, "5.0K"),
            (18_240.0, "18.2K"),
        ] {
            assert_eq!(mode.rate(rate, Language::English), text, "{rate}");
        }
        assert_eq!(mode.rate(0.44, Language::Spanish), "0,4");
        let localized = Mode {
            units: Units::Localized,
            ..Mode::default()
        };
        assert_eq!(localized.rate(20_000.0, Language::Japanese), "2万");
    }

    #[test]
    fn keyboard_switches_every_count_and_disabling_resets_the_view() {
        let ctx = Context::default();
        let key = |key, pressed| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let frame = |events, focus, counts: [&str; 2]| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let mode = Mode::read(ui);
                    for (i, tokens) in [1_250_u64, 2_500_000].into_iter().enumerate() {
                        let displayed = mode.count(tokens, Language::English);
                        assert_eq!(displayed, counts[i]);
                        let value =
                            mode.label(ui, RichText::new(displayed), || format_tokens(tokens));
                        if focus == Some(i) {
                            value.request_focus();
                        }
                    }
                    finish_frame(ui.ctx());
                },
            );
            output.textures_delta.clear();
            assert!(output.platform_output.commands.is_empty());
        };

        configure(&ctx, true, Units::Western);
        frame(vec![], Some(0), ["1.3K", "2.5M"]);
        frame(vec![key(egui::Key::Enter, true)], None, ["1.3K", "2.5M"]);
        frame(
            vec![key(egui::Key::Enter, false)],
            Some(1),
            ["1,250", "2,500,000"],
        );
        frame(
            vec![key(egui::Key::Space, true)],
            None,
            ["1,250", "2,500,000"],
        );
        frame(vec![key(egui::Key::Space, false)], None, ["1.3K", "2.5M"]);
        frame(vec![key(egui::Key::Space, true)], None, ["1.3K", "2.5M"]);
        configure(&ctx, false, Units::Western);
        frame(
            vec![key(egui::Key::Space, false)],
            None,
            ["1,250", "2,500,000"],
        );
        configure(&ctx, true, Units::Western);
        frame(vec![], None, ["1.3K", "2.5M"]);
    }
}
