//! Read the user's Tokscale inputs and prepare a separate configuration for the app's scanner.

use super::wsl::RunningDistributions;
use crate::profile_json;
use crate::scanner_report::{ScannerClient, Tool};
use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub(crate) const PER_TOOL: usize = 16;
pub(crate) const TOTAL: usize = 64;
const SETTINGS_BYTES: u64 = 1024 * 1024;
const PRICE_BYTES: u64 = 16 * 1024 * 1024;
const SETTINGS: &str = "settings.json";
const LAST_FOLDERS: &str = "external-folders.json";
const MISSING_GRACE: Duration = Duration::from_secs(2);
const PRICES: &str = "custom-pricing.json";
const LOCAL_PRICES: &str = "custom-pricing.local.json";

#[derive(Default)]
pub(crate) struct Inputs {
    source: Option<PathBuf>,
    prepare: Mutex<()>,
    settings_missing_since: Mutex<Option<Instant>>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScannerSettings {
    #[serde(default)]
    extra_scan_paths: BTreeMap<String, Vec<PathBuf>>,
}

/// Tokscale applies case-insensitive pricing keys in file order.
#[derive(Default)]
struct Prices(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for Prices {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Ordered;
        impl<'de> Visitor<'de> for Ordered {
            type Value = Prices;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a map of Tokscale model prices")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some(pair) = map.next_entry()? {
                    entries.push(pair);
                }
                Ok(Prices(entries))
            }
        }
        deserializer.deserialize_map(Ordered)
    }
}

