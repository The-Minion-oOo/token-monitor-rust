use super::background_image::BackgroundImage;
use super::dashboard_backdrop::Background;
use super::{detail_tokens, ordered_rows, profile_json};
use crate::desktop_locale::{self, Language, Text};
use crate::desktop_ui::ThemeChoice;
use crate::usage::Tool;
use eframe::egui::{self, Color32, Context, Theme, Ui};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::HWND;

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub(super) accent: Color32,
    pub(super) card: Color32,
    pub(super) text: Color32,
    pub(super) secondary: Color32,
    pub(super) claude: Color32,
    pub(super) extra_model: Color32,
    pub(super) model_colors: [Color32; 4],
    ide_colors: [Color32; 6],
    pub(super) activity: [Color32; 5],
    pub(super) panel: Color32,
    selection: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

const DARK_ACCENT: Color32 = rgb(132, 227, 175);
const DARK_CLAUDE: Color32 = rgb(222, 163, 102);
const LIGHT_ACCENT: Color32 = rgb(26, 108, 73);
const LIGHT_CLAUDE: Color32 = rgb(151, 78, 29);

impl Palette {
    pub(super) fn panel_fill(self, alpha: u8) -> Color32 {
        let [red, green, blue, _] = self.panel.to_array();
        Color32::from_rgba_unmultiplied(red, green, blue, alpha)
    }

    pub(super) fn tool_color(self, tool: Tool) -> Color32 {
        match tool {
            Tool::Codex => self.accent,
            Tool::Claude => self.claude,
            Tool::OpenCode => self.model_colors[1],
            Tool::Hermes => self.model_colors[2],
            Tool::Goose => self.model_colors[3],
            Tool::Cursor => self.model_colors[0],
            Tool::Copilot => self.ide_colors[0],
            Tool::Cline => self.ide_colors[1],
            Tool::Kilo => self.ide_colors[2],
            Tool::Zed => self.ide_colors[3],
            Tool::Kiro => self.ide_colors[4],
            Tool::Antigravity => self.ide_colors[5],
            Tool::Gemini => self.model_colors[2],
            Tool::Amp => self.extra_model,
            Tool::Droid => self.ide_colors[3],
            Tool::Kimi => self.ide_colors[0],
            Tool::Qwen => self.ide_colors[4],
            Tool::Grok => self.secondary,
            Tool::Pi => self.model_colors[1],
            Tool::Omp => self.ide_colors[2],
            Tool::Senpi => self.ide_colors[5],
            Tool::OpenClaw => self.claude,
            Tool::CherryStudio => self.model_colors[2],
            Tool::LmStudio => self.ide_colors[1],
            Tool::Mimo => self.model_colors[0],
            Tool::Muse => self.ide_colors[4],
            Tool::Unsloth => self.extra_model,
            Tool::CodeBuddy => self.ide_colors[0],
            Tool::WorkBuddy => self.ide_colors[5],
            Tool::Qoder => self.model_colors[0],
            Tool::QoderCn => self.model_colors[1],
            Tool::Proma => self.model_colors[3],
            Tool::CatPaw => self.claude,
            Tool::Zcode => self.ide_colors[2],
            Tool::CommandCode => self.model_colors[2],
            Tool::Reasonix => self.ide_colors[5],
            Tool::Dsh => self.accent,
            Tool::Devin => self.model_colors[0],
            Tool::Fx => self.secondary,
            Tool::Mcode => self.model_colors[3],
            Tool::Mistral => self.claude,
            Tool::PrimeAgent => self.ide_colors[4],
            Tool::Jcode => self.ide_colors[1],
            Tool::Junie => self.ide_colors[5],
            Tool::OpenCodeReview => self.ide_colors[2],
        }
    }

