//! Interface palettes, vendor colours and theme codes, matching the Javis v0.108.0 tables.

use eframe::egui::{Color32, Theme};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub(super) const ACCENT: usize = 0;
pub(super) const CHART: usize = 1;
pub(super) const BACKGROUND: usize = 2;
pub(super) const TEXT: usize = 3;
pub(super) const MUTED: usize = 4;

/// Accent, chart, background, text and muted text.
pub(super) type Colors = [Color32; 5];
/// One optional override per interface colour or per `VENDORS` row.
pub(super) type Overrides<const N: usize> = [Option<Color32>; N];

const COLOR_KEYS: [&str; 5] = ["accent", "chart", "bg", "text", "muted"];
/// Theme codes put the chart colour last because TM1 has no field for it.
const CODE_ORDER: [usize; 5] = [ACCENT, BACKGROUND, TEXT, MUTED, CHART];

pub(super) const fn hex(rgb: u32) -> Color32 {
    let [_, r, g, b] = rgb.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

pub(super) const DEFAULT_CHART: Color32 = hex(0x73bdf5);
const LIGHT: Colors = [
    hex(0x1f1e1c),
    DEFAULT_CHART,
    hex(0xffffff),
    hex(0x1f1e1c),
    hex(0x54524e),
];
const DARK: Colors = [
    hex(0xecebe8),
    DEFAULT_CHART,
    hex(0x121212),
    hex(0xecebe8),
    hex(0xa3a19f),
];
const CLASSIC: Colors = [
    hex(0xb7ead4),
    DEFAULT_CHART,
    hex(0x303438),
    hex(0xeef5fb),
    hex(0xa3adbb),
];

/// The selected chip. A manual palette remembers the preset it started from.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Choice {
    #[default]
    System,
    Light,
    Dark,
    Classic,
}

impl Choice {
    pub(super) const ALL: [Self; 4] = [Self::System, Self::Light, Self::Dark, Self::Classic];

    pub(super) fn colors(self) -> Colors {
        match self {
            Self::Light => LIGHT,
            Self::Dark => DARK,
            Self::System | Self::Classic => CLASSIC,
        }
    }

    /// The preset these colours match exactly.
    pub(super) fn matching(colors: Colors) -> Option<Self> {
        [Self::Light, Self::Dark, Self::Classic]
            .into_iter()
            .find(|preset| preset.colors() == colors)
    }
}

pub(super) fn merged<const N: usize>(base: [Color32; N], overrides: &Overrides<N>) -> [Color32; N] {
    std::array::from_fn(|index| overrides[index].unwrap_or(base[index]))
}

/// The colours that differ from a base palette.
pub(super) fn difference<const N: usize>(colors: [Color32; N], base: [Color32; N]) -> Overrides<N> {
    std::array::from_fn(|index| (colors[index] != base[index]).then_some(colors[index]))
}

/// The theme choice with its saved colours. Manual colours are stored against Classic. The two
/// system palettes are stored against Light and Dark.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Settings {
    pub(super) theme: Choice,
    #[serde(with = "by_name")]
    theme_colors: Overrides<5>,
    #[serde(with = "by_name")]
    light_colors: Overrides<5>,
    #[serde(with = "by_name")]
    dark_colors: Overrides<5>,
    #[serde(with = "by_name")]
    pub(super) vendor_colors: Overrides<VENDOR_COUNT>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Choice::System,
            theme_colors: [None; 5],
            light_colors: [None; 5],
            dark_colors: [None; 5],
            vendor_colors: [None; VENDOR_COUNT],
        }
    }
}

impl Settings {
    /// Older profiles saved Light or Dark by name alone.
    pub(super) fn migrate(&mut self) {
        if self.theme_colors == [None; 5] {
            self.theme_colors = difference(self.theme.colors(), CLASSIC);
        }
    }