impl Serialize for Prices {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

#[derive(Default, Deserialize, Serialize)]
struct PriceFile {
    #[serde(default)]
    models: Prices,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    provider_overrides: Vec<Value>,
}

pub(crate) fn supports_folders(tool: Tool) -> bool {
    tool != Tool::Goose
}

fn read_bytes(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.len() > limit {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    Ok(Some(bytes))
}

fn read<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> io::Result<Option<T>> {
    read_bytes(path, limit)?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(io::Error::from))
        .transpose()
}

pub(super) type PriceStamp = Option<(std::time::SystemTime, u64)>;

impl Inputs {
    /// Only share live reads when we can account for the scanner's inputs. External settings can
    /// add folders outside the worker's watches. The user's external prices may change separately.
    pub(super) fn reuse_stamp(&self, cache: &Path) -> Option<PriceStamp> {
        let Some(source) = &self.source else {
            return Some(None);
        };
        if super::wsl::distribution_name(source).is_some() {
            return None;
        }
        for path in [source.join(SETTINGS), cache.join(LAST_FOLDERS)] {
            match fs::metadata(path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                _ => return None,
            }
        }
        match fs::metadata(source.join(PRICES)) {
            Ok(metadata) => Some(Some((metadata.modified().ok()?, metadata.len()))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(None),
            Err(_) => None,
        }
    }

    pub(crate) fn new(source: PathBuf) -> Self {
        Self {
            source: Some(source),
            ..Self::default()
        }
    }

    fn external(&self, cache: &Path, running: &RunningDistributions) -> Option<&Path> {
        self.source
            .as_deref()
            .filter(|source| running.reaches(source) && !same_folder(source, cache))
    }

    pub(super) fn folders(
        &self,
        cache: &Path,
        configured: &BTreeMap<Tool, Vec<PathBuf>>,
        defaults: &[(Tool, PathBuf)],
        running: &RunningDistributions,
    ) -> BTreeMap<Tool, Vec<PathBuf>> {
        let mut roots = configured.clone();
        for (tool, paths) in self.user_folders(cache, running) {
            roots.entry(tool).or_default().extend(paths);
        }
        bounded(roots, defaults, running)
    }

    pub(super) fn user_folders(
        &self,
        cache: &Path,
        running: &RunningDistributions,
    ) -> BTreeMap<Tool, Vec<PathBuf>> {
        #[derive(Default, Deserialize)]
        struct Settings {
            #[serde(default)]
            scanner: ScannerSettings,
        }
        let Some(source) = &self.source else {
            return BTreeMap::new();
        };
        if same_folder(source, cache) {
            return BTreeMap::new();
        }
        #[derive(Deserialize, Serialize)]
        struct LastFolders {
            source: PathBuf,
            paths: BTreeMap<Tool, Vec<PathBuf>>,
        }
        let path = cache.join(LAST_FOLDERS);
        let known = || {
            read::<LastFolders>(&path, SETTINGS_BYTES)
                .ok()
                .flatten()
                .filter(|saved| saved.source == *source)
                .map_or_else(BTreeMap::new, |saved| saved.paths)
        };
        let mut missing = self
            .settings_missing_since
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let readout = self
            .external(cache, running)
            .map(|source| read::<Settings>(&source.join(SETTINGS), SETTINGS_BYTES));
        let settings = match readout {
            Some(Ok(Some(settings))) => {
                *missing = None;
                settings
            }
            Some(Ok(None)) if source.is_dir() => {
                let first = missing.get_or_insert_with(Instant::now);
                if first.elapsed() < MISSING_GRACE {
                    return known();
                }
                Settings::default()
            }
            _ => {
                *missing = None;
                return known();
            }
        };
        let mut roots = BTreeMap::<_, Vec<_>>::new();
        for (name, paths) in settings.scanner.extra_scan_paths {
            let id = serde::de::value::StrDeserializer::<serde::de::value::Error>::new(&name);
            if let Ok(client) = ScannerClient::deserialize(id)
                && supports_folders(client.tool)
            {
                roots.entry(client.tool).or_default().extend(
                    paths.into_iter().take(TOTAL * 2).filter(|path| {
                        path.is_absolute()
                            && path.to_str().is_some_and(|text| {
                                text.len() <= 4096 && !text.contains(['\0', '\r', '\n'])
                            })
                    }),
                );
            }
        }
        roots.retain(|_, paths| !paths.is_empty());
        if (!roots.is_empty() || path.is_file())
            && let Ok(bytes) = serde_json::to_vec(&LastFolders {
                source: source.clone(),
                paths: roots.clone(),
            })
        {
            let _ = write_changed(&path, bytes, SETTINGS_BYTES);
        }
        roots
    }

    pub(super) fn prepare(
        &self,
        cache: &Path,
        extras: &BTreeMap<Tool, Vec<PathBuf>>,
        running: &RunningDistributions,
    ) -> io::Result<()> {
        if self
            .source
            .as_ref()
            .is_some_and(|source| same_folder(source, cache))
        {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        let _guard = self
            .prepare
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let source = self.external(cache, running);
        let settings = cache.join(SETTINGS);
        let paths: BTreeMap<_, _> = extras
            .iter()
            .map(|(&tool, paths)| {
                // Kilo's command line has one database, and its extension takes more folders.
                let own = tool.scanner_id();
                (if tool == Tool::Kilo { "kilocode" } else { own }, paths)
            })
            .collect();
        if !paths.is_empty() || settings.is_file() {
            let mut value = read::<Value>(&settings, SETTINGS_BYTES)?.unwrap_or_else(|| json!({}));
            if !value.is_object() || !value["scanner"].is_null() && !value["scanner"].is_object() {
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            }
            value["scanner"]["extraScanPaths"] = json!(paths);
            write_changed(&settings, serde_json::to_vec(&value)?, SETTINGS_BYTES)?;
        }
        let external_file = source.map(|path| path.join(PRICES));
        let external = external_file
            .as_deref()
            .and_then(|file| read::<PriceFile>(file, PRICE_BYTES).ok().flatten());
        if external.is_some() || cache.join(LOCAL_PRICES).is_file() {
            let local = managed_prices(cache)?;
            let own = read::<PriceFile>(&local, PRICE_BYTES)?;
            if own.is_none() {
                write_changed(&local, b"{}".to_vec(), PRICE_BYTES)?;
            }
            let value = merge_prices(external.unwrap_or_default(), own);
            write_changed(
                &cache.join(PRICES),
                serde_json::to_vec(&value)?,
                PRICE_BYTES,
            )?;
        }
        Ok(())
    }
}

fn bounded(
    mut roots: BTreeMap<Tool, Vec<PathBuf>>,
    defaults: &[(Tool, PathBuf)],
    running: &RunningDistributions,
) -> BTreeMap<Tool, Vec<PathBuf>> {
    let mut remaining = TOTAL;
    roots.retain(|&tool, paths| {
        if !supports_folders(tool) || remaining == 0 {
            return false;
        }
        let covered: Vec<_> = defaults
            .iter()
            .filter(|(owner, _)| *owner == tool)
            .filter_map(|(_, path)| path_key(path, running).map(|(key, _)| key))
            .collect();
        let mut distinct: BTreeMap<_, _> = std::mem::take(paths)
            .into_iter()
            .take(TOTAL * 2)
            .filter_map(|path| path_key(&path, running))
            .filter(|(key, _)| !covered.iter().any(|seen| key.starts_with(seen)))
            .collect();
        let keys: Vec<_> = distinct.keys().cloned().collect();
        distinct.retain(|key, _| {
            !key.ancestors().skip(1).any(|parent| {
                keys.binary_search_by(|candidate| candidate.as_path().cmp(parent))
                    .is_ok()
            })
        });
        paths.extend(distinct.into_values().take(remaining.min(PER_TOOL)));
        remaining -= paths.len();
        !paths.is_empty()
    });
    roots
}

fn path_key(path: &Path, running: &RunningDistributions) -> Option<(PathBuf, PathBuf)> {
    let text = path.to_str()?;
    if !path.is_absolute()
        || text.len() > 4096
        || text.contains(['\0', '\r', '\n'])
        || !running.reaches(path)
    {
        return None;
    }
    let path = std::path::absolute(path).ok()?;
    // Keep the declared path stable when its drive is away. Resolve links only for deduplication.
    let resolved = if path.to_str()?.starts_with(r"\\") {
        path.clone()
    } else {
        path.canonicalize().unwrap_or_else(|_| path.clone())
    };
    let key = if cfg!(windows) {
        let text = resolved.to_str()?;
        if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
            PathBuf::from(format!(r"\\{}", unc.to_lowercase()))
        } else {
            PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text).to_lowercase())
        }
    } else {
        resolved
    };
    Some((key, path))
}

