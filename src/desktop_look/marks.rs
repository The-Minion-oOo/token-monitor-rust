//! Tool, vendor and provider logos, drawn from the SVG files in `logos`. Sources and licenses
//! are in `scripts/packaging/licenses/logos.txt`. A logo whose terms forbid it is a letter.

use super::bold;
use crate::scanner_report::Tool;
use eframe::egui::emath::GuiRounding;
use eframe::egui::{
    self, Align2, Color32, ColorImage, FontSelection, Id, Pos2, Rect, TextureHandle,
    TextureOptions, Ui, Vec2, pos2,
};
use std::sync::LazyLock;
use vello_cpu::filter_effects::{EdgeMode, Filter, FilterPrimitive};
use vello_cpu::kurbo::{Affine, BezPath, Cap, Circle, Join, Shape, Stroke};
use vello_cpu::peniko::{Color, Fill, Gradient};
use vello_cpu::{Pixmap, RenderContext, RenderSettings, Resources};

/// What a logo stands for. The same ID can have different logos, such as Gemini CLI and the
/// Gemini models.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Mark<'a> {
    Tool(Tool),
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
    "alibaba" "amp" "antigravity" "catpaw" "cherrystudio" "claude" "cline" "codebuddy" "codex"
    "cohere" "commandcode" "copilot" "cursor" "deepseek" "devin" "doubao" "droid" "ernie" "fx"
    "gemini" "gemini-cli" "github" "goose" "grok" "hark" "hermes-agent" "hunyuan" "jcode" "junie"
    "kilo" "kimi" "kiro" "lmstudio" "longcat" "manus" "meta" "minimax" "mistral" "newapi" "notion"
    "nvidia" "ollama" "omp" "openclaw" "opencode" "opencodereview" "opendesign" "openrouter" "os-apple" "os-linux" "pi"
    "prime-agent" "proma" "qoder" "qwen" "raven" "reasonix" "stepfun" "sub2api" "system-cpu"
    "system-disk" "system-fleet" "system-gpu" "system-memory" "system-network" "system-storage"
    "thinkingmachines" "thirdparty" "tray-claude" "tray-codex" "trae" "typesafe" "unsloth" "vercel"
    "volcengine" "workbuddy" "xai" "xiaomi" "zai" "zed"
}

