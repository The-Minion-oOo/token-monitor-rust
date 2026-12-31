//! Installed system fonts for the desktop windows. Hack is used when a file is missing.

use super::fallback::{Fallback, Order};
use crate::desktop_locale::Language;
use eframe::egui::epaint::text::{Blob, VariationCoords};
use eframe::egui::{
    Context, FontData, FontDefinitions, FontFamily, FontId, RichText, Style, TextStyle, Ui,
};
use eframe::egui::{Pos2, pos2};
use skrifa::MetadataProvider;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(all(desktop, not(windows)))]
use std::sync::OnceLock;

const BOLD: &str = "bold";
const DISPLAY: &str = "display";
/// The Dashboard's text.
const SANS: &str = "sans";
const SANS_BOLD: &str = "sans-bold";
/// Heavier than the bold text of the Dashboard, for a few numbers and headings.
const HEAVY: &str = "heavy";
pub(super) const TRANSLATIONS: &str = "translations";
const BOLD_TRANSLATIONS: &str = "bold-translations";
/// Consolas keeps its line gap under the text, which would sit high in every row.
pub(super) const LOWERED: f32 = 0.1;
/// Has arrows and shapes that the system fonts lack.
const HACK: &[u8] = include_bytes!("fonts/Hack-Regular.ttf");

/// A file, the face inside it and a weight for variable fonts.
#[derive(Clone, Copy)]
pub(super) struct Face(pub &'static str, pub u32, pub Option<f32>);

#[cfg(windows)]
const FACES: [(&str, &[Face]); 4] = [
    ("interface", &[Face("consola.ttf", 0, None)]),
    (BOLD, &[Face("consolab.ttf", 0, None)]),
    (
        DISPLAY,
        &[Face("seguisb.ttf", 0, None), Face("segoeuib.ttf", 0, None)],
    ),
    (SANS, &[Face("segoeui.ttf", 0, None)]),
];
#[cfg(target_os = "macos")]
const FACES: [(&str, &[Face]); 4] = [
    (
        "interface",
        &[Face("SFNSMono.ttf", 0, None), Face("Menlo.ttc", 0, None)],
    ),
    (
        BOLD,
        &[
            Face("SFNSMono.ttf", 0, Some(700.0)),
            Face("Menlo.ttc", 1, None),
        ],
    ),
    (DISPLAY, &[Face("SFNS.ttf", 0, Some(500.0))]),
    (SANS, &[Face("SFNS.ttf", 0, Some(400.0))]),
];
#[cfg(target_os = "linux")]
const FACES: [(&str, &[Face]); 4] = [
    (
        "interface",
        &[
            Face("truetype/liberation/LiberationMono-Regular.ttf", 0, None),
            Face("liberation-mono/LiberationMono-Regular.ttf", 0, None),
            Face("truetype/dejavu/DejaVuSansMono.ttf", 0, None),
        ],
    ),
    (
        BOLD,
        &[
            Face("truetype/liberation/LiberationMono-Bold.ttf", 0, None),
            Face("liberation-mono/LiberationMono-Bold.ttf", 0, None),
            Face("truetype/dejavu/DejaVuSansMono-Bold.ttf", 0, None),
        ],
    ),
    (
        DISPLAY,
        &[
            Face("truetype/liberation/LiberationSans-Bold.ttf", 0, None),
            Face("truetype/dejavu/DejaVuSans-Bold.ttf", 0, None),
        ],
    ),
    (
        SANS,
        &[
            Face("truetype/liberation/LiberationSans-Regular.ttf", 0, None),
            Face("truetype/dejavu/DejaVuSans.ttf", 0, None),
        ],
    ),
];

/// The font that someone chose for the text or for the large totals.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Source {
    /// The one that this app was designed with.
    #[default]
    App,
    System,
    Mono,
    /// For totals like the text around them.
    Follow,
    /// The regular and the bold face of another installed font.
    Own([Arc<FontData>; 2]),
}

impl Source {
    /// `sans` says what the app itself uses in this place.
    fn load(&self, folder: &Path, sans: bool, bold: bool) -> Option<Arc<FontData>> {
        let sans = match self {
            Self::Own(faces) => return Some(faces[usize::from(bold)].clone()),
            Self::System => true,
            Self::Mono => false,
            Self::App | Self::Follow => sans,
        };
        let name = match (sans, bold) {
            (false, false) => "interface",
            (false, true) => BOLD,
            (true, false) => SANS,
            (true, true) => DISPLAY,
        };
        let (_, faces) = FACES.into_iter().find(|(face, _)| *face == name)?;
        let data = faces.iter().find_map(|face| load(folder, face));
        #[cfg(target_os = "linux")]
        let data = data.or_else(|| preferred(name));
        data.map(Arc::new)
    }