    pub(super) const DARK: Self = Self {
        accent: DARK_ACCENT,
        card: rgb(27, 35, 40),
        text: rgb(235, 242, 239),
        secondary: rgb(163, 180, 180),
        claude: DARK_CLAUDE,
        extra_model: rgb(89, 141, 147),
        model_colors: [
            DARK_ACCENT,
            DARK_CLAUDE,
            rgb(130, 190, 228),
            rgb(182, 157, 224),
        ],
        ide_colors: [
            rgb(180, 196, 255),
            rgb(139, 227, 215),
            rgb(240, 208, 126),
            rgb(219, 173, 139),
            rgb(220, 160, 213),
            rgb(152, 221, 143),
        ],
        activity: [
            rgb(43, 54, 62),
            rgb(36, 94, 77),
            rgb(41, 130, 96),
            rgb(66, 174, 125),
            DARK_ACCENT,
        ],
        panel: rgb(18, 24, 28),
        selection: rgb(41, 80, 64),
    };

    const LIGHT: Self = Self {
        accent: LIGHT_ACCENT,
        card: rgb(233, 240, 236),
        text: rgb(28, 41, 37),
        secondary: rgb(72, 93, 88),
        claude: LIGHT_CLAUDE,
        extra_model: rgb(32, 102, 107),
        model_colors: [
            LIGHT_ACCENT,
            LIGHT_CLAUDE,
            rgb(39, 94, 150),
            rgb(105, 72, 144),
        ],
        ide_colors: [
            rgb(60, 78, 153),
            rgb(31, 111, 106),
            rgb(119, 87, 24),
            rgb(134, 74, 47),
            rgb(132, 63, 124),
            rgb(52, 105, 47),
        ],
        activity: [
            rgb(218, 228, 225),
            rgb(160, 203, 178),
            rgb(113, 175, 141),
            rgb(68, 143, 103),
            LIGHT_ACCENT,
        ],
        panel: rgb(248, 251, 249),
        selection: rgb(198, 228, 211),
    };

    pub(super) fn of(ui: &Ui) -> Self {
        Self::for_dark(ui.visuals().dark_mode)
    }

    pub(super) fn workspace(ui: &Ui) -> Self {
        let mut palette = Self::of(ui);
        if ui.visuals().dark_mode {
            palette.panel = rgb(42, 42, 44);
            palette.card = rgb(52, 52, 55);
            palette.text = rgb(239, 239, 242);
            palette.secondary = rgb(189, 189, 194);
            palette.accent = rgb(108, 192, 211);
            palette.claude = rgb(222, 141, 110);
            palette.extra_model = rgb(158, 165, 176);
            palette.model_colors[2] = rgb(148, 208, 134);
            palette.selection = rgb(64, 71, 76);
            palette.activity = [
                rgb(59, 59, 62),
                rgb(51, 89, 110),
                rgb(61, 119, 151),
                rgb(84, 158, 188),
                palette.accent,
            ];
        } else {
            palette.panel = rgb(245, 245, 247);
            palette.card = rgb(251, 251, 252);
            palette.text = rgb(37, 37, 43);
            palette.secondary = rgb(79, 79, 88);
            palette.accent = rgb(26, 105, 127);
            palette.claude = rgb(147, 65, 38);
            palette.extra_model = rgb(83, 89, 102);
            palette.model_colors[2] = rgb(42, 117, 64);
            palette.selection = rgb(218, 227, 234);
            palette.activity = [
                rgb(224, 226, 231),
                rgb(188, 213, 226),
                rgb(147, 191, 211),
                rgb(85, 148, 183),
                palette.accent,
            ];
        }
        palette.model_colors[0] = palette.accent;
        palette.model_colors[1] = palette.claude;
        palette
    }