impl Mark<'_> {
    /// The logo, or the letter shown in its place.
    pub(crate) fn logo(self) -> Result<Logo, char> {
        let id = match self {
            Self::Tool(Tool::Gemini) => "gemini-cli",
            Self::Tool(Tool::Grok) | Self::Provider("grok") => "xai",
            Self::Vendor(Some("xai")) => "grok",
            Self::Vendor(None) => return Err('Σ'),
            Self::Tool(tool) => tool.id(),
            Self::Tray("claude") => "tray-claude",
            Self::Tray("codex") => "tray-codex",
            Self::Vendor(Some(id)) | Self::Provider(id) | Self::Limit(id) | Self::Tray(id) => id,
        };
        logo(match id {
            "dsh" => "deepseek",
            "factory" => "droid",
            "hermes" => "hermes-agent",
            "mcode" => "minimax",
            "mimo" => "xiaomi",
            "muse" => "meta",
            "openai" => "codex",
            "qodercn" => "qoder",
            "zcode" | "zaiteam" => "zai",
            _ => id,
        })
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
    let logo = match mark.logo() {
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
    // Zed only allows its logo in blue, black and white.
    let color = match logo.0 {
        "zed" if color.intensity() < 0.5 => Color32::BLACK,
        "zed" => Color32::WHITE,
        _ => color,
    };
    paint_logo(ui, logo, center, pixels, false, color);
}

/// Paints one of the logos that belong to no tool, vendor or provider.
pub(crate) fn paint_named(ui: &Ui, name: &str, center: Pos2, size: f32, color: Color32) {
    let pixels = (size * ui.pixels_per_point()).round().max(1.0);
    let logo = logo(name).expect("Logo");
    paint_logo(ui, logo, center, pixels, false, color);
}

/// Paints the app icon, which has its own colors for a light and a dark theme.
pub(crate) fn paint_app(ui: &Ui, area: Rect) {
    let pixels = (area.width() * ui.pixels_per_point()).round().max(1.0);
    let logo = app(pixels, !ui.visuals().dark_mode);
    paint_logo(ui, logo, area.center(), pixels, true, Color32::WHITE);
}

/// The Σ of the app icon without its tile, for the title of a window. The part that is white
/// on the icon takes the color of the text, so it also shows in a light theme.
const SIGN: [Logo; 2] = [
    ("sign", include_str!("logos/sign.svg")),
    ("sign-top", include_str!("logos/sign-top.svg")),
];

pub(crate) fn paint_sign(ui: &Ui, area: Rect, text: Color32) {
    let pixels = (area.width() * ui.pixels_per_point()).round().max(1.0);
    let [sign, top] = SIGN;
    paint_logo(ui, sign, area.center(), pixels, true, Color32::WHITE);
    paint_logo(ui, top, area.center(), pixels, false, text);
}

/// The app icon. A small one has a larger Σ and no border, which would only blur. The light
/// one has a white tile, and the part of the Σ that is white on the dark one is dark.
pub(crate) fn app(pixels: f32, light: bool) -> Logo {
    const DARK: [Logo; 2] = [
        ("app-small", include_str!("logos/app-small.svg")),
        (
            "app",
            include_str!("../../scripts/packaging/token-monitor-rust.svg"),
        ),
    ];
    static LIGHT: LazyLock<[String; 2]> = LazyLock::new(|| {
        DARK.map(|(_, svg)| {
            let svg = svg.replace("#fff", "#0b1220").replace("#05070c", "#ffffff");
            svg.replace("#263041", "#cbd5e1")
        })
    });
    let size = usize::from(pixels >= 64.0);
    if light {
        (["app-small-light", "app-light"][size], &LIGHT[size])
    } else {
        DARK[size]
    }
}

/// The app icon as rows of RGBA, for the system.
pub(crate) fn app_icon(size: u16, light: bool) -> Vec<u8> {
    let mut icon = pixels(app(size.into(), light), size, Color32::WHITE, true);
    for pixel in icon.as_chunks_mut().0 {
        let [r, g, b, a] = *pixel;
        *pixel = Color32::from_rgba_premultiplied(r, g, b, a).to_srgba_unmultiplied();
    }
    icon
}

/// The Σ without its tile as rows of RGBA, for the menu bar of a Mac. It has the room around it
/// that the icons beside it have. `ink` is for the part that is white on the icon.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn sign_icon(size: u16, ink: Color32) -> Vec<u8> {
    let own = size * 3 / 4;
    let [sign, top] = SIGN;
    let layers = [
        pixels(sign, own, Color32::WHITE, true),
        pixels(top, own, ink, false),
    ];
    let mut icon = vec![0; usize::from(size) * usize::from(size) * 4];
    let edge = usize::from(size - own) / 2;
    for layer in &layers {
        for (index, pixel) in layer.as_chunks::<4>().0.iter().enumerate() {
            let own = usize::from(own);
            let at = (index / own + edge) * usize::from(size) + index % own + edge;
            let below = &mut icon.as_chunks_mut::<4>().0[at];
            for (below, above) in below.iter_mut().zip(pixel) {
                let left = u16::from(*below) * u16::from(255 - pixel[3]) / 255;
                *below = above.saturating_add(left as u8);
            }
        }
    }
    for pixel in icon.as_chunks_mut().0 {
        let [r, g, b, a] = *pixel;
        *pixel = Color32::from_rgba_premultiplied(r, g, b, a).to_srgba_unmultiplied();
    }
    icon
}

/// Paints a logo as wide as this many pixels. Each size is loaded once.
fn paint_logo(ui: &Ui, logo: Logo, center: Pos2, pixels: f32, own: bool, color: Color32) {
    let scale = ui.pixels_per_point();
    let corner = center - Vec2::splat(pixels / scale / 2.0);
    let place = Rect::from_min_size(corner.round_to_pixels(scale), Vec2::splat(pixels / scale));
    let key = Id::unique("logo").with((logo.0, pixels as u16));
    let known = ui.data(|data| data.get_temp::<TextureHandle>(key));
    let texture = known.unwrap_or_else(|| {
        let bytes = self::pixels(logo, pixels as u16, Color32::WHITE, own);
        let image = ColorImage::from_rgba_premultiplied([pixels as usize; 2], &bytes);
        let texture = ui.ctx().load_texture(logo.0, image, TextureOptions::LINEAR);
        ui.data_mut(|data| data.insert_temp(key, texture.clone()));
        texture
    });
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter().image(texture.id(), place, whole, color);
}