fn plain_windows_path(path: &Path) -> std::borrow::Cow<'_, Path> {
    use std::borrow::Cow;
    use std::path::{Component, Prefix};

    match (path.components().next(), path.to_str()) {
        (Some(Component::Prefix(prefix)), Some(text)) => match prefix.kind() {
            Prefix::VerbatimDisk(_) => Cow::Borrowed(Path::new(&text[4..])),
            Prefix::VerbatimUNC(_, _) => Cow::Owned(PathBuf::from(format!(r"\\{}", &text[8..]))),
            _ => Cow::Borrowed(path),
        },
        _ => Cow::Borrowed(path),
    }
}

fn same_folder(first: &Path, second: &Path) -> bool {
    let (plain_first, plain_second) = (plain_windows_path(first), plain_windows_path(second));
    let (first, second) = (plain_first.as_ref(), plain_second.as_ref());

    if first == second
        || cfg!(windows) && first.as_os_str().eq_ignore_ascii_case(second.as_os_str())
    {
        return true;
    }
    // Do not resolve a link using a network path. An exact UNC spelling above needs no access.
    let local = |path: &Path| !cfg!(windows) || !path.to_string_lossy().starts_with(r"\\");
    local(first)
        && local(second)
        && first
            .canonicalize()
            .ok()
            .zip(second.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
}

pub(crate) fn isolated_cache(cache: PathBuf, source: &Path) -> io::Result<PathBuf> {
    if !same_folder(&cache, source) {
        return Ok(cache);
    }
    let separate = cache.with_file_name("tokscale-managed");
    if same_folder(&separate, source) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The app’s scanner cache and your Tokscale config name the same folder.",
        ));
    }
    Ok(separate)
}

/// Move no data. The original app cache is a compatibility input on first use.
pub(crate) fn managed_prices(cache: &Path) -> io::Result<PathBuf> {
    let local = cache.join(LOCAL_PRICES);
    if !local.try_exists()?
        && let Some(bytes) = read_bytes(&cache.join(PRICES), PRICE_BYTES)?
    {
        serde_json::from_slice::<Map<String, Value>>(&bytes)?;
        write_changed(&local, bytes, PRICE_BYTES)?;
    }
    Ok(local)
}

