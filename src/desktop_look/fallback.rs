//! Installed fonts for characters that the window's own fonts lack, such as Chinese or emoji in a
//! session title. egui asks once for each such character and remembers the answer, so nothing
//! here is opened for a window that only shows Latin text.

use super::fonts::{Chosen, Face, LOWERED, TRANSLATIONS, font_data, intact, usable};
use crate::desktop_locale::Language;
use eframe::egui::{FallbackRequest, FontData, FontFamily, FontInsert, FontProvider, Plugin, Ui};
use memmap2::Mmap;
use std::fs::{File, Metadata};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

/// The fonts for symbols, for a language that shares its characters, and for all other scripts.
#[cfg(windows)]
mod installed {
    use super::*;

    pub(super) const SYMBOLS: &[Face] = &[
        Face("seguisym.ttf", 0, None),
        // Newer emoji. Without color support egui draws their outlines.
        Face("seguiemj.ttf", 0, None),
    ];
    pub(super) const SCRIPTS: &[Face] = &[
        Face("segoeui.ttf", 0, None),
        Face("Nirmala.ttc", 0, None),
        Face("Nirmala.ttf", 0, None),
        Face("LeelawUI.ttf", 0, None),
        Face("ebrima.ttf", 0, None),
        Face("gadugi.ttf", 0, None),
        Face("mmrtext.ttf", 0, None),
    ];

    pub(super) fn cjk(language: Language) -> &'static [Face] {
        match language {
            Language::SimplifiedChinese => &[Face("msyh.ttc", 0, None)],
            Language::TraditionalChinese => &[Face("msjh.ttc", 0, None)],
            Language::Japanese => &[Face("YuGothM.ttc", 0, None)],
            Language::Korean => &[Face("malgun.ttf", 0, None)],
            _ => &[],
        }
    }

    pub(super) fn bold(language: Language) -> &'static [Face] {
        match language {
            Language::SimplifiedChinese => &[Face("msyhbd.ttc", 0, None)],
            Language::TraditionalChinese => &[Face("msjhbd.ttc", 0, None)],
            Language::Japanese => &[Face("YuGothB.ttc", 0, None)],
            Language::Korean => &[Face("malgunbd.ttf", 0, None)],
            _ => &[],
        }
    }
}

#[cfg(target_os = "macos")]
mod installed {
    use super::*;

    // Apple Color Emoji only has pictures, which egui can't draw in one color.
    pub(super) const SYMBOLS: &[Face] = &[Face("Apple Symbols.ttf", 0, None)];
    pub(super) const SCRIPTS: &[Face] = &[
        Face("SFArabic.ttf", 0, Some(400.0)),
        Face("GeezaPro.ttc", 0, None),
        Face("SFHebrew.ttf", 0, Some(400.0)),
        Face("ArialHB.ttc", 0, None),
        Face("Kohinoor.ttc", 0, None),
        Face("KohinoorBangla.ttc", 0, None),
        Face("KohinoorGujarati.ttc", 0, None),
        Face("KohinoorTelugu.ttc", 0, None),
        Face("ThonburiUI.ttc", 0, None),
        Face("Thonburi.ttc", 0, None),
        Face("Kefa.ttc", 0, None),
        Face("Arial Unicode.ttf", 0, None),
    ];

    pub(super) fn cjk(language: Language) -> &'static [Face] {
        match language {
            Language::SimplifiedChinese => &[Face("Hiragino Sans GB.ttc", 0, None)],
            Language::TraditionalChinese => &[
                Face("PingFang.ttc", 0, None),
                Face("STHeiti Light.ttc", 0, None),
            ],
            Language::Japanese => &[Face("ヒラギノ角ゴシック W3.ttc", 0, None)],
            Language::Korean => &[Face("AppleSDGothicNeo.ttc", 0, None)],
            _ => &[],
        }
    }

    pub(super) fn bold(language: Language) -> &'static [Face] {
        match language {
            Language::SimplifiedChinese => &[Face("Hiragino Sans GB.ttc", 2, None)],
            Language::TraditionalChinese => &[Face("STHeiti Medium.ttc", 0, None)],
            Language::Japanese => &[Face("ヒラギノ角ゴシック W6.ttc", 0, None)],
            Language::Korean => &[Face("AppleSDGothicNeo.ttc", 6, None)],
            _ => &[],
        }
    }
}

