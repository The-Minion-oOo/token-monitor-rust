use crate::desktop_locale::{self, Language, Text, group_digits};
use crate::desktop_look::display;
use eframe::egui::ThemePreference;
use eframe::egui::{self, Color32, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::fmt::Display;

// Windows Appearance has its own presets.
#[cfg_attr(windows, allow(dead_code))]
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ThemeChoice {
    #[default]
    Dark,
    Light,
    System,
}

#[cfg_attr(windows, allow(dead_code))]
impl ThemeChoice {
    pub(crate) const CHOICES: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub(crate) fn label(self, system: &'static str) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::System => system,
        }
    }

    pub(crate) fn translated(self, language: Language, system: &'static str) -> &'static str {
        if language == Language::English {
            return self.label(system);
        }
        language.text(match self {
            Self::Dark => Text::Dark,
            Self::Light => Text::Light,
            Self::System => Text::ThemeSystem,
        })
    }

    pub(crate) fn preference(self) -> ThemePreference {
        match self {
            Self::Dark => ThemePreference::Dark,
            Self::Light => ThemePreference::Light,
            Self::System => ThemePreference::System,
        }
    }
}

pub(crate) fn token_total(ui: &mut Ui, total: u128, text: Color32, secondary: Color32) {
    token_total_with_caption(ui, Some(total), text, secondary, None);
}

pub(crate) fn token_total_with_caption(
    ui: &mut Ui,
    total: Option<u128>,
    text: Color32,
    secondary: Color32,
    compact: Option<&str>,
) {
    let language = desktop_locale::language(ui);
    let body = egui::TextStyle::Body.resolve(ui.style()).size;
    let size = body * ((ui.available_width() + 28.0) / 100.0).clamp(30.0 / 11.0, 46.0 / 11.0);
    ui.label(RichText::new(language.text(Text::TotalTokens)).color(secondary));
    let exact = total.map_or_else(|| "—".to_owned(), |tokens| language.count(tokens));
    let exact = display(ui, exact)
        .size(size)
        .line_height(Some(size * 1.1))
        .color(text);
    let Some(compact) = compact else {
        ui.label(exact);
        return;
    };
    let compact = RichText::new(format!("≈ {compact}")).color(secondary);
    let width = |text: &RichText| {
        egui::WidgetText::from(text.clone())
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            )
            .size()
            .x
    };
    if width(&exact) + width(&compact) + ui.spacing().item_spacing.x <= ui.available_width() {
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), size),
            egui::Layout::left_to_right(egui::Align::Max),
            |ui| {
                ui.label(exact);
                ui.label(compact);
            },
        );
    } else {
        ui.label(exact);
        ui.label(compact);
    }
}

pub(crate) fn usage_row(ui: &mut Ui, name: &str, tokens: impl Display) {
    ui.horizontal(|ui| {
        ui.label(name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(desktop_locale::language(ui).count(tokens)).strong());
        });
    });
}

pub(crate) fn format_tokens(tokens: impl Display) -> String {
    group_digits(&tokens.to_string(), ',')
}

pub(crate) fn compact_tokens(tokens: impl Into<u128>) -> String {
    let tokens = tokens.into();
    for (unit, size) in [("T", 1e12), ("B", 1e9), ("M", 1e6), ("K", 1e3)] {
        if tokens as f64 >= size {
            return format!("{:.1}{unit}", tokens as f64 / size);
        }
    }
    tokens.to_string()
}

pub(crate) fn icon_pixels() -> Vec<u8> {
    let mut rgba = vec![0; 32 * 32 * 4];
    for y in 3_usize..29 {
        for x in 3_usize..29 {
            let corner_x = x.clamp(8, 23);
            let corner_y = y.clamp(8, 23);
            if x.abs_diff(corner_x).pow(2) + y.abs_diff(corner_y).pow(2) > 25 {
                continue;
            }
            let bar = ((8..12).contains(&x) && (17..24).contains(&y))
                || ((14..18).contains(&x) && (13..24).contains(&y))
                || ((20..24).contains(&x) && (8..24).contains(&y));
            let pixel = (y * 32 + x) * 4;
            let color = if bar {
                [132, 227, 175, 255]
            } else {
                [27, 35, 40, 255]
            };
            rgba[pixel..pixel + 4].copy_from_slice(&color);
        }
    }
    rgba
}
