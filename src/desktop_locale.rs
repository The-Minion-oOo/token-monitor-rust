mod catalog;

use crate::desktop_look::rows;
pub(crate) use crate::language::Language;
use crate::language::preferred_languages;
use crate::profile_json;
pub(crate) use catalog::Text;
use chrono::{DateTime, Datelike, Local, NaiveDate, Timelike, Utc};
use eframe::egui::{self, Context, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt::Display;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

const WINDOWS: &str = "Windows";

/// Some texts name the system that the app runs on. They are written for Windows.
fn for_this_system(text: &'static str) -> &'static str {
    static KNOWN: Mutex<BTreeMap<&str, &str>> = Mutex::new(BTreeMap::new());
    let system = if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    };
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    known
        .entry(text)
        .or_insert_with(|| text.replace(WINDOWS, system).leak())
}

impl Language {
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

    #[cfg(any(not(target_os = "macos"), test))]
    pub(crate) const fn text(self, key: Text) -> &'static str {
        key.translations()[self.column()]
    }

    #[cfg(all(target_os = "macos", not(test)))]
    pub(crate) fn text(self, key: Text) -> &'static str {
        let texts = key.translations();
        self.on_a_mac(texts[0]).unwrap_or(texts[self.column()])
    }

    /// The words of a Mac, where they differ from the others.
    #[cfg(any(target_os = "macos", test))]
    fn on_a_mac(self, english: &str) -> Option<&'static str> {
        let found = catalog::MAC.binary_search_by_key(&english, |(text, _)| text);
        found.ok().map(|row| catalog::MAC[row].1[self.column()])
    }

    pub(crate) fn phrase(self, text: &str) -> &str {
        #[cfg(all(target_os = "macos", not(test)))]
        if let Some(text) = self.on_a_mac(text) {
            return text;
        }
        let column = self.column();
        let names_windows = cfg!(not(any(windows, test))) && text.contains(WINDOWS);
        if column == 0 && !names_windows {
            return text;
        }
        let found = catalog::PHRASES.binary_search_by_key(&text, |row| row[0]);
        found.map_or(text, |row| match catalog::PHRASES[row][column] {
            text if names_windows => for_this_system(text),
            text => text,
        })
    }

    pub(crate) fn fill(self, text: &str, gaps: &[(&str, &dyn Display)]) -> String {
        let mut text = self.phrase(text).to_owned();
        for (name, value) in gaps {
            text = text.replace(&format!("{{{name}}}"), &value.to_string());
        }
        text
    }

    /// A text that was put together in English, such as a saved one. Each part between dots
    /// follows the first of the templates that it fits, with an amount in every gap.
    pub(crate) fn refill(self, templates: &[&str], text: &str) -> String {
        let part = |part: &str| {
            let filled = templates.iter().find_map(|template| {
                let gaps = unfill(template, part)?;
                let gaps: Vec<_> = gaps
                    .iter()
                    .map(|(name, value)| (*name, value as &dyn Display))
                    .collect();
                Some(self.fill(template, &gaps))
            });
            filled.unwrap_or_else(|| part.to_owned())
        };
        text.split(" · ").map(part).collect::<Vec<_>>().join(" · ")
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

    /// A date in figures, as in "1/9/27".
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

    /// The day and the month of [`Self::numeric_date`].
    pub(crate) fn numeric_day(self, date: NaiveDate) -> String {
        let format = match self {
            Self::Korean => "%-m. %-d.",
            Self::Portuguese => "%d/%m",
            Self::Spanish => "%-d/%-m",
            _ => "%-m/%-d",
        };
        date.format(format).to_string()
    }

    /// A time of day the way the language writes it. `wide` keeps two digits for the hour.
    pub(crate) fn clock(self, at: DateTime<Local>, wide: bool, seconds: bool) -> String {
        let (morning, evening) = match self {
            Self::English => (" AM", " PM"),
            Self::Korean => ("오전 ", "오후 "),
            Self::TraditionalChinese => ("上午", "下午"),
            _ => ("", ""),
        };
        let hours = match (morning.is_empty(), wide) {
            (false, true) => "%I",
            (false, false) => "%-I",
            (true, true) => "%H",
            (true, false) => "%-H",
        };
        let rest = if seconds { ":%M:%S" } else { ":%M" };
        let time = at.format(&format!("{hours}{rest}")).to_string();
        let half = if at.hour() < 12 { morning } else { evening };
        match self {
            Self::English => time + half,
            _ => format!("{half}{time}"),
        }
    }

    /// A day without its year, and the time.
    pub(crate) fn numeric_moment(self, at: DateTime<Local>, wide: bool) -> String {
        let comma = match self {
            Self::English | Self::Portuguese | Self::Spanish => ",",
            _ => "",
        };
        let (day, clock) = (
            self.numeric_day(at.date_naive()),
            self.clock(at, wide, false),
        );
        format!("{day}{comma} {clock}")
    }

    /// How a date is typed into a field, as chrono writes it.
    pub(crate) fn typed_date(self) -> &'static str {
        match self {
            Self::SimplifiedChinese | Self::TraditionalChinese | Self::Japanese => "%Y/%m/%d",
            Self::Korean => "%Y. %m. %d.",
            Self::Portuguese | Self::Spanish => "%d/%m/%Y",
            _ => "%m/%d/%Y",
        }
    }

    /// A day this year or next, as in "Sat, Dec 26".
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

    /// The name of a month alone, as in "December".
    pub(crate) fn month_name(self, date: NaiveDate) -> String {
        match self {
            Self::SimplifiedChinese => {
                let names = "一 二 三 四 五 六 七 八 九 十 十一 十二";
                let name = names.split(' ').nth(date.month0() as usize);
                format!("{}月", name.unwrap_or_default())
            }
            Self::TraditionalChinese | Self::Japanese | Self::Korean => self.short_month(date),
            Self::Portuguese | Self::Spanish => {
                let date = self.month(date);
                date.split(" de ").next().unwrap_or_default().to_owned()
            }
            _ => date.format("%B").to_string(),
        }
    }

    pub(crate) fn font(self) -> Option<&'static [u8]> {
        Some(match self {
            Self::TraditionalChinese => include_bytes!("desktop_locale/fonts/tc.otf"),
            Self::SimplifiedChinese => include_bytes!("desktop_locale/fonts/sc.otf"),
            Self::Korean => include_bytes!("desktop_locale/fonts/kr.otf"),
            Self::Japanese => include_bytes!("desktop_locale/fonts/jp.otf"),
            _ => return None,
        })
    }
}