#[cfg(target_os = "linux")]
mod installed {
    use super::*;

    // Noto Color Emoji only has pictures, which egui can't draw in one color.
    pub(super) const SYMBOLS: &[Face] = &[
        Face("NotoEmoji-Regular.ttf", 0, None),
        Face("NotoSansSymbols2-Regular.ttf", 0, None),
        Face("NotoSansSymbols-Regular.ttf", 0, None),
        Face("DejaVuSans.ttf", 0, None),
    ];
    pub(super) const SCRIPTS: &[Face] = &[
        Face("NotoSans-Regular.ttf", 0, None),
        Face("NotoSansArabic-Regular.ttf", 0, None),
        Face("NotoSansHebrew-Regular.ttf", 0, None),
        Face("NotoSansDevanagari-Regular.ttf", 0, None),
        Face("NotoSansBengali-Regular.ttf", 0, None),
        Face("NotoSansGurmukhi-Regular.ttf", 0, None),
        Face("NotoSansGujarati-Regular.ttf", 0, None),
        Face("NotoSansTamil-Regular.ttf", 0, None),
        Face("NotoSansTelugu-Regular.ttf", 0, None),
        Face("NotoSansKannada-Regular.ttf", 0, None),
        Face("NotoSansMalayalam-Regular.ttf", 0, None),
        Face("NotoSansSinhala-Regular.ttf", 0, None),
        Face("NotoSansThai-Regular.ttf", 0, None),
        Face("NotoSansLao-Regular.ttf", 0, None),
        Face("NotoSansKhmer-Regular.ttf", 0, None),
        Face("NotoSansMyanmar-Regular.ttf", 0, None),
        Face("NotoSansEthiopic-Regular.ttf", 0, None),
        Face("NotoSansArmenian-Regular.ttf", 0, None),
        Face("NotoSansGeorgian-Regular.ttf", 0, None),
    ];

    pub(super) fn cjk(language: Language) -> &'static [Face] {
        const JAPANESE: &[Face] = &[
            Face("NotoSansCJK-Regular.ttc", 0, None),
            Face("NotoSansCJK-VF.ttc", 0, Some(400.0)),
        ];
        const KOREAN: &[Face] = &[
            Face("NotoSansCJK-Regular.ttc", 1, None),
            Face("NotoSansCJK-VF.ttc", 1, Some(400.0)),
        ];
        const SIMPLIFIED: &[Face] = &[
            Face("NotoSansCJK-Regular.ttc", 2, None),
            Face("NotoSansCJK-VF.ttc", 2, Some(400.0)),
        ];
        const TRADITIONAL: &[Face] = &[
            Face("NotoSansCJK-Regular.ttc", 3, None),
            Face("NotoSansCJK-VF.ttc", 3, Some(400.0)),
        ];
        match language {
            Language::SimplifiedChinese => SIMPLIFIED,
            Language::TraditionalChinese => TRADITIONAL,
            Language::Japanese => JAPANESE,
            Language::Korean => KOREAN,
            _ => &[],
        }
    }

    pub(super) fn bold(language: Language) -> &'static [Face] {
        const SHEET: &str = "NotoSansCJK-Bold.ttc";
        const VARIABLE: &str = "NotoSansCJK-VF.ttc";
        // The sheet has the languages in the same order as the regular one.
        match language {
            Language::Japanese => &[Face(SHEET, 0, None), Face(VARIABLE, 0, Some(700.0))],
            Language::Korean => &[Face(SHEET, 1, None), Face(VARIABLE, 1, Some(700.0))],
            Language::SimplifiedChinese => &[Face(SHEET, 2, None), Face(VARIABLE, 2, Some(700.0))],
            Language::TraditionalChinese => &[Face(SHEET, 3, None), Face(VARIABLE, 3, Some(700.0))],
            _ => &[],
        }
    }
}