    fn is_mono(&self, app: bool) -> bool {
        match self {
            Self::Mono => true,
            Self::App | Self::Follow => app,
            Self::System | Self::Own(_) => false,
        }
    }
}

/// The fonts in use.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Chosen {
    pub interface: Source,
    pub display: Source,
}

impl Chosen {
    fn of(ctx: &Context) -> Arc<Self> {
        ctx.data(|data| data.get_temp(chosen_id()))
            .unwrap_or_default()
    }

    /// The bold face of the large totals.
    fn load_display(&self, folder: &Path) -> Option<Arc<FontData>> {
        match &self.display {
            Source::Follow => self.interface.load(folder, false, true),
            display => display.load(folder, true, true),
        }
    }

    /// Whether the Latin letters of `family` are Consolas.
    pub(super) fn latin_is_lowered(&self, family: &FontFamily) -> bool {
        let mono = match family {
            FontFamily::Name(name) => match &**name {
                SANS | SANS_BOLD | HEAVY => self.interface.is_mono(false),
                DISPLAY if self.display != Source::Follow => self.display.is_mono(false),
                _ => self.interface.is_mono(true),
            },
            _ => self.interface.is_mono(true),
        };
        cfg!(windows) && mono
    }
}

fn chosen_id() -> eframe::egui::Id {
    eframe::egui::Id::unique("chosen-fonts")
}

/// The glyphs and the languages of the last [`install`].
type Installed = (Option<&'static [u8]>, Arc<[Language]>);

/// Shows the text in other fonts.
pub(crate) fn choose(ctx: &Context, chosen: Chosen) {
    if *Chosen::of(ctx) == chosen {
        return;
    }
    ctx.data_mut(|data| data.insert_temp(chosen_id(), Arc::new(chosen)));
    let installed = ctx.data(|data| data.get_temp::<Installed>(chosen_id()));
    if let Some((translations, languages)) = installed {
        install(ctx, translations, &languages);
    }
}

/// Larger than any of the faces above.
const LIMIT: u64 = 32 << 20;

#[cfg(windows)]
fn folder() -> Option<PathBuf> {
    crate::usage::known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_Fonts)
}
#[cfg(target_os = "macos")]
fn folder() -> Option<PathBuf> {
    Some("/System/Library/Fonts".into())
}
#[cfg(target_os = "linux")]
fn folder() -> Option<PathBuf> {
    Some("/usr/share/fonts".into())
}

fn read(path: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= LIMIT).then_some(bytes)
}

/// The installed face that the app itself uses for its text, for drawing outside of egui.
#[cfg(all(desktop, not(windows)))]
pub(crate) fn plain_face(bold: bool, mono: bool) -> FontData {
    let wanted = match (mono, bold) {
        (true, false) => "interface",
        (true, true) => BOLD,
        (false, false) => SANS,
        (false, true) => DISPLAY,
    };
    let faces = FACES.iter().find(|(name, _)| *name == wanted);
    let folder = folder().unwrap_or_default();
    let faces = faces.into_iter().flat_map(|(_, faces)| *faces);
    let mut found = faces.filter_map(|face| load(&folder, face));
    let found = found.next();
    #[cfg(target_os = "linux")]
    let found = found.or_else(|| preferred(wanted));
    found.unwrap_or_else(|| FontData::from_static(HACK))
}

/// The font that this desktop prefers in this place, where the usual ones aren't installed.
#[cfg(target_os = "linux")]
fn preferred(name: &str) -> Option<FontData> {
    type File = Option<(PathBuf, u32)>;
    static KNOWN: OnceLock<[File; 4]> = OnceLock::new();
    if cfg!(test) {
        return None;
    }
    let ask = |pattern: &str| {
        let mut command = std::process::Command::new("fc-match");
        let answer = command.args(["-f", "%{file}\n%{index}", pattern]).output();
        let answer = String::from_utf8(answer.ok()?.stdout).ok()?;
        let (file, index) = answer.split_once('\n')?;
        // The upper half counts the named styles of a variable font.
        Some((file.into(), index.trim().parse::<u32>().ok()? & 0xffff))
    };
    let known = KNOWN.get_or_init(|| {
        [
            "monospace",
            "monospace:bold",
            "sans-serif",
            "sans-serif:bold",
        ]
        .map(ask)
    });
    let place = ["interface", BOLD, SANS, DISPLAY]
        .iter()
        .position(|place| *place == name)?;
    let (file, index) = known[place].as_ref()?;
    let weight = if place % 2 == 1 { 700.0 } else { 400.0 };
    own_face(Arc::new(read(file)?), *index, weight)
}

