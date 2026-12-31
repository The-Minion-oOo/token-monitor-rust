//! Read the portable fields in a format 2 plugin package.

use crate::js_json::{self, KeyOrder};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use base64::read::DecoderReader;
use serde::de::{self, IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{self, Read};

const PACKAGE_LIMIT: u64 = 64 * 1024 * 1024;
const MANIFEST_LIMIT: usize = 256 * 1024;
const MANIFEST_INPUT_LIMIT: usize = 4 * MANIFEST_LIMIT;
const FILE_LIMIT: usize = 4096;
/// The reviewed Quota alerts packages, oldest first. Their backend files are identical.
pub const QUOTA_ALERTS: [Reviewed; 2] = [
    Reviewed {
        version: "0.1.0",
        digest: "0f53ffeea052b42905a90bef482782c2afe3d23ae858ff1c90ab5016ecac8fe5",
    },
    Reviewed {
        version: "0.1.1",
        digest: "2d091f5d37c79dccafa1b16c22dba7125a8ccba2dbf3a42c1874a7d781add836",
    },
];

/// The reviewed Model Intelligence packages, oldest first.
pub const MODEL_INTELLIGENCE: [Reviewed; 1] = [Reviewed {
    version: "0.1.0",
    digest: "91889217db1b892324907215a8d35c171d5ca58c8832f9bd0fb133800352aa08",
}];

/// The reviewed OpenAI API Credits packages, oldest first.
pub const OPENAI_CREDITS: [Reviewed; 2] = [
    Reviewed {
        version: "0.1.0",
        digest: "603b436f91310a129e620d26b9ceab656c1821021a52672bb864d5003acd56be",
    },
    Reviewed {
        version: "0.1.1",
        digest: "60bd3e1344991421a5f91afb0ba96d9f524bc9aa29c47b7e65fc28637e0ee699",
    },
];

/// A package revision whose behavior the app draws natively.
pub struct Reviewed {
    pub version: &'static str,
    pub digest: &'static str,
}

struct PackageSlices<'a> {
    manifest: &'a [u8],
    files: &'a [u8],
}

fn trim_json_space(mut bytes: &[u8]) -> &[u8] {
    while bytes
        .first()
        .is_some_and(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
    {
        bytes = &bytes[1..];
    }
    bytes
}

fn next_json<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> io::Result<(T, usize)> {
    let mut values = serde_json::Deserializer::from_slice(bytes).into_iter::<T>();
    let value = values
        .next()
        .and_then(Result::ok)
        .ok_or_else(|| invalid("The plugin package must contain format 2 JSON."))?;
    Ok((value, values.byte_offset()))
}

fn package_fields(bytes: &[u8]) -> io::Result<PackageSlices<'_>> {
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    let mut rest = trim_json_space(bytes)
        .strip_prefix(b"{")
        .ok_or_else(|| invalid("The plugin package must be a JSON object."))?;
    let (mut format, mut manifest, mut files) = (None, None, None);
    loop {
        let (field, consumed) = next_json::<String>(rest)?;
        rest = trim_json_space(&rest[consumed..])
            .strip_prefix(b":")
            .ok_or_else(|| invalid("The plugin package has an invalid field."))?;
        rest = trim_json_space(rest);
        let slot = match field.as_str() {
            "format" => &mut format,
            "manifest" => &mut manifest,
            "files" => &mut files,
            _ => return Err(invalid("The plugin package has an unknown field.")),
        };
        if slot.is_some() {
            return Err(invalid("The plugin package repeats a field."));
        }
        // Scan the envelope without allocating a tree for an oversized manifest or file map.
        let input = if field == "manifest" && rest.len() > MANIFEST_INPUT_LIMIT {
            &rest[..MANIFEST_INPUT_LIMIT]
        } else {
            rest
        };
        let (_, consumed) = next_json::<IgnoredAny>(input).map_err(|error| {
            if input.len() != rest.len() {
                invalid("The plugin manifest exceeds its input limit or is malformed.")
            } else {
                error
            }
        })?;
        *slot = Some(&rest[..consumed]);
        rest = trim_json_space(&rest[consumed..]);
        if let Some(end) = rest.strip_prefix(b"}") {
            if !trim_json_space(end).is_empty() {
                return Err(invalid("The plugin package has trailing data."));
            }
            break;
        }
        rest = rest
            .strip_prefix(b",")
            .ok_or_else(|| invalid("The plugin package has an invalid field separator."))?;
    }
    if format.and_then(|value| serde_json::from_slice::<f64>(value).ok()) != Some(2.0) {
        return Err(invalid("The plugin package format is unsupported."));
    }
    Ok(PackageSlices {
        manifest: manifest
            .filter(|value| value.starts_with(b"{"))
            .ok_or_else(|| invalid("The plugin manifest must be a JSON object."))?,
        files: files.ok_or_else(|| invalid("The plugin package has no files object."))?,
    })
}

