use super::{
    Period,
    appearance::{Palette, muted},
    atomic_file, codex_limits, ordered_rows, profile_json,
};
use chrono::Utc;
use eframe::egui::{self, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

const FILE_LIMIT: u64 = 8 * 1024;

pub(super) fn limits(ui: &mut Ui, quota: Option<crate::tray_quota::Observation>) -> bool {
    let palette = Palette::workspace(ui);
    let now = Utc::now();
    ui.separator();
    let open = ui
        .horizontal(|ui| {
            ui.small(RichText::new("LIMITS").strong().monospace());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.small_button("Codex limits").clicked()
            })
            .inner
        })
        .inner;
    let Some(quota) = quota else {
        ui.small(RichText::new("No live limit windows yet").color(palette.secondary));
        return open;
    };
    let (mut limits, next) = quota.current(now);
    if let Some(wait) = next {
        ui.ctx()
            .request_repaint_after(wait.min(std::time::Duration::from_secs(60)));
    }
    let Some(first) = limits.next() else {
        ui.small(RichText::new("No live limit windows yet").color(palette.secondary));
        return open;
    };
    ui.small(RichText::new("Codex").strong());
    let render = |ui: &mut Ui, limit: crate::tray_quota::Window| {
        let name = match limit.window_minutes {
            300 => "Session".into(),
            10080 => "Weekly".into(),
            minutes => crate::tray_quota::duration_label(minutes),
        };
        let percent = 100.0 - limit.used_percent;
        ui.horizontal(|ui| {
            ui.small(RichText::new(name).monospace().color(palette.secondary));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(7.0);
                ui.small(
                    RichText::new(format!("{percent:.0}% left"))
                        .monospace()
                        .strong(),
                );
            });
        });
        codex_limits::meter(ui, percent as f32 / 100.0, palette);
        if let Some(reset) = limit.reset_at() {
            ui.small(
                RichText::new(codex_limits::reset_countdown(reset - now)).color(palette.secondary),
            );
        }
    };
    if let Some(second) = limits.next() {
        ui.columns(2, |columns| {
            render(&mut columns[0], first);
            render(&mut columns[1], second);
        });
    } else {
        render(ui, first);
    }
    open
}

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
    #[serde(default = "limits_default")]
    show_limits: bool,
}

fn limits_default() -> bool {
    true
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            order: [
                Section::Summary,
                Section::Models,
                Section::Activity,
                Section::Trends,
            ],
            hidden: [false; 4],
            default_range: Period::Today,
            show_live_rate: false,
            show_limits: true,
        }
    }
}

impl Layout {
    fn read(path: &Path) -> io::Result<Self> {
        let layout: Self = profile_json::read_limited(path, FILE_LIMIT)?;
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
        atomic_file::write(path, &serde_json::to_vec(self)?)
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

    pub(super) fn show_limits(&self) -> bool {
        self.saved.show_limits
    }

    pub(super) fn show_live_rate(&self) -> bool {
        self.saved.show_live_rate
    }

    // Returns the new range only when the saved startup choice changed.
    pub(super) fn ui(&mut self, ui: &mut Ui) -> Option<Period> {
        let previous = self.draft;
        ui.heading("Home layout");
        let range = ui
            .horizontal_wrapped(|ui| {
                let label = ui.label("Default usage range");
                egui::ComboBox::from_id_salt("home-default-range")
                    .selected_text(self.draft.default_range.label())
                    .show_ui(ui, |ui| {
                        for period in Period::HOME {
                            ui.selectable_value(
                                &mut self.draft.default_range,
                                period,
                                period.label(),
                            );
                        }
                    })
                    .response
                    .labelled_by(label.id)
            })
            .inner;
        ui.checkbox(&mut self.draft.show_limits, "Show Codex limits");
        ui.checkbox(&mut self.draft.show_live_rate, "Show live token rate");
        ui.add_space(9.0);
        ui.label(RichText::new("Visible sections in display order").color(muted(ui)));
        let labels = self.draft.order.map(Section::label);
        if let Some((from, to)) = ordered_rows::edit(ui, labels, &mut self.draft.hidden) {
            self.draft.move_row(from, to);
        }
        if self.draft != previous {
            self.message = None;
        }
        ui.add_space(10.0);
        let mut new_range = None;
        ui.horizontal(|ui| {
            let save = ui.add_enabled(
                self.draft != self.saved || self.unreadable,
                egui::Button::new("Save layout"),
            );
            if save.clicked() {
                match self.draft.save(&self.path) {
                    Ok(()) => {
                        new_range = (self.saved.default_range != self.draft.default_range)
                            .then_some(self.draft.default_range);
                        self.saved = self.draft;
                        self.unreadable = false;
                        self.message = Some("Home layout saved.");
                        if !save.clicked_by(egui::PointerButton::Primary) {
                            range.request_focus();
                        }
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
            ui.label(RichText::new(message).color(muted(ui)));
        }
        new_range
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
        assert_eq!(
            Settings::open(&root).sections().collect::<Vec<_>>(),
            [
                Section::Summary,
                Section::Models,
                Section::Activity,
                Section::Trends
            ],
        );
        fs::write(
            &path,
            r#"{"order":["summary","models","trends","activity"],"hidden":[false,false,false,true],"defaultRange":"today"}"#,
        )
        .unwrap();
        let previous_layout = Settings::open(&root);
        assert!(!previous_layout.unreadable);
        assert!(!previous_layout.show_live_rate());
        assert!(previous_layout.show_limits());
        let mut draft = previous_layout.saved;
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