/// Other fonts that have this letter, for the same drawing.
#[cfg(all(desktop, not(windows)))]
pub(crate) fn others_with(letter: char) -> Option<Arc<FontData>> {
    static EMBEDDED: OnceLock<Vec<Arc<FontData>>> = OnceLock::new();
    static INSTALLED: OnceLock<super::fallback::Fallback> = OnceLock::new();
    let embedded = EMBEDDED.get_or_init(|| {
        let translations = Language::CHOICES.iter().filter_map(|known| known.font());
        let files = std::iter::once(HACK).chain(translations);
        files
            .map(|file| Arc::new(FontData::from_static(file)))
            .collect()
    });
    let has = |font: &&Arc<FontData>| usable(font.bytes(), font.index, letter);
    embedded.iter().find(has).cloned().or_else(|| {
        let installed = INSTALLED.get_or_init(|| {
            let folder = folder().unwrap_or_default();
            super::fallback::Fallback::new(folder, &[], false, Arc::default())
        });
        installed.with(letter).map(Arc::new)
    })
}

/// egui panics on a face it cannot parse, so this reads the face the same way first and
/// checks that every table is in the file.
pub(super) fn intact(bytes: &[u8], index: u32) -> Option<skrifa::FontRef<'_>> {
    let font = skrifa::FontRef::from_index(bytes, index).ok()?;
    let complete = font.table_directory().table_records().iter().all(|table| {
        let end = u64::from(table.offset()) + u64::from(table.length());
        end <= bytes.len() as u64
    });
    let size = skrifa::instance::Size::unscaled();
    let metrics = font.metrics(size, skrifa::instance::LocationRef::default());
    let sized = metrics.units_per_em > 0 && metrics.ascent > metrics.descent;
    (complete && sized).then_some(font)
}

/// Whether an intact face can draw `letter`.
pub(super) fn usable(bytes: &[u8], index: u32, letter: char) -> bool {
    intact(bytes, index).is_some_and(|font| {
        let glyph = font.charmap().map(letter);
        glyph.is_some_and(|glyph| font.outline_glyphs().get(glyph).is_some())
    })
}

fn load(folder: &Path, face: &Face) -> Option<FontData> {
    let bytes = read(&folder.join(face.0)).filter(|bytes| usable(bytes, face.1, 'n'))?;
    Some(font_data(Arc::new(bytes), face))
}

pub(super) fn font_data(bytes: Blob, face: &Face) -> FontData {
    let mut data = FontData::from_blob(bytes, face.1);
    if face.0.starts_with("consola") {
        data.tweak.y_offset_factor = LOWERED;
        // With its hints the edges of its letters sit on whole pixels, and small text looks harder
        // than in Javis. Segoe UI looks the same as there with them.
        data.tweak.hinting = Some(false);
    }
    if let Some(weight) = face.2 {
        data.tweak.coords = VariationCoords::new([(b"wght", weight)]);
    }
    data
}

/// A font from its whole `file`, at this weight if it has several. In a collection it is the one
/// with these `names`, the table of that kind.
#[cfg(windows)]
pub(crate) fn own(file: Blob, names: &[u8], weight: f32) -> Option<FontData> {
    use skrifa::Tag;

    let bytes = (*file).as_ref();
    let wanted = |font: &skrifa::FontRef<'_>| {
        let table = font.table_data(Tag::new(b"name"));
        table.is_some_and(|table| table.as_bytes() == names)
    };
    let index = match skrifa::raw::FileRef::new(bytes).ok()? {
        skrifa::raw::FileRef::Font(_) => 0,
        skrifa::raw::FileRef::Collection(fonts) => {
            (0..fonts.len()).find(|index| fonts.get(*index).is_ok_and(|font| wanted(&font)))?
        }
    };
    own_face(file, index, weight)
}

/// The font at `index` of its whole `file`, at this weight if it has several.
pub(crate) fn own_face(file: Blob, index: u32, weight: f32) -> Option<FontData> {
    use skrifa::Tag;

    let bytes = (*file).as_ref();
    if !usable(bytes, index, 'n') {
        return None;
    }
    let varies = skrifa::FontRef::from_index(bytes, index)
        .is_ok_and(|font| font.axes().get_by_tag(Tag::new(b"wght")).is_some());
    let mut data = FontData::from_blob(file, index);
    if varies {
        data.tweak.coords = VariationCoords::new([(b"wght", weight)]);
    }
    Some(data)
}

