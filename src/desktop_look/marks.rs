//! Tool, vendor and provider logos, drawn from the SVG files in `logos`. Sources and licenses
//! are in `scripts/packaging/licenses/logos.txt`. A logo without clear terms is a letter.

use super::bold;
use crate::scanner_report::Tool;
use eframe::egui::emath::GuiRounding;
use eframe::egui::{
    self, Align2, Color32, ColorImage, FontSelection, Id, Pos2, Rect, TextureHandle,
    TextureOptions, Ui, Vec2, pos2,
};
use vello_cpu::kurbo::{Affine, BezPath, Cap, Join, Stroke};
use vello_cpu::peniko::{Color, Fill, Gradient};
use vello_cpu::{Pixmap, RenderContext, RenderSettings, Resources};

/// What a logo stands for. The same ID can have different logos, such as Gemini CLI and the
/// Gemini models.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Mark<'a> {
    Tool(Tool),
    /// A tool in a settings list, where every logo has the color of the text.
    Listed(Tool),
    /// A model's vendor. An unknown one shows the app's own Σ.
    Vendor(Option<&'a str>),
    /// The account or plan a quota belongs to.
    Provider(&'a str),
    /// The same account or plan on the Limits page and in its settings, where Grok Build has a
    /// logo of its own.
    Limit(&'a str),
    /// The same account or plan on the taskbar and the bubble, where two shapes differ.
    Tray(&'a str),
}

pub(crate) type Logo = (&'static str, &'static str);

macro_rules! logos {
    ($($name:literal)*) => {
        fn logo(name: &str) -> Option<Logo> {
            match name {
                $($name => Some(($name, include_str!(concat!("logos/", $name, ".svg")))),)*
                _ => None,
            }
        }
        #[cfg(test)]
        const LOGOS: &[&str] = &[$($name),*];
    };
}

logos! {
    "alibaba" "amp" "antigravity" "cherrystudio" "claude" "cline" "codebuddy" "codex" "cohere"
    "commandcode" "copilot" "cursor" "deepseek" "devin" "doubao" "ernie" "gemini" "gemini-cli"
    "goose" "grok" "hermes-agent" "hunyuan" "junie" "kilo" "kimi" "kiro" "lmstudio" "manus" "meta"
    "minimax" "mistral" "newapi" "notion" "nvidia" "ollama" "openclaw" "opencode" "openrouter"
    "pi" "qoder" "qwen" "raven" "stepfun" "sub2api" "thirdparty" "tray-claude" "tray-codex" "trae" "unsloth" "volcengine" "workbuddy"
    "xai" "xiaomi" "zai"
}

/// The one logo that keeps its own colors.
const FULL_COLOR: &str = "gemini-cli";
/// The same logo in the color of the text.
const ONE_COLOR: &str = "gemini-cli-ink";

/// Xiaomi's logo is two lines of text, which can't be read below this many pixels.
const SMALLEST_XIAOMI: f32 = 28.0;

impl Mark<'_> {
    /// The logo at a size in pixels, or the letter shown in its place.
    pub(crate) fn logo(self, pixels: f32) -> Result<Logo, char> {
        let id = match self {
            Self::Tool(Tool::Gemini) => FULL_COLOR,
            Self::Tool(Tool::Grok) | Self::Provider("grok") => "xai",
            Self::Vendor(Some("xai")) => "grok",
            Self::Vendor(None) => return Err('Σ'),
            Self::Listed(Tool::Gemini) => {
                return logo(FULL_COLOR).map(|(_, svg)| (ONE_COLOR, svg)).ok_or('G');
            }
            Self::Listed(tool) => return Self::Tool(tool).logo(pixels),
            Self::Tool(tool) => tool.id(),
            Self::Tray("claude") => "tray-claude",
            Self::Tray("codex") => "tray-codex",
            // Its lines run together on a small taskbar.
            Self::Tray("minimax") if pixels < 20.0 => return Err('M'),
            Self::Vendor(Some(id)) | Self::Provider(id) | Self::Limit(id) | Self::Tray(id) => id,
        };
        logo(match id {
            "dsh" => "deepseek",
            "hermes" => "hermes-agent",
            "mcode" => "minimax",
            "mimo" => "xiaomi",
            "muse" => "meta",
            "qodercn" => "qoder",
            "zcode" | "zaiteam" => "zai",
            _ => id,
        })
        .filter(|logo| logo.0 != "xiaomi" || pixels >= SMALLEST_XIAOMI)
        .ok_or_else(|| {
            let name = match self {
                Self::Tool(tool) => tool.name(),
                _ => id,
            };
            name.chars().next().map_or('Σ', |c| c.to_ascii_uppercase())
        })
    }
}

/// Adds a logo of `size` points in the text color.
pub(crate) fn mark(ui: &mut Ui, mark: Mark<'_>, size: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    paint(
        ui,
        mark,
        rect.center(),
        size,
        ui.visuals().strong_text_color(),
    );
    response
}

/// Paints a logo of `size` points.
pub(crate) fn paint(ui: &Ui, mark: Mark<'_>, center: Pos2, size: f32, color: Color32) {
    // Drawn at the exact number of pixels, so that it stays sharp at every scale.
    let scale = ui.pixels_per_point();
    let pixels = (size * scale).round().max(1.0);
    let logo = match mark.logo(pixels) {
        Ok(logo) => logo,
        Err(letter) => {
            let text = bold(ui, letter).size(size * 1.1).color(color);
            let text = egui::WidgetText::from(text).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                FontSelection::Default,
            );
            let place = Align2::CENTER_CENTER.anchor_size(center, text.size());
            ui.painter().galley(place.min, text, color);
            return;
        }
    };
    let corner = center - Vec2::splat(pixels / scale / 2.0);
    let place = Rect::from_min_size(corner.round_to_pixels(scale), Vec2::splat(pixels / scale));
    let key = Id::unique("logo").with((logo.0, pixels as u16));
    let known = ui.data(|data| data.get_temp::<TextureHandle>(key));
    let texture = known.unwrap_or_else(|| {
        let bytes = self::pixels(logo, pixels as u16, Color32::WHITE, false);
        let image = ColorImage::from_rgba_premultiplied([pixels as usize; 2], &bytes);
        let texture = ui.ctx().load_texture(logo.0, image, TextureOptions::LINEAR);
        ui.data_mut(|data| data.insert_temp(key, texture.clone()));
        texture
    });
    let tint = if logo.0 == FULL_COLOR {
        Color32::from_white_alpha(color.a())
    } else {
        color
    };
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter().image(texture.id(), place, whole, tint);
}

