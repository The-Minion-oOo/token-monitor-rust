//! Where a credential comes from: the page to open and the steps to find it there.

use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::{Look, bold_font};
use eframe::egui::{self, Ui};

/// Where the browser's developer tools show it.
enum Find {
    Request(&'static str),
    Storage(&'static str),
}

/// What to copy there.
enum Copy {
    Cookie,
    Header(&'static str),
    Value(&'static str),
}

struct Guide {
    check: &'static str,
    page: &'static str,
    name: &'static str,
    /// A page with API keys needs none.
    steps: Option<(Find, Copy)>,
}

const GUIDES: &[Guide] = &[
    Guide {
        check: "claude-web",
        page: "https://claude.ai/settings/usage",
        name: "Claude",
        steps: Some((
            Find::Storage("Cookies → https://claude.ai"),
            Copy::Value("sessionKey"),
        )),
    },
    Guide {
        check: "cursor",
        page: "https://cursor.com/dashboard",
        name: "Cursor",
        steps: Some((
            Find::Storage("Cookies → https://cursor.com"),
            Copy::Value("WorkosCursorSessionToken"),
        )),
    },
    Guide {
        check: "gemini",
        page: "https://gemini.google.com/usage",
        name: "Gemini",
        steps: Some((Find::Request("usage"), Copy::Cookie)),
    },
    Guide {
        check: "kimi-web",
        page: "https://www.kimi.com/code/console",
        name: "Kimi",
        steps: Some((
            Find::Storage("Local Storage → https://www.kimi.com"),
            Copy::Value("access_token"),
        )),
    },
    Guide {
        check: "mimo-console",
        page: "https://mimo.mi.com/platform/console/balance",
        name: "Xiaomi MiMo",
        steps: Some((Find::Request("balance"), Copy::Cookie)),
    },
    Guide {
        check: "mistral",
        page: "https://console.mistral.ai/",
        name: "Mistral",
        steps: Some((Find::Request("billing.vibeUsage"), Copy::Cookie)),
    },
    Guide {
        check: "muse-web",
        page: "https://muse.ai/?settings_tab=general",
        name: "Muse",
        steps: Some((Find::Request("muse.ai"), Copy::Cookie)),
    },
    Guide {
        check: "opencode-console",
        page: "https://opencode.ai/console",
        name: "OpenCode",
        steps: Some((
            Find::Storage("Cookies → https://opencode.ai"),
            Copy::Value("__Host-console_session"),
        )),
    },
    Guide {
        check: "devin",
        page: "https://app.devin.ai/settings/usage",
        name: "Devin",
        steps: Some((
            Find::Request("billing/quota/usage"),
            Copy::Header("Authorization · x-cog-org-id"),
        )),
    },
    Guide {
        check: "deepseek-web",
        page: "https://platform.deepseek.com/usage",
        name: "DeepSeek",
        steps: Some((Find::Request("cost"), Copy::Header("Authorization"))),
    },
    Guide {
        check: "qoder",
        page: "https://qoder.com/account/usage",
        name: "Qoder",
        steps: Some((Find::Request("big_model_credits"), Copy::Cookie)),
    },
    Guide {
        check: "trae",
        page: "https://www.trae.cn",
        name: "Trae CN",
        steps: Some((
            Find::Storage("Local Storage → https://www.trae.cn"),
            Copy::Value("Cloud-IDE-Token"),
        )),
    },
    Guide {
        check: "trae-web",
        page: "https://www.trae.cn",
        name: "Trae CN",
        steps: Some((Find::Request("api.trae.cn"), Copy::Cookie)),
    },
    Guide {
        check: "zed",
        page: "https://dashboard.zed.dev/",
        name: "Zed",
        steps: Some((Find::Request("usage"), Copy::Cookie)),
    },
    Guide {
        check: "commandcode",
        page: "https://commandcode.ai/settings/usage",
        name: "Command Code",
        steps: Some((Find::Request("credits"), Copy::Cookie)),
    },
    Guide {
        check: "notion",
        page: "https://app.notion.com/",
        name: "Notion",
        steps: Some((
            Find::Request("getCreditRateLimitStatus"),
            Copy::Header("token_v2 · spaceId"),
        )),
    },
    Guide {
        check: "ollama-web",
        page: "https://ollama.com/settings",
        name: "Ollama",
        steps: Some((Find::Request("settings"), Copy::Cookie)),
    },
    Guide {
        check: "opendesign",
        page: "https://open-design.ai/cloud/dashboard",
        name: "OpenDesign",
        steps: Some((Find::Request("coding-plan-usage"), Copy::Cookie)),
    },
    Guide {
        check: "stepfun",
        page: "https://platform.stepfun.com/plan-usage",
        name: "StepFun",
        steps: Some((Find::Request("QueryStepPlanRateLimit"), Copy::Cookie)),
    },
    Guide {
        check: "manus",
        page: "https://manus.im/",
        name: "Manus",
        steps: Some((Find::Request("GetAvailableCredits"), Copy::Cookie)),
    },
    Guide {
        check: "hark",
        page: "https://hark.com/",
        name: "Hark",
        steps: Some((
            Find::Storage("Cookies → https://hark.com"),
            Copy::Value("__Secure-hark.session_token"),
        )),
    },
    Guide {
        check: "zaiteam",
        page: "https://bigmodel.cn/coding-plan/team/usage-stats",
        name: "BigModel",
        steps: Some((
            Find::Storage("Local Storage → https://bigmodel.cn"),
            Copy::Value("Bigmodel-Organization · Bigmodel-Project"),
        )),
    },
    Guide {
        check: "cline",
        page: "https://app.cline.bot/dashboard/account",
        name: "Cline",
        steps: None,
    },
    Guide {
        check: "deepseek",
        page: "https://platform.deepseek.com/api_keys",
        name: "DeepSeek",
        steps: None,
    },
    Guide {
        check: "factory",
        page: "https://app.factory.ai/settings/api-keys",
        name: "Factory",
        steps: None,
    },
    Guide {
        check: "minimax",
        page: "https://platform.minimax.io/user-center/payment/token-plan",
        name: "MiniMax",
        steps: None,
    },
    Guide {
        check: "minimax-balance",
        page: "https://platform.minimax.io/user-center/payment/balance",
        name: "MiniMax",
        steps: None,
    },
    Guide {
        check: "minimax-cn",
        page: "https://platform.minimaxi.com/user-center/payment/token-plan",
        name: "MiniMax",
        steps: None,
    },
    Guide {
        check: "minimax-balance-cn",
        page: "https://platform.minimaxi.com/user-center/payment/balance",
        name: "MiniMax",
        steps: None,
    },
    Guide {
        check: "ollama",
        page: "https://ollama.com/settings/keys",
        name: "Ollama",
        steps: None,
    },
    Guide {
        check: "vercel",
        page: "https://vercel.com/docs/ai-gateway/authentication-and-byok/api-keys",
        name: "Vercel",
        steps: None,
    },
    Guide {
        check: "opencode",
        page: "https://opencode.ai/auth",
        name: "OpenCode",
        steps: None,
    },
    Guide {
        check: "openrouter",
        page: "https://openrouter.ai/settings/keys",
        name: "OpenRouter",
        steps: None,
    },
    Guide {
        check: "openrouter-credits",
        page: "https://openrouter.ai/settings/keys",
        name: "OpenRouter",
        steps: None,
    },
    Guide {
        check: "zai",
        page: "https://z.ai/manage-apikey/coding-plan/personal/my-plan",
        name: "Z.ai",
        steps: None,
    },
    Guide {
        check: "zai-cn",
        page: "https://bigmodel.cn/coding-plan/personal/usage",
        name: "BigModel",
        steps: None,
    },
];

pub(super) fn ui(ui: &mut Ui, check: &str) {
    let Some(guide) = GUIDES.iter().find(|guide| guide.check == check) else {
        return;
    };
    let label = fill(ui, "Open {page} in browser", &[("page", &guide.name)]);
    if ui.button(label).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(guide.page));
    }
    let Some((find, copy)) = &guide.steps else {
        if check == "vercel" {
            let note = "Use a standard AI Gateway API key, not a Token Pass-only key.";
            ui.small(phrase(ui, note));
        }
        return;
    };
    let open = "Open {page} in your browser (button above) and sign in.";
    let find = match find {
        Find::Request(name) => fill(
            ui,
            "Open DevTools (F12) → Network, reload the page, then select the {request} request.",
            &[("request", name)],
        ),
        Find::Storage(place) => fill(
            ui,
            "Open DevTools (F12) → Application → Storage → {place}.",
            &[("place", place)],
        ),
    };
    let copy = match copy {
        Copy::Cookie => {
            let text = "In Headers → Request Headers, copy the full Cookie value.";
            phrase(ui, text).to_owned()
        }
        Copy::Header(name) => {
            let text = "In Headers → Request Headers, copy the {name} value.";
            fill(ui, text, &[("name", name)])
        }
        Copy::Value(name) => fill(ui, "Copy the {name} value.", &[("name", name)]),
    };
    let steps = [
        fill(ui, open, &[("page", &guide.name)]),
        find,
        copy,
        phrase(ui, "Paste it below and save.").to_owned(),
    ];
    let muted = Look::of(ui).muted;
    for (index, step) in steps.into_iter().enumerate() {
        let small = egui::TextStyle::Small.resolve(ui.style());
        let mut text = egui::text::LayoutJob::default();
        let height = Some(small.size * 1.5);
        let format = |font| egui::TextFormat {
            line_height: height,
            ..egui::TextFormat::simple(font, muted)
        };
        let number = bold_font(ui, small.size);
        text.append(&format!("{}. ", index + 1), 0.0, format(number));
        text.append(&step, 0.0, format(small));
        ui.label(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_guide_belongs_to_a_check_and_opens_a_secure_page() {
        for guide in GUIDES {
            assert!(
                super::super::provider(guide.check).is_some(),
                "{}",
                guide.check
            );
            assert!(guide.page.starts_with("https://"), "{}", guide.page);
        }
    }

    #[test]
    fn every_web_session_says_where_it_is_found() {
        let known = |id: &str| GUIDES.iter().any(|guide| guide.check == id);
        // OpenAI has a longer text of its own, and WorkBuddy and Grok have no page for it.
        let own = [
            "openai-credits",
            "workbuddy",
            "workbuddy-international",
            "grok",
        ];
        for provider in super::super::PROVIDERS {
            if matches!(provider.source, super::super::Source::Web(_))
                && !own.contains(&provider.id)
            {
                assert!(known(provider.id), "{}", provider.id);
            }
        }
    }
}