/// Changes the fonts to those for `translations`, the glyphs of a language no other font covers.
/// Other text falls back to installed fonts, those for the reader's own `languages` first.
pub(crate) fn install(ctx: &Context, translations: Option<&'static [u8]>, languages: &[Language]) {
    let installed: Installed = (translations, languages.into());
    ctx.data_mut(|data| data.insert_temp(chosen_id(), installed));
    let chosen = Chosen::of(ctx);
    let folder = folder().unwrap_or_default();
    let mut fonts = definitions_in(&folder, translations, &chosen);
    if has(ctx, SANS) {
        add_sans(&mut fonts, &folder, &chosen);
    }
    if let (Some(_), Some(language)) = (translations, languages.first())
        && let Some(font) = super::fallback::bold_font(&folder, *language)
    {
        fonts
            .font_data
            .insert(BOLD_TRANSLATIONS.into(), font.into());
    }
    embolden(&mut fonts);
    ctx.set_fonts(fonts);
    fall_back(ctx, folder, translations.is_some(), languages, chosen);
}

/// Has other text drawn with installed fonts.
fn fall_back(
    ctx: &Context,
    folder: PathBuf,
    translated: bool,
    languages: &[Language],
    chosen: Arc<Chosen>,
) {
    let fallback = Arc::new(Fallback::new(folder, languages, translated, chosen));
    ctx.set_font_providers(vec![fallback.clone()]);
    ctx.add_plugin(Order(fallback.clone()));
    ctx.with_plugin(|order: &mut Order| order.0 = fallback);
}

/// A context that draws as `from` does, for pictures outside its windows.
pub(crate) fn copy(from: &Context) -> Context {
    let ctx = Context::default();
    let (data, theme) = (from.data(|data| data.clone()), from.theme());
    let style = from.global_style();
    ctx.data_mut(|all| *all = data);
    ctx.set_theme(theme);
    ctx.set_global_style(style);
    ctx.set_fonts(from.fonts(|fonts| fonts.definitions().clone()));
    let installed = ctx.data(|data| data.get_temp::<Installed>(chosen_id()));
    if let Some((translations, languages)) = installed {
        let folder = folder().unwrap_or_default();
        let chosen = Chosen::of(&ctx);
        fall_back(&ctx, folder, translations.is_some(), &languages, chosen);
    }
    ctx
}

/// Loads the Dashboard's text, which no other window needs.
pub(crate) fn install_sans(ctx: &Context) {
    if !has(ctx, SANS) {
        // The faces already in use are shared, not read again.
        let mut fonts = ctx.fonts(|fonts| fonts.definitions().clone());
        let folder = folder().unwrap_or_default();
        add_sans(&mut fonts, &folder, &Chosen::of(ctx));
        embolden(&mut fonts);
        ctx.set_fonts(fonts);
    }
}

/// The app's own glyphs for other languages have one weight, so bold text takes an installed
/// font before them.
fn embolden(fonts: &mut FontDefinitions) {
    if !fonts.font_data.contains_key(BOLD_TRANSLATIONS) {
        return;
    }
    for family in [BOLD, DISPLAY, SANS_BOLD, HEAVY] {
        let Some(names) = fonts.families.get_mut(&FontFamily::Name(family.into())) else {
            continue;
        };
        if let Some(at) = names.iter().position(|name| name == TRANSLATIONS)
            && !names.iter().any(|name| name == BOLD_TRANSLATIONS)
        {
            names.insert(at, BOLD_TRANSLATIONS.into());
        }
    }
}

pub(super) fn definitions_in(
    folder: &Path,
    translations: Option<&'static [u8]>,
    chosen: &Chosen,
) -> FontDefinitions {
    let mut fonts = FontDefinitions::empty();
    let mut shared = Vec::new();
    for (name, bytes) in [("Hack", Some(HACK)), (TRANSLATIONS, translations)] {
        if let Some(bytes) = bytes {
            let data = Arc::new(FontData::from_static(bytes));
            fonts.font_data.insert(name.into(), data);
            shared.push(name.to_owned());
        }
    }
    for default in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts.families.insert(default, shared.clone());
    }
    let text = &chosen.interface;
    for (name, data) in [
        ("interface", text.load(folder, false, false)),
        (BOLD, text.load(folder, false, true)),
        (DISPLAY, chosen.load_display(folder)),
    ] {
        let Some(data) = data else {
            continue;
        };
        let mut family = shared.clone();
        family.insert(0, add(&mut fonts, name, data));
        if name == "interface" {
            shared.clone_from(&family);
            for default in [FontFamily::Proportional, FontFamily::Monospace] {
                fonts.families.insert(default, family.clone());
            }
        } else {
            fonts.families.insert(FontFamily::Name(name.into()), family);
        }
    }
    fonts
}

