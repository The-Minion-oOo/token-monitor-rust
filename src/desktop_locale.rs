mod catalog;
mod system;

use crate::desktop_look::rows;
use crate::profile_json;
pub(crate) use catalog::Text;
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use eframe::egui::{self, Context, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fmt::Display;
use std::io;
use std::path::{Path, PathBuf};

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

    pub(crate) fn label(self, active: Self) -> &'static str {
        match self {
            Self::System => active.text(Text::System),
            Self::English => "English",
            Self::TraditionalChinese => "Traditional Chinese",
            Self::SimplifiedChinese => "Simplified Chinese",
            Self::Korean => "Korean",
            Self::Japanese => "Japanese",
            Self::Portuguese => "Português (Brasil)",
            Self::Spanish => "Español",
        }
    }

    pub(crate) const fn text(self, key: Text) -> &'static str {
        key.translations()[self.column()]
    }

    pub(crate) fn phrase(self, text: &str) -> &str {
        let column = self.column();
        if column == 0 {
            return text;
        }
        let found = catalog::PHRASES.binary_search_by_key(&text, |row| row[0]);
        found.map_or(text, |row| catalog::PHRASES[row][column])
    }

    pub(crate) fn fill(self, text: &str, gaps: &[(&str, &dyn Display)]) -> String {
        let mut text = self.phrase(text).to_owned();
        for (name, value) in gaps {
            text = text.replace(&format!("{{{name}}}"), &value.to_string());
        }
        text
    }

    /// How long before `now` something happened.
    pub(crate) fn age(self, at: DateTime<Utc>, now: DateTime<Utc>) -> String {
        let seconds = (now - at).num_seconds().max(0);
        let minutes = (seconds + 30) / 60;
        let hours = (minutes + 30) / 60;
        match (seconds, minutes, hours) {
            (..45, ..) => self.phrase("just now").to_owned(),
            (_, ..60, _) => self.fill("{minutes}m ago", &[("minutes", &minutes)]),
            (_, _, ..24) => self.fill("{hours}h ago", &[("hours", &hours)]),
            _ => self.fill("{days}d ago", &[("days", &((hours + 12) / 24))]),
        }
    }

    /// Where the catalog keeps this language.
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

    fn from_preference(tag: &str) -> Option<Self> {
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

    fn from_preferences(tags: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        tags.into_iter()
            .find_map(|tag| Self::from_preference(tag.as_ref()))
            .unwrap_or_default()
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

    #[cfg(windows)]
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
                "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic",
            ][date.month0() as usize]
                .into(),
            _ => date.format("%b").to_string(),
        }
    }

    #[cfg(windows)]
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

    /// A date in figures, as in "1/9/27".
    #[cfg(windows)]
    pub(crate) fn numeric_date(self, date: NaiveDate) -> String {
        let format = match self {
            Self::SimplifiedChinese | Self::TraditionalChinese => "%Y/%-m/%-d",
            Self::Japanese => "%Y/%m/%d",
            Self::Korean => "%y. %-m. %-d.",
            Self::Portuguese => "%d/%m/%Y",
            Self::Spanish => "%-d/%-m/%y",
            _ => "%-m/%-d/%y",
        };
        date.format(format).to_string()
    }

    /// A day this year or next, as in "Sat, Dec 26".
    #[cfg(windows)]
    pub(crate) fn weekday_date(self, date: NaiveDate) -> String {
        let weekday = date.weekday().num_days_from_monday() as usize;
        let mut names = self.phrase("Mon Tue Wed Thu Fri Sat Sun").split(' ');
        let name = names.nth(weekday).unwrap_or_default();
        let (day, month) = (self.short_date(date), self.short_month(date));
        match self {
            Self::SimplifiedChinese | Self::TraditionalChinese => format!("{day}{name}"),
            Self::Japanese => format!("{day}({name})"),
            Self::Korean => format!("{day} ({name})"),
            Self::Portuguese => format!("{name}, {} de {month}.", date.day()),
            Self::Spanish => format!("{name}, {} {month}", date.day()),
            _ => format!("{name}, {month} {}", date.day()),
        }
    }

    /// A month, as in "December 2026".
    #[cfg(windows)]
    pub(crate) fn month(self, date: NaiveDate) -> String {
        let (year, month) = (date.year(), date.month());
        match self {
            Self::SimplifiedChinese | Self::TraditionalChinese | Self::Japanese => {
                format!("{year}年{month}月")
            }
            Self::Korean => format!("{year}년 {month}월"),
            Self::Portuguese | Self::Spanish => {
                let date = self.date(date);
                date.split_once(" de ")
                    .map_or_else(String::new, |(_, month)| month.to_owned())
            }
            _ => date.format("%B %Y").to_string(),
        }
    }

    fn font(self) -> Option<&'static [u8]> {
        Some(match self {
            Self::TraditionalChinese => include_bytes!("desktop_locale/fonts/tc.otf"),
            Self::SimplifiedChinese => include_bytes!("desktop_locale/fonts/sc.otf"),
            Self::Korean => include_bytes!("desktop_locale/fonts/kr.otf"),
            Self::Japanese => include_bytes!("desktop_locale/fonts/jp.otf"),
            _ => return None,
        })
    }
}

