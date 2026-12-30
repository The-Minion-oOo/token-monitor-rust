mod files;
mod wizard;

pub(crate) use files::read_local_file;
pub(crate) use wizard::Wizard;

use crate::{
    desktop_locale::{Language, Text},
    profile_json,
};
use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

const MAX_TOKEN_COUNT: u64 = (1 << 53) - 1;
const PROFILE_HISTORY: &str = "imported-usage.json";

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum TextSize {
    Standard,
    Larger,
    Largest,
}

impl TextSize {
    fn label(self) -> Text {
        match self {
            Self::Standard => Text::FontSizeStandard,
            Self::Larger => Text::FontSizeLarger,
            Self::Largest => Text::FontSizeLargest,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SourceSettings {
    language: Option<String>,
    text_size: Option<String>,
    zoom_factor: Option<f64>,
    #[cfg(windows)]
    detail_tokens_use_compact_units: Option<bool>,
    #[cfg(windows)]
    compact_token_units: Option<String>,
    /// Everything else. Only what a window knows is taken from it.
    #[cfg(windows)]
    #[serde(flatten)]
    rest: serde_json::Map<String, serde_json::Value>,
}

struct Preferences {
    language: Option<Language>,
    text_size: Option<TextSize>,
    zoom: Option<u8>,
    #[cfg(windows)]
    detail_tokens_use_compact_units: Option<bool>,
    #[cfg(windows)]
    compact_token_units: Option<&'static str>,
    #[cfg(windows)]
    window: crate::windows::imported::Settings,
}

impl From<SourceSettings> for Preferences {
    fn from(settings: SourceSettings) -> Self {
        let language = settings.language.as_deref().and_then(Language::choice);
        let text_size = match settings.text_size.as_deref() {
            Some("standard") => Some(TextSize::Standard),
            Some("larger") => Some(TextSize::Larger),
            Some("largest") => Some(TextSize::Largest),
            _ => None,
        };
        let zoom = settings
            .zoom_factor
            .filter(|zoom| (0.7..=1.6).contains(zoom))
            .map(|zoom| (zoom * 100.0).round() as u8);
        Self {
            language,
            text_size,
            zoom,
            #[cfg(windows)]
            detail_tokens_use_compact_units: settings.detail_tokens_use_compact_units,
            #[cfg(windows)]
            compact_token_units: match settings.compact_token_units.as_deref() {
                Some("western") => Some("western"),
                Some("localized") => Some("localized"),
                _ => None,
            },
            #[cfg(windows)]
            window: crate::windows::imported::Settings::read(&settings.rest),
        }
    }
}

impl Preferences {
    fn supported(&self) -> bool {
        #[cfg(windows)]
        if self.text_size.is_some()
            || self.detail_tokens_use_compact_units.is_some()
            || self.compact_token_units.is_some()
            || !self.window.is_empty()
        {
            return true;
        }
        self.language.is_some() || self.zoom.is_some()
    }

    fn write(&self, profile: &Path) -> io::Result<()> {
        if let Some(language) = self.language {
            profile_json::write(
                &profile.join("desktop-language.json"),
                &json!({ "language": language }),
            )?;
        }
        #[cfg(windows)]
        self.window.write(profile)?;
        #[cfg(windows)]
        if self.text_size.is_some()
            || self.window.theme.is_some()
            || self.zoom.is_some()
            || self.detail_tokens_use_compact_units.is_some()
            || self.compact_token_units.is_some()
        {
            let mut appearance = serde_json::Map::new();
            if let Some(theme) = self.window.theme {
                appearance.insert("theme".into(), json!(theme));
            }
            if let Some(size) = self.text_size {
                appearance.insert("textSize".into(), json!(size));
            }
            if let Some(zoom) = self.zoom {
                appearance.insert("zoom".into(), json!(zoom));
            }
            if let Some(enabled) = self.detail_tokens_use_compact_units {
                appearance.insert("detailTokensUseCompactUnits".into(), json!(enabled));
            }
            if let Some(units) = self.compact_token_units {
                appearance.insert("compactTokenUnits".into(), json!(units));
            }
            profile_json::write(&profile.join("appearance.json"), &appearance)?;
        }
        #[cfg(not(windows))]
        if let Some(zoom) = self.zoom {
            let file = if cfg!(target_os = "macos") {
                "appearance.json"
            } else {
                "settings.json"
            };
            profile_json::write(&profile.join(file), &json!({ "zoom": zoom }))?;
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Observation {
    tokens: u64,
    #[serde(default)]
    cost: f64,
    #[serde(default)]
    messages: u64,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Observations {
    Named(BTreeMap<String, Observation>),
    Rows(Vec<Observation>),
}

impl Observations {
    fn total(&self) -> io::Result<(u64, bool)> {
        fn sum<'a>(mut rows: impl Iterator<Item = &'a Observation>) -> Option<(u64, bool)> {
            rows.try_fold((0u64, false), |(sum, used), row| {
                let sum = sum
                    .checked_add(row.tokens)
                    .filter(|sum| *sum <= MAX_TOKEN_COUNT)?;
                Some((
                    sum,
                    used || row.tokens > 0 || row.cost > 0.0 || row.messages > 0,
                ))
            })
        }
        match self {
            Self::Named(rows) => sum(rows.values()),
            Self::Rows(rows) => sum(rows.iter()),
        }
        .ok_or_else(invalid_data)
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Day {
    date: Option<NaiveDate>,
    observations: Option<Observations>,
    #[serde(default)]
    active_time_ms: u64,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Days {
    days: BTreeMap<NaiveDate, Day>,
    live_days: BTreeMap<NaiveDate, Day>,
    since: Option<NaiveDate>,
}

impl Days {
    fn token_counts(&self, today: NaiveDate) -> io::Result<BTreeMap<NaiveDate, u64>> {
        let mut counts = BTreeMap::<NaiveDate, u64>::new();
        for (&date, day) in self.days.iter().chain(&self.live_days) {
            if day.date.is_some_and(|actual| actual != date) {
                return Err(invalid_data());
            }
            if date <= today {
                let (count, used) = day
                    .observations
                    .as_ref()
                    .map(Observations::total)
                    .transpose()?
                    .unwrap_or_default();
                if used || day.active_time_ms > 0 {
                    counts
                        .entry(date)
                        .and_modify(|total| *total = (*total).max(count))
                        .or_insert(count);
                }
            }
        }
        Ok(counts)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceArchive {
    version: u32,
    #[serde(flatten)]
    root: Days,
    #[serde(default)]
    calendars: BTreeMap<String, Days>,
    active_calendar: Option<String>,
    #[serde(default)]
    selected_calendars: BTreeMap<NaiveDate, String>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct History {
    days: BTreeMap<NaiveDate, u64>,
}

impl SourceArchive {
    fn history(&self, today: NaiveDate) -> io::Result<History> {
        if self.version != 1 {
            return Err(invalid_data());
        }
        let Some(active) = self.active_calendar.as_deref() else {
            if !self.calendars.is_empty() || !self.selected_calendars.is_empty() {
                return Err(invalid_data());
            }
            return Ok(History {
                days: self.root.token_counts(today)?,
            });
        };
        let Some(scope) = self.calendars.get(active) else {
            return Err(invalid_data());
        };
        if self
            .calendars
            .values()
            .any(|calendar| calendar.since.is_none())
            || self
                .selected_calendars
                .values()
                .any(|zone| !self.calendars.contains_key(zone))
        {
            return Err(invalid_data());
        }
        let since = scope.since.ok_or_else(invalid_data)?;
        let mut days = scope.token_counts(today)?;
        days.extend(
            self.root
                .token_counts(today)?
                .into_iter()
                .filter(|(date, _)| *date < since),
        );
        for (name, retained) in &self.calendars {
            days.extend(
                retained
                    .token_counts(today)?
                    .into_iter()
                    .filter(|(date, _)| {
                        *date < since && self.selected_calendars.get(date) == Some(name)
                    }),
            );
        }
        Ok(History { days })
    }
}

fn invalid_data() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "The Token Monitor file is not a supported archive or settings file.",
    )
}

struct FileData<T> {
    value: T,
    digest: [u8; 32],
}

fn read<T: serde::de::DeserializeOwned>(
    file: &Path,
    limit: u64,
) -> io::Result<Option<FileData<T>>> {
    let Some(bytes) = files::read(file, limit)? else {
        return Ok(None);
    };
    let value = serde_json::from_slice(&bytes).map_err(|_| invalid_data())?;
    Ok(Some(FileData {
        value,
        digest: Sha256::digest(bytes).into(),
    }))
}

#[derive(Clone)]
struct Sources {
    settings: PathBuf,
    archive: PathBuf,
}

impl Sources {
    fn open(settings: &Path, archive: &Path) -> io::Result<Self> {
        Ok(Self {
            settings: files::local(settings)?,
            archive: files::local(archive)?,
        })
    }
}

struct Preview {
    sources: Sources,
    settings_hash: Option<[u8; 32]>,
    history_hash: Option<[u8; 32]>,
    settings: Preferences,
    history: Option<History>,
}

// The console route uses the same preview and new-profile publication as Settings.
pub(crate) fn command() -> Option<io::Result<()>> {
    let mut args = std::env::args_os().skip(1);
    let importing = match args.next()?.to_str()? {
        "--preview-import" => false,
        "--import-profile" => true,
        _ => return None,
    };
    Some((|| {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Provide the settings folder, archive folder and, for import, a new profile folder.",
            )
        };
        let settings = PathBuf::from(args.next().ok_or_else(invalid)?);
        let archive = PathBuf::from(args.next().ok_or_else(invalid)?);
        let destination = importing
            .then(|| args.next().map(PathBuf::from).ok_or_else(invalid))
            .transpose()?;
        if args.next().is_some() {
            return Err(invalid());
        }
        let preview = Preview::read(
            Sources::open(&settings, &archive)?,
            Local::now().date_naive(),
        )?;
        let imported = if let Some(destination) = destination {
            preview.import(&destination)?;
            true
        } else {
            false
        };
        use std::io::Write;
        serde_json::to_writer(
            io::stdout().lock(),
            &json!({
                "imported": imported,
                "language": preview.settings.language,
                "textSize": preview.settings.text_size,
                "zoom": preview.settings.zoom,
                "days": preview.history.as_ref().map(|archive| &archive.days),
            }),
        )?;
        io::stdout().lock().write_all(b"\n")
    })())
}

impl Preview {
    fn read(sources: Sources, today: NaiveDate) -> io::Result<Self> {
        let settings =
            read::<SourceSettings>(&sources.settings.join("settings.json"), 4 * 1024 * 1024)?;
        let archive = match read::<SourceArchive>(
            &sources.archive.join("daily-history-calendars.json"),
            64 * 1024 * 1024,
        )? {
            Some(archive) => Some(archive),
            None => read::<SourceArchive>(
                &sources.archive.join("daily-history-archive.json"),
                64 * 1024 * 1024,
            )?,
        };
        if settings.is_none() && archive.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "No Token Monitor settings or daily archive was found.",
            ));
        }
        let settings_hash = settings.as_ref().map(|data| data.digest);
        let history_hash = archive.as_ref().map(|data| data.digest);
        let settings = Preferences::from(settings.map(|data| data.value).unwrap_or_default());
        let history = archive.map(|data| data.value.history(today)).transpose()?;
        if !settings.supported()
            && history
                .as_ref()
                .is_none_or(|history| history.days.is_empty())
        {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(Self {
            sources,
            settings_hash,
            history_hash,
            settings,
            history,
        })
    }

    fn import(&self, destination: &Path) -> io::Result<PathBuf> {
        let verified = Self::read(self.sources.clone(), Local::now().date_naive())?;
        if (self.settings_hash, self.history_hash)
            != (verified.settings_hash, verified.history_hash)
        {
            return Err(io::Error::other(
                "The source changed. Preview the import again.",
            ));
        }
        files::publish(
            destination,
            [&self.sources.settings, &self.sources.archive],
            |profile| {
                #[cfg(windows)]
                let root = profile.join("usage");
                #[cfg(not(windows))]
                let root = profile.to_path_buf();
                std::fs::create_dir_all(&root)?;
                self.settings.write(&root)?;
                if let Some(history) = &self.history {
                    profile_json::write(&root.join(PROFILE_HISTORY), history)?;
                }
                Ok(())
            },
        )
    }
}

pub(crate) fn launch(
    profile: &Path,
    program: Option<&Path>,
    scanner: Option<&Path>,
) -> io::Result<()> {
    let program = program
        .map(Path::to_path_buf)
        .map_or_else(std::env::current_exe, Ok)?;
    let mut child = std::process::Command::new(program);
    child.arg("--profile").arg(profile);
    if let Some(scanner) = scanner {
        child.arg("--scanner").arg(scanner);
    }
    child.spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn import_rejects_changed_source_and_recovers_after_a_fresh_preview() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        fs::create_dir(&source).unwrap();
        let file = source.join("settings.json");
        let destination = root.path().join("destination");
        fs::write(&file, r#"{"language":"es","apiKey":"canary"}"#).unwrap();
        let sources = Sources::open(&source, &source).unwrap();
        let today = Local::now().date_naive();
        let first = Preview::read(sources.clone(), today).unwrap();
        fs::write(&file, r#"{"language":"pt-BR","apiKey":"canary"}"#).unwrap();
        assert!(first.import(&destination).is_err());
        assert!(!destination.exists());
        let next = Preview::read(sources, today).unwrap();
        next.import(&destination).unwrap();
        let data = if cfg!(windows) {
            destination.join("usage")
        } else {
            destination.clone()
        };
        let language = fs::read_to_string(data.join("desktop-language.json")).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&language).unwrap(),
            json!({"language":"pt-BR"})
        );
        assert!(next.import(&destination).is_err());
    }

    #[test]
    fn a_failed_stage_does_not_publish_a_partial_profile() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        fs::create_dir(&source).unwrap();
        let source = files::local(&source).unwrap();
        let destination = root.path().join("new");
        let result = files::publish(&destination, [&source, &source], |pending| {
            fs::write(pending.join("partial.json"), "{}")?;
            Err(io::Error::other("fixture write failed"))
        });
        assert!(result.is_err());
        assert!(!destination.exists());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
}