/// Adds a face, or finds the one that is the same. Returns its name.
fn add(fonts: &mut FontDefinitions, name: &str, data: Arc<FontData>) -> String {
    let same = |known: &Arc<FontData>| Arc::ptr_eq(known, &data) || *known == data;
    let known = fonts.font_data.iter().find(|(_, known)| same(known));
    let name = known.map_or_else(|| name.to_owned(), |(name, _)| name.clone());
    fonts.font_data.entry(name.clone()).or_insert(data);
    name
}

fn add_sans(fonts: &mut FontDefinitions, folder: &Path, chosen: &Chosen) {
    let text = &chosen.interface;
    let heavy = Face("segoeuib.ttf", 0, None);
    let heavy = (cfg!(windows) && matches!(text, Source::App | Source::System))
        .then(|| load(folder, &heavy).map(Arc::new))
        .flatten();
    let rest = fonts.families[&FontFamily::Proportional].clone();
    for (name, data) in [
        (SANS, text.load(folder, true, false)),
        (SANS_BOLD, text.load(folder, true, true)),
        (HEAVY, heavy),
    ] {
        let family = FontFamily::Name(name.into());
        fonts.families.remove(&family);
        if let Some(data) = data {
            let name = add(fonts, name, data);
            let others = rest.iter().filter(|other| **other != name).cloned();
            let names = [name.clone()].into_iter().chain(others).collect();
            fonts.families.insert(family, names);
        }
    }
}

fn has(ctx: &Context, name: &str) -> bool {
    let family = FontFamily::Name(name.into());
    ctx.fonts(|fonts| fonts.definitions().families.contains_key(&family))
}

fn named(ctx: &Context, name: &str) -> FontFamily {
    if has(ctx, name) {
        FontFamily::Name(name.into())
    } else {
        FontFamily::Proportional
    }
}

/// The window's text at `size`, for text that is painted.
pub(crate) fn font(ui: &Ui, size: f32) -> FontId {
    FontId::new(scaled(ui, size), TextStyle::Body.resolve(ui.style()).family)
}

/// Whether the window uses the sans face of the system, as the Dashboard does.
pub(crate) fn is_sans(ui: &Ui) -> bool {
    let family = TextStyle::Body.resolve(ui.style()).family;
    matches!(family, FontFamily::Name(name) if &*name == SANS)
}

/// The window's bold text at `size`, for text that is painted.
pub(crate) fn bold_font(ui: &Ui, size: f32) -> FontId {
    let family = named(ui, if is_sans(ui) { SANS_BOLD } else { BOLD });
    FontId::new(scaled(ui, size), family)
}

/// [`bold_font`], or the heavier face in a window that has it.
pub(crate) fn heavy_font(ui: &Ui, size: f32) -> FontId {
    let bold = bold_font(ui, size);
    if is_sans(ui) && has(ui, HEAVY) {
        FontId::new(bold.size, FontFamily::Name(HEAVY.into()))
    } else {
        bold
    }
}

/// Lets go of the picture with every glyph drawn so far and draws those still in use again. It
/// only grows, so after large text it would keep its size.
pub(crate) fn draw_glyphs_anew(ctx: &Context) {
    const TURN: &str = "turn";
    let mut fonts = ctx.fonts(|fonts| fonts.definitions().clone());
    // egui does nothing when the fonts are the same. No family has this one.
    if fonts.font_data.remove(TURN).is_none() {
        let unused = Arc::new(FontData::from_static(HACK));
        fonts.font_data.insert(TURN.into(), unused);
    }
    ctx.set_fonts(fonts);
    ctx.request_repaint();
}

/// The bold face that also draws the app's mark.
pub(crate) fn mark_font(ctx: &Context) -> FontFamily {
    named(ctx, BOLD)
}

fn scale_id() -> eframe::egui::Id {
    eframe::egui::Id::unique("text-scale")
}

