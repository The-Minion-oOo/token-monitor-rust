use super::period_key;
use crate::windows::{Period, appearance::muted, profile_json};
use eframe::egui::{self, Context, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows_sys::Win32::UI::Shell::{
    BIF_EDITBOX, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, GPFIDL_DEFAULT,
    SHBrowseForFolderW, SHGetPathFromIDListEx,
};
use windows_sys::w;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Interval {
    ThirtySeconds,
    #[default]
    OneMinute,
    FiveMinutes,
    FifteenMinutes,
    ThirtyMinutes,
    SixtyMinutes,
}

impl Interval {
    const ALL: [Self; 6] = [
        Self::ThirtySeconds,
        Self::OneMinute,
        Self::FiveMinutes,
        Self::FifteenMinutes,
        Self::ThirtyMinutes,
        Self::SixtyMinutes,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::ThirtySeconds => "Every 30 seconds",
            Self::OneMinute => "Every minute",
            Self::FiveMinutes => "Every 5 minutes",
            Self::FifteenMinutes => "Every 15 minutes",
            Self::ThirtyMinutes => "Every 30 minutes",
            Self::SixtyMinutes => "Every 60 minutes",
        }
    }

    fn duration(self) -> Duration {
        Duration::from_secs(match self {
            Self::ThirtySeconds => 30,
            Self::OneMinute => 60,
            Self::FiveMinutes => 300,
            Self::FifteenMinutes => 900,
            Self::ThirtyMinutes => 1800,
            Self::SixtyMinutes => 3600,
        })
    }
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
struct Plan {
    enabled: bool,
    folder: PathBuf,
    period: Period,
    interval: Interval,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            enabled: false,
            folder: PathBuf::new(),
            period: Period::Today,
            interval: Interval::default(),
        }
    }
}

pub(super) struct Schedule {
    path: PathBuf,
    saved: Plan,
    draft: Plan,
    folder: String,
    next: Option<Instant>,
    message: Option<&'static str>,
    problem: Option<&'static str>,
}

impl Schedule {
    pub(super) fn open(root: &Path) -> Self {
        let path = root.join("export-schedule.json");
        let (saved, problem) = match profile_json::read::<Plan>(&path) {
            Ok(plan) if !plan.enabled || plan.folder.is_absolute() => (plan, None),
            Ok(_) | Err(_) => (
                Plan::default(),
                Some("Could not load the saved export schedule."),
            ),
        };
        Self {
            path,
            folder: saved.folder.to_string_lossy().into_owned(),
            draft: saved.clone(),
            saved,
            next: None,
            message: None,
            problem,
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.saved.enabled
    }

    pub(super) fn due(&self, ctx: &Context) -> Option<(Period, &Path)> {
        if !self.enabled() {
            return None;
        }
        if let Some(delay) = self
            .next
            .and_then(|next| next.checked_duration_since(Instant::now()))
            && !delay.is_zero()
        {
            ctx.request_repaint_after(delay);
            return None;
        }
        Some((self.saved.period, &self.saved.folder))
    }

    pub(super) fn status(&mut self, message: &'static str) {
        self.message = Some(message);
    }

    pub(super) fn complete(&mut self, message: &'static str) {
        self.status(message);
        self.next = Some(Instant::now() + self.saved.interval.duration());
    }

    fn save(&mut self) -> Result<(), &'static str> {
        if self.draft.enabled && (!self.draft.folder.is_absolute() || !self.draft.folder.is_dir()) {
            return Err("Choose an existing folder for scheduled exports.");
        }
        profile_json::write(&self.path, &self.draft)
            .map_err(|_| "Could not save the export schedule.")?;
        self.saved = self.draft.clone();
        self.next = None;
        self.message = if self.saved.enabled {
            None
        } else {
            Some("Scheduled exports are off.")
        };
        Ok(())
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, owner: HWND, busy: bool) {
        ui.separator();
        ui.heading("Scheduled export");
        ui.checkbox(&mut self.draft.enabled, "Auto-export CSV and JSON");
        if self.draft.enabled {
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("scheduled-export-range")
                    .selected_text(self.draft.period.label())
                    .show_ui(ui, |ui| {
                        for period in Period::HOME {
                            ui.selectable_value(&mut self.draft.period, period, period.label());
                        }
                    });
                egui::ComboBox::from_id_salt("scheduled-export-interval")
                    .selected_text(self.draft.interval.label())
                    .show_ui(ui, |ui| {
                        for interval in Interval::ALL {
                            ui.selectable_value(
                                &mut self.draft.interval,
                                interval,
                                interval.label(),
                            );
                        }
                    });
            });
            let folder_label = ui.label("Scheduled export folder");
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.folder)
                            .hint_text("Export folder")
                            .desired_width((ui.available_width() - 85.0).max(100.0)),
                    )
                    .labelled_by(folder_label.id)
                    .changed()
                {
                    self.draft.folder = PathBuf::from(self.folder.trim().trim_matches('"'));
                }
                if ui.button("Browse…").clicked() {
                    match choose_folder(owner) {
                        Ok(Some(folder)) => {
                            self.folder = folder.to_string_lossy().into_owned();
                            self.draft.folder = folder;
                            self.problem = None;
                        }
                        Ok(None) => (),
                        Err(problem) => self.problem = Some(problem),
                    }
                }
            });
            let key = period_key(self.draft.period);
            ui.label(
                RichText::new(format!("Updates token-monitor-{key}.csv and .json."))
                    .color(muted(ui)),
            );
        }
        if ui
            .add_enabled(
                !busy && self.draft != self.saved,
                egui::Button::new("Save schedule"),
            )
            .clicked()
        {
            self.problem = self.save().err();
            ui.ctx().request_repaint();
        }
        if let Some(message) = self.problem.or(self.message) {
            ui.label(RichText::new(message).color(muted(ui)));
        }
    }
}

fn choose_folder(owner: HWND) -> Result<Option<PathBuf>, &'static str> {
    let mut display = [0_u16; 260];
    let mut path = vec![0_u16; 32_768];
    let info = BROWSEINFOW {
        hwndOwner: owner,
        pszDisplayName: display.as_mut_ptr(),
        lpszTitle: w!("Select the folder for scheduled exports."),
        ulFlags: BIF_NEWDIALOGSTYLE | BIF_RETURNONLYFSDIRS | BIF_EDITBOX,
        ..Default::default()
    };
    // Use STA on the owning window's thread. Shell owns the PIDL allocation
    // until we free it, and the dialog only borrows the buffers during the call.
    unsafe {
        if CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return Err("Could not open the folder picker. Paste the folder path instead.");
        }
        let item = SHBrowseForFolderW(&info);
        let decoded = !item.is_null()
            && SHGetPathFromIDListEx(item, path.as_mut_ptr(), path.len() as u32, GPFIDL_DEFAULT)
                != 0;
        if !item.is_null() {
            CoTaskMemFree(item.cast());
        }
        CoUninitialize();
        if item.is_null() {
            return Ok(None);
        }
        if !decoded {
            return Err("Choose a folder with a Windows file path.");
        }
    }
    let length = path
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(path.len());
    Ok(Some(PathBuf::from(OsString::from_wide(&path[..length]))))
}