fn merge_prices(mut external: PriceFile, local: Option<PriceFile>) -> PriceFile {
    if let Some(local) = local {
        let local_keys: BTreeSet<_> = local
            .models
            .0
            .iter()
            .map(|(key, _)| key.to_ascii_lowercase())
            .collect();
        external
            .models
            .0
            .retain(|(key, _)| !local_keys.contains(&key.to_ascii_lowercase()));
        external.models.0.extend(local.models.0);
        if !local.provider_overrides.is_empty() {
            external.provider_overrides = local.provider_overrides;
        }
    }
    external
}

fn write_changed(path: &Path, bytes: Vec<u8>, limit: u64) -> io::Result<()> {
    if read_bytes(path, limit)
        .ok()
        .flatten()
        .is_some_and(|old| old == bytes)
    {
        return Ok(());
    }
    profile_json::write_bytes(path, bytes, limit)
}

#[cfg(test)]
mod tests {
    #[test]
    fn external_scanner_settings_disable_report_reuse() {
        let root = tempfile::tempdir().unwrap();
        let inputs = super::Inputs::new(root.path().to_owned());
        assert_eq!(inputs.reuse_stamp(root.path()), Some(None));
        let prices = root.path().join(super::PRICES);
        std::fs::write(&prices, "{}").unwrap();
        let old = inputs.reuse_stamp(root.path()).unwrap().unwrap();
        std::fs::write(&prices, "{\"models\":{}}").unwrap();
        assert_ne!(inputs.reuse_stamp(root.path()), Some(Some(old)));
        std::fs::write(root.path().join(super::LAST_FOLDERS), "{}").unwrap();
        assert_eq!(inputs.reuse_stamp(root.path()), None);
        std::fs::remove_file(root.path().join(super::LAST_FOLDERS)).unwrap();
        std::fs::write(root.path().join(super::SETTINGS), "{}").unwrap();
        assert_eq!(inputs.reuse_stamp(root.path()), None);
    }

    use super::*;

    #[test]
    fn reads_user_files_without_changing_them_and_keeps_app_rates_separate() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("user-tokscale");
        let cache = root.path().join("app-tokscale");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&cache).unwrap();
        let folder = root.path().join("extra,claude");
        fs::create_dir(&folder).unwrap();
        let user_settings = json!({
            "signIn": "unrelated generated property",
            "scanner": {"extraScanPaths": {"claude": [&folder, &folder], "goose": [&folder]}}
        });
        fs::write(source.join(SETTINGS), user_settings.to_string()).unwrap();
        let external = br#"{"models":{"ZETA":{"input_cost_per_million_tokens":3},"zeta":{"input_cost_per_million_tokens":7},"GPT-A":{"input_cost_per_million_tokens":11}}}"#;
        fs::write(source.join(PRICES), external).unwrap();
        let saved = br#"{"models":{"gpt-a":{"input_cost_per_million_tokens":19}}}"#;
        fs::write(cache.join(PRICES), saved).unwrap();

        let inputs = Inputs::new(source.clone());
        let running = RunningDistributions::default();
        let files = inputs.folders(&cache, &BTreeMap::new(), &[], &running);
        assert_eq!(files.len(), 1);
        assert_eq!(files[&Tool::Claude].len(), 1);
        assert_eq!(
            files[&Tool::Claude][0].canonicalize().unwrap(),
            folder.canonicalize().unwrap()
        );
        inputs.prepare(&cache, &files, &running).unwrap();

        assert_eq!(
            fs::read_to_string(source.join(SETTINGS)).unwrap(),
            user_settings.to_string()
        );
        assert_eq!(fs::read(source.join(PRICES)).unwrap(), external);
        assert_eq!(fs::read(cache.join(LOCAL_PRICES)).unwrap(), saved);
        let effective: PriceFile = read(&cache.join(PRICES), PRICE_BYTES).unwrap().unwrap();
        let names: Vec<_> = effective
            .models
            .0
            .iter()
            .map(|(key, _)| key.as_str())
            .collect();
        assert_eq!(names, ["ZETA", "zeta", "gpt-a"]);
        let scanner: Value = read(&cache.join(SETTINGS), SETTINGS_BYTES)
            .unwrap()
            .unwrap();
        assert_eq!(
            scanner["scanner"]["extraScanPaths"]["claude"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(scanner.get("signIn").is_none());
    }

    #[test]
    fn removing_an_external_price_drops_only_the_effective_copy() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("user-tokscale");
        let cache = root.path().join("app-tokscale");
        fs::create_dir(&source).unwrap();
        let incoming = source.join(PRICES);
        fs::write(
            &incoming,
            br#"{"models":{"example":{"input_cost_per_million_tokens":5}}}"#,
        )
        .unwrap();
        let inputs = Inputs::new(source);
        let none = BTreeMap::new();
        let running = RunningDistributions::default();
        inputs.prepare(&cache, &none, &running).unwrap();

        let found: PriceFile = read(&cache.join(PRICES), PRICE_BYTES).unwrap().unwrap();
        assert_eq!(found.models.0.len(), 1);
        fs::remove_file(incoming).unwrap();
        inputs.prepare(&cache, &none, &running).unwrap();
        let found: PriceFile = read(&cache.join(PRICES), PRICE_BYTES).unwrap().unwrap();
        assert!(found.models.0.is_empty());
    }

    #[test]
    fn paths_are_deduplicated_before_both_limits_are_applied() {
        let root = tempfile::tempdir().unwrap();
        let running = RunningDistributions::default();
        let folder = root.path().join("parent");
        fs::create_dir_all(folder.join("child")).unwrap();
        let candidates = [(
            Tool::Codex,
            vec![folder.join("child"), folder.clone(), folder],
        )]
        .into();
        assert_eq!(bounded(candidates, &[], &running)[&Tool::Codex].len(), 1);

        let candidates = [
            Tool::Codex,
            Tool::Claude,
            Tool::OpenCode,
            Tool::Mcode,
            Tool::Gemini,
        ]
        .into_iter()
        .map(|tool| {
            let folders = (0..20)
                .map(|i| root.path().join(format!("{tool:?}-{i}")))
                .collect();
            (tool, folders)
        })
        .collect();
        let bounded = bounded(candidates, &[], &running);
        assert_eq!(bounded.values().map(Vec::len).sum::<usize>(), TOTAL);
        assert!(bounded.values().all(|paths| paths.len() <= PER_TOOL));
    }
}

