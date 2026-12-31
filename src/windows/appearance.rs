use super::background_image::BackgroundImage;
use super::dashboard_backdrop::Background;
use super::native::HWND;
use super::profile_json::{self, Saved};
use super::theme::{self, Choice};
use super::{color_picker, detail_tokens, display_options, tool_list};
use crate::desktop_locale::{self, Language, Text};
use crate::desktop_look::rows::{self, card, note, row, undo_menu};
use crate::desktop_look::{Look, icons};
use crate::desktop_ui::{Compact, Units};
use crate::usage::Tool;
use eframe::egui::{self, Color32, Context, RichText, Theme, ThemePreference, Ui};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Palette {
    pub(super) accent: Color32,
    pub(super) chart: Color32,
    pub(super) chart_bar: Color32,
    pub(super) card: Color32,
    pub(super) text: Color32,
    pub(super) secondary: Color32,
    pub(super) warning: Color32,
    pub(super) error: Color32,
    pub(super) extra_model: Color32,
    pub(super) panel: Color32,
    /// Activity shades 1 to 4 before their opacity.
    pub(super) heat: [Color32; 4],
    surface: Color32,
    overlay: Color32,
    line: Color32,
    sunken: Color32,
    selection: Color32,
    pub(super) dark: bool,
    vendors: [Color32; theme::VENDOR_COUNT],
    models: [Color32; theme::FALLBACK_MODELS.len()],
}

fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    let [red, green, blue, _] = color.to_array();
    Color32::from_rgba_unmultiplied(red, green, blue, alpha)
}

fn palette_id(theme: Theme) -> egui::Id {
    egui::Id::unique("windows-palette").with(theme)
}

impl Palette {
    /// The secondary color of labels that stand on their own, a step towards the text.
    pub(super) fn readable(self) -> Color32 {
        let [quiet, text] = [self.secondary, self.text].map(|color| color.to_array());
        let mix = |part: usize| {
            (f32::from(quiet[part]) * 0.78 + f32::from(text[part]) * 0.22).round() as u8
        };
        Color32::from_rgb(mix(0), mix(1), mix(2))
    }

    fn new(colors: theme::Colors, vendors: [Color32; theme::VENDOR_COUNT]) -> Self {
        let background = colors[theme::BACKGROUND];
        let accent = colors[theme::ACCENT];
        let chart = colors[theme::CHART];
        let [overlay, line, surface, sunken] = theme::surfaces(background);
        let dark = !theme::is_light(background);
        Self {
            accent,
            chart,
            chart_bar: if chart == theme::DEFAULT_CHART {
                theme::hex(0x6ab4f0)
            } else {
                chart
            },
            card: background.lerp_to_gamma(overlay, 0.049),
            text: colors[theme::TEXT],
            secondary: colors[theme::MUTED],
            warning: theme::hex(if dark { 0xf4a073 } else { 0x934126 }),
            error: theme::hex(if dark { 0xf47788 } else { 0xb3263c }),
            extra_model: theme::hex(if dark { 0x9ea5b0 } else { 0x535966 }),
            panel: background,
            heat: theme::heat(chart),
            surface,
            overlay,
            line,
            sunken,
            selection: background.lerp_to_gamma(accent, 0.16),
            dark,
            vendors: vendors.map(|color| theme::readable(color, colors)),
            models: theme::FALLBACK_MODELS.map(|rgb| theme::readable(theme::hex(rgb), colors)),
        }
    }

    /// The color of a surface that is on. It does not follow a custom accent.
    pub(super) fn success(self) -> Color32 {
        theme::hex(if self.dark { 0xb7ead4 } else { 0x0c7a50 })
    }

    /// The yellow of a mild warning, dark enough to read on a light window.
    pub(super) fn caution(self) -> Color32 {
        theme::hex(if self.dark { 0xf1d973 } else { 0x856500 })
    }

    pub(super) fn panel_fill(self, alpha: u8) -> Color32 {
        with_alpha(self.panel, alpha)
    }

    pub(super) fn surface_fill(self, alpha: u8) -> Color32 {
        with_alpha(self.surface, alpha)
    }

    /// Activity shades from 0, which has no use, to 4.
    pub(super) fn activity(self, level: usize) -> Color32 {
        match level {
            0 => with_alpha(self.overlay, 8),
            _ => with_alpha(self.heat[level - 1], [46, 115, 204, 255][level - 1]),
        }
    }

    pub(super) fn tool_color(self, tool: Tool) -> Color32 {
        self.vendor(tool.id())
    }

    /// The colour for a tool's display name. Rust may not know a tool from another device.
    pub(super) fn named_tool_color(self, name: &str) -> Color32 {
        Tool::ALL
            .into_iter()
            .find(|tool| tool.name() == name)
            .map_or_else(|| self.vendor("default"), |tool| self.tool_color(tool))
    }

    pub(super) fn vendor(self, id: &str) -> Color32 {
        self.vendors[theme::vendor_index(id)]
    }

    pub(super) fn model_color(self, model: &str) -> Color32 {
        theme::model_vendor(model).map_or_else(
            || self.models[theme::model_hash(model)],
            |vendor| self.vendor(vendor),
        )
    }

    pub(super) fn for_dark(dark: bool) -> Self {
        let preset = if dark { Choice::Dark } else { Choice::Light };
        Self::new(preset.colors(), theme::Settings::default().vendors())
    }

    pub(super) fn active(ctx: &Context) -> Self {
        let theme = ctx.theme();
        ctx.data(|data| data.get_temp(palette_id(theme)))
            .unwrap_or_else(|| Self::for_dark(theme == Theme::Dark))
    }

    /// The thin line around a floating surface.
    pub(super) fn outline(self) -> Color32 {
        with_alpha(self.line, 41)
    }

    pub(super) fn workspace(ui: &Ui) -> Self {
        Self::active(ui.ctx())
    }

    pub(super) fn workspace_style(self, ui: &mut Ui, controls_follow_depth: bool) {
        let depth = ui
            .ctx()
            .data(|data| data.get_temp::<u8>(depth_id()))
            .unwrap_or(0);
        let amount = f32::from(depth) / 100.0;
        let tint =
            |color: Color32, opacity: f32| with_alpha(color, (opacity * 255.0).round() as u8);
        let divider = tint(self.line, 0.10 + amount * 0.09);
        let control = if controls_follow_depth {
            tint(self.overlay, 0.03 + amount * 0.045)
        } else {
            self.card
        };
        let visuals = &mut ui.style_mut().visuals;
        visuals.override_text_color = Some(self.text);
        visuals.selection.bg_fill = self.selection;
        visuals.selection.stroke.color = self.text;
        visuals.widgets.noninteractive.bg_stroke.color = divider;
        if controls_follow_depth {
            visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, divider);
            visuals.widgets.hovered.bg_stroke.color = tint(self.line, 0.18 + amount * 0.14);
        }
        visuals.widgets.inactive.bg_fill = control;
        visuals.widgets.inactive.weak_bg_fill = control;
        visuals.widgets.hovered.weak_bg_fill = self.selection;
    }

    fn look(self) -> Look {
        Look {
            accent: self.accent,
            text: self.text,
            muted: self.secondary,
            panel: self.panel,
            sunken: self.sunken,
            surface: self.surface,
            overlay: self.overlay,
            line: self.line,
            success: self.success(),
        }
    }

    fn visuals(self) -> egui::Visuals {
        let mut visuals = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        visuals.panel_fill = self.panel;
        super::popups::style(&mut visuals, self.panel, self.look().line(0.22));
        // Text fields. Every other sunken area mixes its own strength from the plain color.
        visuals.extreme_bg_color = self.panel.lerp_to_gamma(self.sunken, 0.48);
        visuals.override_text_color = Some(self.text);
        visuals.weak_text_color = Some(self.secondary);
        visuals.warn_fg_color = self.warning;
        visuals.error_fg_color = self.error;
        visuals.selection.bg_fill = self.selection;
        visuals.selection.stroke.color = self.accent;
        // egui takes strong text from here.
        visuals.widgets.active.fg_stroke.color = self.text;
        visuals
    }
}

pub(super) fn muted(ui: &Ui) -> Color32 {
    Palette::workspace(ui).secondary
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum TextSize {
    #[default]
    Standard,
    Larger,
    Largest,
}

impl TextSize {
    pub(super) const CHOICES: [Self; 3] = [Self::Standard, Self::Larger, Self::Largest];

    fn label(self) -> Text {
        match self {
            Self::Standard => Text::FontSizeStandard,
            Self::Larger => Text::FontSizeLarger,
            Self::Largest => Text::FontSizeLargest,
        }
    }

    pub(super) fn factor(self) -> f32 {
        match self {
            Self::Standard => 1.0,
            Self::Larger => 1.1,
            Self::Largest => 1.2,
        }
    }

    pub(super) fn apply(self, ctx: &Context) {
        crate::desktop_look::set_text_scale(ctx, self.factor());
        ctx.all_styles_mut(|style| {
            // What has to fade does it with `scroll_fade`.
            style.spacing.scroll.fade.strength = 0.0;
            for (kind, font) in &mut style.text_styles {
                let size = match kind {
                    egui::TextStyle::Small => 10.0,
                    egui::TextStyle::Heading => 14.0,
                    _ => 11.0,
                };
                font.size = size * self.factor();
            }
        });
    }
}

/// Linux has no materials to choose.
const LINUX: bool = cfg!(target_os = "linux");
/// Without the blur of a material the window has to carry the text.
const DEFAULT_GLASS_OPACITY: u8 = if LINUX { 68 } else { 35 };
const SOLID_OPACITY: u8 = 96;
const DEFAULT_BACKGROUND_IMAGE_OPACITY: u8 = 28;

fn tint_alpha(percent: u8) -> u8 {
    ((u16::from(percent) * 255 + 50) / 100) as u8
}

fn depth_id() -> egui::Id {
    egui::Id::unique("windows-glass-depth")
}

/// The glass of the widget, for the windows that follow it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Glass {
    pub blur: bool,
    /// How much of the background colour is left.
    pub alpha: u8,
}