/// Chinese, Japanese and Korean share characters that each of them draws differently.
const SHARED: [Language; 4] = [
    Language::SimplifiedChinese,
    Language::TraditionalChinese,
    Language::Japanese,
    Language::Korean,
];

pub(super) struct Fallback {
    folder: PathBuf,
    /// `folder` and every folder in it, listed when the first font is needed.
    folders: OnceLock<Vec<PathBuf>>,
    fonts: Vec<(Face, OnceLock<Option<FontData>>)>,
    /// Those of `fonts` for Chinese, Japanese and Korean.
    shared: Range<usize>,
    /// The window's own fonts include translations, which have some of the shared characters.
    translated: bool,
    /// A shared character was needed, and the reader's own font isn't the first that has some.
    unordered: AtomicBool,
    ordered: AtomicBool,
    chosen: Arc<Chosen>,
}

impl Fallback {
    /// The fonts in `folder`, with those of the reader's own `languages` before other languages
    /// that share characters with them.
    pub fn new(
        folder: PathBuf,
        languages: &[Language],
        translated: bool,
        chosen: Arc<Chosen>,
    ) -> Self {
        let mut order = Vec::new();
        for language in languages.iter().chain(&SHARED) {
            if !order.contains(language) {
                order.push(*language);
            }
        }
        let mut faces = installed::SYMBOLS.to_vec();
        faces.extend(order.into_iter().flat_map(installed::cjk));
        let shared = installed::SYMBOLS.len()..faces.len();
        faces.extend(installed::SCRIPTS);
        Self {
            folder,
            folders: OnceLock::new(),
            fonts: faces
                .into_iter()
                .map(|face| (face, OnceLock::new()))
                .collect(),
            shared,
            translated,
            unordered: AtomicBool::new(false),
            ordered: AtomicBool::new(false),
            chosen,
        }
    }

    /// The first installed font that has this letter.
    #[cfg(all(desktop, not(windows)))]
    pub(super) fn with(&self, letter: char) -> Option<FontData> {
        let mut fonts = (0..self.fonts.len()).filter_map(|index| self.font(index));
        fonts
            .find(|font| usable(font.bytes(), font.index, letter))
            .cloned()
    }

    fn font(&self, index: usize) -> Option<&FontData> {
        let (face, font) = &self.fonts[index];
        font.get_or_init(|| self.open(*face)).as_ref()
    }

    /// The font at `index` and its name, on the same line as the Latin text of `family`.
    fn named(&self, index: usize, family: &FontFamily) -> Option<(String, FontData)> {
        let mut font = self.font(index)?.clone();
        let face = self.fonts[index].0;
        let mut name = format!("{} {}", face.0, face.1);
        if self.chosen.latin_is_lowered(family) {
            font.tweak.y_offset_factor = LOWERED;
            name.push_str(" lowered");
        }
        Some((name, font))
    }

    fn open(&self, face: Face) -> Option<FontData> {
        let folders = self.folders.get_or_init(|| folders(&self.folder));
        open(&self.folder, folders, &face)
    }
}

/// The bold letters of a language that has none in the window's own fonts.
pub(super) fn bold_font(root: &Path, language: Language) -> Option<FontData> {
    let faces = installed::bold(language);
    let folders = (!faces.is_empty()).then(|| folders(root))?;
    faces.iter().find_map(|face| open(root, &folders, face))
}

/// Maps a face from the first of the `folders` below `root` that has its file.
fn open(root: &Path, folders: &[PathBuf], face: &Face) -> Option<FontData> {
    // Some systems install one variable font for all weights.
    let names = [
        face.0.to_owned(),
        face.0.replace("-Regular", "[wght]"),
        face.0.replace("-Regular", "[wdth,wght]"),
    ];
    let mut paths = folders
        .iter()
        .flat_map(|folder| names.iter().map(|name| folder.join(name)));
    paths.find_map(|path| {
        let file = File::open(path).ok()?;
        if !same_disk(root, &file.metadata().ok()?) {
            return None;
        }
        let bytes = map(file)?;
        intact(&bytes, face.1)?;
        Some(font_data(Arc::new(bytes), face))
    })
}