    fn follows(&self, system: Option<Theme>) -> Option<Theme> {
        system.filter(|_| self.theme == Choice::System)
    }

    /// The colours a reset restores.
    pub(super) fn base(&self, system: Option<Theme>) -> Colors {
        match self.follows(system) {
            Some(Theme::Light) => LIGHT,
            Some(Theme::Dark) => DARK,
            None => self.theme.colors(),
        }
    }

    /// Follow system uses the manual palette while Windows reports no theme.
    pub(super) fn colors(&self, system: Option<Theme>) -> Colors {
        match self.follows(system) {
            Some(Theme::Light) => merged(LIGHT, &self.light_colors),
            Some(Theme::Dark) => merged(DARK, &self.dark_colors),
            None => merged(CLASSIC, &self.theme_colors),
        }
    }

    pub(super) fn set_colors(&mut self, system: Option<Theme>, colors: Colors) {
        match self.follows(system) {
            Some(Theme::Light) => self.light_colors = difference(colors, LIGHT),
            Some(Theme::Dark) => self.dark_colors = difference(colors, DARK),
            None => {
                self.theme_colors = difference(colors, CLASSIC);
                // A manual palette equal to a preset becomes that preset.
                if self.theme != Choice::System
                    && let Some(preset) = Choice::matching(colors)
                {
                    self.theme = preset;
                }
            }
        }
    }

    pub(super) fn choose(&mut self, choice: Choice) {
        self.theme = choice;
        if choice != Choice::System {
            self.theme_colors = difference(choice.colors(), CLASSIC);
        }
    }

    /// Sets the accent for dark and for light backgrounds. The other colors stay.
    pub(super) fn set_accent(&mut self, [dark, light]: [Color32; 2]) {
        if self.theme == Choice::System {
            self.dark_colors[ACCENT] = (dark != DARK[ACCENT]).then_some(dark);
            self.light_colors[ACCENT] = (light != LIGHT[ACCENT]).then_some(light);
        } else {
            let mut colors = self.colors(None);
            let on_light = is_light(colors[BACKGROUND]);
            colors[ACCENT] = if on_light { light } else { dark };
            self.set_colors(None, colors);
        }
    }

    pub(super) fn vendors(&self) -> [Color32; VENDOR_COUNT] {
        merged(VENDORS.map(|(_, _, rgb)| hex(rgb)), &self.vendor_colors)
    }
}

/// Reads six digits with or without `#`.
pub(super) fn parse_hex(text: &str) -> Option<Color32> {
    let text = text.trim();
    let digits = text.strip_prefix('#').unwrap_or(text);
    (digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(digits, 16).ok().map(hex))
        .flatten()
}

pub(super) fn digits(color: Color32) -> String {
    let [r, g, b, _] = color.to_array();
    format!("{r:02X}{g:02X}{b:02X}")
}

/// TM1 leaves out the default chart colour. TM2 adds a custom one.
pub(super) fn encode(colors: Colors) -> String {
    let custom_chart = colors[CHART] != DEFAULT_CHART;
    let fields = if custom_chart { 5 } else { 4 };
    let mut code = String::from(if custom_chart { "TM2" } else { "TM1" });
    for index in &CODE_ORDER[..fields] {
        code.push('-');
        code.push_str(&digits(colors[*index]));
    }
    code
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum CodeError {
    Invalid,
    Unsupported,
}

pub(super) fn decode(code: &str) -> Result<Colors, CodeError> {
    let mut fields = code.trim().split('-');
    let version = fields.next().unwrap_or_default().to_ascii_uppercase();
    let count = match version.strip_prefix("TM") {
        Some("1") => 4,
        Some("2") => 5,
        Some(digits) if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) => {
            return Err(CodeError::Unsupported);
        }
        _ => return Err(CodeError::Invalid),
    };
    let mut colors = CLASSIC;
    for index in &CODE_ORDER[..count] {
        colors[*index] = fields
            .next()
            .filter(|field| field.len() == 6)
            .and_then(parse_hex)
            .ok_or(CodeError::Invalid)?;
    }
    match fields.next() {
        Some(_) => Err(CodeError::Invalid),
        None => Ok(colors),
    }
}

