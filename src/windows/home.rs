use super::{Period, SECONDARY};
use eframe::egui::{self, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const FILE_LIMIT: u64 = 8 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Section {
    Summary,
    Models,
    Trends,
    Activity,
}

impl Section {
    fn label(self) -> &'static str {
        match self {
            Self::Summary => "Usage summary",
            Self::Models => "Model breakdown",
            Self::Trends => "Usage trends",
            Self::Activity => "Activity calendar",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Layout {
    order: [Section; 4],
    hidden: [bool; 4],
    default_range: Period,
    #[serde(default)]
    show_live_rate: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            order: [
                Section::Summary,
                Section::Models,
                Section::Trends,
                Section::Activity,
            ],
            hidden: [false, false, false, true],
            default_range: Period::Today,
            show_live_rate: false,
        }
    }
}

impl Layout {
    fn read(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut bytes = Vec::new();
        file.take(FILE_LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > FILE_LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let layout: Self = serde_json::from_slice(&bytes)?;
        if !Self::default()
            .order
            .iter()
            .all(|section| layout.order.contains(section))
            || !Period::HOME.contains(&layout.default_range)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(layout)
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        // The process holds the profile lock, so another writer cannot
        // replace the staging file or the settings during this save.
        let staging = path.with_extension("tmp");
        let mut file = File::create(&staging)?;
        serde_json::to_writer(&mut file, self)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(staging, path)
    }

    fn visible(self) -> impl Iterator<Item = Section> {
        self.order
            .into_iter()
            .zip(self.hidden)
            .filter_map(|(section, hidden)| (!hidden).then_some(section))
    }

    fn move_row(&mut self, from: usize, to: usize) {
        self.order.swap(from, to);
        self.hidden.swap(from, to);
    }
}

pub(super) struct Settings {
    path: PathBuf,
    saved: Layout,
    draft: Layout,
    unreadable: bool,
    message: Option<&'static str>,
}

impl Settings {
    pub(super) fn open(root: &Path) -> Self {
        let path = root.join("home-layout.json");
        let (saved, unreadable) = match Layout::read(&path) {
            Ok(layout) => (layout, false),
            Err(error) => (Layout::default(), error.kind() != io::ErrorKind::NotFound),
        };
        Self {
            path,
            saved,
            draft: saved,
            unreadable,
            message: None,
        }
    }

    pub(super) fn default_range(&self) -> Period {
        self.saved.default_range
    }

    pub(super) fn sections(&self) -> impl Iterator<Item = Section> + use<> {
        self.saved.visible()
    }

    pub(super) fn show_live_rate(&self) -> bool {
        self.saved.show_live_rate
    }

    // Returns the new range only when the saved startup choice changed.
    pub(super) fn ui(&mut self, ui: &mut Ui) -> Option<Period> {
        let previous = self.draft;
        ui.heading("Home layout");
        ui.horizontal_wrapped(|ui| {
            ui.label("Default usage range");
            egui::ComboBox::from_id_salt("home-default-range")
                .selected_text(self.draft.default_range.label())
                .show_ui(ui, |ui| {
                    for period in Period::HOME {
                        ui.selectable_value(&mut self.draft.default_range, period, period.label());
                    }
                });
        });
        ui.checkbox(&mut self.draft.show_live_rate, "Show live token rate");
        ui.add_space(9.0);
        ui.label(RichText::new("Visible sections in display order").color(SECONDARY));
        let mut move_to = None;
        for (index, section) in self.draft.order.into_iter().enumerate() {
            ui.push_id(section.label(), |ui| {
                ui.horizontal(|ui| {
                    let mut shown = !self.draft.hidden[index];
                    ui.checkbox(&mut shown, section.label());
                    self.draft.hidden[index] = !shown;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                index + 1 < self.draft.order.len(),
                                egui::Button::new("Down"),
                            )
                            .on_hover_text(format!("Move {} down", section.label()))
                            .clicked()
                        {
                            move_to = Some((index, index + 1));
                        }
                        if ui
                            .add_enabled(index > 0, egui::Button::new("Up"))
                            .on_hover_text(format!("Move {} up", section.label()))
                            .clicked()
                        {
                            move_to = Some((index, index - 1));
                        }
                    });
                });
            });
        }
        if let Some((from, to)) = move_to {
            self.draft.move_row(from, to);
        }
        if self.draft != previous {
            self.message = None;
        }
        ui.add_space(10.0);
        let mut new_range = None;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.draft != self.saved || self.unreadable,
                    egui::Button::new("Save layout"),
                )
                .clicked()
            {
                match self.draft.save(&self.path) {
                    Ok(()) => {
                        new_range = (self.saved.default_range != self.draft.default_range)
                            .then_some(self.draft.default_range);
                        self.saved = self.draft;
                        self.unreadable = false;
                        self.message = Some("Home layout saved.");
                    }
                    Err(_) => self.message = Some("Could not save the Home layout. Try again."),
                }
            }
            if ui.button("Reset defaults").clicked() {
                self.draft = Layout::default();
                self.message = None;
            }
        });
        if let Some(message) = self.message.or(self
            .unreadable
            .then_some("Home settings could not be read. Save a layout to replace them."))
        {
            ui.label(RichText::new(message).color(SECONDARY));
        }
        new_range
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_profile_starts_with_defaults_and_reopens_a_saved_layout() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "token-monitor-home-test-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("home-layout.json");
        assert_eq!(Settings::open(&root).default_range(), Period::Today);
        fs::write(
            &path,
            r#"{"order":["summary","models","trends","activity"],"hidden":[false,false,false,true],"defaultRange":"today"}"#,
        )
        .unwrap();
        let previous_layout = Settings::open(&root);
        assert!(!previous_layout.unreadable);
        assert!(!previous_layout.show_live_rate());
        let mut draft = Layout::default();
        draft.move_row(3, 0);
        assert!(!draft.visible().any(|section| section == Section::Activity));
        draft.hidden[0] = false;
        draft.hidden[2] = true;
        draft.default_range = Period::Month;
        draft.show_live_rate = true;
        draft.save(&path).unwrap();
        let reopened = Settings::open(&root);
        assert_eq!(reopened.default_range(), Period::Month);
        assert!(reopened.show_live_rate());
        assert_eq!(
            reopened.sections().collect::<Vec<_>>(),
            [Section::Activity, Section::Models, Section::Summary]
        );
        Layout::default().save(&path).unwrap();
        assert_eq!(Settings::open(&root).saved, Layout::default());
        fs::write(&path, b"{} malformed").unwrap();
        assert!(Settings::open(&root).unreadable);
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