fn map(font: File) -> Option<Mmap> {
    // SAFETY: Installed fonts are replaced by updates, not rewritten in place, and Windows
    // refuses to shorten a mapped file. The pages stay shared with other apps.
    unsafe { Mmap::map(&font) }.ok()
}

impl FontProvider for Fallback {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        let character = request.cluster.chars().next()?;
        let index = (0..self.fonts.len()).find(|index| {
            self.font(*index)
                .is_some_and(|font| usable(font.bytes(), font.index, character))
        })?;
        if self.shared.contains(&index)
            && (self.translated
                || self.shared.clone().find(|i| self.font(*i).is_some()) != Some(index))
            && !self.ordered.swap(true, Relaxed)
        {
            self.unordered.store(true, Relaxed);
        }
        let (name, font) = self.named(index, request.family)?;
        Some(FontInsert::new(&name, font, Vec::new()))
    }
}

/// egui adds each font it finds after those in use. Malgun Gothic and the translations have some
/// Chinese characters, so a Chinese title could mix two fonts. This puts the font for the
/// reader's own language before them, once and only after a title needed one.
pub(super) struct Order(pub Arc<Fallback>);

impl Plugin for Order {
    fn debug_name(&self) -> &'static str {
        "font order"
    }

    fn on_end_pass(&mut self, ui: &mut Ui) {
        let fallback = &self.0;
        if !fallback.unordered.swap(false, Relaxed) {
            return;
        }
        let mut shared = fallback.shared.clone();
        let Some(first) = shared.find(|index| {
            let font = fallback.font(*index);
            font.is_some_and(|font| usable(font.bytes(), font.index, '\u{4e00}'))
        }) else {
            return;
        };
        let mut fonts = ui.fonts(|fonts| fonts.definitions().clone());
        for (family, names) in &mut fonts.families {
            let Some((name, font)) = fallback.named(first, family) else {
                return;
            };
            let end = names.iter().position(|name| name == TRANSLATIONS);
            names.insert(end.unwrap_or(names.len()), name.clone());
            fonts
                .font_data
                .entry(name)
                .or_insert_with(|| Arc::new(font));
        }
        ui.set_fonts(fonts);
        // A window at rest would keep showing both.
        ui.request_repaint();
    }
}

/// Whether a file or folder is on the same disk as the system's font folder. On Linux another
/// one can be a network share, and the app would end if that went away while a font is mapped.
#[cfg(target_os = "linux")]
fn same_disk(root: &Path, found: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(root).is_ok_and(|root| root.dev() == found.dev())
}
#[cfg(not(target_os = "linux"))]
fn same_disk(_: &Path, _: &Metadata) -> bool {
    true
}

