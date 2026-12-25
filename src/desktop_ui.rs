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

#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn token_total(ui: &mut Ui, total: u128, text: Color32, secondary: Color32) {
    let language = desktop_locale::language(ui);
    let body = egui::TextStyle::Body.resolve(ui.style()).size;
    let size = body * ((ui.available_width() + 28.0) / 100.0).clamp(30.0 / 11.0, 46.0 / 11.0);
    ui.label(RichText::new(language.text(Text::TotalTokens)).color(secondary));
    let total = display(ui, language.count(total)).size(size);
    ui.label(total.line_height(Some(size * 1.1)).color(text));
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

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Units {
    #[default]
    Western,
    Localized,
}

impl Units {
    pub(crate) fn localized_suffixes(language: Language) -> Option<[&'static str; 2]> {
        match language {
            Language::SimplifiedChinese => Some(["万", "亿"]),
            Language::TraditionalChinese => Some(["萬", "億"]),
            Language::Japanese => Some(["万", "億"]),
            Language::Korean => Some(["만", "억"]),
            _ => None,
        }
    }
}

/// How a short count is written, such as 1.2M.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Compact {
    pub(crate) units: Units,
    pub(crate) language: Language,
}

impl Compact {
    pub(crate) fn count(self, tokens: impl Into<u128>) -> String {
        let tokens = tokens.into();
        self.short(tokens as f64, false, None)
            .unwrap_or_else(|| tokens.to_string())
    }

    /// A count for the tray, the floating bubble and the Edge Dock. It keeps its decimals, so
    /// the text moves less.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub(crate) fn tray_count(self, tokens: impl Into<u128>) -> String {
        let tokens = tokens.into();
        self.short(tokens as f64, true, None)
            .unwrap_or_else(|| tokens.to_string())
    }

    /// A rate with one decimal under 1, and from there as the tray writes a count.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn rate(self, rate: f64) -> String {
        if rate <= 0.0 {
            "0".to_owned()
        } else if rate < 0.1 {
            "<0.1".to_owned()
        } else if rate < 1.0 {
            let text = format!("{rate:.1}");
            self.language
                .decimal(text.trim_end_matches(".0").to_owned())
        } else {
            self.tray_count(rate.round() as u128)
        }
    }

    /// `None` for an amount that is too small for a unit.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn amount(self, amount: f64) -> Option<String> {
        self.short(amount, false, None)
    }

    /// Like `amount`, with exactly this many decimals.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn amount_to(self, amount: f64, decimals: u8) -> Option<String> {
        self.short(amount, false, Some(decimals))
    }

    fn short(self, amount: f64, tray: bool, decimals: Option<u8>) -> Option<String> {
        if !amount.is_finite() {
            return None;
        }
        let western = [(1_000, "K"), (1_000_000, "M"), (1_000_000_000, "B")];
        let localized = Units::localized_suffixes(self.language)
            .map(|[small, large]| [(10_000, small), (100_000_000, large)]);
        let localized = localized
            .as_ref()
            .filter(|_| self.units == Units::Localized);
        let table = localized.map_or(western.as_slice(), |table| table.as_slice());
        let mut index = table
            .iter()
            .rposition(|&(divisor, _)| amount >= divisor as f64)?;
        let tray = tray && localized.is_none();
        let promotion = if localized.is_some() { 10_000 } else { 1_000 };
        loop {
            let (divisor, suffix) = table[index];
            let scaled = amount / divisor as f64;
            let two = localized.is_some() && scaled < 10.0 || tray && suffix == "B";
            let digits = decimals.map_or(if two { 2 } else { 1 }, u32::from);
            let power = 10_u128.pow(digits);
            let rounded = fixed(scaled, power);
            if rounded < promotion * power || index + 1 == table.len() {
                let whole = rounded / power;
                let fraction = rounded % power;
                let exact = tray || decimals.is_some();
                if digits == 0 || fraction == 0 && !exact {
                    return Some(format!("{whole}{suffix}"));
                }
                let fraction = format!("{fraction:0width$}", width = digits as usize);
                let shown = if exact {
                    &fraction
                } else {
                    fraction.trim_end_matches('0')
                };
                return Some(format!("{whole}.{shown}{suffix}"));
            }
            index += 1;
        }
    }
}

// Round the binary value, rather than the result of another floating point
// multiplication. Exact halfway values round up, as in Number.toFixed.
fn fixed(scaled: f64, power: u128) -> u128 {
    let bits = scaled.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32 - 1023 - 52;
    let significand = u128::from((bits & ((1 << 52) - 1)) | (1 << 52)) * power;
    if exponent >= 0 {
        significand << exponent
    } else {
        let divisor = 1_u128 << -exponent;
        (significand + divisor / 2) / divisor
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_counts_match_western_and_east_asian_boundaries() {
        let western = Compact::default();
        for (tokens, short, tray) in [
            (0_u128, "0", "0"),
            (999, "999", "999"),
            (1_000, "1K", "1.0K"),
            (1_150, "1.1K", "1.1K"),
            (1_250, "1.3K", "1.3K"),
            (34_040, "34K", "34.0K"),
            (999_949, "999.9K", "999.9K"),
            (999_950, "1M", "1.0M"),
            (1_250_000, "1.3M", "1.3M"),
            (999_950_000, "1B", "1.00B"),
            (1_254_000_000, "1.3B", "1.25B"),
            (1_000_000_000_000, "1000B", "1000.00B"),
        ] {
            assert_eq!(western.count(tokens), short, "{tokens}");
            assert_eq!(western.tray_count(tokens), tray, "{tokens}");
        }
        for (language, thousands, millions) in [
            (Language::SimplifiedChinese, "1.23万", "1亿"),
            (Language::TraditionalChinese, "1.23萬", "1億"),
            (Language::Japanese, "1.23万", "1億"),
            (Language::Korean, "1.23만", "1억"),
            (Language::Spanish, "12.3K", "100M"),
        ] {
            let localized = Compact {
                units: Units::Localized,
                language,
            };
            assert_eq!(localized.count(12_340_u32), thousands);
            assert_eq!(localized.count(99_999_999_u32), millions);
        }
        let japanese = Compact {
            units: Units::Localized,
            language: Language::Japanese,
        };
        assert_eq!(japanese.tray_count(20_000_u32), "2万");
        assert!(western.count(u128::MAX).ends_with('B'));
    }

    #[test]
    fn a_rate_has_a_decimal_only_under_one() {
        let rate = |rate, language| {
            let units = Units::Localized;
            Compact { units, language }.rate(rate)
        };
        for (value, text) in [
            (0.0, "0"),
            (0.04, "<0.1"),
            (0.44, "0.4"),
            (0.97, "1"),
            (42.4, "42"),
            (42.5, "43"),
            (999.6, "1.0K"),
            (18_240.0, "18.2K"),
        ] {
            assert_eq!(rate(value, Language::English), text, "{value}");
        }
        assert_eq!(rate(0.44, Language::Spanish), "0,4");
        assert_eq!(rate(20_000.0, Language::Japanese), "2万");
    }
}