impl Glass {
    #[cfg(test)]
    pub const SOLID: Self = Self {
        blur: false,
        alpha: 255,
    };

    fn id() -> egui::Id {
        egui::Id::unique("windows-widget-glass")
    }

    /// Plain while Windows shows no transparency.
    pub(super) fn of(ctx: &Context) -> Self {
        let saved: Self = ctx
            .data(|data| data.get_temp(Self::id()))
            .unwrap_or_default();
        if super::dashboard_backdrop::transparency_allowed() {
            saved
        } else {
            Self {
                alpha: 255,
                ..Self::default()
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Profile {
    #[serde(flatten)]
    theme: theme::Settings,
    text_size: TextSize,
    zoom: Zoom,
    show_compact_token_total: bool,
    detail_tokens_use_compact_units: bool,
    compact_token_units: Units,
    glass_style: Background,
    system_glass: bool,
    glass_opacity: u8,
    glass_depth: u8,
    background_image_opacity: u8,
    #[serde(
        deserialize_with = "tool_list::earlier_rows",
        skip_serializing_if = "Option::is_none"
    )]
    tool_rows: Option<tool_list::Rows>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            theme: theme::Settings::default(),
            text_size: TextSize::default(),
            zoom: Zoom::default(),
            show_compact_token_total: false,
            detail_tokens_use_compact_units: false,
            compact_token_units: Units::default(),
            glass_style: Background::Acrylic,
            system_glass: true,
            glass_opacity: DEFAULT_GLASS_OPACITY,
            glass_depth: 0,
            background_image_opacity: DEFAULT_BACKGROUND_IMAGE_OPACITY,
            tool_rows: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub(super) struct Zoom(u8);

impl Zoom {
    const RANGE: std::ops::RangeInclusive<u8> = 70..=160;

    fn bounded(value: u8) -> Self {
        Self(value.clamp(*Self::RANGE.start(), *Self::RANGE.end()))
    }

    /// The zoom every window shows now.
    fn shown(ctx: &Context) -> Self {
        Self::bounded((ctx.zoom_factor() * 100.0).round() as u8)
    }

    /// The zoom that a key asked for in this window. A key that changes nothing stays unread.
    fn pressed(self, ctx: &Context) -> Option<Self> {
        ctx.input_mut(|input| {
            use egui::{Event, Key};
            let mut zoom = None;
            input.events.retain(|event| {
                let Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                else {
                    return true;
                };
                let held = modifiers.ctrl && !modifiers.mac_cmd
                    || cfg!(target_os = "macos") && modifiers.mac_cmd;
                if zoom.is_some() || !held || modifiers.alt {
                    return true;
                }
                let next = match key {
                    Key::Plus | Key::Equals => Self::bounded(self.0 + 10),
                    Key::Minus if !modifiers.shift => Self::bounded(self.0 - 10),
                    Key::Num0 if !modifiers.shift => Self::default(),
                    _ => return true,
                };
                if next == self {
                    return true;
                }
                zoom = Some(next);
                false
            });
            zoom
        })
    }
}

/// The zoom keys pressed in the Dashboard. The main window saves and applies them.
pub(super) fn dashboard_zoom(ctx: &Context) -> Option<Zoom> {
    Zoom::shown(ctx).pressed(ctx)
}

impl Default for Zoom {
    fn default() -> Self {
        Self(100)
    }
}

impl Profile {
    fn load(path: &Path) -> io::Result<Self> {
        let mut profile: Self = profile_json::read(path)?;
        profile.theme.migrate();
        profile.zoom = Zoom::bounded(profile.zoom.0);
        profile.glass_style = profile.glass_style.main_style();
        profile.glass_opacity = profile.glass_opacity.min(100);
        profile.glass_depth = profile.glass_depth.min(100);
        profile.background_image_opacity = profile.background_image_opacity.min(100);
        Ok(profile)
    }

    /// Shows everything except zoom, which waits for a save. Rescaling the window under a dragged
    /// slider would move the slider away from the pointer.
    fn preview(&self, ctx: &Context, system: Option<Theme>) {
        let vendors = self.theme.vendors();
        for theme in [Theme::Dark, Theme::Light] {
            let colors = self.theme.colors(system.map(|_| theme));
            let palette = Palette::new(colors, vendors);
            ctx.set_visuals_of(theme, palette.visuals());
            ctx.data_mut(|data| data.insert_temp(palette_id(theme), palette));
            palette.look().save(ctx, theme);
        }
        ctx.set_theme(if self.theme.theme == Choice::System {
            ThemePreference::System
        } else if theme::is_light(self.theme.colors(system)[theme::BACKGROUND]) {
            ThemePreference::Light
        } else {
            ThemePreference::Dark
        });
        self.text_size.apply(ctx);
        let glass = Glass {
            blur: self.system_glass,
            alpha: tint_alpha(self.glass_opacity),
        };
        ctx.data_mut(|data| {
            data.insert_temp(depth_id(), self.glass_depth);
            data.insert_temp(Glass::id(), glass);
        });
        detail_tokens::configure(
            ctx,
            self.detail_tokens_use_compact_units,
            self.compact_token_units,
        );
        ctx.request_repaint();
        ctx.request_repaint_of(super::dashboard_window::id());
    }

    fn apply(&self, ctx: &Context, system: Option<Theme>) {
        self.preview(ctx, system);
        ctx.set_zoom_factor(f32::from(self.zoom.0) / 100.0);
    }
}

/// A look chosen in the setup window. What is `None` stays as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Restyle {
    pub(super) material: Option<Background>,
    pub(super) theme: Option<Choice>,
    /// For a dark and for a light background.
    pub(super) accent: Option<[Color32; 2]>,
}

impl Restyle {
    fn applied(self, mut profile: Profile) -> Profile {
        if let Some(material) = self.material {
            let solid = material == Background::Solid;
            profile.system_glass = match material {
                Background::Transparent => LINUX,
                _ => !solid,
            };
            profile.glass_opacity = if solid {
                SOLID_OPACITY
            } else {
                DEFAULT_GLASS_OPACITY
            };
            // Elsewhere there is no style to choose.
            if cfg!(windows) {
                profile.glass_style = material;
            }
        }
        if let Some(theme) = self.theme {
            profile.theme.choose(theme);
        }
        if let Some(accent) = self.accent {
            profile.theme.set_accent(accent);
        }
        profile
    }
}

const SAVE_FAILED: &str = "Could not save appearance. Try again.";
const READ_FAILED: &str = "Could not read saved appearance settings.";

pub(super) struct Settings {
    path: PathBuf,
    fonts: super::font_settings::Settings,
    background_image: BackgroundImage,
    saved: Profile,
    /// What the app shows. It differs from `saved` while a control is being dragged or the
    /// setup window tries a look.
    draft: Profile,
    tried: Option<Profile>,
    system: Option<Theme>,
    unreadable: bool,
    message: Option<&'static str>,
    code: ThemeCode,
    /// Opens both color groups for a capture. True also scrolls to Vendor Colors.
    show_colors: Option<bool>,
    /// Whether Windows shows Acrylic where Accent Blur was chosen.
    pub(super) accent_missing: bool,
}

/// The theme code field, which shows the current palette until it is edited.
#[derive(Default)]
struct ThemeCode {
    edited: Option<String>,
    status: Option<(Text, bool)>,
    /// Frames left for the clipboard text to arrive after Paste and apply.
    pasting: u8,
}

impl Settings {
    pub(super) fn open(root: &Path, ctx: &Context) -> Self {
        let path = root.join("appearance.json");
        let (saved, unreadable) = match Profile::load(&path) {
            Ok(profile) => (profile, false),
            Err(_) => (Profile::default(), true),
        };
        let system = ctx.system_theme();
        ctx.options_mut(|options| options.zoom_with_keyboard = false);
        crate::desktop_look::follow_expand_requests(ctx);
        super::popups::install(ctx);
        saved.apply(ctx, system);
        Self {
            path,
            fonts: super::font_settings::Settings::open(root, ctx),
            background_image: BackgroundImage::new(root),
            accent_missing: false,
            saved,
            draft: saved,
            tried: None,
            system,
            unreadable,
            message: None,
            code: ThemeCode::default(),
            show_colors: None,
        }
    }

    pub(super) fn show_colors(&mut self, vendors: bool) {
        self.show_colors = Some(vendors);
    }

    pub(super) fn poll(&mut self, ctx: &Context) {
        let system = ctx.system_theme();
        if self.system != system {
            self.system = system;
            self.code = ThemeCode::default();
            // An open picker would carry its color into the other theme.
            egui::Popup::close_all(ctx);
            self.draft.preview(ctx, system);
        }
        self.settle(ctx);
    }

    pub(super) fn poll_background(&mut self, ctx: &Context) {
        self.background_image.poll(ctx);
    }

    pub(super) fn paint_background(&self, ui: &Ui, rect: egui::Rect, palette: Palette) {
        self.background_image.paint(
            ui.painter(),
            rect,
            palette,
            self.draft.background_image_opacity,
            super::chrome::corners(ui.ctx()),
        );
    }

    pub(super) fn background(&self) -> Background {
        if self.draft.system_glass {
            self.draft.glass_style
        } else {
            Background::Transparent
        }
    }

    pub(super) fn glass_tint_alpha(&self) -> u8 {
        tint_alpha(self.draft.glass_opacity)
    }

    /// The material, the theme and the accent in use, as the setup window names them.
    pub(super) fn look(&self) -> (Option<Background>, Choice, Color32) {
        let theme = &self.draft.theme;
        let colors = theme.colors(self.system);
        let shown = match theme.theme {
            Choice::System => Choice::System,
            _ if theme::is_light(colors[theme::BACKGROUND]) => Choice::Light,
            _ => Choice::Dark,
        };
        let material = match (self.draft.system_glass, self.draft.glass_style) {
            (glass, _) if LINUX => Some(if glass {
                Background::Transparent
            } else {
                Background::Solid
            }),
            (glass, _) if cfg!(target_os = "macos") => Some(if glass {
                Background::Acrylic
            } else {
                Background::Transparent
            }),
            (true, Background::MicaAlt) => Some(Background::Mica),
            (true, style) => Some(style),
            (false, _) => None,
        };
        (material, shown, colors[theme::ACCENT])
    }

    /// Shows a look without saving it, or the saved one again.
    pub(super) fn try_look(&mut self, ctx: &Context, restyle: Option<Restyle>) {
        self.draft = restyle.map_or(self.saved, |restyle| restyle.applied(self.saved));
        self.tried = restyle.map(|_| self.draft);
        self.code = ThemeCode::default();
        self.draft.preview(ctx, self.system);
    }

    /// Saves a look that was tried. Returns whether it is saved now.
    pub(super) fn keep_look(&mut self, ctx: &Context, restyle: Restyle) -> bool {
        let wanted = restyle.applied(self.saved);
        self.try_look(ctx, Some(restyle));
        self.tried = None;
        if self.draft != self.saved {
            self.save_draft(ctx);
        }
        self.saved == wanted
    }

    pub(super) fn compact_token_total(&self, tokens: u128, language: Language) -> Option<String> {
        if !self.draft.show_compact_token_total {
            return None;
        }
        let units = self.draft.compact_token_units;
        Compact { units, language }.amount(tokens as f64)
    }

    pub(super) fn text_size(&self) -> TextSize {
        self.draft.text_size
    }

    pub(super) fn summary(&self, language: Language) -> String {
        let theme = &self.draft.theme;
        let name = language.text(match Choice::matching(theme.colors(self.system)) {
            Some(preset) => choice_label(preset),
            None => Text::ThemeCustom,
        });
        match theme.vendor_colors.iter().flatten().count() {
            0 => name.to_owned(),
            count => language
                .text(Text::AppearanceSummary)
                .replace("{theme}", name)
                .replace("{vendors}", &count.to_string()),
        }
    }

    /// Saves a finished edit. A control that is still held only previews its value.
    fn settle(&mut self, ctx: &Context) {
        use egui::Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp};

        let held = [ArrowLeft, ArrowRight, ArrowUp, ArrowDown];
        if self.draft == self.saved
            || self.tried == Some(self.draft)
            || ctx.egui_is_using_pointer()
            || ctx.input(|input| held.into_iter().any(|key| input.key_down(key)))
        {
            return;
        }
        self.tried = None;
        self.save_draft(ctx);
    }

    fn save_draft(&mut self, ctx: &Context) {
        let rows = self.saved.tool_rows;
        self.draft.tool_rows = rows.filter(|_| tool_list::Rows::needed(&self.path));
        let result =
            profile_json::save(&self.path, &self.draft, &mut self.unreadable, Profile::load);
        self.message = match result {
            Ok(Saved::Written) => {
                self.saved = self.draft;
                None
            }
            Ok(Saved::Replaced) => {
                self.saved = self.draft;
                Some("The unreadable settings file was kept beside the new one.")
            }
            Ok(Saved::Loaded(loaded)) => {
                self.saved = loaded;
                Some("Loaded the saved appearance settings. Make the change again.")
            }
            Err(_) if self.unreadable => Some(READ_FAILED),
            Err(_) => Some(SAVE_FAILED),
        };
        if self.draft != self.saved {
            self.draft = self.saved;
            // The theme code it reported is no longer in use.
            self.code.status.take_if(|(_, success)| *success);
        }
        self.draft.apply(ctx, self.system);
    }

    pub(super) fn zoom_shortcuts(&mut self, ctx: &Context, recording: bool) {
        if self.unreadable || recording {
            return;
        }
        if let Some(zoom) = self.draft.zoom.pressed(ctx) {
            self.set_zoom(ctx, zoom);
        }
    }

    pub(super) fn set_zoom(&mut self, ctx: &Context, zoom: Zoom) {
        if !self.unreadable && self.draft.zoom != zoom {
            self.draft.zoom = zoom;
            self.settle(ctx);
        }
    }

    /// `usage` adds the usage display settings that another part of the app saves.
    pub(super) fn ui(
        &mut self,
        ui: &mut Ui,
        owner: HWND,
        display: &mut display_options::Settings,
        usage: impl FnOnce(&mut Ui),
    ) {
        let previous = self.draft;
        let language = desktop_locale::language(ui);
        self.theme_ui(ui, language);
        card(ui, language.text(Text::AppearanceMaterial), |ui| {
            self.glass_ui(ui, language, owner);
        });
        card(ui, language.text(Text::AppearanceType), |ui| {
            let draft = &mut self.draft;
            choice(
                ui,
                language.text(Text::FontSize),
                &mut draft.text_size,
                TextSize::CHOICES.map(|size| (size, language.text(size.label()))),
            );
            note(ui, language.text(Text::FontSizeNote));
            slider(
                ui,
                [Text::Zoom, Text::ResetZoom],
                &mut draft.zoom.0,
                Zoom::RANGE,
                5.0,
                Zoom::default().0,
            );
            self.fonts.ui(ui);
        });
        card(ui, language.text(Text::AppearanceUsage), |ui| {
            self.usage_ui(ui, language);
            usage(ui);
        });
        display.motion_ui(ui);
        self.vendor_ui(ui, language);
        display.advanced_ui(ui);
        if let Some(message) = self.message.or(self.unreadable.then_some(READ_FAILED)) {
            note(ui, message);
        }
        if previous != self.draft {
            self.message = None;
            self.draft.preview(ui.ctx(), self.system);
            self.settle(ui.ctx());
        }
    }

    fn theme_ui(&mut self, ui: &mut Ui, language: Language) {
        let system = self.system;
        let colors = self.draft.theme.colors(system);
        let base = self.draft.theme.base(system);
        let undo = (colors != base).then(|| language.text(Text::ResetAll));
        let title = language.text(Text::InterfaceTheme);
        let mut applied = false;
        let reset = rows::card_with_reset(ui, title, undo, |ui| {
            let active = if self.draft.theme.theme == Choice::System {
                Some(Choice::System)
            } else {
                Choice::matching(colors)
            };
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().interact_size.y = 24.0;
                ui.spacing_mut().button_padding = egui::vec2(9.0, 4.0);
                ui.spacing_mut().item_spacing.x = 5.0;
                for preset in Choice::ALL {
                    if chip(ui, preset, language, active == Some(preset)) {
                        self.draft.theme.choose(preset);
                    }
                }
            });
            rows::line_follows(ui, 3);
            let open = self.show_colors.map(|_| true);
            let title = language.text(Text::CustomizeTheme);
            let fold = rows::fold_row(ui, title, "", open, |ui| {
                for (index, label) in [
                    (theme::BACKGROUND, Text::ColorBackground),
                    (theme::TEXT, Text::ColorForeground),
                    (theme::MUTED, Text::ColorMuted),
                    (theme::ACCENT, Text::ColorAccent),
                    (theme::CHART, Text::ColorChart),
                ] {
                    let color = colors[index];
                    let undo = (color != base[index]).then(|| language.text(Text::ResetColor));
                    if let Some(color) =
                        color_row(ui, language.text(label), color, base[index], undo)
                    {
                        let mut colors = colors;
                        colors[index] = color;
                        self.draft.theme.set_colors(system, colors);
                    }
                }
                applied = self.code_ui(ui, language, colors);
            });
            // Closed, the card ends closer to its last line than below a row.
            rows::line_follows(ui, (8.0 * fold.openness - 8.0) as i8);
        });
        if reset {
            self.draft.theme.set_colors(system, base);
        }
        // Any other color change replaces the code, so its last message no longer applies.
        if !applied && self.draft.theme.colors(system) != colors {
            self.code = ThemeCode::default();
        }
    }

    /// Returns whether a code was applied.
    fn code_ui(&mut self, ui: &mut Ui, language: Language, colors: theme::Colors) -> bool {
        ui.add_space(9.0);
        let muted = Look::of(ui).muted;
        let label = ui.colored_label(muted, language.text(Text::ThemeCode));
        let mut code = self
            .code
            .edited
            .clone()
            .unwrap_or_else(|| theme::encode(colors));
        let mut submitted = false;
        ui.horizontal(|ui| {
            let copy = language.text(Text::ThemeCodeCopy);
            let paste = language.text(Text::ThemeCodeApply);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let pasted = rows::field_button(ui, icons::PASTE, paste).clicked();
                if pasted {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                    self.code.pasting = 3;
                }
                let copied = rows::field_button(ui, icons::COPY, copy).clicked();
                if copied {
                    ui.ctx().copy_text(code.clone());
                    self.code.status = Some((Text::ThemeCodeCopied, true));
                }
                let field = ui
                    .add(
                        rows::text_edit(&mut code)
                            .char_limit(64)
                            .font(egui::TextStyle::Monospace)
                            .hint_text(language.text(Text::ThemeCodePlaceholder))
                            .desired_width(ui.available_width()),
                    )
                    .labelled_by(label.id);
                if field.changed() {
                    self.code.edited = Some(code.clone());
                    self.code.status = None;
                }
                submitted =
                    field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            });
        });
        if self.code.pasting > 0 {
            let pasted = ui.input(|input| {
                input.events.iter().find_map(|event| match event {
                    egui::Event::Paste(text) => Some(text.clone()),
                    _ => None,
                })
            });
            if let Some(text) = pasted {
                code = text;
                submitted = true;
                self.code.pasting = 0;
            } else {
                self.code.pasting -= 1;
                if self.code.pasting == 0 {
                    self.code.status = Some((Text::ThemeCodePasteFailed, false));
                }
                ui.ctx().request_repaint();
            }
        }
        if submitted {
            self.apply_code(&code);
        }
        note(ui, language.text(Text::ThemeCodeNote));
        if let Some((status, success)) = self.code.status {
            let palette = Palette::workspace(ui);
            let color = if success {
                palette.accent
            } else {
                palette.error
            };
            ui.label(RichText::new(language.text(status)).small().color(color));
        }
        submitted && self.code.edited.is_none()
    }

    fn apply_code(&mut self, code: &str) {
        let status = match theme::decode(code) {
            Ok(colors) => {
                self.draft.theme.set_colors(self.system, colors);
                self.code.edited = None;
                (Text::ThemeCodeApplied, true)
            }
            Err(error) => {
                self.code.edited = Some(code.chars().take(64).collect());
                (
                    match error {
                        theme::CodeError::Invalid => Text::ThemeCodeInvalid,
                        theme::CodeError::Unsupported => Text::ThemeCodeUnsupported,
                    },
                    false,
                )
            }
        };
        self.code.status = Some(status);
    }

    fn glass_ui(&mut self, ui: &mut Ui, language: Language, owner: HWND) {
        if !LINUX {
            self.material_ui(ui, language);
        }
        let draft = &mut self.draft;
        slider(
            ui,
            [Text::GlassTint, Text::ResetGlassTint],
            &mut draft.glass_opacity,
            0..=100,
            1.0,
            DEFAULT_GLASS_OPACITY,
        );
        slider(
            ui,
            [Text::GlassDepth, Text::ResetGlassDepth],
            &mut draft.glass_depth,
            0..=100,
            1.0,
            0,
        );
        self.background_image.settings(ui, owner);
        if self.background_image.active() {
            slider(
                ui,
                [
                    Text::BackgroundImageOpacity,
                    Text::ResetBackgroundImageOpacity,
                ],
                &mut draft.background_image_opacity,
                0..=100,
                1.0,
                DEFAULT_BACKGROUND_IMAGE_OPACITY,
            );
        }
    }

    /// The materials that Windows draws behind the window.
    fn material_ui(&mut self, ui: &mut Ui, language: Language) {
        let draft = &mut self.draft;
        let title = language.text(Text::GlassBackdrop);
        let undo = reset_label(language, title, !draft.system_glass);
        let backdrops = [
            (true, language.text(Text::GlassBackdropSystem)),
            (false, language.text(Text::GlassBackdropTransparent)),
        ];
        if rows::choices_with_reset(
            ui,
            title,
            undo.as_deref(),
            &mut draft.system_glass,
            &backdrops,
        )
        .1
        {
            draft.system_glass = true;
        }
        if draft.system_glass && cfg!(windows) {
            let title = language.text(Text::WindowsGlassStyle);
            undo_menu(
                ui,
                title,
                &mut draft.glass_style,
                Background::MAIN_STYLES,
                |style| language.text(style.label()),
                Background::Acrylic,
            );
            if draft.glass_style == Background::Accent && self.accent_missing {
                let missing =
                    "Accent Blur is unavailable on this system, so Acrylic is being used.";
                ui.small(RichText::new(language.phrase(missing)).color(ui.visuals().warn_fg_color));
            }
        }
    }

    fn usage_ui(&mut self, ui: &mut Ui, language: Language) {
        let draft = &mut self.draft;
        for (value, label) in [
            (
                &mut draft.show_compact_token_total,
                Text::CompactTotalTokens,
            ),
            (
                &mut draft.detail_tokens_use_compact_units,
                Text::DetailCompactTokens,
            ),
        ] {
            let title = language.text(label);
            rows::undo_switch(ui, title, value, false);
        }
        note(ui, language.text(Text::DetailCompactTokensNote));
        if Units::localized_suffixes(language).is_some() {
            choice(
                ui,
                language.text(Text::CompactTokenUnits),
                &mut draft.compact_token_units,
                [
                    (Units::Western, language.text(Text::CompactUnitsWestern)),
                    (Units::Localized, language.text(Text::CompactUnitsLocalized)),
                ],
            );
        }
    }

    fn vendor_ui(&mut self, ui: &mut Ui, language: Language) {
        let overrides = &mut self.draft.theme.vendor_colors;
        let shown = self.show_colors.take();
        let title = language.text(Text::VendorColors);
        let header = rows::plain_fold_card(ui, title, shown, |ui| {
            let label = language.text(Text::ResetBrand);
            note(ui, language.text(Text::VendorColorsNote));
            if overrides.iter().any(Option::is_some) && reset(ui, label) {
                *overrides = [None; theme::VENDOR_COUNT];
            }
            egui::ScrollArea::vertical()
                .id_salt("vendor-color-list")
                .max_height(196.0)
                // egui would shrink it to 64 points inside the page scroll area.
                .min_scrolled_height(196.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for ((id, name, brand), saved) in theme::VENDORS.into_iter().zip(overrides) {
                        let name = if name.is_empty() {
                            language.text(Text::VendorOther)
                        } else {
                            name
                        };
                        let brand = theme::hex(brand);
                        let undo = saved.is_some().then_some(label);
                        let color = saved.unwrap_or(brand);
                        ui.push_id(id, |ui| {
                            // These rows have no lines between them.
                            ui.data_mut(|data| data.insert_temp(rows::divider_id(), false));
                            if let Some(color) = color_row(ui, name, color, brand, undo) {
                                *saved = (color != brand).then_some(color);
                            }
                        });
                    }
                });
        });
        if shown.is_some() && header.openness < 1.0 {
            // The scroll waits until the open groups have their full height.
            self.show_colors = shown;
            ui.ctx().request_repaint();
        } else if shown == Some(true) {
            header.response.scroll_to_me(Some(egui::Align::TOP));
        }
    }
}