pub(super) fn is_light(color: Color32) -> bool {
    let [r, g, b, _] = color.to_array().map(f32::from);
    (0.299 * r + 0.587 * g + 0.114 * b) / 255.0 > 0.6
}

/// Overlay, line, panel and sunken surfaces for a background.
pub(super) fn surfaces(background: Color32) -> [Color32; 4] {
    if background == LIGHT[BACKGROUND] {
        [0x1f1e1c, 0x1f1e1c, 0xffffff, 0xbfbfbf].map(hex)
    } else if background == DARK[BACKGROUND] {
        [0xecebe8, 0xecebe8, 0x1e1e1e, 0x060606].map(hex)
    } else if is_light(background) {
        [0x0f1218, 0x181c24, 0xffffff, 0xbcc4ce].map(hex)
    } else {
        [0xffffff, 0xe8eef4, 0x10151e, 0x04080d].map(hex)
    }
}

/// The four activity shades, from light use to heavy use.
pub(super) fn heat(chart: Color32) -> [Color32; 4] {
    if chart == DEFAULT_CHART {
        return [0x5aaaff, 0x78beff, 0x96d2ff, 0xb4e6ff].map(hex);
    }
    let [r, g, b, _] = chart.to_array().map(f32::from);
    [0.0, 0.18, 0.36, 0.54].map(|tint| {
        let [r, g, b] = [r, g, b].map(|channel| (channel + (255.0 - channel) * tint).round() as u8);
        Color32::from_rgb(r, g, b)
    })
}

