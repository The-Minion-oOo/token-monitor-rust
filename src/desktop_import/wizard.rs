use super::{History, PROFILE_HISTORY, Preview, Sources};
#[cfg(windows)]
use crate::desktop_locale::Text;
use crate::desktop_locale::phrase;
use crate::desktop_look::rows;
use crate::{desktop_locale, profile_json};
use chrono::{Local, NaiveDate};
use eframe::egui::{self, Ui};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::{sync::Arc, thread};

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
            rows::fold_card(ui, "Imported daily usage", "", None, |ui| {
                rows::note(ui, "Daily tokens from the Token Monitor archive.");
                rows::note(ui, "Live usage and Hub totals are collected separately.");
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
            ui.label(phrase(ui, "Could not read the imported daily usage."));
        }
        rows::card(ui, "Import from Token Monitor", |ui| {
            let form = self.form.get_or_insert_with(|| Form::new(&self.root));
            form.ui(ui, launch);
        });
    }
}

struct Form {
    settings_folder: String,
    archive_folder: String,
    destination: String,
    preview: Option<Arc<Preview>>,
    result: Option<PathBuf>,
    message: Option<&'static str>,
    task: Option<Receiver<Done>>,
}

enum Done {
    Preview(io::Result<Preview>),
    Import(io::Result<PathBuf>),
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
            task: None,
        }
    }

    /// A long archive takes a while to read, so the files stay off the window's thread.
    fn start(&mut self, ui: &Ui, work: impl FnOnce() -> Done + Send + 'static) {
        let (send, receive) = mpsc::channel();
        let ctx = ui.ctx().clone();
        let viewport = ctx.viewport_id();
        self.message = None;
        self.task = Some(receive);
        thread::spawn(move || {
            let _ = send.send(work());
            ctx.request_repaint_of(viewport);
        });
    }

    fn poll(&mut self) {
        let Some(task) = &self.task else {
            return;
        };
        let done = match task.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(io::ErrorKind::Other.into()),
            Ok(Done::Preview(preview)) => {
                preview.map(|preview| self.preview = Some(Arc::new(preview)))
            }
            Ok(Done::Import(path)) => path.map(|path| self.result = Some(path)),
        };
        self.task = None;
        self.message = done.err().map(|error| message(&error));
    }

    fn ui(&mut self, ui: &mut Ui, launch: impl FnOnce(&Path) -> io::Result<()>) {
        self.poll();
        rows::note(
            ui,
            "Copy display preferences and archived usage into a new Rust profile.",
        );
        ui.add_enabled_ui(self.task.is_none(), |ui| self.controls(ui, launch));
        if self.task.is_some() {
            rows::note(ui, "Working on the import…");
        } else if let Some(message) = self.message {
            rows::note(ui, message);
        }
    }

    fn controls(&mut self, ui: &mut Ui, launch: impl FnOnce(&Path) -> io::Result<()>) {
        let mut changed = false;
        for (label, value) in [
            ("Token Monitor settings folder", &mut self.settings_folder),
            (
                "Token Monitor daily archive folder",
                &mut self.archive_folder,
            ),
            ("New Rust profile folder", &mut self.destination),
        ] {
            changed |= rows::field(ui, label, rows::text_edit(value)).changed();
        }
        if changed {
            self.preview = None;
            self.result = None;
            self.message = None;
        }
        if ui.button(phrase(ui, "Preview import")).clicked() {
            self.preview = None;
            self.result = None;
            let settings = PathBuf::from(&self.settings_folder);
            let archive = PathBuf::from(&self.archive_folder);
            self.start(ui, move || {
                Done::Preview(
                    Sources::open(&settings, &archive)
                        .and_then(|sources| Preview::read(sources, Local::now().date_naive())),
                )
            });
        }
        if let Some(preview) = self.preview.clone() {
            if let Some(language) = preview.settings.language {
                ui.label(format!("{}  {}", phrase(ui, "Language"), language.tag()));
            }
            if cfg!(windows)
                && let Some(size) = preview.settings.text_size
            {
                let size = desktop_locale::language(ui).text(size.label());
                ui.label(format!("{}  {size}", phrase(ui, "Text size")));
            }
            if let Some(zoom) = preview.settings.zoom {
                ui.label(format!("{}  {zoom}%", phrase(ui, "Zoom")));
            }
            #[cfg(windows)]
            window_settings(ui, &preview.settings.window);
            if let Some(history) = &preview.history {
                let language = desktop_locale::language(ui);
                let days = history.days.len();
                ui.label(format!(
                    "{}  {}",
                    phrase(ui, "Archived days"),
                    language.count(days)
                ));
                if let Some((date, count)) = history.days.last_key_value() {
                    let recent = phrase(ui, "Most recent");
                    let tokens = desktop_locale::tokens_label(ui, count);
                    ui.label(format!("{recent}  {} · {tokens}", language.date(*date)));
                }
            }
            rows::note(
                ui,
                "Account credentials and connected services stay in the original profile.",
            );
            if self.result.is_none() && ui.button(phrase(ui, "Create imported profile")).clicked() {
                let destination = PathBuf::from(&self.destination);
                self.start(ui, move || Done::Import(preview.import(&destination)));
            }
        }
        if let Some(result) = &self.result {
            ui.label(phrase(ui, "The imported profile is ready."));
            if ui.button(phrase(ui, "Open imported profile")).clicked() {
                self.message = launch(result)
                    .err()
                    .map(|_| "Could not open the imported profile.");
            }
        }
    }
}

