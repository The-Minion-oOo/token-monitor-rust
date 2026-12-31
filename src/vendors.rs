//! The tools and model makers, with the colour of each.

pub(crate) const VENDOR_COUNT: usize = 75;

/// Id, label and brand colour in picker order. The last row colours every other tool. Moonshot
/// is left out until Rust shows its limits. Its models use the Kimi row.
pub(crate) const VENDORS: [(&str, &str, u32); VENDOR_COUNT] = [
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
    ("longcat", "LongCat", 0x29e154),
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
    ("vercel", "Vercel", 0xffffff),
    ("thirdparty", "Third-party APIs", 0x8090a6),
    ("default", "", 0x6ab4f0),
];

pub(crate) const FALLBACK_MODELS: [u32; 6] =
    [0x6ab4f0, 0x5fbf8a, 0xa57df0, 0xd97bc4, 0xf0d66a, 0xf06a7b];

/// Picks a stable fallback for a model with no known vendor.
pub(crate) fn model_hash(model: &str) -> usize {
    let hash = model
        .to_lowercase()
        .encode_utf16()
        .fold(0_i32, |hash, unit| {
            hash.wrapping_mul(31).wrapping_add(i32::from(unit))
        });
    hash.unsigned_abs() as usize % FALLBACK_MODELS.len()
}

pub(crate) fn model_vendor(model: &str) -> Option<&'static str> {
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
    } else if any(&["longcat"]) {
        "longcat"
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
pub(crate) fn vendor_index(id: &str) -> usize {
    VENDORS
        .iter()
        .position(|(vendor, ..)| *vendor == id)
        .unwrap_or(VENDOR_COUNT - 1)
}