/// The WCAG contrast ratio.
pub(super) fn contrast(a: Color32, b: Color32) -> f32 {
    let luminance = |color: Color32| {
        let [r, g, b, _] = color.to_array().map(|channel| {
            let channel = f32::from(channel) / 255.0;
            if channel <= 0.03928 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let (a, b) = (luminance(a), luminance(b));
    a.max(b) / a.min(b)
}

/// Swaps in the text colour when a vendor colour would vanish into the background.
pub(super) fn readable(color: Color32, colors: Colors) -> Color32 {
    if contrast(color, colors[BACKGROUND]) < 1.8 {
        colors[TEXT]
    } else {
        color
    }
}

pub(super) const FALLBACK_MODELS: [u32; 6] =
    [0x6ab4f0, 0x5fbf8a, 0xa57df0, 0xd97bc4, 0xf0d66a, 0xf06a7b];

/// Picks a stable fallback for a model with no known vendor.
pub(super) fn model_hash(model: &str) -> usize {
    let hash = model
        .to_lowercase()
        .encode_utf16()
        .fold(0_i32, |hash, unit| {
            hash.wrapping_mul(31).wrapping_add(i32::from(unit))
        });
    hash.unsigned_abs() as usize % FALLBACK_MODELS.len()
}

pub(super) fn model_vendor(model: &str) -> Option<&'static str> {
    let name = model.to_lowercase();
    let any = |parts: &[&str]| parts.iter().any(|part| name.contains(part));
    let word = |part: &str| {
        name.match_indices(part)
            .any(|(at, _)| !name[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_'))
    };
    let words = || name.split(|c: char| !c.is_ascii_alphanumeric());
    let reasoning = |series: &str| {
        name.match_indices(series).any(|(at, _)| {
            let rest = &name[at + series.len()..];
            at == 0 && (rest.is_empty() || rest.starts_with('-'))
                || ["-mini", "-pro", "-preview"]
                    .iter()
                    .any(|kind| rest.starts_with(kind))
        })
    };
    let ernie = name
        .rsplit('/')
        .next()
        .and_then(|last| last.trim_start().strip_prefix("ernie"))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '_', '.', ':', ' ']));
    let muse = || {
        words().zip(words().skip(1)).any(|(first, second)| {
            first == "muse" && ["spark", "wonder", "glimmer", "image", "voice"].contains(&second)
        })
    };
    let hy = name
        .match_indices("hy")
        .any(|(at, _)| name[at + 2..].starts_with(|c: char| c.is_ascii_digit()));
    Some(if name == "auto" || name == "cursor-auto" {
        "cursor"
    } else if ernie {
        "ernie"
    } else if any(&["claude", "anthropic", "sonnet", "opus", "haiku"]) {
        "claude"
    } else if any(&["gpt", "openai", "codex"]) || ["o1", "o3", "o4"].into_iter().any(reasoning) {
        "codex"
    } else if any(&["gemini", "gemma", "google"]) {
        "gemini"
    } else if any(&["grok", "xai"]) {
        "xai"
    } else if any(&["deepseek"]) {
        "deepseek"
    } else if any(&["nemotron", "nvidia"]) {
        "nvidia"
    } else if any(&["llama", "meta"]) || muse() {
        "meta"
    } else if any(&["mistral", "mixtral", "codestral"]) {
        "mistral"
    } else if any(&["qwen", "qwq", "qvq", "qmodel"]) {
        "qwen"
    } else if any(&["kimi", "moonshot", "k2d6-agent", "k3-agent"])
        || words().any(|word| ["k2", "k3"].contains(&word))
    {
        "kimi"
    } else if any(&["chatglm", "z.ai", "zhipu"])
        || word("glm-")
        || words().any(|word| word == "zai")
    {
        "zai"
    } else if any(&["cohere", "command-r"]) {
        "cohere"
    } else if any(&["mimo", "xiaomi"]) {
        "xiaomi"
    } else if any(&["minimax"]) || word("abab") {
        "minimax"
    } else if any(&["doubao"]) || word("seed-") || words().next_back() == Some("seed") {
        "doubao"
    } else if any(&["stepfun", "step-"]) {
        "stepfun"
    } else if hy || any(&["hunyuan"]) {
        "hunyuan"
    } else if name.starts_with("swe-") || name.starts_with("swe_") || any(&["devin", "cognition"]) {
        "devin"
    } else if any(&[
        "inkling",
        "thinkingmachines",
        "thinking machines",
        "thinking-machines",
    ]) {
        "thinkingmachines"
    } else if name == "big-pickle" {
        "opencode"
    } else {
        return None;
    })
}

/// The row for a tool or model vendor, or the last row for any other id.
pub(super) fn vendor_index(id: &str) -> usize {
    VENDORS
        .iter()
        .position(|(vendor, ..)| *vendor == id)
        .unwrap_or(VENDOR_COUNT - 1)
}

/// Saves colour overrides as `#RRGGBB` by name.
mod by_name {
    use super::*;

    fn name<const N: usize>(index: usize) -> &'static str {
        if N == VENDOR_COUNT {
            VENDORS[index].0
        } else {
            COLOR_KEYS[index]
        }
    }

    pub(super) fn serialize<S: Serializer, const N: usize>(
        overrides: &Overrides<N>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_map(overrides.iter().enumerate().filter_map(|(index, color)| {
            Some((name::<N>(index), format!("#{}", digits((*color)?))))
        }))
    }

    /// Drops unknown keys and anything other than `#RRGGBB`.
    pub(super) fn deserialize<'de, D: Deserializer<'de>, const N: usize>(
        deserializer: D,
    ) -> Result<Overrides<N>, D::Error> {
        let saved = serde_json::Value::deserialize(deserializer)?;
        Ok(std::array::from_fn(|index| {
            let value = saved.get(name::<N>(index))?.as_str()?.trim();
            value.starts_with('#').then(|| parse_hex(value)).flatten()
        }))
    }
}

pub(super) const VENDOR_COUNT: usize = 73;