#[cfg(test)]
mod failure_tests {
    use super::*;

    #[test]
    fn corrupted_external_settings_keep_the_last_folders_even_after_reopening() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("user-tokscale");
        let cache = root.path().join("app-tokscale");
        let logs = root.path().join("logs");
        fs::create_dir_all(&source).unwrap();
        let settings = source.join(SETTINGS);
        fs::write(
            &settings,
            json!({"scanner":{"extraScanPaths":{"codex":[&logs]}}}).to_string(),
        )
        .unwrap();
        let running = RunningDistributions::default();
        let inputs = Inputs::new(source.clone());
        assert_eq!(
            inputs.user_folders(&cache, &running)[&Tool::Codex].as_slice(),
            std::slice::from_ref(&logs)
        );

        fs::write(&settings, b"{").unwrap();
        let reopened = Inputs::new(source);
        assert_eq!(
            reopened.user_folders(&cache, &running)[&Tool::Codex],
            [logs]
        );
        fs::write(settings, b"{}").unwrap();
        assert!(reopened.user_folders(&cache, &running).is_empty());
    }

    #[test]
    fn a_user_config_at_the_app_cache_is_never_written_through() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("tokscale");
        fs::create_dir_all(&source).unwrap();
        let settings = source.join(SETTINGS);
        let before = br#"{"scanner":{"extraScanPaths":{"codex":["D:/my-generated-logs"]}}}"#;
        fs::write(&settings, before).unwrap();

        let inputs = Inputs::new(source.clone());
        let result = inputs.prepare(&source, &BTreeMap::new(), &RunningDistributions::default());
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            isolated_cache(source.clone(), &source).unwrap(),
            root.path().join("tokscale-managed")
        );

        #[cfg(windows)]
        {
            let full = source.canonicalize().unwrap();
            assert!(same_folder(&full, &source));
            assert!(same_folder(
                Path::new(r"\\?\UNC\server\share\tokscale"),
                Path::new(r"\\SERVER\SHARE\Tokscale")
            ));
            assert_eq!(
                isolated_cache(source.clone(), &full).unwrap(),
                root.path().join("tokscale-managed")
            );
            let result = Inputs::new(full).prepare(
                &source,
                &BTreeMap::new(),
                &RunningDistributions::default(),
            );
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        }
        assert_eq!(fs::read(settings).unwrap(), before);
    }
}