fn attribute<'a>(element: &'a str, name: &str) -> Option<&'a str> {
    let start = element.find(&format!(" {name}=\""))? + name.len() + 3;
    element[start..].split('"').next()
}

/// The logo as rows of premultiplied RGBA, for windows that aren't drawn by egui. With `own`
/// it keeps the colors it has, and `ink` is for the rest.
pub(crate) fn pixels((name, svg): Logo, size: u16, ink: Color32, own: bool) -> Vec<u8> {
    // Antigravity colors the shape of a mask, which comes first. The rest isn't needed here.
    let svg = svg.split("</mask>").next().unwrap_or(svg);
    // Clip paths and gradients come last.
    let svg = svg.split("<defs>").next().unwrap_or(svg);
    let (root, shapes) = svg[svg.find("<svg").expect("Logo")..]
        .split_once('>')
        .expect("Logo");
    let view: Vec<f64> = attribute(root, "viewBox")
        .expect("Logo")
        .split(' ')
        .map(|number| number.parse().expect("Logo"))
        .collect();
    let extent = view[2].max(view[3]);
    let corner = [2, 3].map(|side| view[side - 2] - (extent - view[side]) / 2.0);
    // One thread, as in egui. The default can start a pool for each logo.
    let settings = RenderSettings {
        num_threads: 0,
        ..Default::default()
    };
    let mut canvas = RenderContext::new_with(size, size, settings);
    let shift = Affine::translate((-corner[0], -corner[1]));
    canvas.set_transform(Affine::scale(f64::from(size) / extent) * shift);
    let linear = |[start, end]: [(f64, f64); 2], stops: [(f32, u32); 3]| {
        let stops = stops.map(|(at, rgb)| {
            let [_, red, green, blue] = rgb.to_be_bytes();
            (at, Color::from_rgb8(red, green, blue))
        });
        Some(Gradient::new_linear(start, end).with_stops(stops))
    };
    let gradient = match name {
        FULL_COLOR => linear(
            [(24.0, 6.587), (0.0, 16.494)],
            [(0.0, 0xee4d5d), (0.328, 0xb381dd), (0.476, 0x207cfe)],
        ),
        "tray-codex" if own => linear(
            [(12.0, 3.0), (12.0, 21.0)],
            [(0.0, 0xb1a7ff), (0.5, 0x7a9dff), (1.0, 0x3941ff)],
        ),
        _ => None,
    };
    let lines = attribute(root, "stroke").is_some();
    for element in shapes.split('<').filter(|part| part.starts_with("path")) {
        let path = BezPath::from_svg(attribute(element, "d").expect("Logo")).expect("Logo");
        let opacity = attribute(element, "fill-opacity");
        let fill = match name {
            // The most common color in the parts that aren't read.
            "antigravity" => Some("#3186ff"),
            // White follows the text, or Kimi would vanish on a light taskbar.
            _ => attribute(element, "fill").filter(|&fill| fill != "#fff"),
        };
        let fill = fill
            .filter(|_| own)
            .and_then(|fill| Color32::from_hex(fill).ok());
        let [red, green, blue, alpha] = fill.unwrap_or(ink).to_srgba_unmultiplied();
        let color = Color::from_rgba8(red, green, blue, alpha);
        canvas.set_paint(color.multiply_alpha(opacity.map_or(1.0, |a| a.parse().expect("Logo"))));
        if let Some(gradient) = &gradient {
            canvas.set_paint(gradient.clone());
        }
        if lines || attribute(element, "fill") == Some("none") {
            let width = attribute(element, "stroke-width");
            let stroke = Stroke::new(width.map_or(2.0, |width| width.parse().expect("Logo")))
                .with_caps(Cap::Round)
                .with_join(Join::Round);
            canvas.set_stroke(stroke);
            canvas.stroke_path(&path);
        } else {
            let rule = attribute(element, "fill-rule").or_else(|| attribute(root, "fill-rule"));
            canvas.set_fill_rule(match rule {
                Some("evenodd") => Fill::EvenOdd,
                _ => Fill::NonZero,
            });
            canvas.fill_path(&path);
        }
    }
    let mut image = Pixmap::new(size, size);
    canvas.flush();
    canvas.render(&mut image, &mut Resources::new());
    image.data_as_u8_slice().to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, Pos2, RawInput, TextureId};
    use std::collections::BTreeSet;

    fn alpha(name: &str, size: u16) -> Vec<u8> {
        pixels(logo(name).unwrap(), size, Color32::BLACK, false)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| pixel[3])
            .collect()
    }

    #[test]
    fn every_logo_draws_its_shape_at_small_and_large_sizes() {
        for &name in LOGOS {
            for size in [9, 12, 17, 48] {
                let alpha = alpha(name, size);
                let ink = alpha.iter().map(|&a| f32::from(a) / 255.0).sum::<f32>();
                let share = ink / alpha.len() as f32;
                assert!((0.1..0.9).contains(&share), "{name} {size} {share}");
            }
        }
        // The frame of OpenCode has a hole, and the brackets of a custom API are lines.
        let at = |name, x: usize, y: usize| alpha(name, 24)[y * 24 + x];
        assert_eq!(at("opencode", 12, 10), 0);
        assert_eq!(at("opencode", 5, 12), 255);
        assert!(at("thirdparty", 1, 11) > 100);
        assert_eq!(at("thirdparty", 6, 11), 0);
        // LM Studio and Unsloth have lighter parts.
        for name in ["lmstudio", "unsloth"] {
            let alpha = alpha(name, 96);
            let lighter = |value: &&u8| alpha.iter().filter(|other| other == value).count() > 90;
            let shades: BTreeSet<_> = alpha.iter().filter(lighter).collect();
            assert!(shades.len() > 2, "{name} {shades:?}");
        }
    }

    #[test]
    fn only_gemini_cli_keeps_its_own_colors_outside_the_settings() {
        let own = |logo| {
            let red = Color32::from_rgb(200, 30, 30);
            let image = pixels(logo, 24, red, false);
            let mut dots = image.as_chunks::<4>().0.iter();
            dots.any(|pixel| pixel[2] > pixel[0])
        };
        for &name in LOGOS {
            assert_eq!(own(logo(name).unwrap()), name == FULL_COLOR, "{name}");
        }
        assert!(!own(Mark::Listed(Tool::Gemini).logo(24.0).unwrap()));
    }

    #[test]
    fn every_id_has_its_logo_or_a_letter() {
        let name = |mark: Mark<'_>| mark.logo(48.0).map(|logo| logo.0);
        assert_eq!(name(Mark::Tool(Tool::Gemini)), Ok("gemini-cli"));
        assert_eq!(name(Mark::Vendor(Some("gemini"))), Ok("gemini"));
        assert_eq!(name(Mark::Tool(Tool::Grok)), Ok("xai"));
        assert_eq!(name(Mark::Vendor(Some("xai"))), Ok("grok"));
        assert_eq!(name(Mark::Provider("grok")), Ok("xai"));
        assert_eq!(name(Mark::Limit("grok")), Ok("grok"));
        assert_eq!(name(Mark::Tray("grok")), Ok("grok"));
        assert_eq!(name(Mark::Tool(Tool::Mimo)), Ok("xiaomi"));
        // Its text can't be read in a list, at any scale of the screen.
        for (size, scale) in [(10.0, 1.0), (12.0, 1.0), (10.0, 2.0), (12.0, 2.0)] {
            let at = |mark: Mark<'_>| mark.logo(size * scale).map(|logo| logo.0);
            assert_eq!(at(Mark::Tool(Tool::Mimo)), Err('M'));
            assert_eq!(at(Mark::Vendor(Some("xiaomi"))), Err('X'));
            assert_eq!(at(Mark::Tool(Tool::Codex)), Ok("codex"));
        }
        assert_eq!(name(Mark::Provider("zed")), Err('Z'));
        assert_eq!(name(Mark::Tray("claude")), Ok("tray-claude"));
        assert_eq!(name(Mark::Tray("kiro")), Ok("kiro"));
        assert_eq!(name(Mark::Tray("minimax")), Ok("minimax"));
        assert_eq!(Mark::Tray("minimax").logo(16.0).err(), Some('M'));
        assert_eq!(name(Mark::Listed(Tool::Droid)), Err('F'));
        assert_eq!(name(Mark::Vendor(None)), Err('Σ'));
        let letters: Vec<_> = Tool::ALL
            .into_iter()
            .filter(|&tool| Mark::Tool(tool).logo(48.0).is_err())
            .map(Tool::id)
            .collect();
        assert_eq!(
            letters,
            [
                "zed",
                "droid",
                "omp",
                "senpi",
                "proma",
                "catpaw",
                "reasonix",
                "fx",
                "prime-agent",
                "jcode",
                "opencodereview",
                "augment",
            ]
        );
    }

    #[test]
    fn a_logo_is_loaded_once_for_each_size_and_sits_on_whole_pixels() {
        let ctx = Context::default();
        let frame = |scale: f32| {
            let mut input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.0))),
                ..RawInput::default()
            };
            let viewport = input.viewports.entry(input.viewport_id).or_default();
            viewport.native_pixels_per_point = Some(scale);
            let mut output = ctx.run_ui(input, |ui| {
                ui.add_space(3.3);
                for tool in [Tool::Claude, Tool::Codex, Tool::Claude] {
                    mark(ui, Mark::Tool(tool), 10.0);
                }
            });
            let logos: Vec<[usize; 2]> = output
                .textures_delta
                .set
                .values()
                .flatten()
                .map(|delta| delta.image.resolution())
                .filter(|size| size[0] < 64)
                .collect();
            output.textures_delta.clear();
            let mut painted = 0;
            for shape in &output.shapes {
                if shape.shape.texture_id() != TextureId::default() {
                    painted += 1;
                    let rect = shape.shape.visual_bounding_rect();
                    for edge in [rect.min.x, rect.min.y, rect.max.y] {
                        let pixel = edge * scale;
                        assert!((pixel - pixel.round()).abs() < 0.01, "{pixel}");
                    }
                }
            }
            assert_eq!(painted, 3);
            logos
        };
        assert_eq!(frame(1.0), [[10, 10]; 2]);
        assert!(frame(1.0).is_empty());
        assert_eq!(frame(1.5), [[15, 15]; 2]);
        assert!(frame(1.5).is_empty());
    }
}