/// The weekday that This Week starts on. Synced devices all use Monday so their totals cover the
/// same days. Otherwise the first Windows display language with a known week decides.
#[cfg(windows)]
pub(crate) fn week_start(synced: bool) -> chrono::Weekday {
    let languages = if synced {
        Vec::new()
    } else {
        system::preferred_languages()
    };
    first_weekday(&languages)
}

#[cfg(windows)]
fn first_weekday(languages: &[String]) -> chrono::Weekday {
    let mut days = languages
        .iter()
        .filter_map(|tag| system::first_weekday(tag));
    days.next().unwrap_or(chrono::Weekday::Mon)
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

fn language_id() -> egui::Id {
    egui::Id::unique("desktop-language")
}

pub(crate) fn language(ui: &Ui) -> Language {
    language_of(ui.ctx())
}

pub(crate) fn language_of(ctx: &Context) -> Language {
    ctx.data(|data| data.get_temp(language_id()))
        .unwrap_or_default()
}

pub(crate) fn text(ui: &Ui, key: Text) -> &'static str {
    language(ui).text(key)
}

/// `text` in the chosen language. English without a translation stays as it is.
pub(crate) fn phrase<'a>(ui: &Ui, text: &'a str) -> &'a str {
    language(ui).phrase(text)
}

/// A [`phrase`] with its `{named}` gaps filled in.
pub(crate) fn fill(ui: &Ui, text: &str, gaps: &[(&str, &dyn Display)]) -> String {
    language(ui).fill(text, gaps)
}

pub(crate) fn tokens_label(ui: &Ui, count: impl Display) -> String {
    let count = language(ui).count(count);
    fill(ui, "{count} tokens", &[("count", &count)])
}

#[derive(Default, Deserialize, Serialize)]
struct Saved {
    language: Language,
}

pub(crate) struct Settings {
    path: PathBuf,
    choice: Language,
    active: Language,
    fonts: bool,
    unavailable: bool,
    save_error: bool,
    benchmark: bool,
    report: Option<Value>,
}

impl Settings {
    pub(crate) fn open(root: &Path, ctx: &Context, benchmark: bool) -> Self {
        let path = root.join(if benchmark {
            "desktop-language-fixture.json"
        } else {
            "desktop-language.json"
        });
        let saved: io::Result<Saved> = profile_json::read(&path);
        let unavailable = saved.is_err();
        let mut settings = Self {
            path,
            choice: Language::default(),
            active: Language::default(),
            fonts: false,
            unavailable,
            save_error: false,
            benchmark,
            report: None,
        };
        settings.apply(ctx, saved.unwrap_or_default().language);
        settings
    }

    fn apply(&mut self, ctx: &Context, choice: Language) {
        let preferred = system::preferred_languages();
        let next = if choice == Language::System {
            Language::from_preferences(&preferred)
        } else {
            choice
        };
        if !self.fonts
            || next != self.active && (next.font().is_some() || self.active.font().is_some())
        {
            let preferred = preferred
                .iter()
                .filter_map(|tag| Language::from_preference(tag));
            let languages: Vec<_> = [next].into_iter().chain(preferred).collect();
            crate::desktop_look::install(ctx, next.font(), &languages);
            self.fonts = true;
        }
        self.choice = choice;
        self.active = next;
        ctx.data_mut(|data| data.insert_temp(language_id(), next));
        let viewports: Vec<_> = ctx.input(|input| input.raw.viewports.keys().copied().collect());
        for viewport in viewports {
            ctx.request_repaint_of(viewport);
        }
    }

