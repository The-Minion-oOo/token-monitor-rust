//! The interface languages, for every program of Token Monitor.

mod system;

use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use std::fmt::Display;
#[cfg(windows)]
pub(crate) use system::first_weekday;
pub(crate) use system::preferred_languages;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) enum Language {
    #[serde(rename = "auto")]
    System,
    #[default]
    #[serde(rename = "en")]
    English,
    #[serde(rename = "zh-TW")]
    TraditionalChinese,
    #[serde(rename = "zh-CN")]
    SimplifiedChinese,
    #[serde(rename = "ko")]
    Korean,
    #[serde(rename = "ja")]
    Japanese,
    #[serde(rename = "pt-BR")]
    Portuguese,
    #[serde(rename = "es")]
    Spanish,
}

impl Language {
    pub(crate) const CHOICES: [Self; 8] = [
        Self::System,
        Self::English,
        Self::TraditionalChinese,
        Self::SimplifiedChinese,
        Self::Korean,
        Self::Japanese,
        Self::Portuguese,
        Self::Spanish,
    ];

    pub(crate) const fn tag(self) -> &'static str {
        match self {
            Self::System => "auto",
            Self::English => "en",
            Self::TraditionalChinese => "zh-TW",
            Self::SimplifiedChinese => "zh-CN",
            Self::Korean => "ko",
            Self::Japanese => "ja",
            Self::Portuguese => "pt-BR",
            Self::Spanish => "es",
        }
    }

    pub(crate) fn choice(tag: &str) -> Option<Self> {
        Self::CHOICES.into_iter().find(|choice| choice.tag() == tag)
    }

    /// Where a list of translations keeps this language.
    pub(crate) const fn column(self) -> usize {
        match self {
            Self::System | Self::English => 0,
            Self::TraditionalChinese => 1,
            Self::SimplifiedChinese => 2,
            Self::Korean => 3,
            Self::Japanese => 4,
            Self::Portuguese => 5,
            Self::Spanish => 6,
        }
    }

    pub(crate) fn from_preference(tag: &str) -> Option<Self> {
        let tag = tag
            .trim()
            .split(['.', '@'])
            .next()?
            .replace('_', "-")
            .to_ascii_lowercase();
        let mut parts = tag.split('-');
        Some(match parts.next()? {
            "en" => Self::English,
            "zh" => {
                let context: Vec<_> = parts.collect();
                if !context
                    .iter()
                    .any(|part| matches!(*part, "hant" | "tw" | "hk" | "mo"))
                    && context
                        .iter()
                        .any(|part| matches!(*part, "hans" | "cn" | "sg" | "my"))
                {
                    Self::SimplifiedChinese
                } else {
                    Self::TraditionalChinese
                }
            }
            "ko" | "kr" => Self::Korean,
            "ja" => Self::Japanese,
            "pt" => Self::Portuguese,
            "es" => Self::Spanish,
            _ => return None,
        })
    }

    pub(crate) fn from_preferences(tags: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        tags.into_iter()
            .find_map(|tag| Self::from_preference(tag.as_ref()))
            .unwrap_or_default()
    }

    pub(crate) fn date(self, date: NaiveDate) -> String {
        let day = date.day();
        let year = date.year();
        let month = date.month();
        match self {
            Self::SimplifiedChinese | Self::TraditionalChinese | Self::Japanese => {
                format!("{year}年{month}月{day}日")
            }
            Self::Korean => format!("{year}년 {month}월 {day}일"),
            Self::Portuguese | Self::Spanish => {
                let names = if self == Self::Portuguese {
                    [
                        "janeiro",
                        "fevereiro",
                        "março",
                        "abril",
                        "maio",
                        "junho",
                        "julho",
                        "agosto",
                        "setembro",
                        "outubro",
                        "novembro",
                        "dezembro",
                    ]
                } else {
                    [
                        "enero",
                        "febrero",
                        "marzo",
                        "abril",
                        "mayo",
                        "junio",
                        "julio",
                        "agosto",
                        "septiembre",
                        "octubre",
                        "noviembre",
                        "diciembre",
                    ]
                };
                format!("{day} de {} de {year}", names[date.month0() as usize])
            }
            _ => date.format("%B %-d, %Y").to_string(),
        }
    }

    /// A day with the name of its month, and with the year outside this one, as in
    /// "Dec 28" or "Jan 9, 2027".
    pub(crate) fn named_date(self, date: NaiveDate, today: NaiveDate) -> String {
        let (year, day, month) = (date.year(), date.day(), self.short_month(date));
        let near = year == today.year();
        match self {
            Self::SimplifiedChinese | Self::TraditionalChinese | Self::Japanese | Self::Korean => {
                if near {
                    self.short_date(date)
                } else {
                    self.date(date)
                }
            }
            Self::Portuguese if near => format!("{day} de {month}."),
            Self::Portuguese => format!("{day} de {month}. de {year}"),
            Self::Spanish if near => format!("{day} {month}"),
            Self::Spanish => format!("{day} {month} {year}"),
            _ if near => format!("{month} {day}"),
            _ => format!("{month} {day}, {year}"),
        }
    }

    /// A [`Self::named_date`] that always says the year.
    #[cfg(desktop)]
    pub(crate) fn full_date(self, date: NaiveDate) -> String {
        self.named_date(date, NaiveDate::MIN)
    }

    pub(crate) fn count(self, value: impl Display) -> String {
        let digits = value.to_string();
        let separator = match self {
            Self::Portuguese => '.',
            Self::Spanish if digits.trim_start_matches('-').len() <= 4 => return digits,
            Self::Spanish => '.',
            _ => ',',
        };
        group_digits(&digits, separator)
    }

    /// An amount of money with grouped digits. Like Javis, it settles on six decimals and
    /// rounds those half up.
    pub(crate) fn money(self, amount: f64, digits: u32) -> String {
        let micros = format!("{:.6}", amount.abs()).replace('.', "");
        let Ok(micros) = micros.parse::<u128>() else {
            return amount.to_string();
        };
        let step = 10_u128.pow(6 - digits);
        let rounded = (micros + step / 2) / step;
        let unit = 10_u128.pow(digits);
        let sign = if amount < 0.0 && rounded > 0 { "-" } else { "" };
        let whole = self.count(rounded / unit);
        if digits == 0 {
            return format!("{sign}{whole}");
        }
        let fraction = format!(".{:0width$}", rounded % unit, width = digits as usize);
        format!("{sign}{whole}{}", self.decimal(fraction))
    }

    pub(crate) fn decimal(self, value: String) -> String {
        if matches!(self, Self::Portuguese | Self::Spanish) {
            value.replace('.', ",")
        } else {
            value
        }
    }

    pub(crate) fn short_month(self, date: NaiveDate) -> String {
        let month = date.month();
        match self {
            Self::Korean => format!("{month}월"),
            Self::SimplifiedChinese | Self::TraditionalChinese | Self::Japanese => {
                format!("{month}月")
            }
            Self::Portuguese => [
                "jan", "fev", "mar", "abr", "mai", "jun", "jul", "ago", "set", "out", "nov", "dez",
            ][date.month0() as usize]
                .into(),
            Self::Spanish => [
                "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic",
            ][date.month0() as usize]
                .into(),
            _ => date.format("%b").to_string(),
        }
    }

    pub(crate) fn short_date(self, date: NaiveDate) -> String {
        match self {
            Self::Portuguese | Self::Spanish => date.format("%-d/%-m").to_string(),
            Self::Korean => format!("{}월 {}일", date.month(), date.day()),
            Self::SimplifiedChinese | Self::TraditionalChinese | Self::Japanese => {
                format!("{}月{}日", date.month(), date.day())
            }
            _ => date.format("%-m/%-d").to_string(),
        }
    }
}

/// `scaled` times `power`, rounded. Rounds the binary value, rather than the result of another
/// floating point multiplication. Exact halfway values round up, as in Number.toFixed.
pub(crate) fn fixed(scaled: f64, power: u128) -> u128 {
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

pub(crate) fn group_digits(value: &str, separator: char) -> String {
    let digits = value.trim_start_matches('-');
    let mut result = String::with_capacity(value.len() + value.len() / 3);
    if digits.len() != value.len() {
        result.push('-');
    }
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            result.push(separator);
        }
        result.push(digit);
    }
    result
}