fn choice_label(choice: Choice) -> Text {
    match choice {
        Choice::System => Text::ThemeSystem,
        Choice::Light => Text::Light,
        Choice::Dark => Text::Dark,
        Choice::Classic => Text::ThemeClassic,
    }
}

fn reset(ui: &mut Ui, label: &str) -> bool {
    rows::icon_button(ui, icons::UNDO, label).clicked()
}

fn reset_label(language: Language, setting: &str, changed: bool) -> Option<String> {
    changed.then(|| {
        language
            .text(Text::ResetSetting)
            .replace("{setting}", setting)
    })
}

pub(super) fn choice<T: Copy + Default + PartialEq, const N: usize>(
    ui: &mut Ui,
    title: &str,
    value: &mut T,
    choices: [(T, &str); N],
) {
    let language = desktop_locale::language(ui);
    let undo = reset_label(language, title, *value != T::default());
    let selected = choices
        .iter()
        .find(|(choice, _)| choice == value)
        .map_or("", |(_, label)| label);
    let width = rows::menu_width(ui, selected);
    if row(ui, title, undo.as_deref(), width, |ui, _| {
        let response = rows::combo(title, selected)
            .width(width)
            .truncate()
            .show_ui(ui, |ui| {
                for (choice, label) in choices {
                    ui.selectable_value(value, choice, label);
                }
            })
            .response;
        let name = format!("{title}: {selected}");
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, &name));
    }) {
        *value = T::default();
    }
}

