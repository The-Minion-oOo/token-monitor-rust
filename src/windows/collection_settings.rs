use super::{appearance::muted, profile_json};
use crate::collection::Cadence;
use crate::usage::{Config, Tool};
use eframe::egui::{self, RichText, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::Duration;

const MAX_FOLDERS_PER_TOOL: usize = 16;

pub(super) fn configure_cursor(config: &Config) -> io::Result<()> {
    if config.cursor_conflict()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    configure_scanner_root(
        config,
        Tool::Cursor,
        &config.cursor_cache,
        config.uses_private_cursor_cache(),
    )
}

pub(super) fn configure_antigravity(config: &Config) -> io::Result<()> {
    let private = config.cache.join("antigravity-cache/sessions");
    configure_scanner_root(
        config,
        Tool::Antigravity,
        &config.antigravity_cache,
        config.antigravity_cache == private,
    )
}

fn configure_scanner_root(
    config: &Config,
    tool: Tool,
    root: &Path,
    built_in: bool,
) -> io::Result<()> {
    let path = config.cache.join("settings.json");
    let mut settings: Map<String, Value> = profile_json::read(&path)?;
    let scanner = settings
        .entry("scanner")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or(io::ErrorKind::InvalidData)?;
    let sources = scanner
        .entry("extraScanPaths")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or(io::ErrorKind::InvalidData)?;
    let selected_root = serde_json::to_value([root])?;
    if built_in {
        // An explicit scanner config can belong to the caller. The scanner
        // already discovers this directory without a settings write.
        return if sources.get(tool.id()).is_none_or(|value| {
            *value == selected_root || value.as_array().is_some_and(Vec::is_empty)
        }) {
            Ok(())
        } else {
            Err(io::ErrorKind::AlreadyExists.into())
        };
    }
    if sources.get(tool.id()) == Some(&selected_root) {
        return Ok(());
    }
    sources.insert(tool.id().into(), selected_root);
    profile_json::write(&path, &settings)
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
struct Profile {
    extra_roots: BTreeMap<Tool, Vec<PathBuf>>,
    cadence: Cadence,
    preserve_deleted: bool,
    catpaw: bool,
    scan_wsl: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            extra_roots: BTreeMap::new(),
            cadence: Cadence::Live,
            preserve_deleted: true,
            catpaw: false,
            scan_wsl: false,
        }
    }
}

pub(super) struct Settings {
    path: PathBuf,
    base: Config,
    saved: Profile,
    draft: Profile,
    tool: Tool,
    input: String,
    message: Option<&'static str>,
}

impl Settings {
    pub(super) fn open(base: Config) -> Self {
        let path = base.state_root().join("collection.json");
        let (mut saved, message) = match profile_json::read::<Profile>(&path) {
            Ok(profile) => (profile, None),
            Err(_) => (
                Profile::default(),
                Some("Could not read saved collection settings."),
            ),
        };
        let defaults = base.default_roots();
        saved.extra_roots.retain(|&tool, folders| {
            let mut distinct = Vec::new();
            for folder in folders.iter().filter_map(|path| clean_path(path).ok()) {
                if !is_covered(&defaults, tool, &folder, &distinct) {
                    remove_children(&mut distinct, &folder);
                    distinct.push(folder);
                }
                if distinct.len() >= MAX_FOLDERS_PER_TOOL {
                    break;
                }
            }
            distinct.sort_by_key(|path| path_key(path));
            *folders = distinct;
            !folders.is_empty()
        });
        Self {
            path,
            base,
            draft: saved.clone(),
            saved,
            tool: Tool::Codex,
            input: String::new(),
            message,
        }
    }

    pub(super) fn config(&self) -> Config {
        Config {
            extra_roots: self.saved.extra_roots.clone(),
            cadence: self.saved.cadence,
            preserve_deleted: self.saved.preserve_deleted,
            catpaw: self.saved.catpaw,
            scan_wsl: self.saved.scan_wsl,
            wsl_sources: Default::default(),
            ..self.base.clone()
        }
    }

    pub(super) fn interval(&self) -> Duration {
        self.saved.cadence.interval()
    }