struct Files(BTreeMap<String, String>);

impl<'de> Deserialize<'de> for Files {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FileMap;

        impl<'de> Visitor<'de> for FileMap {
            type Value = Files;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a bounded package file map")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut files = BTreeMap::new();
                while let Some(name) = map.next_key::<String>()? {
                    if files.len() == FILE_LIMIT
                        || !portable_path(&name)
                        || files.contains_key(&name)
                    {
                        return Err(de::Error::custom(
                            "invalid, duplicate or excessive package files",
                        ));
                    }
                    files.insert(name, map.next_value()?);
                }
                Ok(Files(files))
            }
        }

        deserializer.deserialize_map(FileMap)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    tm_api: f64,
    id: String,
    version: String,
    name: Localized,
    #[serde(default)]
    description: Value,
    #[serde(default)]
    author: Value,
    #[cfg(desktop)]
    #[serde(default)]
    identity_icon: Value,
    ui: Option<String>,
    backend: Option<String>,
    #[serde(default)]
    css: Vec<String>,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    views: Vec<View>,
    #[serde(default)]
    settings: Option<Value>,
    #[serde(default)]
    background: bool,
    #[serde(default)]
    defaults: Defaults,
    #[serde(default)]
    engines: Engines,
    #[serde(default)]
    skins: Vec<Value>,
    #[serde(default)]
    limits: Vec<Value>,
}