    #[cfg(windows)]
    pub(crate) fn choice(&self) -> Language {
        self.choice
    }

    /// Shows a language without saving it.
    #[cfg(windows)]
    pub(crate) fn preview(&mut self, choice: Language, ctx: &Context) {
        if choice != self.choice {
            self.apply(ctx, choice);
        }
    }

    pub(crate) fn choose(&mut self, choice: Language, ctx: &Context) -> bool {
        if self.unavailable {
            return false;
        }
        self.save_error = profile_json::write(&self.path, &Saved { language: choice }).is_err();
        if !self.save_error {
            self.apply(ctx, choice);
        }
        !self.save_error
    }

    pub(crate) fn ui(&mut self, ui: &mut Ui) -> bool {
        let right_edge = ui.clip_rect().right();
        let mut choice = self.choice;
        let row = ui.add_enabled_ui(!self.unavailable, |ui| {
            let selected = choice.label(self.active);
            rows::menu_with(ui, self.active.text(Text::Language), selected, |ui| {
                for option in Language::CHOICES {
                    ui.selectable_value(&mut choice, option, option.label(self.active));
                }
            });
        });
        if choice != self.choice {
            self.choose(choice, ui.ctx());
        }
        if self.unavailable {
            rows::note(ui, "Could not read the desktop language setting.");
        } else if self.save_error {
            rows::note(ui, "Could not save the desktop language.");
        }
        if !self.benchmark {
            return false;
        }
        let active = self.active;
        let date = NaiveDate::from_ymd_opt(2026, 3, 4).unwrap();
        let glyphs = ui.fonts_mut(|fonts| {
            fonts.has_glyphs(
                &egui::FontId::proportional(15.0),
                active.text(Text::Settings),
            )
        });
        let status = json!({
            "choice": self.choice.tag(),
            "active": active.tag(),
            "date": active.date(date),
            "count": active.count(1_234_567),
            "value": active.decimal("0.000073".to_owned()),
            "glyphsReady": glyphs,
            "controlsFit": row.response.rect.right() <= right_edge + 0.5,
        });
        let changed = self.report.as_ref() != Some(&status);
        self.report = Some(status);
        changed
    }

    /// The saved choice and the language it resolves to.
    #[cfg(windows)]
    pub(crate) fn tags(&self) -> [&'static str; 2] {
        [self.choice, self.active].map(Language::tag)
    }