/// Sets the factor of the chosen text size.
pub(crate) fn set_text_scale(ctx: &Context, factor: f32) {
    ctx.data_mut(|data| data.insert_temp(scale_id(), factor));
}

/// A size of the design in the chosen text size. It also fits the height of a row to its text.
pub(crate) fn scaled(ui: &Ui, points: f32) -> f32 {
    let factor = ui.data(|data| data.get_temp::<f32>(scale_id()));
    points * factor.unwrap_or(1.0)
}

/// `style` with proportional text, which the Dashboard window uses.
pub(crate) fn sans_style(ctx: &Context, style: &Style) -> Style {
    let family = named(ctx, SANS);
    let mut style = style.clone();
    for font in style.text_styles.values_mut() {
        font.family = family.clone();
    }
    style
}

/// Text in the real bold face. egui's own `strong` only changes the color.
pub(crate) fn bold(ui: &Ui, text: impl Into<String>) -> RichText {
    RichText::new(text)
        .family(bold_font(ui, 0.0).family)
        .strong()
}

/// A small heading in capitals. `spacing` is a part of the size, as in CSS.
pub(crate) fn capitals(ui: &Ui, text: &str, size: f32, spacing: f32) -> RichText {
    RichText::new(text.to_uppercase())
        .font(bold_font(ui, size))
        .extra_letter_spacing(scaled(ui, size) * spacing)
}

/// Large totals.
pub(crate) fn display(ui: &Ui, text: impl Into<String>) -> RichText {
    let follows = is_sans(ui) && Chosen::of(ui).display == Source::Follow;
    let family = named(ui, if follows { SANS_BOLD } else { DISPLAY });
    RichText::new(text).family(family).strong()
}