/// Id, label and brand colour in picker order. The last row colours every other tool. Moonshot
/// is left out until Rust shows its limits. Its models use the Kimi row.
pub(super) const VENDORS: [(&str, &str, u32); VENDOR_COUNT] = [
    ("claude", "Claude", 0xcc7c5e),
    ("codex", "Codex", 0x49a3b0),
    ("opencode", "OpenCode", 0x000000),
    ("hermes", "Hermes Agent", 0xd4af37),
    ("openclaw", "OpenClaw", 0xff4d4d),
    ("cursor", "Cursor", 0x000000),
    ("antigravity", "Antigravity", 0x4285f4),
    ("gemini", "Gemini", 0x4285f4),
    ("cline", "Cline", 0x9d4edd),
    ("amp", "Amp", 0xf34e3f),
    ("droid", "Factory Droid", 0x000000),
    ("kimi", "Kimi", 0x16191e),
    ("qwen", "Qwen", 0x615ced),
    ("grok", "Grok Build", 0x000000),
    ("copilot", "GitHub Copilot", 0x000000),
    ("pi", "Pi", 0x000000),
    ("omp", "Oh My Pi", 0xed4abf),
    ("senpi", "OmO Native", 0x00d4ff),
    ("goose", "Goose", 0xffffff),
    ("zed", "Zed", 0x4173e7),
    ("kilo", "Kilo", 0xf8f676),
    ("commandcode", "Command Code", 0x8c4edd),
    ("mimo", "Xiaomi MiMo", 0x000000),
    ("muse", "Muse Code", 0x0866ff),
    ("zcode", "ZCode", 0x000000),
    ("kiro", "Kiro", 0x9046ff),
    ("codebuddy", "CodeBuddy", 0x6c4dff),
    ("workbuddy", "WorkBuddy", 0x0dc8a5),
    ("proma", "Proma", 0x000000),
    ("catpaw", "CatPaw", 0x00ffa2),
    ("qoder", "Qoder", 0x2adb5c),
    ("qodercn", "Qoder CN", 0x2adb5c),
    ("reasonix", "Reasonix", 0x4d6bfe),
    ("dsh", "DeepSeek Harness", 0x4d6bfe),
    ("cherrystudio", "Cherry Studio", 0xea5e5d),
    ("lmstudio", "LM Studio", 0x6c5ce7),
    ("unsloth", "Unsloth", 0x40b85a),
    ("devin", "Devin", 0x000000),
    ("fx", "fx", 0x000000),
    ("mcode", "MiniMax Code", 0xf23f5d),
    ("mistral", "Mistral Vibe", 0xfa520f),
    ("prime-agent", "Prime Agent", 0x000000),
    ("jcode", "Jcode", 0x000000),
    ("junie", "Junie", 0x47e054),
    ("opencodereview", "OpenCodeReview", 0x2bde5e),
    ("raven", "Raven", 0xd99400),
    ("augment", "Augment Code", 0x1aa049),
    ("openrouter", "OpenRouter", 0x6566f1),
    ("deepseek", "DeepSeek", 0x4d6bfe),
    ("ernie", "ERNIE", 0x167adf),
    ("xai", "xAI", 0x000000),
    ("meta", "Meta", 0x1d65c1),
    ("zai", "GLM", 0x000000),
    ("zaiteam", "GLM Team", 0x000000),
    ("cohere", "Cohere", 0x39594d),
    ("xiaomi", "Xiaomi", 0x000000),
    ("minimax", "MiniMax", 0xf23f5d),
    ("doubao", "Doubao", 0x1e37fc),
    ("hunyuan", "Hunyuan", 0x0053e0),
    ("volcengine", "Volcengine", 0x006eff),
    ("ollama", "Ollama", 0x888888),
    ("trae", "Trae CN", 0x32f08c),
    ("alibaba", "Alibaba Cloud", 0x615ced),
    ("stepfun", "StepFun", 0x000000),
    ("nvidia", "NVIDIA", 0x74b71b),
    ("thinkingmachines", "Thinking Machines", 0x000000),
    ("typesafe", "TypeSafe", 0x000000),
    ("notion", "Notion AI", 0xffffff),
    ("manus", "Manus", 0xffffff),
    ("hark", "Hark", 0x1c1c1c),
    ("opendesign", "OpenDesign", 0xffffff),
    ("thirdparty", "Third-party APIs", 0x8090a6),
    ("default", "", 0x6ab4f0),
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn color(settings: &Settings, system: Option<Theme>, index: usize) -> String {
        digits(settings.colors(system)[index])
    }

    #[test]
    fn presets_match_the_reference_tables() {
        for (choice, code) in [
            (Choice::Light, "TM1-1F1E1C-FFFFFF-1F1E1C-54524E"),
            (Choice::Dark, "TM1-ECEBE8-121212-ECEBE8-A3A19F"),
            (Choice::Classic, "TM1-B7EAD4-303438-EEF5FB-A3ADBB"),
        ] {
            assert_eq!(encode(choice.colors()), code);
            assert_eq!(decode(code), Ok(choice.colors()));
            assert_eq!(Choice::matching(choice.colors()), Some(choice));
            assert_eq!(digits(choice.colors()[CHART]), "73BDF5");
        }
        for (id, rgb) in [
            ("codex", 0x49a3b0),
            ("claude", 0xcc7c5e),
            ("default", 0x6ab4f0),
        ] {
            assert_eq!(VENDORS[vendor_index(id)].2, rgb, "{id}");
        }
        assert_eq!(vendor_index("unheard-of"), VENDOR_COUNT - 1);
    }

    #[test]
    fn older_profiles_keep_their_theme() {
        for (saved, choice, background) in [
            (json!({}), Choice::System, "303438"),
            (json!({"theme": "system"}), Choice::System, "303438"),
            (json!({"theme": "light"}), Choice::Light, "FFFFFF"),
            (json!({"theme": "dark"}), Choice::Dark, "121212"),
        ] {
            let mut settings: Settings = serde_json::from_value(saved).unwrap();
            settings.migrate();
            assert_eq!(settings.theme, choice);
            assert_eq!(color(&settings, None, BACKGROUND), background);
        }
    }

    #[test]
    fn invalid_and_unknown_colors_are_dropped() {
        let settings: Settings = serde_json::from_value(json!({
            "theme": "classic",
            "themeColors": {
                "bg": " #ABCDEF ", "text": "#abc", "muted": "a3adbb",
                "accent": 7, "chart": "#+12345", "glow": "#123456",
            },
            "darkColors": "none",
            "vendorColors": { "codex": "#010203", "claude": "#zzzzzz", "nobody": "#010203" },
        }))
        .unwrap();
        assert_eq!(
            settings.colors(None),
            [
                CLASSIC[0],
                CLASSIC[1],
                hex(0xabcdef),
                CLASSIC[3],
                CLASSIC[4]
            ]
        );
        assert_eq!(settings.dark_colors, [None; 5]);
        assert_eq!(settings.vendor_colors.iter().flatten().count(), 1);
        assert_eq!(settings.vendors()[vendor_index("codex")], hex(0x010203));
        let saved = serde_json::to_value(settings).unwrap();
        assert_eq!(saved["themeColors"], json!({"bg": "#ABCDEF"}));
        assert_eq!(serde_json::from_value::<Settings>(saved).unwrap(), settings);
    }

    #[test]
    fn follow_system_keeps_separate_colors_and_resets_to_its_own_preset() {
        let (light, dark) = (Some(Theme::Light), Some(Theme::Dark));
        let mut settings = Settings::default();
        for (system, accent) in [(light, 0x112233), (dark, 0x445566)] {
            let mut colors = settings.colors(system);
            colors[ACCENT] = hex(accent);
            settings.set_colors(system, colors);
        }
        assert_eq!(color(&settings, light, ACCENT), "112233");
        assert_eq!(color(&settings, dark, ACCENT), "445566");
        assert_eq!(settings.colors(None), CLASSIC);
        settings.set_colors(light, settings.base(light));
        assert_eq!(settings.light_colors, [None; 5]);
        assert_eq!(color(&settings, dark, ACCENT), "445566");
    }

    #[test]
    fn a_manual_palette_equal_to_a_preset_becomes_it() {
        let mut settings = Settings::default();
        settings.choose(Choice::Dark);
        let mut colors = settings.colors(None);
        colors[ACCENT] = hex(0x112233);
        settings.set_colors(Some(Theme::Light), colors);
        assert_eq!(
            (settings.theme, settings.colors(None)),
            (Choice::Dark, colors)
        );
        assert_eq!(settings.base(None), DARK);
        settings.set_colors(None, LIGHT);
        assert_eq!(settings.theme, Choice::Light);
    }

    #[test]
    fn theme_codes_round_trip_and_report_bad_input() {
        let mut colors = DARK;
        colors[CHART] = hex(0x00ff80);
        let code = encode(colors);
        assert_eq!(code, "TM2-ECEBE8-121212-ECEBE8-A3A19F-00FF80");
        assert_eq!(decode(&format!(" {} ", code.to_lowercase())), Ok(colors));
        assert_eq!(decode("TM3-000000"), Err(CodeError::Unsupported));
        for bad in [
            "",
            "TM",
            "TMX-000000",
            "TM1-ECEBE8-121212-ECEBE8",
            "TM1-ECEBE8-121212-ECEBE8-A3A19F-00FF80",
            "TM1-#ECEBE8-121212-ECEBE8-A3A19F",
            "TM1-ECEBE8-121212-ECEBE8-#3A19F",
        ] {
            assert_eq!(decode(bad), Err(CodeError::Invalid), "{bad}");
        }
    }

    #[test]
    fn models_use_their_vendor_color() {
        for (model, vendor) in [
            ("auto", Some("cursor")),
            ("claude-sonnet-4-5", Some("claude")),
            ("gpt-5.2-codex", Some("codex")),
            ("o3", Some("codex")),
            ("openrouter/o4-mini", Some("codex")),
            ("o1-2024", Some("codex")),
            ("router/o3", None),
            ("o30", None),
            ("gemini-3-pro", Some("gemini")),
            ("grok-4", Some("xai")),
            ("muse-spark-1", Some("meta")),
            ("spark-muse", None),
            ("kimi-k2", Some("kimi")),
            ("token k3", Some("kimi")),
            ("glm-4.6", Some("zai")),
            ("new.zai", Some("zai")),
            ("k25", None),
            ("seed-1.6", Some("doubao")),
            ("bytedance/seed", Some("doubao")),
            ("hy3", Some("hunyuan")),
            ("swe-1.5", Some("devin")),
            ("baidu/ernie-5", Some("ernie")),
            ("big-pickle", Some("opencode")),
            ("local-test", None),
        ] {
            assert_eq!(model_vendor(model), vendor, "{model}");
        }
    }

    #[test]
    fn chart_shades_and_readable_colors_follow_the_palette() {
        assert_eq!(heat(DEFAULT_CHART)[0], hex(0x5aaaff));
        assert_eq!(
            heat(hex(0x640000)),
            [0x640000, 0x802e2e, 0x9c5c5c, 0xb88a8a].map(hex)
        );
        assert_eq!(readable(hex(0xffffff), LIGHT), LIGHT[TEXT]);
        assert_eq!(readable(hex(0xffffff), DARK), hex(0xffffff));
        assert!(is_light(LIGHT[BACKGROUND]) && !is_light(CLASSIC[BACKGROUND]));
    }
}