fn slider(
    ui: &mut Ui,
    [title, undo]: [Text; 2],
    value: &mut u8,
    range: std::ops::RangeInclusive<u8>,
    step: f64,
    default: u8,
) {
    let language = desktop_locale::language(ui);
    let title = language.text(title);
    let undo = (*value != default).then(|| language.text(undo));
    if rows::slider(ui, title, undo, value, range, step).0 {
        *value = default;
    }
}

/// Returns the edited or restored colour.
fn color_row(
    ui: &mut Ui,
    name: &str,
    color: Color32,
    base: Color32,
    undo: Option<&str>,
) -> Option<Color32> {
    let mut edited = None;
    let pressed = row(ui, name, undo, 32.0, |ui, _| {
        edited = color_picker::swatch(ui, name, color);
    });
    ui.add_space(-4.0);
    if pressed { Some(base) } else { edited }
}

fn chip(ui: &mut Ui, preset: Choice, language: Language, active: bool) -> bool {
    let palette = Palette::workspace(ui);
    let dot = egui::IdSalt::new("theme-dot");
    let label = language.text(choice_label(preset));
    let (text, stroke, fill) = if active {
        (
            palette.accent,
            egui::Stroke::new(1.0, with_alpha(palette.accent, 148)),
            with_alpha(palette.accent, 20),
        )
    } else {
        let visuals = &ui.visuals().widgets;
        (
            palette.secondary,
            visuals.noninteractive.bg_stroke,
            visuals.inactive.weak_bg_fill,
        )
    };
    let chip = egui::Button::new((
        egui::Atom::custom(dot, egui::vec2(12.0, 12.0)),
        RichText::new(label).color(text),
    ))
    .corner_radius(255)
    .stroke(stroke)
    .fill(fill)
    .atom_ui(ui);
    if let Some(rect) = chip.rect(dot) {
        let (center, painter) = (rect.center(), ui.painter());
        if preset == Choice::System {
            // A half-filled circle stands for the light and dark pair.
            painter.circle_stroke(center, 5.0, egui::Stroke::new(1.0, text));
            let half = (0..=16).map(|step| {
                let angle = std::f32::consts::PI * (step as f32 / 16.0 - 0.5);
                center + 5.0 * egui::Vec2::angled(angle)
            });
            painter.add(egui::Shape::convex_polygon(
                half.collect(),
                text,
                egui::Stroke::NONE,
            ));
        } else {
            let index = if preset == Choice::Classic {
                theme::ACCENT
            } else {
                theme::BACKGROUND
            };
            let edge = egui::Stroke::new(1.0, Color32::from_black_alpha(64));
            painter.circle(center, 5.0, preset.colors()[index], edge);
        }
    }
    chip.response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), active, label)
    });
    chip.response.clicked()
}