fn folders(root: &Path) -> Vec<PathBuf> {
    let mut found = vec![root.to_owned()];
    let mut next = 0;
    while let Some(folder) = found.get(next) {
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let inner: Vec<_> = entries
            .filter(|entry| {
                let found = entry.metadata();
                found.is_ok_and(|found| found.is_dir() && same_disk(root, &found))
            })
            .map(|entry| entry.path())
            .collect();
        found.extend(inner);
        next += 1;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_look::fonts::definitions_in;
    use eframe::egui::{Context, FontId, RawInput, ViewportId};
    use std::sync::atomic::AtomicUsize;

    const SC: &[u8] = include_bytes!("../desktop_locale/fonts/sc.otf");

    /// Whether the window asks to be drawn again.
    fn show(ctx: &Context, text: &str) -> bool {
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            ui.label(text);
        });
        output.textures_delta.clear();
        output.viewport_output[&ViewportId::ROOT]
            .repaint_delay
            .is_zero()
    }

    fn drawn(ctx: &Context, text: &str) -> bool {
        ctx.fonts_mut(|fonts| fonts.has_glyphs(&FontId::proportional(12.0), text))
    }

    /// A window whose installed fonts are the files in `folder`.
    fn window(folder: &Path, translations: Option<&'static [u8]>) -> (Context, Arc<Fallback>) {
        let languages = [Language::SimplifiedChinese];
        let fallback = Fallback::new(
            folder.into(),
            &languages,
            translations.is_some(),
            Arc::default(),
        );
        let fallback = Arc::new(fallback);
        let ctx = Context::default();
        ctx.set_fonts(definitions_in(folder, translations, &Chosen::default()));
        ctx.set_font_providers(vec![fallback.clone()]);
        ctx.add_plugin(Order(fallback.clone()));
        (ctx, fallback)
    }

    fn write(folder: &Path, language: Language, bytes: &[u8]) {
        std::fs::write(folder.join(installed::cjk(language)[0].0), bytes).unwrap();
    }

    #[test]
    fn a_font_is_opened_only_for_text_that_needs_it() {
        let root = tempfile::tempdir().unwrap();
        // A folder of its own, as on Linux.
        let folder = root.path().join("opentype/noto");
        std::fs::create_dir_all(&folder).unwrap();
        let mut fallback = Fallback::new(root.path().into(), &[], false, Arc::default());
        fallback.fonts = vec![(Face("Some-Regular.ttf", 0, None), OnceLock::new())];
        fallback.shared = 0..1;
        std::fs::write(folder.join("Some[wght].ttf"), SC).unwrap();

        let fallback = Arc::new(fallback);
        let ctx = Context::default();
        ctx.set_fonts(definitions_in(root.path(), None, &Chosen::default()));
        ctx.set_font_providers(vec![fallback.clone()]);
        show(&ctx, "Fix the login page · 12%");
        assert!(fallback.folders.get().is_none());
        assert!(fallback.fonts[0].1.get().is_none());
        show(&ctx, "修复");
        assert!(drawn(&ctx, "修复"));
        assert!(fallback.fonts[0].1.get().is_some());
    }

    #[test]
    fn a_character_no_font_has_is_looked_for_once() {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let ctx = Context::default();
        ctx.set_fonts(definitions_in(
            Path::new("missing"),
            None,
            &Chosen::default(),
        ));
        ctx.set_font_providers(vec![Arc::new(move |_: &FallbackRequest<'_>| {
            count.fetch_add(1, Relaxed);
            None
        })]);
        for text in ["報", "報 again", "a longer 報報 title", "報"] {
            show(&ctx, text);
        }
        assert_eq!(asked.load(Relaxed), 1);
    }

    #[test]
    fn a_damaged_or_missing_font_is_skipped() {
        let root = tempfile::tempdir().unwrap();
        let language = Language::SimplifiedChinese;
        for bytes in [&b""[..], b"\0\x01\0\0", &[0xff; 4096], &SC[..SC.len() / 2]] {
            write(root.path(), language, bytes);
            let (ctx, _) = window(root.path(), None);
            show(&ctx, "修复 🚀");
            assert!(!drawn(&ctx, "修"));
        }
        let (ctx, _) = window(&root.path().join("missing"), None);
        show(&ctx, "修复");
        assert!(!drawn(&ctx, "修"));

        for spot in (0..SC.len()).step_by(SC.len() / 60) {
            let mut damaged = SC.to_vec();
            for byte in damaged.iter_mut().skip(spot).take(16) {
                *byte = !*byte;
            }
            write(root.path(), language, &damaged);
            // With translations the font is also put before them.
            for translations in [
                None,
                Some(&include_bytes!("../desktop_locale/fonts/kr.otf")[..]),
            ] {
                let (ctx, _) = window(root.path(), translations);
                show(&ctx, "修复登录");
                show(&ctx, "修复登录");
            }
        }
    }

    #[test]
    fn a_later_folder_is_tried_when_an_earlier_font_cannot_be_used() {
        let root = tempfile::tempdir().unwrap();
        let language = Language::SimplifiedChinese;
        let folder = root.path().join("noto");
        std::fs::create_dir(&folder).unwrap();
        write(&folder, language, SC);
        for bytes in [&b""[..], &SC[..SC.len() / 2]] {
            write(root.path(), language, bytes);
            let (ctx, _) = window(root.path(), None);
            show(&ctx, "修复");
            assert!(drawn(&ctx, "修复"));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_font_on_another_disk_is_left_out() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir_in("/dev/shm").unwrap();
        let language = Language::SimplifiedChinese;
        write(other.path(), language, SC);
        let name = installed::cjk(language)[0].0;
        std::os::unix::fs::symlink(other.path().join(name), root.path().join(name)).unwrap();
        let (ctx, _) = window(root.path(), None);
        show(&ctx, "修复");
        assert!(!drawn(&ctx, "修"));
        std::fs::remove_file(root.path().join(name)).unwrap();
        write(root.path(), language, SC);
        let (ctx, _) = window(root.path(), None);
        show(&ctx, "修复");
        assert!(drawn(&ctx, "修"));
    }

    /// Fonts for other languages and the translations have some Chinese characters too.
    #[cfg(windows)]
    #[test]
    fn the_readers_own_font_comes_first() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), Language::SimplifiedChinese, SC);
        let japanese = include_bytes!("../desktop_locale/fonts/jp.otf");
        write(root.path(), Language::Japanese, japanese);
        let names = |ctx: &Context| {
            ctx.fonts_mut(|fonts| fonts.characters(&FontFamily::Proportional)[&'日'].clone())
        };

        let (ctx, fallback) = window(root.path(), None);
        // Only the Japanese font has this one, so it is found first.
        show(&ctx, "ア");
        assert_eq!(names(&ctx), ["YuGothM.ttc 0 lowered"]);
        show(&ctx, "ア 日");
        let expected = ["msyh.ttc 0 lowered", "YuGothM.ttc 0 lowered"];
        assert_eq!(names(&ctx), expected);
        assert!(drawn(&ctx, "ア日"));
        // Later finds leave the fonts alone.
        show(&ctx, "한 🚀 ا");
        assert!(!fallback.unordered.load(Relaxed));

        let (ctx, _) = window(root.path(), Some(japanese));
        while show(&ctx, "日") {}
        assert_eq!(names(&ctx), ["translations"]);
        assert!(show(&ctx, "复"));
        show(&ctx, "日");
        assert_eq!(names(&ctx), ["msyh.ttc 0 lowered", "translations"]);
        assert!((0..3).any(|_| !show(&ctx, "复 日")), "It settles");
    }

    #[test]
    fn the_readers_languages_order_the_shared_characters() {
        let first = |languages: &[Language]| {
            let fallback = Fallback::new(PathBuf::new(), languages, false, Arc::default());
            let faces = &fallback.fonts[fallback.shared.clone()];
            assert_eq!(
                faces.len(),
                Fallback::new(PathBuf::new(), &[], false, Arc::default())
                    .shared
                    .len()
            );
            (faces[0].0.0, faces[0].0.1)
        };
        for language in SHARED {
            let face = installed::cjk(language)[0];
            assert_eq!(first(&[Language::English, language]), (face.0, face.1));
        }
        let face = installed::cjk(Language::SimplifiedChinese)[0];
        assert_eq!(first(&[Language::Spanish]), (face.0, face.1));
    }

    #[cfg(windows)]
    #[test]
    fn titles_in_every_script_are_drawn() {
        let folder = crate::usage::known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_Fonts);
        let folder = folder.unwrap();
        let ctx = Context::default();
        crate::desktop_look::install(&ctx, None, &[]);
        for (file, text) in [
            ("seguisym.ttf", "✅🐛🔥🎉🛠❤🚀"),
            ("seguiemj.ttf", "🫠🦾🥹"),
            ("msyh.ttc", "修复登录页面的错误"),
            ("msjh.ttc", "整理專案報表與預算"),
            ("YuGothM.ttc", "週次レポートの集計を直す"),
            ("malgun.ttf", "재고보고서정리하기"),
            ("segoeui.ttf", "إصلاحתיקון"),
            ("Nirmala.ttc", "डैशबोर्डরিপোর্টஅறிக்கை"),
            ("LeelawUI.ttf", "แก้ไขລາວខ្មែរ"),
            ("ebrima.ttf", "የመግቢያ"),
            ("gadugi.ttf", "ᏣᎳᎩ"),
            ("mmrtext.ttf", "မြန်မာ"),
        ] {
            show(&ctx, text);
            assert!(!folder.join(file).exists() || drawn(&ctx, text), "{file}");
        }
    }
}
