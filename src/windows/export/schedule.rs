use super::{Choice, Devices, period_key};
use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::rows::{note, switch_row, undo_menu};
use crate::windows::{
    appearance::Palette,
    profile_json::{self, Stored},
};
use eframe::egui::{self, Context, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io;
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
    period: Choice,
    interval: Interval,
    /// Missing in the schedules from before there was a choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    devices: Option<Devices>,
}

impl Plan {
    /// A schedule from before keeps the usage of this computer, because its files would jump.
    fn devices(&self) -> Devices {
        self.devices
            .unwrap_or(match self.folder.as_os_str().is_empty() {
                true => Devices::All,
                false => Devices::This,
            })
    }
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            enabled: false,
            folder: PathBuf::new(),
            period: Choice::default(),
            interval: Interval::default(),
            devices: None,
        }
    }
}

fn load(path: &Path) -> io::Result<Plan> {
    let plan: Plan = profile_json::read(path)?;
    if !plan.folder.as_os_str().is_empty() && !plan.folder.is_absolute() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(plan)
}

pub(super) struct Schedule {
    saved: Stored<Plan>,
    next: Option<Instant>,
    /// An edit made while an export runs is checked as soon as that export ends.
    edited: bool,
    message: Option<&'static str>,
}

impl Schedule {
    pub(super) fn open(root: &Path) -> Self {
        Self {
            saved: Stored::open(root.join("export-schedule.json"), load),
            next: None,
            edited: false,
            message: None,
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.saved.value.enabled && !self.saved.value.folder.as_os_str().is_empty()
    }

    pub(super) fn devices(&self) -> Devices {
        self.saved.value.devices()
    }

    pub(super) fn due(&self, ctx: &Context) -> Option<(Choice, &Path)> {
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
        Some((self.saved.value.period, &self.saved.value.folder))
    }

    pub(super) fn status(&mut self, message: &'static str) {
        self.message = Some(message);
    }

    pub(super) fn started(&mut self) {
        self.edited = false;
        self.status("Saving scheduled export…");
    }

    pub(super) fn complete(&mut self, message: &'static str) {
        self.status(message);
        self.next = (!self.edited).then(|| Instant::now() + self.saved.value.interval.duration());
    }

    /// Saves one edit right away and checks the changed schedule on the next frame.
    fn save(&mut self, edit: impl FnOnce(&mut Plan)) {
        let mut next = self.saved.value.clone();
        edit(&mut next);
        // The first folder makes it a schedule that has its devices.
        if next.devices.is_none() && next.folder != self.saved.value.folder {
            next.devices = Some(self.devices());
        }
        if self.saved.save(next, load) {
            self.next = None;
            self.edited = true;
            self.message = None;
        }
    }

    /// `hub` is whether there can be other devices.
    pub(super) fn ui(&mut self, ui: &mut Ui, owner: HWND, hub: bool) {
        let mut next = self.saved.value.clone();
        switch_row(ui, "Auto-export to a folder", &mut next.enabled);
        if self.enabled() {
            let accent = Palette::workspace(ui).accent;
            ui.label(RichText::new(phrase(ui, "● Active")).small().color(accent));
        } else if self.saved.value.enabled {
            note(ui, "Not set");
        }
        if next.enabled {
            ui.horizontal_wrapped(|ui| {
                if next.folder.as_os_str().is_empty() {
                    note(ui, "No folder chosen yet");
                } else {
                    let folder = next.folder.display().to_string();
                    ui.add(egui::Label::new(&folder).truncate())
                        .on_hover_text(folder);
                }
            });
            if ui.button(phrase(ui, "Choose folder…")).clicked() {
                match choose_folder(owner, phrase(ui, SELECT_FOLDER)) {
                    Ok(Some(folder)) => next.folder = folder,
                    Ok(None) => (),
                    Err(problem) => self.saved.message = Some(problem),
                }
            }
            let (value, first) = (&mut next.interval, Plan::default().interval);
            let all = Interval::ALL;
            undo_menu(
                ui,
                "Auto-export frequency",
                value,
                all,
                Interval::label,
                first,
            );
            next.period.menu(ui, "Auto-export range");
            if hub {
                let mut devices = next.devices();
                devices.menu(ui, "Auto-export devices");
                if devices != next.devices() {
                    next.devices = Some(devices);
                }
            }
            let files = match next.period {
                Choice::Everything => {
                    phrase(ui, "Updates token-monitor-export.json and three CSV files.").to_owned()
                }
                Choice::One(period) => {
                    let gaps: [(&str, &dyn std::fmt::Display); 1] =
                        [("range", &period_key(period))];
                    fill(ui, "Updates token-monitor-{range}.csv and .json.", &gaps)
                }
            };
            note(ui, files);
        }
        self.save(|plan| *plan = next);
        if let Some(message) = self
            .saved
            .message
            .or(self.message.filter(|_| self.saved.value.enabled))
        {
            note(ui, message);
        }
    }
}

pub(super) const SELECT_FOLDER: &str = "Select the export folder.";

/// `title` is the instruction inside the Windows dialog.
pub(super) fn choose_folder(owner: HWND, title: &str) -> Result<Option<PathBuf>, &'static str> {
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let mut display = [0_u16; 260];
    let mut path = vec![0_u16; 32_768];
    let info = BROWSEINFOW {
        hwndOwner: owner,
        pszDisplayName: display.as_mut_ptr(),
        lpszTitle: title.as_ptr(),
        ulFlags: BIF_NEWDIALOGSTYLE | BIF_RETURNONLYFSDIRS | BIF_EDITBOX,
        ..Default::default()
    };
    // Use STA on the owning window's thread. Shell owns the PIDL allocation
    // until we free it, and the dialog only borrows the buffers during the call.
    unsafe {
        if CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return Err("Could not open the folder picker.");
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::Period;

    #[test]
    fn a_schedule_from_before_keeps_its_range() {
        let plan = |json: &str| serde_json::from_str::<Plan>(json).unwrap().period;
        assert_eq!(plan("{}"), Choice::Everything);
        assert_eq!(plan(r#"{"period":"all"}"#), Choice::Everything);
        for period in Period::HOME {
            let saved = serde_json::json!({ "period": period }).to_string();
            assert_eq!(plan(&saved), Choice::One(period));
            let same = serde_json::json!({ "period": Choice::One(period) });
            assert_eq!(same.to_string(), saved);
        }
    }

    #[test]
    fn a_schedule_from_before_keeps_to_this_computer() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("export-schedule.json");
        let folder = root.path().to_owned();
        let old = serde_json::json!({"enabled": true, "folder": folder, "period": "today"});
        std::fs::write(&path, old.to_string()).unwrap();
        let mut schedule = Schedule::open(root.path());
        assert_eq!(schedule.devices(), Devices::This);
        // Another folder or time doesn't change whose usage it is.
        schedule.save(|plan| plan.folder = root.path().join("other"));
        schedule.save(|plan| plan.interval = Interval::ThirtyMinutes);
        assert_eq!(Schedule::open(root.path()).devices(), Devices::This);
        schedule.save(|plan| plan.devices = Some(Devices::All));
        assert_eq!(Schedule::open(root.path()).devices(), Devices::All);

        // A schedule that never had a folder is a new one.
        std::fs::write(&path, r#"{"enabled":true}"#).unwrap();
        let mut schedule = Schedule::open(root.path());
        schedule.save(|plan| plan.folder = folder);
        assert_eq!(Schedule::open(root.path()).devices(), Devices::All);
    }

    #[test]
    fn schedule_waits_for_a_folder_and_each_edit_keeps_the_rest() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut schedule = Schedule::open(root.path());
        assert!(
            !schedule.saved.value.enabled && schedule.saved.value.interval == Interval::OneMinute
        );
        schedule.save(|plan| plan.enabled = true);
        assert!(!schedule.enabled() && schedule.due(&ctx).is_none());

        let mut schedule = Schedule::open(root.path());
        assert!(schedule.saved.value.enabled && schedule.saved.message.is_none());
        schedule.save(|plan| plan.folder = root.path().to_owned());
        assert_eq!(schedule.due(&ctx), Some((Choice::Everything, root.path())));
        schedule.save(|plan| plan.interval = Interval::ThirtyMinutes);
        schedule.save(|plan| plan.enabled = false);

        let mut expected = Plan {
            folder: root.path().to_owned(),
            interval: Interval::ThirtyMinutes,
            devices: Some(Devices::All),
            ..Plan::default()
        };
        assert!(Schedule::open(root.path()).saved.value == expected);
        schedule.save(|plan| plan.enabled = true);
        expected.enabled = true;
        assert!(Schedule::open(root.path()).saved.value == expected);
    }

    #[test]
    fn a_schedule_with_a_relative_folder_is_kept_when_an_edit_replaces_it() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("export-schedule.json");
        std::fs::write(&path, r#"{"enabled":true,"folder":"exports"}"#).unwrap();
        let mut schedule = Schedule::open(root.path());
        assert!(!schedule.enabled() && schedule.saved.message.is_some());
        schedule.save(|plan| plan.enabled = true);
        assert!(!schedule.enabled() && schedule.saved.value.enabled);
        assert!(
            root.path()
                .join("export-schedule.unreadable-1.json")
                .exists()
        );
    }

    #[test]
    fn an_export_that_cannot_start_waits_for_the_next_time() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut export = super::super::Settings::new(root.path());
        export.schedule.save(|plan| {
            plan.enabled = true;
            plan.folder = root.path().to_owned();
        });
        assert!(export.schedule.due(&ctx).is_some());
        export.launched(None, true, &ctx);
        assert!(export.schedule.due(&ctx).is_none() && !export.in_progress());
    }

    #[test]
    fn an_edit_during_an_export_is_checked_when_it_ends() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut schedule = Schedule::open(root.path());
        schedule.save(|plan| {
            plan.enabled = true;
            plan.folder = root.path().to_owned();
        });
        schedule.started();
        schedule.complete("done");
        assert!(schedule.due(&ctx).is_none());
        schedule.started();
        schedule.save(|plan| plan.period = Choice::One(Period::Month));
        schedule.complete("done");
        assert_eq!(
            schedule.due(&ctx),
            Some((Choice::One(Period::Month), root.path()))
        );
    }
}