    fn add_folder(&mut self) -> Result<(), &'static str> {
        let path = clean_path(Path::new(self.input.trim()))?;
        if !path.is_dir() {
            return Err("Choose an existing folder.");
        }
        let folders = self.draft.extra_roots.entry(self.tool).or_default();
        if is_covered(&self.base.default_roots(), self.tool, &path, folders) {
            return Err("This folder is already covered by another source.");
        }
        let mut next = folders.clone();
        remove_children(&mut next, &path);
        if next.len() >= MAX_FOLDERS_PER_TOOL {
            return Err("A tool can have up to 16 extra folders.");
        }
        next.push(path);
        next.sort_by_key(|path| path_key(path));
        *folders = next;
        self.input.clear();
        Ok(())
    }

    fn save(&mut self) -> Result<(), &'static str> {
        profile_json::write(&self.path, &self.draft)
            .map_err(|_| "Could not save collection settings.")?;
        self.saved = self.draft.clone();
        Ok(())
    }

    pub(super) fn ui(&mut self, ui: &mut Ui) -> bool {
        ui.heading("Collection");
        ui.horizontal_wrapped(|ui| {
            ui.label("Collection frequency");
            egui::ComboBox::from_id_salt("collection_cadence")
                .selected_text(self.draft.cadence.label())
                .show_ui(ui, |ui| {
                    for cadence in Cadence::CHOICES {
                        ui.selectable_value(&mut self.draft.cadence, cadence, cadence.label());
                    }
                });
        });
        ui.checkbox(
            &mut self.draft.preserve_deleted,
            "Preserve deleted session usage",
        );
        ui.label(RichText::new("The active archive keeps up to 400 days.").color(muted(ui)));
        ui.checkbox(&mut self.draft.catpaw, "Collect CatPaw usage");
        ui.checkbox(
            &mut self.draft.scan_wsl,
            "Collect usage from running WSL distributions",
        );
        ui.label("Cursor account exports")
            .on_hover_text(self.base.cursor_cache.display().to_string());
        if let Some(message) = self.base.cursor_error {
            ui.label(RichText::new(message).color(muted(ui)));
        }
        if !self.base.antigravity_cache_ready {
            ui.label(
                RichText::new("The Antigravity cache folder could not be registered.")
                    .color(muted(ui)),
            );
        }
        ui.add_space(12.0);
        ui.heading("Extra source folders");
        ui.label(
            RichText::new("Default Codex and Claude Code folders are always included.")
                .color(muted(ui)),
        );
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("collection_tool")
                .selected_text(self.tool.name())
                .show_ui(ui, |ui| {
                    for tool in [Tool::Codex, Tool::Claude] {
                        ui.selectable_value(&mut self.tool, tool, tool.name());
                    }
                });
        });
        let folder_label = ui.label("Extra source folder");
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .hint_text("Full folder path")
                    .desired_width((ui.available_width() - 86.0).max(100.0))
                    .char_limit(4096),
            )
            .labelled_by(folder_label.id);
            if ui
                .add_enabled(
                    !self.input.trim().is_empty(),
                    egui::Button::new("Add folder"),
                )
                .clicked()
            {
                self.message = self.add_folder().err();
            }
        });
        for tool in [Tool::Codex, Tool::Claude] {
            let Some(folders) = self.draft.extra_roots.get_mut(&tool) else {
                continue;
            };
            ui.label(tool.name());
            let mut remove = None;
            for (index, path) in folders.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("Remove").clicked() {
                        remove = Some(index);
                    }
                    let label = path.display().to_string();
                    ui.add(egui::Label::new(&label).truncate())
                        .on_hover_text(label);
                });
            }
            if let Some(index) = remove {
                folders.remove(index);
                self.message = None;
            }
        }
        self.draft
            .extra_roots
            .retain(|_, folders| !folders.is_empty());
        ui.add_space(10.0);
        let mut changed = false;
        if ui
            .add_enabled(
                self.draft != self.saved,
                egui::Button::new("Save collection"),
            )
            .clicked()
        {
            self.message = Some(match self.save() {
                Ok(()) => {
                    changed = true;
                    "Collection settings saved."
                }
                Err(error) => error,
            });
        }
        if let Some(message) = self.message {
            ui.label(RichText::new(message).color(muted(ui)));
        }
        changed
    }
}

