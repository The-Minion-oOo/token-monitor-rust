use super::{History, PROFILE_HISTORY, Preview, Sources};
use crate::{desktop_locale, profile_json};
use chrono::{Local, NaiveDate};
use eframe::egui::{self, Ui};
use std::io;
use std::path::{Path, PathBuf};

pub(crate) struct Wizard {
    root: PathBuf,
    form: Option<Form>,
    history: Vec<(NaiveDate, u64)>,
    history_error: bool,
}

impl Wizard {
    pub(crate) fn open(root: &Path) -> Self {
        let history = profile_json::read::<History>(&root.join(PROFILE_HISTORY));
        let history_error = history.is_err();
        Self {
            root: root.to_path_buf(),
            form: None,
            history: history
                .map(|history| history.days.into_iter().rev().collect())
                .unwrap_or_default(),
            history_error,
        }
    }

    pub(crate) fn ui(&mut self, ui: &mut Ui, launch: impl FnOnce(&Path) -> io::Result<()>) {
        if !self.history.is_empty() {
            egui::CollapsingHeader::new("Imported daily usage").show(ui, |ui| {
                ui.label("Daily tokens from the Token Monitor archive.");
                ui.label("Live usage and Hub totals are collected separately.");
                let language = desktop_locale::language(ui);
                let row_height = ui.text_style_height(&egui::TextStyle::Body);
                egui::ScrollArea::vertical()
                    .id_salt("imported-daily-usage")
                    .max_height(210.0)
                    .show_rows(ui, row_height, self.history.len(), |ui, range| {
                        for &(day, count) in &self.history[range] {
                            let row = format!("{} · {}", language.date(day), language.count(count));
                            ui.add(egui::Label::new(&row).truncate()).on_hover_text(row);
                        }
                    });
            });
        } else if self.history_error {
            ui.label("Could not read the imported daily usage.");
        }
        egui::CollapsingHeader::new("Import from Token Monitor").show(ui, |ui| {
            let form = self.form.get_or_insert_with(|| Form::new(&self.root));
            form.ui(ui, launch);
        });
    }
}

struct Form {
    settings_folder: String,
    archive_folder: String,
    destination: String,
    preview: Option<Preview>,
    result: Option<PathBuf>,
    message: Option<&'static str>,
}

impl Form {
    fn new(root: &Path) -> Self {
        let settings = default_source()
            .and_then(|path| path.into_os_string().into_string().ok())
            .unwrap_or_default();
        Self {
            archive_folder: settings.clone(),
            settings_folder: settings,
            destination: root
                .parent()
                .map(|parent| parent.join("Imported Token Monitor").display().to_string())
                .unwrap_or_default(),
            preview: None,
            result: None,
            message: None,
        }
    }

    fn ui(&mut self, ui: &mut Ui, launch: impl FnOnce(&Path) -> io::Result<()>) {
        ui.label("Copy display preferences and archived usage into a new Rust profile.");
        let mut changed = false;
        for (label, value) in [
            ("Token Monitor settings folder", &mut self.settings_folder),
            (
                "Token Monitor daily archive folder",
                &mut self.archive_folder,
            ),
            ("New Rust profile folder", &mut self.destination),
        ] {
            ui.label(label);
            changed |= ui.text_edit_singleline(value).changed();
        }
        if changed {
            self.preview = None;
            self.result = None;
            self.message = None;
        }
        if ui.button("Preview import").clicked() {
            let preview = Sources::open(
                Path::new(&self.settings_folder),
                Path::new(&self.archive_folder),
            )
            .and_then(|sources| Preview::read(sources, Local::now().date_naive()));
            (self.preview, self.message) = match preview {
                Ok(preview) => (Some(preview), None),
                Err(error) => (None, Some(message(&error))),
            };
            self.result = None;
        }
        if let Some(preview) = &self.preview {
            if let Some(language) = preview.settings.language {
                ui.label(format!("Language  {}", language.tag()));
            }
            if cfg!(windows) {
                if let Some(size) = preview.settings.text_size {
                    ui.label(format!("Text size  {}", size.label()));
                }
            } else if let Some(zoom) = preview.settings.zoom {
                ui.label(format!("Zoom  {zoom}%"));
            }
            if let Some(history) = &preview.history {
                let language = desktop_locale::language(ui);
                let days = history.days.len();
                ui.label(format!("Archived days  {}", language.count(days)));
                if let Some((date, count)) = history.days.last_key_value() {
                    ui.label(format!(
                        "Most recent  {} · {} tokens",
                        language.date(*date),
                        language.count(count)
                    ));
                }
            }
            ui.small("Account credentials and connected services stay in the original profile.");
            if self.result.is_none() && ui.button("Create imported profile").clicked() {
                match preview.import(Path::new(&self.destination)) {
                    Ok(path) => {
                        self.result = Some(path);
                        self.message = None;
                    }
                    Err(error) => self.message = Some(message(&error)),
                }
            }
        }
        if let Some(result) = &self.result {
            ui.label("The imported profile is ready.");
            if ui.button("Open imported profile").clicked() {
                self.message = launch(result)
                    .err()
                    .map(|_| "Could not open the imported profile.");
            }
        }
        if let Some(message) = self.message {
            ui.label(message);
        }
    }
}

fn message(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::NotFound => {
            "Check the folders for Token Monitor settings or a daily archive."
        }
        io::ErrorKind::InvalidData => "The settings or daily archive could not be read.",
        io::ErrorKind::Unsupported => {
            "There are no supported display settings or archived days to import."
        }
        io::ErrorKind::AlreadyExists => "Choose a profile folder that does not already exist.",
        io::ErrorKind::InvalidInput => {
            "Use local folders and choose a new profile outside the source folders."
        }
        _ => "The import could not be completed. Preview the source again.",
    }
}

fn default_source() -> Option<PathBuf> {
    let value = |name| {
        std::env::var_os(name)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(windows) {
        value("APPDATA")
    } else if cfg!(target_os = "macos") {
        value("HOME").map(|home| home.join("Library/Application Support"))
    } else {
        value("XDG_CONFIG_HOME").or_else(|| value("HOME").map(|home| home.join(".config")))
    };
    base.map(|path| path.join("Token Monitor"))
}
