#[cfg(any(windows, target_os = "macos"))]
use eframe::egui::ThemePreference;
use eframe::egui::{self, Color32, RichText, Ui};
#[cfg(any(windows, target_os = "macos"))]
use serde::{Deserialize, Serialize};
use std::fmt::Display;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg(any(windows, target_os = "macos"))]
pub(crate) enum ThemeChoice {
    #[default]
    Dark,
    Light,
    System,
}

#[cfg(any(windows, target_os = "macos"))]
impl ThemeChoice {
    pub(crate) const CHOICES: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub(crate) fn label(self, system: &'static str) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::System => system,
        }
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
    let size = ui.text_style_height(&egui::TextStyle::Body) * 3.2;
    ui.label(
        RichText::new("TOTAL TOKENS")
            .small()
            .monospace()
            .color(secondary),
    );
    ui.label(
        RichText::new(format_tokens(total))
            .size(size)
            .strong()
            .color(text),
    );
}

pub(crate) fn usage_row(ui: &mut Ui, name: &str, tokens: impl Display) {
    ui.horizontal(|ui| {
        ui.label(name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(format_tokens(tokens)).strong());
        });
    });
}

pub(crate) fn format_tokens(tokens: impl Display) -> String {
    let digits = tokens.to_string();
    let mut result = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i != 0 && (digits.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(digit);
    }
    result
}

#[cfg(any(windows, target_os = "macos"))]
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