/// Draws `content` in the smallest and the largest text size. Returns the texts that stay as they
/// are, and those that then run into another one.
#[cfg(test)]
pub(super) fn text_that_does_not_fit(
    size: egui::Vec2,
    mut content: impl FnMut(&mut Ui),
) -> (Vec<String>, Vec<String>) {
    fn collect(shape: &egui::Shape, clip: egui::Rect, found: &mut Vec<(String, f32, egui::Rect)>) {
        match shape {
            egui::Shape::Text(text) => {
                let place = text.visual_bounding_rect().intersect(clip);
                let format = &text.galley.job.sections[0].format;
                let size = format.font_id.size;
                if place.is_positive() {
                    found.push((text.galley.text().to_owned(), size, place));
                }
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, clip, found);
                }
            }
            _ => {}
        }
    }
    let [small, large] = [TextSize::Standard, TextSize::Largest].map(|text_size| {
        let ctx = Context::default();
        text_size.apply(&ctx);
        let mut found = Vec::new();
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, &mut content);
            output.textures_delta.clear();
            found.clear();
            for shape in &output.shapes {
                collect(&shape.shape, shape.clip_rect, &mut found);
            }
        }
        found
    });
    // The same words can appear in several sizes, so the largest ones are compared.
    let largest = |texts: &[(String, f32, egui::Rect)], wanted: &str| {
        let same = texts.iter().filter(|(text, ..)| text == wanted);
        same.map(|(_, size, _)| *size).fold(0.0, f32::max)
    };
    let fixed = small
        .iter()
        .filter(|(text, ..)| largest(&large, text) == largest(&small, text));
    let fixed = fixed.map(|(text, ..)| text.clone()).collect();
    let overlaps = |texts: &[(String, f32, egui::Rect)]| {
        let mut pairs = std::collections::BTreeSet::new();
        for (index, (text, _, place)) in texts.iter().enumerate() {
            for (other, _, near) in &texts[..index] {
                if place.shrink(0.5).intersects(near.shrink(0.5)) {
                    pairs.insert(format!("{other} | {text}"));
                }
            }
        }
        pairs
    };
    let before = overlaps(&small);
    let after = overlaps(&large).into_iter();
    (fixed, after.filter(|pair| !before.contains(pair)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn display() -> display_options::Settings {
        display_options::Settings::open(Path::new("no-such-folder"), &Context::default(), false)
    }

    #[test]
    fn glass_depth_restores_the_workspace_style_without_changing_tint() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("appearance.json");
        profile_json::write(&path, &serde_json::json!({ "glassOpacity": 70 })).unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        let sample = |ctx: &Context, controls_follow_depth| {
            let mut values = None;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let palette = Palette::workspace(ui);
                let prior_outline = ui.visuals().widgets.inactive.bg_stroke;
                palette.workspace_style(ui, controls_follow_depth);
                let visuals = ui.visuals();
                if controls_follow_depth {
                    assert_eq!(visuals.widgets.inactive.bg_stroke.width, 1.0);
                    assert_eq!(
                        visuals.widgets.inactive.bg_stroke.color,
                        visuals.widgets.noninteractive.bg_stroke.color
                    );
                } else {
                    assert_eq!(visuals.widgets.inactive.bg_stroke, prior_outline);
                }
                assert_eq!(visuals.override_text_color, Some(palette.text));
                assert_eq!(visuals.selection.stroke.color, palette.text);
                values = Some((
                    visuals.widgets.noninteractive.bg_stroke.color.a(),
                    visuals.widgets.hovered.bg_stroke.color.a(),
                    visuals.widgets.inactive.weak_bg_fill.a(),
                ));
            });
            output.textures_delta.clear();
            values.unwrap()
        };
        assert_eq!(sample(&ctx, true), (26, 46, 8));
        let dashboard_before = sample(&ctx, false);
        settings.draft.glass_depth = 100;
        settings.settle(&ctx);
        assert_eq!(sample(&ctx, true), (48, 82, 19));
        assert_eq!(
            sample(&ctx, false),
            (48, dashboard_before.1, dashboard_before.2)
        );

        let restarted = Context::default();
        let settings = Settings::open(root.path(), &restarted);
        assert_eq!(settings.glass_tint_alpha(), 179);
        assert_eq!(sample(&restarted, true), (48, 82, 19));
    }

    #[test]
    fn the_earlier_tool_rows_stay_until_the_tool_list_is_written() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("appearance.json");
        let rows = serde_json::json!({"order": ["claude", "codex"], "hidden": [false, true]});
        profile_json::write(&path, &serde_json::json!({ "toolRows": rows })).unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        let mut save = |opacity| {
            settings.draft = Profile {
                glass_opacity: opacity,
                ..Profile::default()
            };
            settings.settle(&ctx);
            let saved: serde_json::Value = profile_json::read(&path).unwrap();
            assert_eq!(saved["glassOpacity"], opacity);
            saved.get("toolRows").cloned()
        };
        assert_eq!(save(60), Some(rows));
        tool_list::Settings::open(root.path());
        assert_eq!(save(70), None);
        // Rows that can't be read don't cost the other settings.
        let bad = serde_json::json!({ "toolRows": {"order": ["later"]}, "glassOpacity": 60 });
        profile_json::write(&path, &bad).unwrap();
        assert_eq!(Settings::open(root.path(), &ctx).saved.glass_opacity, 60);
    }

    #[test]
    fn glass_tint_keeps_a_saved_value_across_modes_and_restart() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("appearance.json");
        profile_json::write(&path, &serde_json::json!({ "glassStyle": "mica" })).unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        assert_eq!(
            settings.glass_tint_alpha(),
            tint_alpha(DEFAULT_GLASS_OPACITY)
        );
        settings.draft.glass_opacity = 70;
        assert_eq!(settings.glass_tint_alpha(), 179);
        settings.settle(&ctx);
        let mut reopened = Settings::open(root.path(), &ctx);
        assert_eq!(reopened.glass_tint_alpha(), 179);
        reopened.draft.system_glass = false;
        reopened.settle(&ctx);
        let transparent = Settings::open(root.path(), &ctx);
        assert_eq!(transparent.background(), Background::Transparent);
        assert_eq!(transparent.glass_tint_alpha(), 179);

        profile_json::write(&path, &serde_json::json!({ "glassOpacity": 155 })).unwrap();
        assert_eq!(Settings::open(root.path(), &ctx).glass_tint_alpha(), 255);
    }

    #[test]
    fn transparent_backdrop_survives_restart_and_restores_the_saved_glass_style() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("appearance.json");
        profile_json::write(&path, &serde_json::json!({ "glassStyle": "accent" })).unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        assert_eq!(settings.background(), Background::Accent);
        settings.draft.system_glass = false;
        settings.settle(&ctx);

        let mut restarted = Settings::open(root.path(), &ctx);
        assert_eq!(restarted.background(), Background::Transparent);
        assert_eq!(restarted.saved.glass_style, Background::Accent);
        restarted.draft.system_glass = true;
        restarted.settle(&ctx);
        assert_eq!(
            Settings::open(root.path(), &ctx).background(),
            Background::Accent
        );
    }

    #[test]
    fn main_glass_style_defaults_to_acrylic_and_a_failed_save_restores_it() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("appearance.json");
        profile_json::write(&path, &serde_json::json!({ "theme": "light" })).unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        assert_eq!(settings.background(), Background::Acrylic);
        settings.draft.glass_style = Background::MicaAlt;
        settings.settle(&ctx);

        let mut reopened = Settings::open(root.path(), &ctx);
        assert_eq!(reopened.background(), Background::MicaAlt);
        assert_eq!(reopened.saved.theme.theme, Choice::Light);
        let failed_save = tempfile::tempdir().unwrap();
        reopened.path = failed_save.path().to_owned();
        reopened.draft.glass_style = Background::Accent;
        reopened.settle(&ctx);
        assert_eq!(reopened.message, Some(SAVE_FAILED));
        assert_eq!(reopened.background(), Background::MicaAlt);
        assert_eq!(
            Settings::open(root.path(), &ctx).background(),
            Background::MicaAlt
        );

        profile_json::write(&path, &serde_json::json!({ "glassStyle": "unknown" })).unwrap();
        assert_eq!(
            Settings::open(root.path(), &ctx).background(),
            Background::Acrylic
        );
    }

    #[test]
    fn compact_total_saves_independently_and_uses_the_selected_unit_threshold() {
        let root = tempfile::tempdir().unwrap();
        profile_json::write(
            &root.path().join("appearance.json"),
            &serde_json::json!({ "detailTokensUseCompactUnits": true }),
        )
        .unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        assert_eq!(
            settings.compact_token_total(12_340, Language::English),
            None
        );
        settings.draft.show_compact_token_total = true;
        settings.draft.detail_tokens_use_compact_units = false;
        settings.draft.compact_token_units = Units::Localized;
        settings.settle(&ctx);
        let reopened = Settings::open(root.path(), &ctx);
        assert!(!reopened.saved.detail_tokens_use_compact_units);
        assert_eq!(reopened.compact_token_total(999, Language::English), None);
        assert_eq!(
            reopened.compact_token_total(9_999, Language::Japanese),
            None
        );
        assert_eq!(
            reopened
                .compact_token_total(12_340, Language::English)
                .as_deref(),
            Some("12.3K"),
        );
        assert_eq!(
            reopened
                .compact_token_total(12_340, Language::Japanese)
                .as_deref(),
            Some("1.23万"),
        );
    }

    #[test]
    fn opening_appearance_preserves_an_imported_zoom_between_slider_steps() {
        let root = tempfile::tempdir().unwrap();
        profile_json::write(
            &root.path().join("appearance.json"),
            &serde_json::json!({ "zoom": 123 }),
        )
        .unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            settings.ui(
                ui,
                crate::windows::native::NO_WINDOW,
                &mut display(),
                |_| {},
            );
        });
        output.textures_delta.clear();
        assert_eq!(settings.saved.zoom.0, 123);
        assert_eq!(settings.draft.zoom.0, 123);
        assert_eq!(ctx.zoom_factor(), 1.23);
    }

    #[test]
    fn zoom_and_text_size_stay_separate_in_both_themes() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        settings.draft.text_size = TextSize::Larger;
        settings.draft.zoom = Zoom(125);
        settings.settle(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| ());
        output.textures_delta.clear();
        assert_eq!(ctx.zoom_factor(), 1.25);
        assert_eq!(
            Settings::open(root.path(), &ctx).saved.text_size,
            TextSize::Larger
        );
        assert_eq!(Settings::open(root.path(), &ctx).saved.zoom.0, 125);
        assert_eq!(Zoom::bounded(123).0, 123);
        assert_eq!(Zoom::bounded(20).0, 70);
        assert_eq!(Zoom::bounded(220).0, 160);

        settings.draft.theme.choose(Choice::Light);
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Plus,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_ui(input.clone(), |_| settings.zoom_shortcuts(&ctx, false));
        output.textures_delta.clear();
        assert_eq!(settings.saved.zoom.0, 135);
        assert_eq!(settings.saved.text_size, TextSize::Larger);
        assert_eq!(settings.saved.theme.theme, Choice::Light);
        settings.draft.theme.choose(Choice::Dark);
        settings.settle(&ctx);
        assert_eq!(
            (settings.saved.zoom, settings.saved.text_size),
            (Zoom(135), TextSize::Larger)
        );
        assert_eq!(Settings::open(root.path(), &ctx).saved.zoom.0, 135);

        // The Dashboard passes its keys on, starting from the zoom it shows.
        let mut pressed = None;
        let mut output = ctx.run_ui(input.clone(), |_| {
            pressed = dashboard_zoom(&ctx).or(pressed);
        });
        output.textures_delta.clear();
        assert_eq!(pressed, Some(Zoom(145)));
        settings.set_zoom(&ctx, Zoom(145));
        assert_eq!(Settings::open(root.path(), &ctx).saved.zoom.0, 145);

        let corrupt = b"{";
        fs::write(&settings.path, corrupt).unwrap();
        let mut unreadable = Settings::open(root.path(), &ctx);
        let mut output = ctx.run_ui(input, |_| unreadable.zoom_shortcuts(&ctx, false));
        output.textures_delta.clear();
        unreadable.set_zoom(&ctx, Zoom(90));
        assert_eq!(fs::read(settings.path).unwrap(), corrupt);
    }

    #[test]
    fn zoom_leaves_shortcut_recording_and_extra_modifiers_available() {
        use egui::{Event, Key, Modifiers};

        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        settings.draft.zoom = Zoom(125);
        settings.settle(&ctx);

        let mut check = |key, modifiers, recording, keep_event, expected_zoom| {
            let event = Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            };
            let input = egui::RawInput {
                events: vec![event.clone()],
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |_| {
                settings.zoom_shortcuts(&ctx, recording);
                let delivered = ctx.input(|input| {
                    input.events.iter().any(|event| {
                        matches!(event, Event::Key { key: delivered, modifiers: chord, pressed: true, .. }
                            if *delivered == key && *chord == modifiers)
                    })
                });
                assert_eq!(delivered, keep_event, "{key:?} {modifiers:?} recording={recording}");
            });
            output.textures_delta.clear();
            assert_eq!(settings.saved.zoom.0, expected_zoom);
        };

        let alt = Modifiers {
            alt: true,
            ..Modifiers::CTRL
        };
        let shift = Modifiers {
            shift: true,
            ..Modifiers::CTRL
        };
        check(Key::Num0, Modifiers::CTRL, true, true, 125);
        check(Key::Num0, alt, false, true, 125);
        check(Key::Num0, shift, false, true, 125);
        check(Key::Equals, shift, false, false, 135);
        check(Key::Num0, Modifiers::CTRL, false, false, 100);
        check(Key::Num0, Modifiers::CTRL, false, true, 100);
    }

    #[test]
    fn preserves_defaults_and_reopens_saved_choices() {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "token-monitor-appearance-{}-{id}",
            std::process::id()
        ));
        let ctx = Context::default();
        let mut settings = Settings::open(&root, &ctx);
        assert_eq!(ctx.theme(), Theme::Dark);
        settings.draft.theme.choose(Choice::Light);
        settings.draft.text_size = TextSize::Largest;
        settings.settle(&ctx);
        let reopened = Settings::open(&root, &ctx);
        assert_eq!(reopened.saved, settings.draft);
        assert_eq!(ctx.theme(), Theme::Light);
        fs::write(&settings.path, "{\"textSize\":7}").unwrap();
        let reset = Settings::open(&root, &ctx);
        assert!(reset.unreadable);
        assert_eq!(reset.saved, Profile::default());
        fs::remove_file(settings.path).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn system_theme_switches_palettes_without_rescaling_text() {
        let ctx = Context::default();
        Profile {
            text_size: TextSize::Largest,
            ..Profile::default()
        }
        .apply(&ctx, Some(Theme::Dark));
        let expected = 11.0 * 1.2;
        for theme in [Theme::Dark, Theme::Light, Theme::Dark] {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    system_theme: Some(theme),
                    ..Default::default()
                },
                |ui| {
                    assert_eq!(ui.visuals().dark_mode, theme == Theme::Dark);
                    let palette = Palette::workspace(ui);
                    assert_eq!(palette.dark, theme == Theme::Dark);
                    assert_eq!(ui.visuals().panel_fill, palette.panel);
                    assert_eq!(
                        ui.style().text_styles[&egui::TextStyle::Body].size,
                        expected
                    );
                },
            );
            output.textures_delta.clear();
        }
        TextSize::Standard.apply(&ctx);
        assert_eq!(
            ctx.global_style().text_styles[&egui::TextStyle::Body].size,
            11.0
        );
    }

    #[test]
    fn a_missing_system_theme_uses_the_manual_palette_until_windows_reports_one() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        assert_eq!(settings.saved.theme.theme, Choice::System);
        assert_eq!(settings.summary(Language::English), "Classic");
        for (theme, background, label) in [
            (Some(Theme::Light), 0xffffff, "Light"),
            (Some(Theme::Dark), 0x121212, "Dark"),
            (None, 0x303438, "Classic"),
        ] {
            let input = egui::RawInput {
                system_theme: theme,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |_| settings.poll(&ctx));
            output.textures_delta.clear();
            assert_eq!(Palette::active(&ctx).panel, theme::hex(background));
            assert_eq!(settings.summary(Language::English), label);
        }
        assert!(!settings.path.exists());
    }

    #[test]
    fn sunken_areas_mix_their_own_strength_from_the_plain_color() {
        let custom = |background: u32| {
            let mut colors = Choice::Light.colors();
            colors[theme::BACKGROUND] = theme::hex(background);
            colors
        };
        // A text field at 0.48 and a strip at 0.72, over the plain background.
        for (colors, sunken, field, strip) in [
            (Choice::Light.colors(), 0xbfbfbf, 0xe0e0e0, 0xd1d1d1),
            (Choice::Dark.colors(), 0x060606, 0x0c0c0c, 0x090909),
            (Choice::Classic.colors(), 0x04080d, 0x1b1f23, 0x101519),
            (custom(0xf4e8d0), 0xbcc4ce, 0xd9d7cf, 0xccced0),
            (custom(0x203040), 0x04080d, 0x131d28, 0x0c131b),
        ] {
            let palette = Palette::new(colors, theme::Settings::default().vendors());
            let look = palette.look();
            assert_eq!(look.sunken, theme::hex(sunken));
            let near = |shown: Color32, expected: u32| {
                let expected = theme::hex(expected).to_array();
                let pairs = shown.to_array().into_iter().zip(expected);
                assert!(
                    pairs.into_iter().all(|(a, b)| a.abs_diff(b) <= 1),
                    "{shown:?} {expected:?}"
                );
            };
            near(palette.visuals().extreme_bg_color, field);
            near(look.panel.blend(look.tint(look.sunken, 0.72)), strip);
        }
    }

    #[test]
    fn a_manual_palette_picks_controls_that_suit_its_background() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        settings.draft.theme.choose(Choice::Dark);
        let mut colors = settings.draft.theme.colors(None);
        colors[theme::BACKGROUND] = theme::hex(0xf0f0e0);
        settings.draft.theme.set_colors(None, colors);
        settings.draft.theme.vendor_colors[0] = Some(theme::hex(0x010203));
        settings.settle(&ctx);
        assert_eq!(ctx.theme(), Theme::Light);
        assert!(!Palette::active(&ctx).dark);
        assert_eq!(settings.summary(Language::English), "Custom · 1 custom");
        assert_eq!(Settings::open(root.path(), &ctx).saved, settings.saved);
    }

    #[test]
    fn theme_codes_apply_and_bad_codes_keep_the_palette() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        settings.draft.theme.choose(Choice::Dark);
        for (code, status) in [
            ("TM1-12", Text::ThemeCodeInvalid),
            ("TM9-1", Text::ThemeCodeUnsupported),
        ] {
            settings.apply_code(code);
            assert!(matches!(settings.code.status, Some((shown, false))
                if shown as usize == status as usize));
            assert_eq!(settings.draft.theme.theme, Choice::Dark);
        }
        settings.apply_code("tm1-1f1e1c-ffffff-1f1e1c-54524e");
        assert_eq!(settings.draft.theme.theme, Choice::Light);
        assert!(settings.code.edited.is_none());
    }

    #[test]
    fn a_held_control_previews_without_saving() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        let button = |pressed| egui::RawInput {
            events: vec![
                egui::Event::PointerMoved(egui::pos2(10.0, 10.0)),
                egui::Event::PointerButton {
                    pos: egui::pos2(10.0, 10.0),
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let mut frame = |input, glass| {
            let mut output = ctx.run_ui(input, |ui| {
                ui.allocate_response(ui.available_size(), egui::Sense::drag());
                settings.draft.glass_opacity = glass;
                settings.settle(&ctx);
            });
            output.textures_delta.clear();
            (settings.glass_tint_alpha(), settings.saved.glass_opacity)
        };
        frame(egui::RawInput::default(), DEFAULT_GLASS_OPACITY);
        assert_eq!(frame(button(true), 80), (204, DEFAULT_GLASS_OPACITY));
        assert_eq!(frame(button(false), 80), (204, 80));
    }

    #[test]
    fn a_failed_read_never_loses_the_saved_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("appearance.json");
        let ctx = Context::default();
        let saved = br#"{"theme":"light","zoom":125}"#;
        fs::write(&path, saved).unwrap();
        let locked = crate::platform::testing::shut(&path);
        let mut settings = Settings::open(root.path(), &ctx);
        assert!(settings.unreadable);
        settings.draft.glass_opacity = 70;
        settings.settle(&ctx);
        assert_eq!(settings.message, Some(READ_FAILED));
        assert_eq!(settings.draft, settings.saved);
        drop(locked);

        settings.draft.glass_opacity = 70;
        settings.settle(&ctx);
        assert!(!settings.unreadable);
        assert_eq!(settings.draft.zoom, Zoom(125));
        assert_eq!(fs::read(&path).unwrap(), saved);

        fs::write(&path, "{").unwrap();
        let mut damaged = Settings::open(root.path(), &ctx);
        damaged.draft.glass_opacity = 70;
        damaged.settle(&ctx);
        assert_eq!(
            fs::read(root.path().join("appearance.unreadable-1.json")).unwrap(),
            b"{"
        );
        assert_eq!(Settings::open(root.path(), &ctx).saved.glass_opacity, 70);
    }

    #[test]
    fn appearance_fits_a_narrow_window_in_every_language_and_text_size() {
        use egui::epaint::Shape;

        let root = tempfile::tempdir().unwrap();
        for language in [
            Language::English,
            Language::TraditionalChinese,
            Language::SimplifiedChinese,
            Language::Korean,
            Language::Japanese,
            Language::Portuguese,
            Language::Spanish,
        ] {
            for size in TextSize::CHOICES {
                for theme in [Choice::Light, Choice::Dark] {
                    let ctx = Context::default();
                    let mut locale = desktop_locale::Settings::open(root.path(), &ctx, true);
                    assert!(locale.choose(language, &ctx));
                    let mut settings = Settings::open(root.path(), &ctx);
                    settings.draft.theme.choose(theme);
                    settings.draft.text_size = size;
                    settings.draft.glass_opacity = 1;
                    settings.draft.glass_depth = 1;
                    settings.draft.preview(&ctx, None);
                    ctx.all_styles_mut(|style| style.animation_time = 0.0);
                    let screen =
                        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 2000.0));
                    let mut frame = |events| {
                        let mut width = 0.0;
                        let mut output = ctx.run_ui(
                            egui::RawInput {
                                screen_rect: Some(screen),
                                events,
                                ..Default::default()
                            },
                            |ui| {
                                let mono = egui::FontId::monospace(14.0);
                                assert!(ui.fonts_mut(|fonts| fonts.has_glyph(&mono, '↺')));
                                settings.ui(
                                    ui,
                                    crate::windows::native::NO_WINDOW,
                                    &mut display(),
                                    |_| {},
                                );
                                width = ui.min_rect().right();
                            },
                        );
                        output.textures_delta.clear();
                        assert!(width <= 320.5, "{language:?} {size:?} {width}");
                        let mut labels = Vec::new();
                        for shape in &output.shapes {
                            let Shape::Text(text) = &shape.shape else {
                                continue;
                            };
                            let rect = shape.shape.visual_bounding_rect();
                            if rect.is_finite() {
                                let elided = text.galley.elided;
                                let text = text.galley.job.text.clone();
                                assert!(!elided, "{language:?} {size:?} {text:?}");
                                // The code field scrolls its own text.
                                assert!(
                                    text.starts_with("TM1-")
                                        || rect.right() <= shape.clip_rect.right() + 0.5,
                                    "{language:?} {size:?} {text:?} {rect:?}"
                                );
                                labels.push((text, rect));
                            }
                        }
                        labels
                    };
                    let mut labels = frame(Vec::new());
                    // Open the lower group first so the upper one stays in place.
                    for (group, row) in [
                        (Text::VendorColors, Text::VendorColorsNote),
                        (Text::CustomizeTheme, Text::ColorMuted),
                    ] {
                        let find = |labels: &[(String, egui::Rect)], text| {
                            let text = language.text(text);
                            labels
                                .iter()
                                .find(|label| label.0 == text || label.0 == text.to_uppercase())
                                .map(|label| label.1)
                        };
                        let pos = find(&labels, group).unwrap().center();
                        for pressed in [true, false] {
                            frame(vec![
                                egui::Event::PointerMoved(pos),
                                egui::Event::PointerButton {
                                    pos,
                                    button: egui::PointerButton::Primary,
                                    pressed,
                                    modifiers: egui::Modifiers::NONE,
                                },
                            ]);
                        }
                        for _ in 0..2 {
                            labels = frame(Vec::new());
                        }
                        assert!(find(&labels, row).is_some(), "{language:?} {size:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn settings_sections_fit_a_narrow_window_in_every_language() {
        use super::super::*;

        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let (sender, _receiver) = mpsc::channel();
        for language in [
            Language::English,
            Language::TraditionalChinese,
            Language::SimplifiedChinese,
            Language::Korean,
            Language::Japanese,
            Language::Portuguese,
            Language::Spanish,
        ] {
            let ctx = Context::default();
            let mut locale = desktop_locale::Settings::open(path, &ctx, true);
            assert!(locale.choose(language, &ctx));
            let mut look = Settings::open(path, &ctx);
            look.draft.text_size = TextSize::Largest;
            look.draft.preview(&ctx, None);
            ctx.all_styles_mut(|style| style.animation_time = 0.0);
            // A 340-point window less its margins and the section's own.
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(292.0, 4000.0));
            let check = |name: &str, draw: &mut dyn FnMut(&mut Ui)| {
                for _ in 0..3 {
                    let (mut width, mut left) = (0.0, 0.0);
                    let input = egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| {
                        let edge = ui.max_rect().left();
                        draw(ui);
                        width = ui.min_rect().right();
                        left = ui.min_rect().left() - edge;
                    });
                    output.textures_delta.clear();
                    assert!(width <= 292.5, "{language:?} {name} {width}");
                    assert!(left >= -0.5, "{language:?} {name} {left}");
                    for shape in &output.shapes {
                        let egui::epaint::Shape::Text(text) = &shape.shape else {
                            continue;
                        };
                        let rect = shape.shape.visual_bounding_rect();
                        let shown = &text.galley.job.text;
                        // A text field scrolls the folder typed into it.
                        let cut = rect.is_finite()
                            && rect.right() > shape.clip_rect.right() + 0.5
                            && !Path::new(shown).is_absolute();
                        assert!(!text.galley.elided && !cut, "{language:?} {name} {shown:?}");
                    }
                }
            };
            let mut models = model_settings::Settings::open(path, path);
            let mut views = workspace_views::Settings::open(path, true);
            check("views", &mut |ui| views.ui(ui, &mut models, |_, _| {}));
            models.edit("gpt-5.4");
            check("models", &mut |ui| {
                models.ui(ui, std::iter::empty());
            });
            let mut collection = collection_settings::Settings::open(Config::fixture(path));
            let mut tools = tool_list::Settings::open(path);
            use super::super::tool_details::Usage;
            check("collection", &mut |ui| {
                collection.ui(
                    ui,
                    &mut tools,
                    |tool| tool == Tool::Codex,
                    |_| Usage::default(),
                );
            });
            let mut limits = limit_settings::Settings::open(path);
            check("limits", &mut |ui| {
                limits.ui(ui);
            });
            let mut dock = edge_dock::Dock::open(path, sender.clone(), true);
            check("dock", &mut |ui| {
                dock.ui(ui, &[]);
            });
            let mut bubble = bubble::Bubble::open(path, sender.clone(), true);
            check("bubble", &mut |ui| {
                bubble.ui(ui, &[]);
            });
            let mut money = currency::Settings::open(path);
            check("currency", &mut |ui| money.ui(ui));
            let mut billing = billing::Billing::open(path);
            check("billing", &mut |ui| {
                billing.settings_ui(ui, money.billing_rates());
            });
            let mut home = home::Settings::open(path);
            let mut providers = limit_providers::Providers::open(path, Default::default(), None);
            check("home", &mut |ui| {
                home.ui(ui, &mut providers);
                home.date_tab_settings(ui, &mut Period::Today);
                home.start_range_ui(ui);
            });
            let mut proxy = proxy::Settings::open(path.join("proxy.json"));
            check("proxy", &mut |ui| {
                proxy.ui(ui);
            });
            let mut releases = release_check::Settings::open(path, true);
            check("releases", &mut |ui| releases.ui(ui));
            let mut status = crate::desktop_status::Status::open(path, true);
            check("status", &mut |ui| status.settings(ui));
            let mut discord = crate::discord_presence::Presence::open(path, true);
            check("discord", &mut |ui| discord.settings(ui, None, true));
            let mut plugins = crate::desktop_plugins::Plugins::open(path, true);
            check("plugins", &mut |ui| {
                plugins.windows_settings(ui);
            });
            let mut import = crate::desktop_import::Wizard::open(path);
            check("import", &mut |ui| import.ui(ui, |_| Ok(())));
            let mut receiver = hub_receiver::Receiver::open(path, &ctx);
            check("sync", &mut |ui| {
                receiver.connection_ui(ui);
                receiver.this_device_ui(ui);
                receiver.additional_ui(ui, &mut models, None, |_| {});
            });
        }
    }

    #[test]
    fn a_drag_continues_after_the_reset_button_appears() {
        let ctx = Context::default();
        let mut value = 35;
        let mut frame = |x: f32, pressed: Option<bool>| {
            let pos = egui::pos2(x, 10.0);
            let mut events = vec![egui::Event::PointerMoved(pos)];
            events.extend(pressed.map(|pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }));
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                ui.set_width(320.0);
                let labels = [Text::GlassTint, Text::ResetGlassTint];
                slider(ui, labels, &mut value, 0..=100, 1.0, 35);
            });
            output.textures_delta.clear();
            value
        };
        frame(230.0, None);
        let pressed = frame(230.0, Some(true));
        let moved = frame(240.0, None);
        let last = frame(250.0, None);
        assert_ne!(pressed, 35);
        assert!(pressed < moved && moved < last, "{pressed} {moved} {last}");
    }

    fn key(key: egui::Key, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn pointer(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    /// Draws one frame and returns its text with the positions.
    fn draw(
        ctx: &Context,
        system_theme: Option<Theme>,
        events: Vec<egui::Event>,
        contents: impl FnMut(&mut Ui),
    ) -> Vec<(String, egui::Rect)> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 2000.0),
            )),
            system_theme,
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, contents);
        output.textures_delta.clear();
        let text = |shape: &egui::epaint::ClippedShape| match &shape.shape {
            egui::Shape::Text(text) => Some((
                text.galley.job.text.clone(),
                shape.shape.visual_bounding_rect(),
            )),
            _ => None,
        };
        output.shapes.iter().filter_map(text).collect()
    }

    /// Card titles are drawn in capitals.
    fn find(labels: &[(String, egui::Rect)], text: &str) -> Option<egui::Rect> {
        labels
            .iter()
            .find(|label| label.0 == text || label.0 == text.to_uppercase())
            .map(|label| label.1)
    }

    #[test]
    fn strong_and_error_text_stay_readable_in_every_preset() {
        for preset in [Choice::Light, Choice::Dark, Choice::Classic] {
            let palette = Palette::new(preset.colors(), theme::Settings::default().vendors());
            let visuals = palette.visuals();
            assert_eq!(visuals.strong_text_color(), palette.text);
            let pressed = visuals.widgets.active;
            for (text, background) in [
                (pressed.fg_stroke.color, pressed.weak_bg_fill),
                (pressed.fg_stroke.color, pressed.bg_fill),
                (palette.error, palette.panel),
            ] {
                let contrast = theme::contrast(text, background);
                assert!(
                    contrast >= 4.5,
                    "{preset:?} {text:?} {background:?} {contrast}"
                );
            }
        }
    }

    #[test]
    fn a_typed_percentage_applies_on_enter_or_focus_loss() {
        let ctx = Context::default();
        let mut value = 100;
        let mut frame = |events| {
            let labels = draw(&ctx, None, events, |ui| {
                ui.set_width(320.0);
                let labels = [Text::Zoom, Text::ResetZoom];
                slider(ui, labels, &mut value, Zoom::RANGE, 5.0, 100);
            });
            (value, labels)
        };
        let number = find(&frame(Vec::new()).1, "100").unwrap().center();
        for (typed, finish, applied) in [
            (["1", "2", "5"], vec![key(egui::Key::Enter, true)], 125),
            (["0", "8", "0"], pointer(egui::pos2(10.0, 400.0), true), 80),
        ] {
            frame(pointer(number, true));
            frame(pointer(number, false));
            let before = frame(Vec::new()).0;
            for digit in typed {
                assert_eq!(frame(vec![egui::Event::Text(digit.into())]).0, before);
            }
            frame(finish);
            frame(pointer(egui::pos2(10.0, 400.0), false));
            assert_eq!(frame(Vec::new()).0, applied);
        }
    }

    #[test]
    fn a_theme_switch_during_a_drag_leaves_the_other_theme_alone() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let mut settings = Settings::open(root.path(), &ctx);
        settings.show_colors(true);
        let mut frame = |system, events| {
            draw(&ctx, Some(system), events, |ui| {
                settings.poll(ui.ctx());
                settings.ui(
                    ui,
                    crate::windows::native::NO_WINDOW,
                    &mut display(),
                    |_| {},
                );
            })
        };
        frame(Theme::Dark, Vec::new());
        let labels = frame(Theme::Dark, Vec::new());
        assert!(find(&labels, Language::English.text(Text::VendorColorsNote)).is_some());
        let row = find(&labels, Language::English.text(Text::ColorAccent)).unwrap();
        let swatch = egui::pos2(370.0, row.center().y);
        frame(Theme::Dark, pointer(swatch, true));
        frame(Theme::Dark, pointer(swatch, false));
        frame(Theme::Dark, Vec::new());
        let hex = find(&frame(Theme::Dark, Vec::new()), "HEX").unwrap();
        let plane = hex.min + egui::vec2(40.0, -70.0);
        frame(Theme::Dark, pointer(plane, true));
        frame(Theme::Light, vec![egui::Event::PointerMoved(plane)]);
        let labels = frame(
            Theme::Light,
            vec![egui::Event::PointerMoved(plane + egui::vec2(9.0, 9.0))],
        );
        assert!(find(&labels, "HEX").is_none());
        frame(Theme::Light, pointer(plane, false));
        frame(Theme::Light, Vec::new());
        let saved = settings.saved.theme;
        assert_ne!(saved.colors(Some(Theme::Dark)), Choice::Dark.colors());
        assert_eq!(saved.colors(Some(Theme::Light)), Choice::Light.colors());
    }

    #[test]
    fn a_capture_opens_both_color_groups_and_reaches_vendor_colors() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        settings.show_colors(true);
        let mut page = |height| {
            draw(&ctx, None, Vec::new(), |ui| {
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .show(ui, |ui| {
                        settings.ui(
                            ui,
                            crate::windows::native::NO_WINDOW,
                            &mut display(),
                            |_| {},
                        )
                    });
            })
        };
        for _ in 0..90 {
            page(300.0);
        }
        let labels = page(300.0);
        let title = find(&labels, Language::English.text(Text::VendorColors)).unwrap();
        assert!((0.0..100.0).contains(&title.top()), "{title:?}");
        // The scroll position returns to the top after one frame.
        page(2000.0);
        let labels = page(2000.0);
        assert!(find(&labels, Language::English.text(Text::ColorMuted)).is_some());
        // The list keeps its height inside the page's own scroll area.
        assert!(find(&labels, "Hermes Agent").is_some());
        assert!(settings.show_colors.is_none());
    }

    #[test]
    fn a_held_arrow_key_saves_after_release() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        for depth in 1..=3 {
            settings.draft.glass_depth = depth;
            draw(&ctx, None, vec![key(egui::Key::ArrowRight, true)], |ui| {
                settings.poll(ui.ctx());
            });
            assert!(!settings.path.exists());
        }
        draw(&ctx, None, vec![key(egui::Key::ArrowRight, false)], |ui| {
            settings.poll(ui.ctx());
        });
        assert_eq!(Settings::open(root.path(), &ctx).saved.glass_depth, 3);
    }

    #[test]
    fn a_theme_code_is_not_reported_as_applied_after_a_failed_save_or_reload() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        let path = std::mem::replace(&mut settings.path, root.path().to_owned());
        let code = theme::encode(Choice::Light.colors());
        settings.apply_code(&code);
        settings.settle(&ctx);
        assert_eq!(settings.message, Some(SAVE_FAILED));
        assert!(settings.code.status.is_none());

        fs::write(&path, r#"{"theme":"dark"}"#).unwrap();
        settings.path = path;
        settings.unreadable = true;
        settings.apply_code(&code);
        settings.settle(&ctx);
        assert_eq!(settings.draft.theme.theme, Choice::Dark);
        assert!(settings.code.status.is_none());

        settings.apply_code(&code);
        settings.settle(&ctx);
        assert_eq!(settings.saved.theme.theme, Choice::Light);
        assert!(matches!(settings.code.status, Some((_, true))));
    }
}