    pub(crate) fn evidence(&self) -> Option<&Value> {
        self.report.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{FontId, RawInput};

    #[test]
    fn preferred_languages_are_selected_in_order() {
        assert_eq!(
            Language::from_preferences(["de-DE", "pt_PT.UTF-8", "en-GB"]),
            Language::Portuguese
        );
        assert_eq!(
            Language::from_preferences(["zh_Hant_CN"]),
            Language::TraditionalChinese
        );
        assert_eq!(
            Language::from_preferences(["zh-sg"]),
            Language::SimplifiedChinese
        );
        assert_eq!(Language::from_preferences(["en-SG"]), Language::English);
        assert_eq!(
            Language::from_preferences(["zh-Hans-HK"]),
            Language::TraditionalChinese
        );
        assert_eq!(
            Language::from_preferences(["C.UTF-8", "de-DE"]),
            Language::English
        );
    }

    #[test]
    fn counts_and_date_labels_follow_the_selected_language() {
        let date = NaiveDate::from_ymd_opt(2026, 3, 4).unwrap();
        assert_eq!(Language::English.date(date), "March 4, 2026");
        assert_eq!(Language::Japanese.date(date), "2026年3月4日");
        assert_eq!(Language::Korean.date(date), "2026년 3월 4일");
        assert_eq!(Language::Portuguese.date(date), "4 de março de 2026");
        assert_eq!(Language::Spanish.date(date), "4 de marzo de 2026");
        assert_eq!(Language::English.count(1_234_567), "1,234,567");
        assert_eq!(Language::Portuguese.count(1_234), "1.234");
        assert_eq!(Language::Spanish.count(1_234), "1234");
        assert_eq!(Language::Spanish.count(12_345), "12.345");
        assert_eq!(Language::Portuguese.decimal("0.000073".into()), "0,000073");
    }

    #[test]
    fn phrases_are_sorted_and_keep_their_gaps() {
        assert!(catalog::PHRASES.is_sorted_by(|a, b| a[0] < b[0]));
        let gaps = |text: &str| {
            let mut gaps: Vec<_> = text
                .split('{')
                .skip(1)
                .map(|part| part.split('}').next().unwrap().to_owned())
                .collect();
            gaps.sort();
            gaps
        };
        for row in catalog::PHRASES {
            for text in row {
                assert_eq!(gaps(text), gaps(row[0]), "{text}");
            }
        }
    }

    /// The text of every `phrase` and `fill` call that names it in place.
    fn phrases_in(folder: &std::path::Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                phrases_in(&path, found);
                continue;
            }
            if path.extension().is_none_or(|extension| extension != "rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path)
                .unwrap()
                .replace("\r\n", "\n");
            let source = source.split("#[cfg(test)]\nmod tests").next().unwrap();
            for call in ["phrase(", "fill("] {
                for (at, _) in source.match_indices(call) {
                    let named = source[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_');
                    let after = &source[at + call.len()..];
                    let Some((before, text)) = after.split_once('"').filter(|_| !named) else {
                        continue;
                    };
                    if !before
                        .chars()
                        .all(|c| c.is_alphanumeric() || " \n_.,&()".contains(c))
                    {
                        continue;
                    }
                    if before.matches('(').count() != before.matches(')').count() {
                        continue;
                    }
                    let mut escaped = false;
                    let end = text.find(|c| {
                        let end = c == '"' && !escaped;
                        escaped = c == '\\' && !escaped;
                        end
                    });
                    let text = &text[..end.unwrap()];
                    let mut lines = text.split("\\\n");
                    let mut text = lines.next().unwrap().to_owned();
                    lines.for_each(|line| text.push_str(line.trim_start()));
                    found.push(text.replace("\\\"", "\""));
                }
            }
        }
    }

    #[test]
    fn every_phrase_has_translations() {
        let mut found = Vec::new();
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        phrases_in(&source, &mut found);
        assert!(found.len() > 200, "{}", found.len());
        found.retain(|text| {
            catalog::PHRASES
                .binary_search_by_key(&text.as_str(), |row| row[0])
                .is_err()
        });
        assert!(found.is_empty(), "{found:#?}");
    }

    #[cfg(windows)]
    #[test]
    fn the_week_starts_on_monday_when_synced_and_by_the_first_display_language_otherwise() {
        use chrono::Weekday::{Mon, Sat, Sun};

        assert_eq!(week_start(true), Mon);
        for (tags, first) in [
            (&["en-US", "de-DE"][..], Sun),
            (&["en-GB", "en-US"], Mon),
            (&["de-DE"], Mon),
            (&["pt-BR"], Sun),
            (&["ar-EG"], Sat),
            (&["not a tag", "ja-JP"], Sun),
            (&[], Mon),
        ] {
            let tags: Vec<_> = tags.iter().map(|&tag| tag.to_owned()).collect();
            assert_eq!(first_weekday(&tags), first, "{tags:?}");
        }
    }

    #[test]
    fn translated_controls_and_dates_have_glyphs() {
        let profile = tempfile::tempdir().unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 3, 4).unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(profile.path(), &ctx, true);
        for selected in Language::CHOICES
            .into_iter()
            .filter(|choice| *choice != Language::System)
        {
            assert!(settings.choose(selected, &ctx));
            let mut output = ctx.run_ui(RawInput::default(), |ui| {
                let body = FontId::proportional(15.0);
                let mono = FontId::monospace(15.0);
                let phrases = catalog::PHRASES.iter().map(|row| row[selected.column()]);
                let labels = catalog::ALL_TEXT.iter().map(|key| selected.text(*key));
                for value in labels.chain(phrases) {
                    assert!(
                        ui.fonts_mut(|fonts| fonts.has_glyphs(&body, value)),
                        "{} {value}",
                        selected.tag()
                    );
                }
                assert!(
                    ui.fonts_mut(|fonts| fonts.has_glyphs(&mono, selected.text(Text::TotalTokens)))
                );
                assert!(ui.fonts_mut(|fonts| fonts.has_glyphs(&body, &selected.date(date))));
            });
            output.textures_delta.clear();
        }
        let reopened = Settings::open(profile.path(), &Context::default(), true);
        assert_eq!(reopened.active, Language::Spanish);
        assert!(!profile.path().join("desktop-language.json").exists());
    }
}