/// What stands in the gaps of `template` in `text`.
fn unfill<'a>(template: &'a str, text: &'a str) -> Option<Vec<(&'a str, &'a str)>> {
    let mut pieces = template.split('{');
    let mut rest = text.strip_prefix(pieces.next()?)?;
    let mut gaps = Vec::new();
    for piece in pieces {
        let (name, after) = piece.split_once('}')?;
        let end = if after.is_empty() {
            rest.len()
        } else {
            rest.find(after)?
        };
        let value = &rest[..end];
        if !value.contains(|letter: char| letter.is_ascii_digit()) {
            return None;
        }
        gaps.push((name, value));
        rest = &rest[end + after.len()..];
    }
    rest.is_empty().then_some(gaps)
}

/// The weekday that This Week starts on. Synced devices all use Monday so their totals cover the
/// same days. Otherwise the first Windows display language with a known week decides.
pub(crate) fn week_start(synced: bool) -> chrono::Weekday {
    let languages = if synced {
        Vec::new()
    } else {
        preferred_languages()
    };
    first_weekday(&languages)
}

fn first_weekday(languages: &[String]) -> chrono::Weekday {
    let mut days = languages
        .iter()
        .filter_map(|tag| crate::language::first_weekday(tag));
    days.next().unwrap_or(chrono::Weekday::Mon)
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
        let preferred = preferred_languages();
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

    pub(crate) fn choice(&self) -> Language {
        self.choice
    }

    /// Shows a language without saving it.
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
    pub(crate) fn tags(&self) -> [&'static str; 2] {
        [self.choice, self.active].map(Language::tag)
    }

    pub(crate) fn evidence(&self) -> Option<&Value> {
        self.report.as_ref()
    }
}