#[derive(Deserialize, Default)]
struct Defaults {
    #[serde(default)]
    background: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Engines {
    token_monitor: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Localized {
    Text(String),
    Map(BTreeMap<String, String>),
}

impl Localized {
    fn english(&self, limit: usize) -> Option<String> {
        let label = |value: &String| {
            let clean: String = value.trim().chars().filter(|ch| {
                !ch.is_control()
                    && !matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            }).take(limit).collect();
            (!clean.is_empty()).then_some(clean)
        };
        match self {
            Self::Text(value) => label(value),
            Self::Map(values) => values
                .get("en")
                .into_iter()
                .chain(values.values())
                .find_map(label),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct View {
    id: String,
    title: Option<Localized>,
    #[serde(default)]
    surfaces: Vec<Surface>,
    #[serde(default)]
    default_surfaces: Vec<Surface>,
    #[serde(default)]
    targets: Vec<String>,
    #[serde(default)]
    mode: ViewMode,
    selector: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Surface {
    Home,
    Page,
    Notch,
    EdgeDock,
    Tray,
    Settings,
    Dashboard,
    DashboardPage,
}

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ViewMode {
    #[default]
    Append,
    Replace,
    Decorate,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ViewReport {
    id: String,
    pub(crate) title: String,
    pub(crate) surfaces: Vec<Surface>,
    default_surfaces: Vec<Surface>,
    pub(crate) targets: Vec<String>,
    pub(crate) mode: ViewMode,
    has_selector: bool,
}

#[derive(Deserialize, Serialize)]
struct InternalSettings {
    version: u32,
    fields: Vec<Setting>,
}

#[derive(Deserialize, Serialize)]
struct Setting {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    default: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    min: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max: Option<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub(crate) id: String,
    pub(crate) version: String,
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) author: String,
    /// The picture of the plugin as a data URL.
    #[cfg(desktop)]
    #[serde(skip)]
    pub(crate) icon: Option<String>,
    tm_api: u8,
    ui: Option<String>,
    backend: Option<String>,
    css: Vec<String>,
    pub(crate) files: usize,
    pub(crate) views: Vec<ViewReport>,
    background_capable: bool,
    background_default: bool,
    pub(crate) host_settings: bool,
    quota_alert_settings: Option<InternalSettings>,
    /// The text with the model scores of Model Intelligence.
    #[cfg(desktop)]
    #[serde(skip)]
    pub(crate) model_scores: Option<String>,
    pub(crate) limits_modules: usize,
    skins: usize,
    required_javis_version: Option<String>,
    sha256: String,
    pub(crate) content_digest: String,
}

/// A text that is only shown. One of another kind is left out.
fn shown(value: Value, limit: usize) -> String {
    let text = serde_json::from_value::<Localized>(value).ok();
    text.and_then(|text| text.english(limit))
        .unwrap_or_default()
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn safe_id(value: &str, max: usize, plugin: bool) -> bool {
    let length = value.len();
    (if plugin { 2 } else { 1 }..=max).contains(&length)
        && value
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_lowercase() || plugin && byte.is_ascii_digit())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn portable_path(path: &str) -> bool {
    path.len() <= 240
        && path.split('/').all(|part| {
            let device = part
                .split('.')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            !part.is_empty()
                && !part.ends_with('.')
                && part.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'@' | b'.' | b'-')
                })
                && !matches!(device.as_str(), "con" | "prn" | "aux" | "nul")
                && !matches!(
                    device.as_bytes(),
                    [b'c', b'o', b'm', b'1'..=b'9'] | [b'l', b'p', b't', b'1'..=b'9']
                )
        })
}

fn check_files(manifest: &Manifest, files: &BTreeMap<String, String>) -> io::Result<()> {
    if manifest.files.len() > FILE_LIMIT || manifest.files.len() != files.len() {
        return Err(invalid("Package file list does not match its manifest."));
    }
    let mut paths = BTreeSet::from(["manifest.json".to_owned()]);
    for name in &manifest.files {
        if !portable_path(name)
            || !files.contains_key(name)
            || !paths.insert(name.to_ascii_lowercase())
        {
            return Err(invalid("The package has a missing or invalid file path."));
        }
    }
    for path in &paths {
        if path
            .match_indices('/')
            .any(|(index, _)| paths.contains(&path[..index]))
        {
            return Err(invalid("Package file paths conflict."));
        }
    }
    for entry in [&manifest.ui, &manifest.backend].into_iter().flatten() {
        if !files.contains_key(entry)
            || !entry
                .rsplit_once('.')
                .is_some_and(|(_, ext)| matches!(ext, "js" | "mjs" | "cjs"))
        {
            return Err(invalid(
                "A declared entry point is missing or is not JavaScript.",
            ));
        }
    }
    if manifest
        .css
        .iter()
        .any(|entry| !entry.ends_with(".css") || !files.contains_key(entry))
    {
        return Err(invalid("A declared stylesheet is missing or invalid."));
    }
    for encoded in files.values() {
        let mut source = DecoderReader::new(encoded.as_bytes(), &STANDARD);
        io::copy(&mut source, &mut io::sink())
            .map_err(|_| invalid("A packaged file has invalid base64."))?;
    }
    Ok(())
}

fn target_valid(target: &str) -> bool {
    target.len() <= 120
        && target
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
        && target
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
}

fn view_reports(views: Vec<View>, name: &str, has_ui: bool) -> io::Result<Vec<ViewReport>> {
    let mut ids = BTreeSet::new();
    let mut replacements = BTreeSet::new();
    let mut reports = Vec::with_capacity(views.len());
    for mut view in views {
        let mut known_surfaces = BTreeSet::new();
        view.surfaces
            .retain(|surface| known_surfaces.insert(*surface));
        let mut known_targets = BTreeSet::new();
        view.targets
            .retain(|target| known_targets.insert(target.clone()));
        let preferred = view
            .default_surfaces
            .iter()
            .copied()
            .collect::<BTreeSet<_>>();
        if !has_ui
            || !safe_id(&view.id, 32, false)
            || !ids.insert(view.id.clone())
            || (view.targets.is_empty() && view.surfaces.is_empty())
            || preferred.len() != view.default_surfaces.len()
            || !preferred.is_subset(&known_surfaces)
            || preferred.contains(&Surface::Settings)
            || view.targets.iter().any(|target| !target_valid(target))
            || view.selector.as_ref().is_some_and(|selector| {
                view.targets.is_empty()
                    || selector.trim().is_empty()
                    || selector.chars().count() > 500
            })
        {
            return Err(invalid("The manifest has an invalid view or placement."));
        }
        if view.mode == ViewMode::Replace
            && view.targets.iter().any(|target| {
                target == "main.navigation.content" || !replacements.insert(target.clone())
            })
        {
            return Err(invalid("Package views declare a conflicting replacement."));
        }
        reports.push(ViewReport {
            id: view.id,
            title: view
                .title
                .and_then(|title| title.english(80))
                .unwrap_or_else(|| name.into()),
            surfaces: view.surfaces,
            default_surfaces: view.default_surfaces,
            targets: view.targets,
            mode: view.mode,
            has_selector: view.selector.is_some(),
        });
    }
    Ok(reports)
}

fn quota_alert_settings(
    manifest: &Manifest,
    files: &BTreeMap<String, String>,
) -> Option<InternalSettings> {
    if manifest.id != "quota-alerts" {
        return None;
    }
    let bytes = files
        .get("settings-schema.json")
        .filter(|encoded| encoded.len() <= MANIFEST_LIMIT)?;
    let schema: Value = serde_json::from_slice(&STANDARD.decode(bytes).ok()?).ok()?;
    if !schema.is_object() || !schema["fields"].as_array()?.iter().all(Value::is_object) {
        return None;
    }
    let values: InternalSettings = serde_json::from_value(schema).ok()?;
    let mut ids = BTreeSet::new();
    (values.version == 1
        && values.fields.len() == 3
        && values.fields.iter().all(|field| {
            ids.insert(&field.id)
                && match field.id.as_str() {
                    "lowQuota" | "recovery" => {
                        field.kind == "boolean" && field.default.is_boolean()
                    }
                    "threshold" => {
                        field.kind == "number"
                            && field.min == Some(1)
                            && field.max == Some(99)
                            && field
                                .default
                                .as_u64()
                                .is_some_and(|value| (1..=99).contains(&value))
                    }
                    _ => false,
                }
        }))
    .then_some(values)
}

/// The scores are data in a script, which is read and never run.
#[cfg(desktop)]
fn model_scores(id: &str, files: &BTreeMap<String, String>) -> Option<String> {
    let encoded = files
        .get("snapshot.mjs")
        .filter(|encoded| id == "model-intelligence" && encoded.len() <= MANIFEST_LIMIT)?;
    String::from_utf8(STANDARD.decode(encoded).ok()?).ok()
}

fn content_digest(manifest: &str, files: &BTreeMap<String, String>) -> String {
    let mut hash = Sha256::new();
    hash.update(b"[\"tmplugin-content-v2\",");
    hash.update(manifest);
    hash.update(b",[");
    for (index, (name, data)) in files.iter().enumerate() {
        if index != 0 {
            hash.update(b",");
        }
        // Checked portable file names and canonical base64 are already safe JSON strings.
        hash.update(b"[\"");
        hash.update(name);
        hash.update(b"\",\"");
        hash.update(data);
        hash.update(b"\"]");
    }
    hash.update(b"]]");
    format!("{:x}", hash.finalize())
}

/// Inspect package metadata and content hashes without extracting or loading any package file.
pub fn inspect(input: impl Read) -> io::Result<Report> {
    let mut bytes = Vec::new();
    input.take(PACKAGE_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > PACKAGE_LIMIT {
        return Err(invalid("The plugin package exceeds 64 MiB."));
    }
    let sha256 = format!("{:x}", Sha256::digest(&bytes));
    let package = package_fields(&bytes)?;
    let raw: Value = serde_json::from_slice(package.manifest)
        .map_err(|_| invalid("The plugin manifest is invalid."))?;
    let Files(files) = serde_json::from_slice(package.files)
        .map_err(|_| invalid("The plugin has an invalid or excessive file map."))?;
    drop(bytes);
    let mut canonical = String::new();
    js_json::write(&raw, &mut canonical, KeyOrder::Sorted);
    if canonical.len() > MANIFEST_LIMIT {
        return Err(invalid("The plugin manifest exceeds 256 KiB."));
    }
    for removed in [
        "main",
        "permissions",
        "network",
        "metrics",
        "alerts",
        "webUi",
        "visible",
    ] {
        if raw.get(removed).is_some() {
            return Err(invalid("The plugin uses an unsupported manifest field."));
        }
    }
    if raw.get("views").is_some_and(|views| {
        !views
            .as_array()
            .is_some_and(|items| items.iter().all(Value::is_object))
    }) {
        return Err(invalid("Manifest views must be objects."));
    }
    if ["defaults", "settings", "engines"].iter().any(|field| {
        raw.get(field)
            .is_some_and(|value| !(value.is_object() || value.is_null()))
    }) {
        return Err(invalid("Manifest options must be objects."));
    }
    let manifest: Manifest =
        serde_json::from_value(raw).map_err(|_| invalid("The plugin manifest is invalid."))?;
    let version = manifest.version.trim();
    if manifest.tm_api != 1.0
        || !safe_id(&manifest.id, 40, true)
        || semver::Version::parse(version.strip_prefix('v').unwrap_or(version)).is_err()
        || (manifest.ui.is_none() && manifest.backend.is_none() && manifest.skins.is_empty())
        || (manifest.defaults.background && (!manifest.background || manifest.backend.is_none()))
    {
        return Err(invalid(
            "The plugin identity or declared entry points are invalid.",
        ));
    }
    let name = manifest
        .name
        .english(48)
        .ok_or_else(|| invalid("The plugin needs a usable name."))?;
    check_files(&manifest, &files)?;
    let quota_alert_settings = quota_alert_settings(&manifest, &files);
    #[cfg(desktop)]
    let model_scores = model_scores(&manifest.id, &files);
    let views = view_reports(manifest.views, &name, manifest.ui.is_some())?;
    Ok(Report {
        id: manifest.id,
        version: manifest.version,
        name,
        description: shown(manifest.description, 240),
        author: shown(manifest.author, 80),
        #[cfg(desktop)]
        icon: manifest.identity_icon.as_str().map(ToOwned::to_owned),
        tm_api: 1,
        background_capable: manifest.background && manifest.backend.is_some(),
        background_default: manifest.defaults.background,
        host_settings: manifest.settings.is_some(),
        ui: manifest.ui,
        backend: manifest.backend,
        css: manifest.css,
        files: files.len(),
        views,
        quota_alert_settings,
        #[cfg(desktop)]
        model_scores,
        limits_modules: manifest.limits.len(),
        skins: manifest.skins.len(),
        required_javis_version: manifest.engines.token_monitor,
        sha256,
        content_digest: content_digest(&canonical, &files),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Value {
        json!({
            "format": 2,
            "manifest": {
                "tmApi": 1,
                "id": "quota-alerts",
                "version": "0.1.0",
                "name": {"en": "Quota alerts"},
                "ui": "ui.mjs",
                "backend": "backend.cjs",
                "files": ["ui.mjs", "backend.cjs", "settings-schema.json"],
                "views": [{"id": "panel", "surfaces": ["settings"]}],
                "background": true,
                "defaults": {"background": true}
            },
            "files": {
                "ui.mjs": STANDARD.encode("throw new Error('metadata fixture');"),
                "backend.cjs": STANDARD.encode("throw new Error('metadata fixture');"),
                "settings-schema.json": STANDARD.encode(json!({"version":1,"fields":[
                    {"id":"lowQuota","type":"boolean","default":false},
                    {"id":"threshold","type":"number","default":10,"min":1,"max":99},
                    {"id":"recovery","type":"boolean","default":false}
                ]}).to_string())
            }
        })
    }

    fn parse(value: &Value) -> io::Result<Report> {
        inspect(serde_json::to_vec(value).unwrap().as_slice())
    }

    #[test]
    fn inspects_an_executable_package_as_data_and_separates_background_from_settings() {
        let package = fixture();
        let report = parse(&package).unwrap();
        assert_eq!(report.id, "quota-alerts");
        assert_eq!(report.ui.as_deref(), Some("ui.mjs"));
        assert_eq!(report.backend.as_deref(), Some("backend.cjs"));
        assert_eq!(report.files, 3);
        assert_eq!(report.views[0].surfaces, [Surface::Settings]);
        assert!(report.views[0].default_surfaces.is_empty());
        assert!(report.background_capable && report.background_default);
        assert!(!report.host_settings);
        let fields = report.quota_alert_settings.unwrap().fields;
        assert_eq!(fields[1].default, 10);
        assert_eq!(fields[1].min, Some(1));
        assert_eq!(fields[1].max, Some(99));
    }

    #[test]
    fn reads_views_placed_in_the_dashboard() {
        let mut package = fixture();
        package["manifest"]["views"] = json!([
            {"id": "card", "surfaces": ["dashboard"]},
            {"id": "tab", "surfaces": ["dashboardPage"], "defaultSurfaces": ["dashboardPage"]},
        ]);
        let views = parse(&package).unwrap().views;
        assert_eq!(views[0].surfaces, [Surface::Dashboard]);
        assert!(views[0].default_surfaces.is_empty());
        assert_eq!(views[1].default_surfaces, [Surface::DashboardPage]);
        package["manifest"]["views"][0]["surfaces"] = json!(["dashboardCard"]);
        assert!(parse(&package).is_err());
    }

    #[test]
    fn canonical_hash_ignores_input_order_but_raw_hash_keeps_it() {
        let source = fixture();
        let first = parse(&source).unwrap();
        let reordered = json!({
            "files": source["files"],
            "manifest": source["manifest"],
            "format": source["format"],
        });
        let second = parse(&reordered).unwrap();
        assert_eq!(first.content_digest, second.content_digest);
        assert_ne!(first.sha256, second.sha256);
    }

    #[test]
    fn rejects_conflicting_paths_invalid_encoding_and_unlisted_entries() {
        for path in [
            "../child.js",
            "/ui.js",
            "D:/ui.js",
            "folder\\ui.js",
            "nul.js",
            "a./x.js",
            "UI.MJS",
            "ui.mjs/child.js",
            "manifest.json/meta",
        ] {
            let mut package = fixture();
            package["manifest"]["files"]
                .as_array_mut()
                .unwrap()
                .push(json!(path));
            package["files"][path] = json!("");
            assert!(parse(&package).is_err(), "{path}");
        }
        let mut package = fixture();
        package["files"]["ui.mjs"] = json!("Zh==");
        assert!(parse(&package).is_err());
        let mut package = fixture();
        package["manifest"]["ui"] = json!("unlisted.js");
        assert!(parse(&package).is_err());
    }

    #[test]
    fn rejects_an_invalid_host_profile_and_unavailable_navigation_replacement() {
        let mut package = fixture();
        package["format"] = json!(1);
        assert!(parse(&package).is_err());
        let mut package = fixture();
        package["manifest"]["tmApi"] = json!(2);
        assert!(parse(&package).is_err());
        let mut package = fixture();
        package["manifest"]["views"][0]["defaultSurfaces"] = json!(["settings"]);
        assert!(parse(&package).is_err());
        let mut package = fixture();
        package["manifest"]["views"][0]["mode"] = json!("replace");
        package["manifest"]["views"][0]["targets"] = json!(["main.navigation.content"]);
        assert!(parse(&package).is_err());
    }

    #[test]
    fn bounds_manifest_and_file_map_before_materializing_json_trees() {
        let mut package = fixture();
        package["manifest"]["extra"] = json!("x".repeat(MANIFEST_INPUT_LIMIT));
        assert!(parse(&package).is_err());
        let mut package = fixture();
        let map = package["files"].as_object_mut().unwrap();
        for index in 0..=FILE_LIMIT {
            map.insert(format!("data-{index}.txt"), json!(""));
        }
        assert!(parse(&package).is_err());
    }

    #[test]
    fn rejects_positional_structs_and_accepts_whitespace_and_utf8_bom() {
        let package = fixture();
        assert!(parse(&json!([2, package["manifest"], package["files"]])).is_err());
        let mut malformed = package.clone();
        malformed["manifest"] = json!([1, "qa", "1.0.0", "Test", "ui.mjs"]);
        assert!(parse(&malformed).is_err());
        let mut malformed = package.clone();
        malformed["manifest"]["views"][0] = json!(["panel", "Test", ["settings"]]);
        assert!(parse(&malformed).is_err());
        let mut malformed = package.clone();
        malformed["files"]["settings-schema.json"] = json!(STANDARD.encode("[1,[]]"));
        assert!(parse(&malformed).unwrap().quota_alert_settings.is_none());
        let mut with_bom = vec![0xef, 0xbb, 0xbf, b' ', b'\n'];
        with_bom.extend_from_slice(&serde_json::to_vec_pretty(&package).unwrap());
        assert_eq!(
            inspect(with_bom.as_slice()).unwrap().content_digest,
            parse(&package).unwrap().content_digest
        );
    }
}
