//! The fonts of the text and of the large totals.

use super::atomic_file;
use crate::desktop_locale::{self, phrase};
use crate::desktop_look::{self, Look, fonts, rows};
use crate::profile_json;
use eframe::egui::{self, Context, FontData, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::Arc;
use windows_sys::Win32::Foundation::LPARAM;
use windows_sys::Win32::Graphics::Gdi::*;

const LONGEST: usize = 160;
const SAMPLE: &str = "Aa 中文 0123";
const MISSING: &str = "This font isn’t installed, so the default is shown.";
const SAVE_FAILED: &str = "Couldn't save the font settings.";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Preset {
    Follow,
    App,
    System,
    Mono,
    Custom,
}

impl Preset {
    const ALL: [Self; 5] = [
        Self::Follow,
        Self::App,
        Self::System,
        Self::Mono,
        Self::Custom,
    ];

    fn texts(self) -> [&'static str; 2] {
        match self {
            Self::Follow => ["Follow interface", "Use the interface font."],
            Self::App => ["App default", "Use Token Monitor's built-in typography."],
            Self::System => ["System UI", "Use your operating system's interface font."],
            Self::Mono => ["Monospace", "Use a monospace font."],
            Self::Custom => ["Custom…", "Enter a font family below."],
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Choice {
    preset: Preset,
    /// Font names in the order to try, as in "Inter, Arial".
    family: String,
}

impl Default for Choice {
    fn default() -> Self {
        Self {
            preset: Preset::App,
            family: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Profile {
    interface: Choice,
    display: Choice,
}

impl Profile {
    fn load(path: &Path) -> std::io::Result<Self> {
        let mut profile = profile_json::read::<Self>(path)?;
        for choice in [&mut profile.interface, &mut profile.display] {
            choice.family = family(&choice.family);
        }
        if profile.interface.preset == Preset::Follow {
            profile.interface.preset = Preset::App;
        }
        Ok(profile)
    }
}

/// The text of a font name field without what can't be in a name.
fn family(text: &str) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let allowed = |c: char| !c.is_control() && !";{}<>".contains(c);
    words
        .chars()
        .filter(|c| allowed(*c))
        .take(LONGEST)
        .collect()
}

pub(super) struct Settings {
    path: PathBuf,
    saved: Profile,
    draft: Profile,
    /// Whether each named font is missing on this computer.
    missing: [bool; 2],
    message: Option<&'static str>,
}

impl Settings {
    pub(super) fn open(root: &Path, ctx: &Context) -> Self {
        let path = root.join("fonts.json");
        let saved = Profile::load(&path).unwrap_or_default();
        let mut settings = Self {
            path,
            draft: saved.clone(),
            saved,
            missing: [false; 2],
            message: None,
        };
        settings.apply(ctx);
        settings
    }

    fn apply(&mut self, ctx: &Context) {
        let mut source = |index: usize, choice: &Choice| {
            self.missing[index] = false;
            match choice.preset {
                Preset::Follow => fonts::Source::Follow,
                Preset::App => fonts::Source::App,
                Preset::System => fonts::Source::System,
                Preset::Mono => fonts::Source::Mono,
                Preset::Custom if choice.family.is_empty() => fonts::Source::App,
                Preset::Custom => match installed(&choice.family) {
                    Some(faces) => fonts::Source::Own(faces),
                    None => {
                        self.missing[index] = true;
                        fonts::Source::App
                    }
                },
            }
        };
        let interface = source(0, &self.saved.interface);
        let display = source(1, &self.saved.display);
        fonts::choose(ctx, fonts::Chosen { interface, display });
    }

    fn save(&mut self, ctx: &Context) {
        if self.draft == self.saved {
            return;
        }
        let saved = profile_json::recover(&self.path, Profile::load)
            .and_then(|_| Ok(serde_json::to_vec_pretty(&self.draft)?))
            .and_then(|json| atomic_file::write(&self.path, &json));
        if saved.is_err() {
            self.message = Some(SAVE_FAILED);
            self.draft = self.saved.clone();
            return;
        }
        self.message = None;
        self.saved = self.draft.clone();
        self.apply(ctx);
    }

    pub(super) fn ui(&mut self, ui: &mut Ui) {
        let mut done = true;
        let Profile { interface, display } = &mut self.draft;
        for (index, title, undo, choice) in [
            (0, "Interface font", "Reset interface font", interface),
            (1, "Display font", "Reset display font", display),
        ] {
            ui.push_id(title, |ui| {
                done &= choice_ui(ui, title, undo, choice, index == 1, self.missing[index]);
            });
        }
        if done {
            self.save(ui.ctx());
        }
        if let Some(message) = self.message {
            rows::note(ui, message);
        }
    }
}

/// Returns whether the choice can be saved, which it can't while a name is being typed.
fn choice_ui(
    ui: &mut Ui,
    title: &str,
    undo: &str,
    choice: &mut Choice,
    display: bool,
    missing: bool,
) -> bool {
    let title = phrase(ui, title);
    let undo = (choice.preset != Preset::App).then(|| phrase(ui, undo));
    let selected = phrase(ui, choice.preset.texts()[0]);
    let room = ui.available_width() - rows::text_width(ui, title) - 32.0;
    let width = rows::menu_width(ui, selected).max(room.min(220.0));
    let reset = rows::row(ui, title, undo, width, |ui, _| {
        let response = rows::combo(title, selected)
            .width(width)
            .truncate()
            .show_ui(ui, |ui| {
                for preset in &Preset::ALL[usize::from(!display)..] {
                    let [name, about] = preset.texts().map(|text| phrase(ui, text));
                    ui.selectable_value(&mut choice.preset, *preset, name)
                        .on_hover_text(about);
                }
            })
            .response;
        let name = format!("{title}: {selected}");
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, &name));
    });
    if reset {
        *choice = Choice::default();
    }
    if choice.preset != Preset::Custom {
        return true;
    }
    let label = phrase(ui, "Custom font family");
    rows::note(ui, label);
    let edit = rows::text_edit(&mut choice.family).char_limit(LONGEST);
    let field = rows::hint_field(ui, label, "Enter a font family", edit);
    let typing = field.has_focus();
    if !typing {
        choice.family = family(&choice.family);
    }
    ui.horizontal(|ui| {
        let language = desktop_locale::language(ui);
        rows::note(ui, language.text(desktop_locale::Text::FontPreview));
        let sample = if display {
            desktop_look::display(ui, SAMPLE)
        } else {
            RichText::new(SAMPLE).color(Look::of(ui).text)
        };
        ui.add(egui::Label::new(sample.size(14.0)).selectable(false));
    });
    if missing && !typing {
        rows::note(ui, MISSING);
    }
    !typing
}

/// The regular and bold face of the first installed font in `families`.
fn installed(families: &str) -> Option<[Arc<FontData>; 2]> {
    families.split(',').find_map(|name| {
        let name = name.trim().trim_matches(['"', '\'']).trim();
        let regular = Arc::new(face(name, FW_NORMAL)?);
        let bold = face(name, FW_BOLD).filter(|bold| *bold != *regular);
        let bold = bold.map_or_else(|| regular.clone(), Arc::new);
        Some([regular, bold])
    })
}

/// The file of an installed font as Windows picks it for this weight.
fn face(name: &str, weight: u32) -> Option<FontData> {
    unsafe extern "system" fn found(
        _: *const LOGFONTW,
        _: *const TEXTMETRICW,
        _: u32,
        found: LPARAM,
    ) -> i32 {
        // SAFETY: `face` waits for this call and gives it its own flag.
        unsafe { *(found as *mut bool) = true };
        0
    }

    let mut wanted = LOGFONTW {
        lfWeight: weight as i32,
        lfCharSet: DEFAULT_CHARSET,
        lfOutPrecision: OUT_TT_ONLY_PRECIS,
        ..Default::default()
    };
    let letters: Vec<u16> = name.encode_utf16().collect();
    // Windows shows a font of its own for a name that is empty or too long.
    if letters.is_empty() || letters.len() >= wanted.lfFaceName.len() {
        return None;
    }
    wanted.lfFaceName[..letters.len()].copy_from_slice(&letters);
    let mut exists = false;
    // SAFETY: Every handle is checked, used only here, and given back.
    let (file, names) = unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let flag = (&raw mut exists) as LPARAM;
        EnumFontFamiliesExW(dc, &wanted, Some(found), flag, 0);
        let font = if exists {
            CreateFontIndirectW(&wanted)
        } else {
            null_mut()
        };
        let mut data = (Vec::new(), Vec::new());
        if !font.is_null() {
            let before = SelectObject(dc, font);
            let read = |table: u32| {
                let size = GetFontData(dc, table, 0, null_mut(), 0);
                if size == GDI_ERROR as u32 || size == 0 {
                    return Vec::new();
                }
                let mut bytes = vec![0; size as usize];
                let read = GetFontData(dc, table, 0, bytes.as_mut_ptr().cast(), size);
                bytes.truncate(if read == size { size as usize } else { 0 });
                bytes
            };
            let mut file = read(u32::from_le_bytes(*b"ttcf"));
            if file.is_empty() {
                file = read(0);
            }
            data = (file, read(u32::from_le_bytes(*b"name")));
            SelectObject(dc, before);
            DeleteObject(font);
        }
        DeleteDC(dc);
        data
    };
    fonts::own(file, &names, weight as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installed_font_is_found_by_its_name() {
        let [regular, bold] = installed("No Such Font, 'segoe ui'").unwrap();
        assert_ne!(regular, bold);
        // One of several fonts in a file.
        let [regular, _] = installed("MS Gothic").unwrap();
        let [other, _] = installed("MS PGothic").unwrap();
        assert_ne!(regular.index, other.index);
        // One file for every weight.
        let [regular, bold] = installed("Bahnschrift").unwrap();
        assert_ne!(regular.tweak.coords, bold.tweak.coords);
        for missing in ["", "No Such Font", "\"\"", &"x".repeat(40)] {
            assert!(installed(missing).is_none(), "{missing}");
        }
    }

    #[test]
    fn a_choice_is_kept_and_a_damaged_one_is_the_default() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        assert_eq!(settings.saved, Profile::default());
        settings.draft.interface.preset = Preset::Custom;
        settings.draft.interface.family = "No Such Font".into();
        settings.draft.display.preset = Preset::Follow;
        settings.save(&ctx);
        assert_eq!((settings.missing, settings.message), ([true, false], None));
        let opened = Settings::open(root.path(), &ctx);
        assert_eq!(
            (opened.saved, opened.missing),
            (settings.saved, [true, false])
        );

        std::fs::write(root.path().join("fonts.json"), "{").unwrap();
        let mut settings = Settings::open(root.path(), &ctx);
        assert_eq!(settings.saved, Profile::default());
        settings.draft.display.preset = Preset::Mono;
        settings.save(&ctx);
        assert_eq!(Settings::open(root.path(), &ctx).saved, settings.saved);
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 2);
    }

    #[test]
    fn a_font_name_has_no_other_characters() {
        assert_eq!(
            family("  Fira   Code,\tArial; {x}<b> "),
            "Fira Code, Arial xb"
        );
        assert_eq!(family(&"字".repeat(200)).chars().count(), LONGEST);
    }
}