    pub(super) fn workspace_style(self, ui: &mut Ui, controls_follow_depth: bool) {
        let depth = ui
            .ctx()
            .data(|data| data.get_temp::<u8>(depth_id()))
            .unwrap_or(0);
        let amount = f32::from(depth) / 100.0;
        let (line, overlay) = if ui.visuals().dark_mode {
            (rgb(232, 238, 244), Color32::WHITE)
        } else {
            (rgb(24, 28, 36), rgb(15, 18, 24))
        };
        let tint = |color: Color32, opacity: f32| {
            let [red, green, blue, _] = color.to_array();
            Color32::from_rgba_unmultiplied(red, green, blue, (opacity * 255.0).round() as u8)
        };
        let divider = tint(line, 0.10 + amount * 0.09);
        let control = if controls_follow_depth {
            tint(overlay, 0.03 + amount * 0.045)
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
            visuals.widgets.hovered.bg_stroke.color = tint(line, 0.18 + amount * 0.14);
        }
        visuals.widgets.inactive.bg_fill = control;
        visuals.widgets.inactive.weak_bg_fill = control;
        visuals.widgets.hovered.weak_bg_fill = self.selection;
    }

    pub(super) fn for_dark(dark: bool) -> Self {
        if dark { Self::DARK } else { Self::LIGHT }
    }

    pub(super) fn configure(ctx: &Context) {
        for (theme, palette, mut visuals) in [
            (Theme::Dark, Self::DARK, egui::Visuals::dark()),
            (Theme::Light, Self::LIGHT, egui::Visuals::light()),
        ] {
            visuals.panel_fill = palette.panel;
            visuals.override_text_color = Some(palette.text);
            visuals.selection.bg_fill = palette.selection;
            if theme == Theme::Light {
                visuals.window_fill = palette.panel;
                visuals.selection.stroke.color = palette.accent;
            }
            ctx.set_visuals_of(theme, visuals);
        }
    }
}