/// Windows has fonts of its own, which hide a gap in the ones that Linux needs. So this reads
/// the bundled font of the language itself.
#[cfg(test)]
pub(crate) fn assert_bundled<'a>(language: Language, texts: impl Iterator<Item = &'a str>) {
    use skrifa::MetadataProvider;
    let Some(bytes) = language.font() else {
        return;
    };
    let font = skrifa::FontRef::new(bytes).unwrap();
    let known = font.charmap();
    let missing: std::collections::BTreeSet<_> = texts
        .flat_map(str::chars)
        .filter(|&letter| letter >= '\u{2e80}' && known.map(letter).is_none())
        .collect();
    let tag = language.tag();
    assert!(
        missing.is_empty(),
        "{tag}: {missing:?}, run scripts/subset_desktop_fonts.py"
    );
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
    fn a_named_date_has_its_year_only_outside_this_one() {
        let day = |year, month, day| NaiveDate::from_ymd_opt(year, month, day).unwrap();
        let today = day(2026, 12, 24);
        for (language, near, far) in [
            (Language::English, "Sep 9", "Jan 28, 2027"),
            (Language::TraditionalChinese, "9月9日", "2027年1月28日"),
            (Language::SimplifiedChinese, "9月9日", "2027年1月28日"),
            (Language::Korean, "9월 9일", "2027년 1월 28일"),
            (Language::Japanese, "9月9日", "2027年1月28日"),
            (Language::Portuguese, "9 de set.", "28 de jan. de 2027"),
            (Language::Spanish, "9 sept", "28 ene 2027"),
        ] {
            assert_eq!(language.named_date(day(2026, 9, 9), today), near);
            assert_eq!(language.named_date(day(2027, 1, 28), today), far);
        }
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
    fn a_mac_has_its_own_words_for_texts_that_exist() {
        assert!(catalog::MAC.is_sorted_by(|a, b| a.0 < b.0));
        for (english, _) in catalog::MAC {
            let known = catalog::PHRASES.binary_search_by_key(english, |row| row[0]);
            let named = catalog::ALL_TEXT
                .iter()
                .any(|key| key.translations()[0] == *english);
            assert!(known.is_ok() || named, "{english}");
        }
        let words = Language::Japanese.on_a_mac("Hide taskbar icon");
        assert_eq!(words, Some("Dock アイコンを非表示"));
        assert_eq!(Language::Japanese.on_a_mac("Home"), None);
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
                    found.push(text.replace("\\\"", "\"").replace("\\n", "\n"));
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
    fn the_bundled_fonts_have_every_translated_character() {
        for language in Language::CHOICES {
            let phrases = catalog::PHRASES.iter().map(|row| row[language.column()]);
            let labels = catalog::ALL_TEXT.iter().map(|key| language.text(*key));
            assert_bundled(language, labels.chain(phrases));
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
                for value in labels.chain(phrases).flat_map(str::lines) {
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
                for month in (1..=12).filter_map(|month| date.with_month(month)) {
                    let name = selected.month_name(month);
                    assert!(
                        ui.fonts_mut(|fonts| fonts.has_glyphs(&body, &name)),
                        "{name}"
                    );
                }
            });
            output.textures_delta.clear();
        }
        let reopened = Settings::open(profile.path(), &Context::default(), true);
        assert_eq!(reopened.active, Language::Spanish);
        assert!(!profile.path().join("desktop-language.json").exists());
    }

    #[test]
    fn a_text_names_the_system_of_the_app() {
        let system = if cfg!(target_os = "macos") {
            "macOS"
        } else {
            "Linux"
        };
        for _ in 0..2 {
            assert_eq!(
                for_this_system("Windows: Windows"),
                format!("{system}: {system}")
            );
        }
        // Only the name itself is replaced, so every translation has to keep it.
        for row in catalog::PHRASES
            .iter()
            .filter(|row| row[0].contains(WINDOWS))
        {
            assert!(row.iter().all(|text| text.contains(WINDOWS)), "{}", row[0]);
        }
    }

    #[test]
    fn a_time_of_day_is_written_like_in_the_language() {
        use chrono::{Local, TimeZone};
        let at = |hour| Local.with_ymd_and_hms(2027, 1, 7, hour, 5, 9).unwrap();
        // The answers of `toLocaleString` for the same times.
        for (language, moments, clock) in [
            (
                Language::English,
                ["1/7, 04:05 AM", "1/7, 4:05 PM"],
                "12:05:09 AM",
            ),
            (
                Language::TraditionalChinese,
                ["1/7 上午04:05", "1/7 下午4:05"],
                "上午12:05:09",
            ),
            (
                Language::SimplifiedChinese,
                ["1/7 04:05", "1/7 16:05"],
                "00:05:09",
            ),
            (
                Language::Korean,
                ["1. 7. 오전 04:05", "1. 7. 오후 4:05"],
                "오전 12:05:09",
            ),
            (Language::Japanese, ["1/7 04:05", "1/7 16:05"], "00:05:09"),
            (
                Language::Portuguese,
                ["07/01, 04:05", "07/01, 16:05"],
                "00:05:09",
            ),
            (Language::Spanish, ["7/1, 04:05", "7/1, 16:05"], "00:05:09"),
        ] {
            let shown = [(4, true), (16, false)];
            let shown = shown.map(|(hour, wide)| language.numeric_moment(at(hour), wide));
            assert_eq!(shown, moments);
            assert_eq!(language.clock(at(0), true, true), clock);
        }
    }
}