/// The outline of `text` in the face of large totals as straight lines, for a font size of 1 with
/// the baseline at 0, and how wide the text is.
pub(crate) fn outline(ctx: &Context, text: &str) -> (Vec<[Pos2; 2]>, f32) {
    use skrifa::instance::{LocationRef, Size};
    use skrifa::outline::{DrawSettings, OutlinePen};

    #[derive(Default)]
    struct Pen {
        lines: Vec<[Pos2; 2]>,
        shift: f32,
        start: Pos2,
        at: Pos2,
    }
    impl Pen {
        fn curve(&mut self, point: impl Fn(f32) -> Pos2) {
            for step in 1..=8 {
                let to = point(step as f32 / 8.0);
                self.lines.push([self.at, to]);
                self.at = to;
            }
        }
    }
    impl OutlinePen for Pen {
        fn move_to(&mut self, x: f32, y: f32) {
            self.at = pos2(self.shift + x, -y);
            self.start = self.at;
        }
        fn line_to(&mut self, x: f32, y: f32) {
            let to = pos2(self.shift + x, -y);
            self.lines.push([self.at, to]);
            self.at = to;
        }
        fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
            let points = [
                self.at,
                pos2(self.shift + cx, -cy),
                pos2(self.shift + x, -y),
            ];
            let curve = [
                points[0],
                points[0].lerp(points[1], 2.0 / 3.0),
                points[2].lerp(points[1], 2.0 / 3.0),
                points[2],
            ];
            self.curve(|t| cubic(curve, t));
        }
        fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
            let to = |x: f32, y: f32| pos2(self.shift + x, -y);
            let curve = [self.at, to(ax, ay), to(bx, by), to(x, y)];
            self.curve(|t| cubic(curve, t));
        }
        fn close(&mut self) {
            self.lines.push([self.at, self.start]);
            self.at = self.start;
        }
    }
    fn cubic(points: [Pos2; 4], t: f32) -> Pos2 {
        let [a, b, c] = [0, 1, 2].map(|at| points[at].lerp(points[at + 1], t));
        a.lerp(b, t).lerp(b.lerp(c, t), t)
    }

    let data = ctx.fonts(|fonts| {
        let fonts = fonts.definitions();
        let family = |name: &str| fonts.families.get(&FontFamily::Name(name.into()));
        let names = [HEAVY, SANS_BOLD, DISPLAY].into_iter().find_map(family);
        let names = names.or_else(|| fonts.families.get(&FontFamily::Proportional))?;
        fonts.font_data.get(names.first()?).cloned()
    });
    let mut pen = Pen::default();
    let font = data
        .as_ref()
        .and_then(|data| intact((*data.font).as_ref(), data.index));
    if let Some(font) = font {
        let (glyphs, map) = (font.outline_glyphs(), font.charmap());
        let metrics = font.glyph_metrics(Size::new(1.0), LocationRef::default());
        for glyph in text.chars().filter_map(|letter| map.map(letter)) {
            if let Some(shape) = glyphs.get(glyph) {
                let settings = DrawSettings::unhinted(Size::new(1.0), LocationRef::default());
                _ = shape.draw(settings, &mut pen);
            }
            pen.shift += metrics.advance_width(glyph).unwrap_or(0.0);
        }
    }
    (pen.lines, pen.shift)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::RawInput;

    /// Lays out and draws text with `bytes` as the only font.
    fn draw(bytes: Vec<u8>) {
        let mut fonts = FontDefinitions::empty();
        let data = Arc::new(FontData::from_owned(bytes));
        fonts.font_data.insert("face".into(), data);
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.insert(family, vec!["face".into()]);
        }
        let ctx = Context::default();
        ctx.set_fonts(fonts);
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            ui.label("Tokens 0123456789 · fi");
        });
        output.textures_delta.clear();
    }

    #[test]
    fn a_face_egui_cannot_use_is_skipped() {
        let root = tempfile::tempdir().unwrap();
        let load = |bytes: &[u8], index| {
            std::fs::write(root.path().join("face.ttf"), bytes).unwrap();
            load(root.path(), &Face("face.ttf", index, None)).is_some()
        };
        let whole = HACK.to_vec();
        assert!(load(&whole, 0));
        draw(whole.clone());

        for length in (0..600).chain((600..whole.len()).step_by(9973)) {
            assert!(!load(&whole[..length], 0), "{length} bytes");
        }
        assert!(!load(&whole, 1));
        assert!(!load(b"\0\x01\0\0", 0));
        assert!(!load(&[0xff; 4096], 0));
        assert!(!load(&vec![0; LIMIT as usize + 1], 0));
        let mut long = whole.clone();
        long.resize(LIMIT as usize + 1, 0);
        assert!(!load(&long, 0));
        std::fs::remove_file(root.path().join("face.ttf")).unwrap();
        assert!(super::load(root.path(), &Face("face.ttf", 0, None)).is_none());
        std::fs::create_dir(root.path().join("face.ttf")).unwrap();
        assert!(super::load(root.path(), &Face("face.ttf", 0, None)).is_none());

        // The window starts with Hack beside a header or half a file.
        let interface = FACES[0].1[0].0;
        let interface = root.path().join(interface);
        std::fs::create_dir_all(interface.parent().unwrap()).unwrap();
        // One byte more, because a copy of the built-in Hack would be shared with it.
        let mut other = whole.clone();
        other.push(0);
        for bytes in [&other[..4], &other[..whole.len() / 2], &other[..]] {
            std::fs::write(&interface, bytes).unwrap();
            let fonts = definitions_in(root.path(), None, &Chosen::default());
            let complete = bytes.len() == other.len();
            assert_eq!(fonts.font_data.contains_key("interface"), complete);
        }

        // Damage in the directory or in a table is either refused or drawn without a panic.
        let spots = (0..400).step_by(3);
        for spot in spots.chain((400..whole.len()).step_by(whole.len() / 60)) {
            let mut damaged = whole.clone();
            for byte in damaged.iter_mut().skip(spot).take(16) {
                *byte = !*byte;
            }
            if usable(&damaged, 0, 'n') {
                draw(damaged);
            }
        }
    }

    #[test]
    fn only_a_window_with_the_sans_style_changes_its_faces() {
        let ctx = Context::default();
        install(&ctx, None, &[]);
        assert!(!has(&ctx, SANS));
        install_sans(&ctx);
        // Another language keeps it.
        let installed = has(&ctx, SANS);
        install(
            &ctx,
            Some(include_bytes!("../desktop_locale/fonts/kr.otf")),
            &[],
        );
        assert_eq!(has(&ctx, SANS), installed);
        #[cfg(windows)]
        assert!(installed);
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            assert_eq!(font(ui, 12.0), FontId::proportional(12.0));
            assert_eq!(bold_font(ui, 12.0).family, named(ui, BOLD));
            let sans = sans_style(ui.ctx(), ui.style());
            ui.set_style(sans);
            assert_eq!(font(ui, 12.0).family, named(ui, SANS));
            if font(ui, 12.0).family != FontFamily::Proportional {
                assert_eq!(bold_font(ui, 12.0).family, named(ui, SANS_BOLD));
            }
        });
        output.textures_delta.clear();
    }

    #[cfg(windows)]
    #[test]
    fn chosen_fonts_reach_every_window_and_share_their_faces() {
        let ctx = Context::default();
        install(&ctx, None, &[]);
        install_sans(&ctx);
        let first = |family: &str| {
            let family = match family {
                "" => FontFamily::Proportional,
                name => FontFamily::Name(name.into()),
            };
            let chosen = Chosen::of(&ctx);
            ctx.fonts(|fonts| {
                let fonts = fonts.definitions();
                let name = fonts.families.get(&family)?.first()?;
                let data = fonts.font_data[name].clone();
                let lowered = data.tweak.y_offset_factor == LOWERED;
                assert_eq!(chosen.latin_is_lowered(&family), lowered, "{family:?}");
                Some(data)
            })
        };
        let all = || ["", BOLD, DISPLAY, SANS, SANS_BOLD, HEAVY].map(first);
        let count = || ctx.fonts(|fonts| fonts.definitions().font_data.len());
        let begin = || {
            let mut output = ctx.run_ui(RawInput::default(), |_| ());
            output.textures_delta.clear();
        };
        begin();
        let [mono, mono_bold, large, sans, sans_bold, heavy] = all().map(Option::unwrap);
        assert_eq!(large, sans_bold);
        // Hack and the five faces.
        assert_eq!(count(), 6);

        let choose = |interface: Source, display: Source| {
            super::choose(&ctx, Chosen { interface, display });
            begin();
            all()
        };
        let [a, b, c, d, e, f] = choose(Source::Mono, Source::App);
        assert_eq!([a, d], [Some(mono.clone()), Some(mono.clone())]);
        assert_eq!([b, e], [Some(mono_bold.clone()), Some(mono_bold.clone())]);
        assert_eq!((c, f), (Some(large.clone()), None));
        let [a, b, c, d, e, f] = choose(Source::System, Source::Mono);
        assert_eq!([a, d], [Some(sans.clone()), Some(sans)]);
        assert_eq!([b, e], [Some(sans_bold.clone()), Some(sans_bold)]);
        assert_eq!((c, f), (Some(mono_bold.clone()), Some(heavy)));
        assert_eq!(choose(Source::App, Source::Follow)[2], Some(mono_bold));

        let hack = Arc::new(FontData::from_static(HACK));
        let own = Source::Own([hack.clone(), hack.clone()]);
        let [a, b, c, d, e, f] = choose(own, Source::Follow);
        assert!(
            [a, b, c, d, e]
                .iter()
                .all(|face| *face == Some(hack.clone()))
        );
        assert_eq!((f, count()), (None, 1));
    }

    /// Every symbol in the interface needs a glyph, whichever of the fonts are installed.
    #[test]
    fn interface_symbols_have_glyphs() {
        let folder = folder().unwrap_or_default();
        let mut all = definitions_in(&folder, None, &Chosen::default());
        add_sans(&mut all, &folder, &Chosen::default());
        for fonts in [all.clone(), {
            let mut fonts = all;
            for family in fonts.families.values_mut() {
                family.retain(|name| !FACES.iter().any(|(face, _)| name == face));
            }
            fonts.families.retain(|_, names| !names.is_empty());
            fonts
        }] {
            let ctx = Context::default();
            ctx.set_fonts(fonts);
            let mut output = ctx.run_ui(RawInput::default(), |ui| {
                for family in [
                    FontFamily::Proportional,
                    FontFamily::Monospace,
                    named(ui, BOLD),
                    named(ui, SANS),
                ] {
                    let font = FontId::new(11.0, family);
                    let missing: String = "£¥·Σ–—’…‹›₩€₹↑→↓↺⇅−≈⌄◈◉●"
                        .chars()
                        .filter(|symbol| !ui.fonts_mut(|fonts| fonts.has_glyph(&font, *symbol)))
                        .collect();
                    assert_eq!(missing, "", "{font:?}");
                }
            });
            output.textures_delta.clear();
        }
    }

    #[cfg(windows)]
    #[test]
    fn large_text_leaves_no_large_picture_behind() {
        let ctx = Context::default();
        let height = |size: f32| {
            let mut output = ctx.run_ui(RawInput::default(), |ui| {
                ui.label(RichText::new("2026").size(size));
            });
            output.textures_delta.clear();
            ctx.fonts(|fonts| fonts.image().resolution()[1])
        };
        let small = height(12.0);
        let large = height(200.0);
        assert!(large > small);
        assert_eq!(height(12.0), large);
        for _ in 0..2 {
            draw_glyphs_anew(&ctx);
            assert_eq!(height(12.0), small);
            assert_eq!(height(200.0), large);
        }
    }
}