pub(super) fn muted(ui: &Ui) -> Color32 {
    Palette::of(ui).secondary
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
    const CHOICES: [Self; 3] = [Self::Standard, Self::Larger, Self::Largest];

    fn name(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Larger => "Larger",
            Self::Largest => "Largest",
        }
    }

    pub(super) fn factor(self) -> f32 {
        match self {
            Self::Standard => 1.0,
            Self::Larger => 1.1,
            Self::Largest => 1.2,
        }
    }

    fn apply(self, ctx: &Context) {
        let defaults = egui::Style::default().text_styles;
        for theme in [Theme::Dark, Theme::Light] {
            ctx.style_mut_of(theme, |style| {
                style.text_styles.clone_from(&defaults);
                for font in style.text_styles.values_mut() {
                    font.size *= self.factor();
                }
            });
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct ToolRows {
    order: [Tool; 2],
    hidden: [bool; 2],
}

impl Default for ToolRows {
    fn default() -> Self {
        Self {
            order: [Tool::Codex, Tool::Claude],
            hidden: [false; 2],
        }
    }
}

impl ToolRows {
    pub(super) fn visible(self) -> impl Iterator<Item = Tool> {
        self.order
            .into_iter()
            .zip(self.hidden)
            .filter_map(|(tool, hidden)| (!hidden).then_some(tool))
    }

    fn ui(&mut self, ui: &mut Ui) {
        if let Some((from, to)) =
            ordered_rows::edit(ui, self.order.map(Tool::name), Some(&mut self.hidden))
        {
            self.order.swap(from, to);
            self.hidden.swap(from, to);
        }
    }
}

const DEFAULT_GLASS_OPACITY: u8 = 35;
const DEFAULT_BACKGROUND_IMAGE_OPACITY: u8 = 28;

fn depth_id() -> egui::Id {
    egui::Id::unique("windows-glass-depth")
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Profile {
    theme: ThemeChoice,
    text_size: TextSize,
    zoom: Zoom,
    tool_rows: ToolRows,
    show_compact_token_total: bool,
    detail_tokens_use_compact_units: bool,
    compact_token_units: detail_tokens::Units,
    glass_style: Background,
    system_glass: bool,
    glass_opacity: u8,
    glass_depth: u8,
    background_image_opacity: u8,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::default(),
            text_size: TextSize::default(),
            zoom: Zoom::default(),
            tool_rows: ToolRows::default(),
            show_compact_token_total: false,
            detail_tokens_use_compact_units: false,
            compact_token_units: detail_tokens::Units::default(),
            glass_style: Background::Acrylic,
            system_glass: true,
            glass_opacity: DEFAULT_GLASS_OPACITY,
            glass_depth: 0,
            background_image_opacity: DEFAULT_BACKGROUND_IMAGE_OPACITY,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
struct Zoom(u8);

impl Zoom {
    const RANGE: std::ops::RangeInclusive<u8> = 70..=160;

    fn bounded(value: u8) -> Self {
        Self(value.clamp(*Self::RANGE.start(), *Self::RANGE.end()))
    }
}

impl Default for Zoom {
    fn default() -> Self {
        Self(100)
    }
}

impl Profile {
    fn load(path: &Path) -> io::Result<Self> {
        let mut profile: Self = profile_json::read(path)?;
        if profile.tool_rows.order[0] == profile.tool_rows.order[1] {
            return Err(io::ErrorKind::InvalidData.into());
        }
        profile.zoom = Zoom::bounded(profile.zoom.0);
        profile.glass_style = profile.glass_style.main_style();
        profile.glass_opacity = profile.glass_opacity.min(100);
        profile.glass_depth = profile.glass_depth.min(100);
        profile.background_image_opacity = profile.background_image_opacity.min(100);
        Ok(profile)
    }

    fn apply(self, ctx: &Context) {
        ctx.set_theme(self.theme.preference());
        self.text_size.apply(ctx);
        ctx.set_zoom_factor(f32::from(self.zoom.0) / 100.0);
        let depth_changed = ctx.data_mut(|data| {
            let previous = data.get_temp::<u8>(depth_id()).unwrap_or(0);
            data.insert_temp(depth_id(), self.glass_depth);
            previous != self.glass_depth
        });
        if depth_changed {
            ctx.request_repaint_of(super::dashboard_window::id());
        }
        detail_tokens::configure(
            ctx,
            self.detail_tokens_use_compact_units,
            self.compact_token_units,
        );
        ctx.request_repaint();
    }
}

pub(super) struct Settings {
    path: PathBuf,
    background_image: BackgroundImage,
    saved: Profile,
    draft: Profile,
    unreadable: bool,
    message: Option<&'static str>,
}

impl Settings {
    pub(super) fn open(root: &Path, ctx: &Context) -> Self {
        let path = root.join("appearance.json");
        let (saved, unreadable) = match Profile::load(&path) {
            Ok(profile) => (profile, false),
            Err(_) => (Profile::default(), true),
        };
        Palette::configure(ctx);
        ctx.options_mut(|options| options.zoom_with_keyboard = false);
        saved.apply(ctx);
        Self {
            path,
            background_image: BackgroundImage::new(root),
            saved,
            draft: saved,
            unreadable,
            message: None,
        }
    }

    pub(super) fn poll_background(&mut self, ctx: &Context) {
        self.background_image.poll(ctx);
    }

    pub(super) fn paint_background(&self, ui: &Ui, rect: egui::Rect, palette: Palette) {
        self.background_image.paint(
            ui.painter(),
            rect,
            palette,
            self.saved.background_image_opacity,
        );
    }

    pub(super) fn background(&self) -> Background {
        if self.saved.system_glass {
            self.saved.glass_style
        } else {
            Background::Transparent
        }
    }

    pub(super) fn glass_tint_alpha(&self) -> u8 {
        ((u16::from(self.saved.glass_opacity) * 255 + 50) / 100) as u8
    }

    pub(super) fn compact_token_total(&self, tokens: u128, language: Language) -> Option<String> {
        if !self.saved.show_compact_token_total {
            return None;
        }
        detail_tokens::compact_amount(tokens as f64, self.saved.compact_token_units, language)
    }

    pub(super) fn tool_rows(&self) -> ToolRows {
        self.saved.tool_rows
    }

    pub(super) fn text_size(&self) -> TextSize {
        self.saved.text_size
    }

    pub(super) fn theme_name(&self, language: Language) -> &'static str {
        self.saved.theme.translated(language, "Follow Windows")
    }

    fn save(&mut self, ctx: &Context) -> io::Result<()> {
        self.save_profile(self.draft, ctx)
    }

    fn save_profile(&mut self, profile: Profile, ctx: &Context) -> io::Result<()> {
        profile_json::write(&self.path, &profile)?;
        self.saved = profile;
        self.unreadable = false;
        self.saved.apply(ctx);
        Ok(())
    }

    pub(super) fn zoom_shortcuts(&mut self, ctx: &Context, recording: bool) {
        if self.unreadable || recording {
            return;
        }
        let current = self.saved.zoom;
        let pressed = ctx.input_mut(|input| {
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
                if zoom.is_some() || !modifiers.ctrl || modifiers.alt || modifiers.mac_cmd {
                    return true;
                }
                let next = match key {
                    Key::Plus | Key::Equals => Zoom::bounded(current.0 + 10),
                    Key::Minus if !modifiers.shift => Zoom::bounded(current.0 - 10),
                    Key::Num0 if !modifiers.shift => Zoom::default(),
                    _ => return true,
                };
                if next == current {
                    return true;
                }
                zoom = Some(next);
                false
            });
            zoom
        });
        let Some(zoom) = pressed else {
            return;
        };
        let profile = Profile { zoom, ..self.saved };
        if self.save_profile(profile, ctx).is_err() {
            self.message = Some("Could not save appearance. Try again.");
        } else if self.draft.zoom == current {
            self.draft.zoom = zoom;
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, owner: HWND) {
        let previous = self.draft;
        let language = desktop_locale::language(ui);
        ui.strong(if language == Language::English {
            "Interface theme"
        } else {
            language.text(Text::Theme)
        });
        ui.horizontal_wrapped(|ui| {
            for theme in ThemeChoice::CHOICES {
                ui.selectable_value(
                    &mut self.draft.theme,
                    theme,
                    theme.translated(language, "Follow Windows"),
                );
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Text size");
            for size in TextSize::CHOICES {
                ui.selectable_value(&mut self.draft.text_size, size, size.name());
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Zoom");
            ui.add(
                egui::Slider::new(&mut self.draft.zoom.0, Zoom::RANGE)
                    .step_by(5.0)
                    .clamping(egui::SliderClamping::Edits)
                    .suffix("%"),
            );
            if ui.button("Reset zoom").clicked() {
                self.draft.zoom = Zoom::default();
            }
        });
        ui.add_space(10.0);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(language.text(Text::GlassBackdrop));
            ui.selectable_value(
                &mut self.draft.system_glass,
                true,
                language.text(Text::GlassBackdropSystem),
            );
            ui.selectable_value(
                &mut self.draft.system_glass,
                false,
                language.text(Text::GlassBackdropTransparent),
            );
        });
        if self.draft.system_glass {
            egui::ComboBox::from_label(language.text(Text::WindowsGlassStyle))
                .selected_text(language.text(self.draft.glass_style.label()))
                .show_ui(ui, |ui| {
                    for style in Background::MAIN_STYLES {
                        ui.selectable_value(
                            &mut self.draft.glass_style,
                            style,
                            language.text(style.label()),
                        );
                    }
                });
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::Slider::new(&mut self.draft.glass_opacity, 0..=100)
                    .text(language.text(Text::GlassTint))
                    .suffix("%"),
            );
            if ui.button(language.text(Text::ResetGlassTint)).clicked() {
                self.draft.glass_opacity = DEFAULT_GLASS_OPACITY;
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::Slider::new(&mut self.draft.glass_depth, 0..=100)
                    .text(language.text(Text::GlassDepth))
                    .suffix("%"),
            );
            if ui.button(language.text(Text::ResetGlassDepth)).clicked() {
                self.draft.glass_depth = 0;
            }
        });
        self.background_image.settings(ui, owner);
        if self.background_image.active() {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::Slider::new(&mut self.draft.background_image_opacity, 0..=100)
                        .text(language.text(Text::BackgroundImageOpacity))
                        .suffix("%"),
                );
                if ui
                    .button(language.text(Text::ResetBackgroundImageOpacity))
                    .clicked()
                {
                    self.draft.background_image_opacity = DEFAULT_BACKGROUND_IMAGE_OPACITY;
                }
            });
        }
        ui.checkbox(
            &mut self.draft.show_compact_token_total,
            "Show compact token total",
        );
        ui.checkbox(
            &mut self.draft.detail_tokens_use_compact_units,
            "Compact detail tokens",
        );
        ui.small("Click any detail count to switch between compact and exact numbers.");
        if let Some([small, large]) = detail_tokens::Units::localized_suffixes(language) {
            ui.horizontal_wrapped(|ui| {
                ui.label("Compact token units");
                ui.radio_value(
                    &mut self.draft.compact_token_units,
                    detail_tokens::Units::Western,
                    "International (K/M/B)",
                );
                ui.radio_value(
                    &mut self.draft.compact_token_units,
                    detail_tokens::Units::Localized,
                    format!("East Asian ({small}/{large})"),
                );
            });
        }
        ui.add_space(10.0);
        ui.separator();
        ui.heading("Tool rows");
        ui.label("Choose which tools appear in Home and Dashboard summaries.");
        self.draft.tool_rows.ui(ui);
        if previous != self.draft {
            self.message = None;
        }
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.draft != self.saved || self.unreadable,
                    egui::Button::new("Save appearance"),
                )
                .clicked()
            {
                self.message = Some(match self.save(ui.ctx()) {
                    Ok(()) => "Appearance saved.",
                    Err(_) => "Could not save appearance. Try again.",
                });
            }
            if ui.button("Reset defaults").clicked() {
                self.draft = Profile::default();
                self.message = None;
            }
        });
        if let Some(message) = self.message.or(self
            .unreadable
            .then_some("Could not read saved appearance settings."))
        {
            ui.label(egui::RichText::new(message).color(muted(ui)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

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
        assert_eq!(sample(&ctx, true), (26, 46, 8));
        settings.save(&ctx).unwrap();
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
    fn glass_tint_keeps_a_saved_value_across_modes_and_restart() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("appearance.json");
        profile_json::write(&path, &serde_json::json!({ "glassStyle": "mica" })).unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        assert_eq!(settings.glass_tint_alpha(), 89);
        settings.draft.glass_opacity = 70;
        assert_eq!(settings.glass_tint_alpha(), 89);
        settings.save(&ctx).unwrap();
        let mut reopened = Settings::open(root.path(), &ctx);
        assert_eq!(reopened.glass_tint_alpha(), 179);
        reopened.draft.system_glass = false;
        reopened.save(&ctx).unwrap();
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
        assert_eq!(settings.background(), Background::Accent);
        settings.save(&ctx).unwrap();

        let mut restarted = Settings::open(root.path(), &ctx);
        assert_eq!(restarted.background(), Background::Transparent);
        assert_eq!(restarted.saved.glass_style, Background::Accent);
        restarted.draft.system_glass = true;
        restarted.save(&ctx).unwrap();
        assert_eq!(
            Settings::open(root.path(), &ctx).background(),
            Background::Accent
        );
    }

    #[test]
    fn main_glass_style_defaults_to_acrylic_and_takes_effect_only_after_save() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("appearance.json");
        profile_json::write(&path, &serde_json::json!({ "theme": "light" })).unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        assert_eq!(settings.background(), Background::Acrylic);
        settings.draft.glass_style = Background::MicaAlt;
        assert_eq!(settings.background(), Background::Acrylic);
        settings.save(&ctx).unwrap();

        let mut reopened = Settings::open(root.path(), &ctx);
        assert_eq!(reopened.background(), Background::MicaAlt);
        assert_eq!(reopened.saved.theme, ThemeChoice::Light);
        let failed_save = tempfile::tempdir().unwrap();
        reopened.path = failed_save.path().to_owned();
        reopened.draft.glass_style = Background::Accent;
        assert!(reopened.save(&ctx).is_err());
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
        settings.draft.compact_token_units = detail_tokens::Units::Localized;
        settings.save(&ctx).unwrap();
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
            settings.ui(ui, std::ptr::null_mut());
        });
        output.textures_delta.clear();
        assert_eq!(settings.saved.zoom.0, 123);
        assert_eq!(settings.draft.zoom.0, 123);
        assert_eq!(ctx.zoom_factor(), 1.23);
    }

    #[test]
    fn zoom_saves_separately_from_text_size_and_keeps_other_draft_changes() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        let initial_theme = settings.saved.theme;
        settings.draft.text_size = TextSize::Larger;
        settings.draft.zoom = Zoom(125);
        settings.save(&ctx).unwrap();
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

        settings.draft.theme = ThemeChoice::Light;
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
        assert_eq!(settings.saved.theme, initial_theme);
        assert_eq!(settings.draft.theme, ThemeChoice::Light);
        assert_eq!(Settings::open(root.path(), &ctx).saved.zoom.0, 135);

        let corrupt = b"{";
        fs::write(&settings.path, corrupt).unwrap();
        let mut unreadable = Settings::open(root.path(), &ctx);
        let mut output = ctx.run_ui(input, |_| unreadable.zoom_shortcuts(&ctx, false));
        output.textures_delta.clear();
        assert_eq!(fs::read(settings.path).unwrap(), corrupt);
    }

    #[test]
    fn zoom_leaves_shortcut_recording_and_extra_modifiers_available() {
        use egui::{Event, Key, Modifiers};

        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut settings = Settings::open(root.path(), &ctx);
        settings.draft.zoom = Zoom(125);
        settings.save(&ctx).unwrap();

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
    fn preserves_defaults_and_reopens_saved_tool_choices() {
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
        assert_eq!(
            settings.tool_rows().visible().collect::<Vec<_>>(),
            [Tool::Codex, Tool::Claude]
        );
        settings.draft.theme = ThemeChoice::Light;
        settings.draft.text_size = TextSize::Largest;
        settings.draft.tool_rows = ToolRows {
            order: [Tool::Claude, Tool::Codex],
            hidden: [false, true],
        };
        settings.save(&ctx).unwrap();
        let reopened = Settings::open(&root, &ctx);
        assert_eq!(reopened.saved, settings.draft);
        assert_eq!(
            reopened.tool_rows().visible().collect::<Vec<_>>(),
            [Tool::Claude]
        );
        assert_eq!(ctx.theme(), Theme::Light);
        let bad = Profile {
            tool_rows: ToolRows {
                order: [Tool::Claude; 2],
                hidden: [false; 2],
            },
            ..settings.saved
        };
        profile_json::write(&settings.path, &bad).unwrap();
        let reset = Settings::open(&root, &ctx);
        assert!(reset.unreadable);
        assert_eq!(reset.saved, Profile::default());
        fs::remove_file(settings.path).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn system_theme_switches_palettes_without_rescaling_text() {
        let ctx = Context::default();
        Palette::configure(&ctx);
        Profile {
            theme: ThemeChoice::System,
            text_size: TextSize::Largest,
            ..Profile::default()
        }
        .apply(&ctx);
        let expected = egui::Style::default().text_styles[&egui::TextStyle::Body].size * 1.2;
        for theme in [Theme::Dark, Theme::Light, Theme::Dark] {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    system_theme: Some(theme),
                    ..Default::default()
                },
                |ui| {
                    assert_eq!(ui.visuals().dark_mode, theme == Theme::Dark);
                    let palette = Palette::of(ui);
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
            ctx.global_style().text_styles,
            egui::Style::default().text_styles
        );
    }
}