fn clean_path(path: &Path) -> Result<PathBuf, &'static str> {
    clean_path_with(path, |path| path.canonicalize())
}

fn clean_path_with(
    path: &Path,
    resolve: impl FnOnce(&Path) -> io::Result<PathBuf>,
) -> Result<PathBuf, &'static str> {
    let value = path.to_str().ok_or("Use a folder path with valid text.")?;
    if !path.is_absolute() || value.len() > 4096 || value.contains([',', '\0', '\r', '\n']) {
        return Err("Enter a full Windows folder path without commas.");
    }
    let absolute = std::path::absolute(path).map_err(|_| "Could not read the folder path.")?;
    // A share can be offline for a while, and this runs while the window opens.
    let resolved = if on_network(&absolute) {
        absolute
    } else {
        resolve(&absolute).unwrap_or(absolute)
    };
    let text = resolved
        .to_str()
        .ok_or("Use a folder path with valid text.")?;
    let path = if let Some(network) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{network}"))
    } else if let Some(local) = text
        .strip_prefix(r"\\?\")
        .filter(|p| Path::new(p).is_absolute())
    {
        PathBuf::from(local)
    } else {
        resolved
    };
    if path
        .to_str()
        .is_none_or(|value| value.len() > 4096 || value.contains([',', '\0', '\r', '\n']))
    {
        return Err("Enter a full Windows folder path without commas.");
    }
    Ok(path)
}

fn on_network(path: &Path) -> bool {
    matches!(path.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)))
}

fn path_key(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

fn is_covered(
    defaults: &[(Tool, PathBuf)],
    tool: Tool,
    candidate: &Path,
    existing: &[PathBuf],
) -> bool {
    let candidate = path_key(candidate);
    defaults
        .iter()
        .filter(|(owner, _)| *owner == tool)
        .map(|(_, root)| path_key(&clean_path(root).unwrap_or_else(|_| root.clone())))
        .chain(existing.iter().map(|path| path_key(path)))
        .any(|root| candidate.starts_with(root))
}

fn remove_children(folders: &mut Vec<PathBuf>, parent: &Path) {
    let parent = path_key(parent);
    folders.retain(|path| !path_key(path).starts_with(&parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_folders_are_cleaned_without_opening_the_share() {
        for (saved, clean) in [
            (
                r"\\server\share\logs\..\sessions",
                r"\\server\share\sessions",
            ),
            (r"\\?\UNC\server\share\sessions", r"\\server\share\sessions"),
        ] {
            let path = clean_path_with(Path::new(saved), |_| panic!("opened the share"));
            assert_eq!(path.unwrap(), Path::new(clean));
        }
        // A mapped drive still resolves to its share when the folder is added.
        let share = |_: &Path| Ok(PathBuf::from(r"\\?\UNC\server\share\sessions"));
        assert_eq!(
            clean_path_with(Path::new(r"Z:\sessions"), share).unwrap(),
            Path::new(r"\\server\share\sessions")
        );
    }

    #[test]
    fn existing_path_and_its_children_are_covered_only_for_that_tool() {
        let default = PathBuf::from(r"C:\Example\Codex\sessions");
        let extra = PathBuf::from(r"C:\Backup\sessions");
        let defaults = [(Tool::Codex, default.clone())];
        let extras = [extra.clone()];
        for path in [
            default.join("2026"),
            extra.clone(),
            PathBuf::from(r"c:\backup\SESSIONS\extra"),
        ] {
            assert!(is_covered(&defaults, Tool::Codex, &path, &extras));
            assert!(!is_covered(&defaults, Tool::Claude, &path, &[]));
        }
        let other = PathBuf::from(r"C:\Backup\sessions-old");
        let mut folders = vec![extra, other.clone()];
        remove_children(&mut folders, Path::new(r"c:\backup\sessions"));
        assert_eq!(folders, [other]);
    }
}