/// What the new profile gets for its pages.
#[cfg(windows)]
fn window_settings(ui: &mut Ui, window: &crate::windows::imported::Settings) {
    let language = desktop_locale::language(ui);
    let theme = window.theme.map(|theme| match theme {
        "light" => language.text(Text::Light),
        _ => language.text(Text::Dark),
    });
    let count = |count: usize| (count > 0).then(|| count.to_string());
    for (name, value) in [
        (phrase(ui, "Home modules"), count(window.home_sections)),
        (language.text(Text::Main), count(window.shown_views)),
        (
            language.text(Text::Subscriptions),
            count(window.subscriptions()),
        ),
        (
            language.text(Text::InterfaceTheme),
            theme.map(str::to_owned),
        ),
        (phrase(ui, "Currency"), window.currency.map(str::to_owned)),
    ] {
        if let Some(value) = value {
            ui.label(format!("{name}  {value}"));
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn preview_and_import_finish_away_from_the_window_thread() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("settings.json"), r#"{"language":"es"}"#).unwrap();
        let destination = root.path().join("destination");
        let window = thread::current().id();
        let mut form = Form::new(root.path());
        egui::__run_test_ui(|ui| {
            let wait = |form: &mut Form, work: Box<dyn FnOnce() -> Done + Send>| {
                let (hold, held) = mpsc::channel::<()>();
                form.start(ui, move || {
                    held.recv().unwrap();
                    assert_ne!(thread::current().id(), window);
                    work()
                });
                form.poll();
                assert!(form.task.is_some());
                hold.send(()).unwrap();
                let end = Instant::now() + Duration::from_secs(10);
                while form.task.is_some() && Instant::now() < end {
                    form.poll();
                    thread::sleep(Duration::from_millis(5));
                }
                assert!(form.task.is_none());
            };
            let folder = source.clone();
            wait(
                &mut form,
                Box::new(move || {
                    Done::Preview(
                        Sources::open(&folder, &folder)
                            .and_then(|sources| Preview::read(sources, Local::now().date_naive())),
                    )
                }),
            );
            let preview = form.preview.clone().unwrap();
            let target = destination.clone();
            wait(
                &mut form,
                Box::new(move || Done::Import(preview.import(&target))),
            );
            assert!(form.message.is_none());
            assert!(form.result.take().unwrap().is_dir());
            wait(&mut form, Box::new(|| panic!("fixture failure")));
            assert!(form.message.is_some());
        });
    }
}