fn attribute<'a>(element: &'a str, name: &str) -> Option<&'a str> {
    let start = element.find(&format!(" {name}=\""))? + name.len() + 3;
    element[start..].split('"').next()
}

/// The logo as rows of premultiplied RGBA, for windows that aren't drawn by egui. With `own`
/// it keeps the colors it has, and `ink` is for the rest.
pub(crate) fn pixels((name, svg): Logo, size: u16, ink: Color32, own: bool) -> Vec<u8> {
    // Antigravity's shape is a mask, which comes first. Its colors are blurred circles below.
    let blurs: Vec<f32> = svg
        .split("stdDeviation=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next()?.parse().ok())
        .collect();
    let blurred = own && !blurs.is_empty();
    let shape = if own {
        None
    } else {
        svg.split("</mask>").next()
    };
    let svg = shape.unwrap_or(svg);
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
    let gradient = match name {
        "tray-codex" => Some((
            (12.0, 3.0),
            (12.0, 21.0),
            [0xb1a7ff_u32, 0x7a9dff, 0x3941ff],
        )),
        "omp" => Some(((0.0, 0.0), (24.0, 24.0), [0xed4abf, 0x9b4dff, 0x5ad8e6])),
        _ => None,
    };
    let gradient = gradient.filter(|_| own).map(|(from, to, colors)| {
        let mut at = -0.5;
        let stops = colors.map(|rgb| {
            let [_, red, green, blue] = rgb.to_be_bytes();
            at += 0.5;
            (at, Color::from_rgb8(red, green, blue))
        });
        Gradient::new_linear(from, to).with_stops(stops)
    });
    let lines = attribute(root, "stroke").is_some();
    let number = |element, name| attribute(element, name)?.parse::<f64>().ok();
    let elements = shapes.split('<').filter_map(|part| {
        let path = if part.starts_with("path") {
            BezPath::from_svg(attribute(part, "d")?).expect("Logo")
        } else if part.starts_with("circle") {
            let center = (number(part, "cx")?, number(part, "cy")?);
            Circle::new(center, number(part, "r")?).to_path(0.1)
        } else {
            return None;
        };
        Some((part, path))
    });
    for (index, (element, path)) in elements.enumerate() {
        if blurred && index == 0 {
            canvas.push_clip_layer(&path);
            continue;
        }
        let blur = blurs.get(index.wrapping_sub(1)).filter(|_| blurred);
        if let Some(&blur) = blur {
            canvas.push_filter_layer(Filter::from_primitive(FilterPrimitive::GaussianBlur {
                std_deviation_x: blur,
                std_deviation_y: blur,
                edge_mode: EdgeMode::None,
            }));
        }
        let opacity = attribute(element, "fill-opacity");
        // White follows the text, or Kimi would vanish on a light taskbar.
        let fill = attribute(element, "fill")
            .filter(|&fill| own && fill != "#fff")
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
        if blur.is_some() {
            canvas.pop_layer();
        }
    }
    if blurred {
        canvas.pop_layer();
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
    fn the_menu_bar_sign_has_no_tile_and_takes_the_ink() {
        for ink in [Color32::BLACK, Color32::WHITE] {
            let icon = sign_icon(44, ink);
            let (pixels, _) = icon.as_chunks::<4>();
            assert_eq!(pixels.len(), 44 * 44);
            assert!(pixels[..44 * 5].iter().all(|pixel| pixel[3] == 0));
            let [r, g, b, _] = ink.to_array();
            assert!(pixels.contains(&[r, g, b, 255]));
        }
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
    fn every_logo_takes_the_color_of_the_text() {
        let red = Color32::from_rgb(200, 30, 30);
        for &name in LOGOS {
            let image = pixels(logo(name).unwrap(), 24, red, false);
            let mut dots = image.as_chunks::<4>().0.iter();
            assert!(dots.all(|pixel| pixel[2] <= pixel[0]), "{name}");
        }
    }

    #[test]
    fn every_id_has_its_logo_or_a_letter() {
        let name = |mark: Mark<'_>| mark.logo().map(|logo| logo.0);
        assert_eq!(name(Mark::Tool(Tool::Gemini)), Ok("gemini-cli"));
        assert_eq!(name(Mark::Vendor(Some("gemini"))), Ok("gemini"));
        assert_eq!(name(Mark::Vendor(Some("longcat"))), Ok("longcat"));
        assert_eq!(name(Mark::Tool(Tool::Grok)), Ok("xai"));
        assert_eq!(name(Mark::Vendor(Some("xai"))), Ok("grok"));
        assert_eq!(name(Mark::Provider("grok")), Ok("xai"));
        assert_eq!(name(Mark::Limit("grok")), Ok("grok"));
        assert_eq!(name(Mark::Tray("grok")), Ok("grok"));
        assert_eq!(name(Mark::Tool(Tool::Mimo)), Ok("xiaomi"));
        assert_eq!(name(Mark::Vendor(Some("xiaomi"))), Ok("xiaomi"));
        assert_eq!(name(Mark::Provider("zed")), Ok("zed"));
        assert_eq!(name(Mark::Tray("claude")), Ok("tray-claude"));
        assert_eq!(name(Mark::Tray("kiro")), Ok("kiro"));
        assert_eq!(name(Mark::Tray("minimax")), Ok("minimax"));
        assert_eq!(name(Mark::Tool(Tool::Droid)), Ok("droid"));
        assert_eq!(name(Mark::Provider("factory")), Ok("droid"));
        assert_eq!(name(Mark::Vendor(None)), Err('Σ'));
        let letters: Vec<_> = Tool::ALL
            .into_iter()
            .filter(|&tool| Mark::Tool(tool).logo().is_err())
            .map(Tool::id)
            .collect();
        assert_eq!(letters, ["senpi", "augment"]);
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

    #[test]
    fn the_app_icon_has_the_same_logo_in_every_size() {
        let [small, large] = [48.0, 256.0].map(|size| app(size, false));
        let shapes = |(_, svg): Logo| Vec::from_iter(svg.lines().rev().skip(1).take(3));
        assert_ne!(small.0, large.0);
        assert_eq!(shapes(small), shapes(large));
        for size in [16, 20, 24, 32, 48, 256] {
            let light = app_icon(size, true);
            let light = light.as_chunks::<4>().0;
            for color in [[255; 3], [0x0b, 0x12, 0x20], [0x58, 0xaa, 0xff]] {
                assert!(
                    light.iter().any(|dot| dot[..3] == color),
                    "{size} {color:?}"
                );
            }
            let icon = app_icon(size, false);
            let dots = icon.as_chunks::<4>().0;
            assert_eq!(dots.len(), usize::from(size).pow(2));
            // The tile reaches every side, and its corners are round.
            let middle = usize::from(size / 2);
            assert!(dots[middle][3] == 255 && dots[0][3] < 128, "{size}");
            for color in [[255; 3], [0x58, 0xaa, 0xff], [0x1a, 0x6c, 0xf0]] {
                assert!(dots.iter().any(|dot| dot[..3] == color), "{size} {color:?}");
            }
        }
    }

    #[test]
    fn the_sign_in_a_title_has_the_shapes_of_the_icon_and_no_tile() {
        let icon = app(48.0, false).1;
        for (_, svg) in SIGN {
            let shapes = svg
                .lines()
                .filter_map(|line| attribute(line.trim_start(), "d"));
            for shape in shapes {
                assert!(icon.contains(shape), "{shape}");
            }
        }
        let [sign, top] = SIGN.map(|logo| self::pixels(logo, 16, Color32::WHITE, logo.0 == "sign"));
        let shown = |bytes: &[u8]| {
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|dot| dot[3] > 0)
                .count()
        };
        // The corners and most of the area stay clear.
        assert!((20..160).contains(&shown(&sign)) && (8..80).contains(&shown(&top)));
        assert_eq!((sign[3], top[16 * 16 * 4 - 1]), (0, 0));
    }

    /// Explorer reads the icon of Windows from the exe, and Finder that of macOS from the app.
    mod files {
        use super::*;
        use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder, imageops};

        const ICO: &str = "scripts/packaging/token-monitor-rust.ico";
        const ICNS: &str = "scripts/packaging/token-monitor-rust.icns";
        const WINDOWS: [u16; 8] = [16, 20, 24, 32, 40, 48, 64, 256];
        const MACOS: [(&str, u16); 8] = [
            ("ic11", 32),
            ("ic12", 64),
            ("ic07", 128),
            ("ic13", 256),
            ("ic08", 256),
            ("ic14", 512),
            ("ic09", 512),
            ("ic10", 1024),
        ];

        fn drawn(size: u16) -> image::RgbaImage {
            image::RgbaImage::from_raw(size.into(), size.into(), app_icon(size, false)).unwrap()
        }

        /// Apple leaves a margin around the tile, which is 824 of 1024 pixels wide.
        fn with_margin(size: u16) -> image::RgbaImage {
            let tile = (f32::from(size) * 412.0 / 1024.0).round() as u16 * 2;
            let mut icon = image::RgbaImage::new(size.into(), size.into());
            let margin = i64::from((size - tile) / 2);
            imageops::replace(&mut icon, &drawn(tile), margin, margin);
            icon
        }

        fn png(icon: &image::RgbaImage) -> Vec<u8> {
            let mut file = Vec::new();
            let (width, height) = icon.dimensions();
            let encoder = PngEncoder::new(&mut file);
            let kind = ExtendedColorType::Rgba8;
            encoder.write_image(icon, width, height, kind).unwrap();
            file
        }

        #[test]
        #[ignore = "Writes both files after a change of the drawing"]
        fn write_the_icon_files() {
            let pictures = WINDOWS.map(|size| png(&drawn(size)));
            let mut file = [0, 1, WINDOWS.len() as u16].map(u16::to_le_bytes).concat();
            let mut start = 6 + 16 * WINDOWS.len();
            for (size, picture) in WINDOWS.into_iter().zip(&pictures) {
                // A byte has no room for 256, which is written as 0.
                file.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
                file.extend(
                    [picture.len(), start]
                        .map(|n| (n as u32).to_le_bytes())
                        .concat(),
                );
                start += picture.len();
            }
            file.extend(pictures.concat());
            std::fs::write(ICO, file).unwrap();

            let mut file = Vec::new();
            for (kind, size) in MACOS {
                let picture = png(&with_margin(size));
                file.extend(kind.bytes());
                file.extend((picture.len() as u32 + 8).to_be_bytes());
                file.extend(picture);
            }
            let mut whole = b"icns".to_vec();
            whole.extend((file.len() as u32 + 8).to_be_bytes());
            whole.extend(file);
            std::fs::write(ICNS, whole).unwrap();
        }

        #[test]
        fn the_icon_files_have_the_picture_the_app_draws() {
            let same = |file: &[u8], drawn: image::RgbaImage| {
                let read = image::load_from_memory(file).unwrap().into_rgba8();
                assert_eq!(read.dimensions(), drawn.dimensions());
                // Another processor may round differently.
                let mut pairs = read.iter().zip(drawn.iter());
                assert!(
                    pairs.all(|(a, b)| a.abs_diff(*b) <= 3),
                    "{:?}",
                    drawn.width()
                );
            };
            let file = std::fs::read(ICO).unwrap();
            assert_eq!(usize::from(file[4]), WINDOWS.len());
            for (entry, size) in file[6..].chunks(16).zip(WINDOWS) {
                let number = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap());
                let picture = &file[number(12) as usize..][..number(8) as usize];
                assert_eq!(entry[0], size as u8);
                same(picture, drawn(size));
            }
            let mut file = &std::fs::read(ICNS).unwrap()[8..];
            for (kind, size) in MACOS {
                let length = u32::from_be_bytes(file[4..8].try_into().unwrap()) as usize;
                assert_eq!(&file[..4], kind.as_bytes());
                same(&file[8..length], with_margin(size));
                file = &file[length..];
            }
            assert!(file.is_empty());
        }
    }
}
