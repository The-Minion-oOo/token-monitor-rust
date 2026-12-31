//! The services a subscription can be recorded for, and the accounts it can be bound to.

use super::appearance::Palette;
use super::display_options::Options;
use super::subscriptions::{Binding, Record};
use super::theme;
use super::top_ups::Live;
use super::{limit_settings, service_icon};
use crate::desktop_locale::{self, Language};
use crate::desktop_look::{Look, bold_font, marks};
use crate::usage::{ByTool, Tool};
use eframe::egui::{self, Color32, Ui};
use sha2::{Digest, Sha256};

pub(super) const CUSTOM: &str = "custom";

/// Id and name of every service with account limits, in the order Settings lists them.
pub(super) const SERVICES: [(&str, &str); 38] = [
    ("claude", "Claude"),
    ("codex", "Codex"),
    ("opencode", "OpenCode"),
    ("hermes", "Hermes"),
    ("cursor", "Cursor"),
    ("antigravity", "Antigravity"),
    ("cline", "Cline"),
    ("factory", "Factory Droid"),
    ("kimi", "Kimi"),
    ("grok", "Grok"),
    ("copilot", "GitHub Copilot"),
    ("zed", "Zed"),
    ("commandcode", "Command Code"),
    ("mimo", "Xiaomi MiMo"),
    ("muse", "Muse"),
    ("zai", "Z.ai / GLM"),
    ("zaiteam", "GLM Team"),
    ("kiro", "Kiro"),
    ("workbuddy", "WorkBuddy"),
    ("qoder", "Qoder"),
    ("deepseek", "DeepSeek"),
    ("devin", "Devin"),
    ("minimax", "Minimax"),
    ("mistral", "Mistral"),
    ("gemini", "Gemini"),
    ("typesafe", "TypeSafe"),
    ("openrouter", "OpenRouter"),
    ("volcengine", "Volcengine"),
    ("ollama", "Ollama"),
    ("trae", "Trae CN"),
    ("alibaba", "Alibaba Cloud"),
    ("stepfun", "StepFun"),
    ("notion", "Notion AI"),
    ("manus", "Manus"),
    ("hark", "Hark"),
    ("opendesign", "OpenDesign"),
    ("vercel", "Vercel"),
    ("thirdparty", "Third-party APIs"),
];

pub(super) const CUSTOM_COLORS: [u32; 8] = [
    0x6366f1, 0x10b981, 0xf59e0b, 0xf43f5e, 0x8b5cf6, 0x06b6d4, 0xf97316, 0x64748b,
];

pub(super) fn index(id: &str) -> Option<usize> {
    SERVICES.iter().position(|(service, _)| *service == id)
}

/// The service that bills a tool's usage.
pub(super) fn for_tool(tool: Tool) -> Option<usize> {
    index(match tool {
        Tool::Droid => "factory",
        Tool::Zcode => "zai",
        Tool::QoderCn => "qoder",
        Tool::Dsh => "deepseek",
        Tool::Mcode => "minimax",
        _ => tool.id(),
    })
}

/// Adds up a value for each tool by the service that bills it.
pub(super) fn by_service<T: Copy + Default>(
    values: ByTool<T>,
    add: impl Fn(&mut T, T),
) -> [T; SERVICES.len()] {
    let mut totals = [T::default(); SERVICES.len()];
    for tool in Tool::ALL {
        if let Some(service) = for_tool(tool) {
            add(&mut totals[service], values[tool.index()]);
        }
    }
    totals
}

pub(super) fn name(record: &Record) -> &str {
    if record.is_custom() {
        match record.custom_name.trim() {
            "" => "Custom service",
            name => name,
        }
    } else {
        index(&record.provider).map_or(record.provider.as_str(), |index| SERVICES[index].1)
    }
}

/// The [`name`] to show. Only the stand-in for a missing one is translated.
pub(super) fn shown(language: Language, record: &Record) -> &str {
    if record.is_custom() && record.custom_name.trim().is_empty() {
        language.phrase("Custom service")
    } else {
        name(record)
    }
}

fn automatic(seed: &str) -> Color32 {
    let hash = seed.encode_utf16().fold(0_u32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(unit.into())
    });
    theme::hex(CUSTOM_COLORS[hash as usize % CUSTOM_COLORS.len()])
}

pub(super) fn color(record: &Record, palette: Palette) -> Color32 {
    if record.is_custom() {
        let seed = [&record.custom_name, &record.id]
            .into_iter()
            .find(|text| !text.is_empty())
            .map_or(CUSTOM, String::as_str);
        theme::parse_hex(&record.custom_color).unwrap_or_else(|| automatic(seed))
    } else {
        service_color(&record.provider, palette)
    }
}

pub(super) fn service_color(id: &str, palette: Palette) -> Color32 {
    match id {
        // As in Javis, whose colors don't know it by this name.
        "factory" => automatic(id),
        _ if index(id).is_some() => palette.vendor(id),
        _ => automatic(id),
    }
}

/// The colour a service fills shapes with. A black brand uses soft ink instead.
pub(super) fn fill(ui: &Ui, color: Color32) -> Color32 {
    ink_or(ui, color, 0.5)
}

/// `color`, or soft ink instead of one that is nearly black.
pub(super) fn ink_or(ui: &Ui, color: Color32, ink: f32) -> Color32 {
    let [red, green, blue, _] = egui::Rgba::from(color).to_array();
    if 0.2126 * red + 0.7152 * green + 0.0722 * blue < 0.045 {
        Look::of(ui).overlay(ink)
    } else {
        color
    }
}

/// The tile of a recorded service, with its own icon if one was chosen.
pub(super) fn paint_record(ui: &Ui, rect: egui::Rect, record: &Record, name: &str, color: Color32) {
    if !record.is_custom() || record.custom_icon.is_empty() {
        return paint_tile(ui, rect, &record.provider, name, color);
    }
    paint_ground(ui, rect, color);
    let area = egui::Rect::from_center_size(rect.center(), rect.size() * 0.76);
    let (icon, flat) = (&record.custom_icon, record.custom_icon_monochrome);
    if !service_icon::paint(ui, area, icon, flat, Look::of(ui).text) {
        paint_letter(ui, rect, name);
    }
}

fn paint_ground(ui: &Ui, rect: egui::Rect, color: Color32) {
    let (color, radius) = (ink_or(ui, color, 0.62), rect.height() * 0.28);
    let line = egui::Stroke::new(1.0, color.gamma_multiply(0.3));
    let painter = ui.painter();
    painter.rect_filled(rect, radius, Look::of(ui).sunken.gamma_multiply(0.42));
    painter.rect_filled(rect, radius, color.gamma_multiply(0.24));
    painter.rect_stroke(rect, radius, line, egui::StrokeKind::Inside);
}

fn paint_letter(ui: &Ui, rect: egui::Rect, name: &str) {
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        name.chars().next().unwrap_or('+').to_uppercase(),
        egui::FontId::new(rect.height() * 0.46, bold_font(ui, 0.0).family),
        Look::of(ui).text,
    );
}

/// A tile with the service's logo, or the first letter of its name if it has none.
pub(super) fn paint_tile(ui: &Ui, rect: egui::Rect, id: &str, name: &str, color: Color32) {
    let look = Look::of(ui);
    paint_ground(ui, rect, color);
    // Gemini is billed for its command line here, not for its app.
    let of = if id == "gemini" { "gemini-cli" } else { id };
    let (logo, glyph) = (marks::Mark::Provider(of), rect.height() * 0.56);
    let icons = Options::of(ui.ctx()).tool_icons;
    if icons && index(id).is_some() && logo.logo().is_ok() {
        marks::paint(ui, logo, rect.center(), glyph, look.text);
    } else {
        paint_letter(ui, rect, name);
    }
}

/// An account this PC can name for a service.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Account {
    pub service: String,
    pub binding: Binding,
    /// Its name on this computer. A record keeps only the key, because a name can be an address
    /// and other devices can read the list.
    pub shown: Option<String>,
    /// The Limits view already distinguishes these accounts when their names are masked.
    pub mark: Option<String>,
    /// The plan of its last reading.
    pub plan: Option<String>,
    /// A key that this computer made for it. Records have it when the provider gave none.
    pub own: String,
    /// What is left there now, when the provider says it.
    pub balance: Option<Live>,
    /// It has no quota besides money, so it is topped up and has no plan.
    pub only_money: bool,
}

impl Account {
    pub(super) fn label(&self, ui: &Ui) -> String {
        if let Some(shown) = &self.shown {
            return shown.clone();
        }
        let language = desktop_locale::language(ui);
        Some(label(language, &self.binding))
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| language.fill("Account {number}", &[("number", &1)]))
    }

    /// What tells it from the other accounts in `all`: its own name or the service, and what is
    /// known beside that. The start of its key is only there when nothing else tells two apart.
    pub(super) fn named(&self, ui: &Ui, all: &[Self]) -> [String; 2] {
        let named = !self.binding.profile_name.is_empty() || !self.binding.account_email.is_empty();
        let name = if self.shown.is_some() || named {
            let raw = self.label(ui);
            let mut name = limit_settings::account_label(ui.ctx(), &raw).into_owned();
            if limit_settings::masks_emails(ui.ctx())
                && raw.contains('@')
                && let Some(mark) = self.masked_mark(ui, all, &name)
            {
                name.push_str(" · ");
                name.push_str(&mark);
            }
            name
        } else {
            index(&self.service)
                .map_or(self.service.as_str(), |index| SERVICES[index].1)
                .into()
        };
        let same = |other: &&Self| {
            other.service == self.service
                && (&other.shown, &other.plan) == (&self.shown, &self.plan)
        };
        let twin = !named && all.iter().filter(same).nth(1).is_some();
        let language = desktop_locale::language(ui);
        let key = twin.then(|| label(language, &self.binding));
        let plan = self.plan.as_deref();
        let plan = plan.map(|plan| language.fill("{plan} detected", &[("plan", &plan)]));
        let facts = plan.into_iter().chain(key.filter(|key| !key.is_empty()));
        [name, facts.collect::<Vec<_>>().join(" · ")]
    }

    fn masked_mark(&self, ui: &Ui, all: &[Self], masked: &str) -> Option<String> {
        let alike = || {
            all.iter().filter(|other| {
                other.service == self.service
                    && limit_settings::mask_emails(&other.label(ui)).eq_ignore_ascii_case(masked)
            })
        };
        alike().nth(1)?;
        if let Some(mark) = &self.mark {
            let same_mark = || alike().filter(|other| other.mark.as_ref() == Some(mark));
            if same_mark().nth(1).is_none() {
                return Some(mark.clone());
            }
            let rank_key = |account: &Account| {
                (
                    account.binding.account_key.clone(),
                    account.own.clone(),
                    account.label(ui),
                )
            };
            let key = rank_key(self);
            let rank = same_mark().filter(|other| rank_key(other) < key).count();
            return Some(format!("{mark}.{}", rank + 1));
        }
        let key = if self.binding.account_key.is_empty() {
            &self.own
        } else {
            &self.binding.account_key
        };
        let number = if key.is_empty() {
            // A record without a provider key still has a local order among masked names.
            let own = self.label(ui);
            let prior = alike().filter(|other| other.label(ui) < own).count();
            prior as u64 + 1
        } else {
            let digest = Sha256::digest(key.as_bytes());
            let (first, _) = digest.split_first_chunk().expect("a hash has 32 bytes");
            u64::from_be_bytes(*first)
        };
        Some(limit_settings::account_mark(number))
    }
}

/// The name of a bound account, or the start of its key.
pub(super) fn label(language: Language, binding: &Binding) -> String {
    [&binding.profile_name, &binding.account_email]
        .into_iter()
        .find(|name| !name.is_empty())
        .cloned()
        .unwrap_or_else(|| {
            let key = binding.account_key.trim_start_matches("sha256:");
            match key.chars().take(8).collect::<String>() {
                key if key.is_empty() => key,
                key => language.fill("Account {number}", &[("number", &key)]),
            }
        })
}

/// Takes the name of an account on this computer out of a record, because anything can be typed
/// there and other devices can read the list. The account's key goes in instead. In a list that
/// was `made_here`, a name that belongs to no account goes too.
pub(super) fn drop_name(record: &mut Record, accounts: &[Account], made_here: bool) {
    let name = &record.binding.profile_name;
    if name.is_empty() {
        return;
    }
    let known = || accounts.iter().filter(|a| a.service == record.provider);
    let typed = known().any(|account| account.shown.as_ref() == Some(name));
    let fixed = known().any(|account| account.binding.profile_name == *name);
    if fixed || !(typed || made_here) {
        return;
    }
    if record.binding.account_key.is_empty()
        && let Some(account) = matched(record, accounts)
    {
        record.binding.account_key = account.binding.account_key.clone();
    }
    record.binding.profile_name.clear();
}

/// Finds the account a record belongs to. Exact keys win. An email or a unique profile name heals a
/// key that changed, and a service with one account leaves nothing to choose.
pub(super) fn matched<'a>(record: &Record, accounts: &'a [Account]) -> Option<&'a Account> {
    if !record.bound() {
        return None;
    }
    let known: Vec<_> = accounts
        .iter()
        .filter(|account| account.service == record.provider)
        .collect();
    let binding = &record.binding;
    let find = |same: &dyn Fn(&Binding) -> bool| {
        known.iter().copied().find(|account| same(&account.binding))
    };
    let (devin, antigravity) = (record.provider == "devin", record.provider == "antigravity");
    if !binding.account_key.is_empty() {
        let same = known.iter().copied().find(|account| {
            [&account.binding.account_key, &account.own].contains(&&binding.account_key)
        });
        if same.is_some() || record.provider == "workbuddy" {
            return same;
        }
    }
    let email = &binding.account_email;
    if !email.is_empty()
        && !devin
        && let Some(same) = find(&|account| account.account_email.eq_ignore_ascii_case(email))
    {
        return Some(same);
    }
    if antigravity && !(binding.account_key.is_empty() && email.is_empty()) {
        return None;
    }
    if !binding.profile_name.is_empty() {
        let name = Some(&binding.profile_name);
        let mut named = known.iter().filter(|account| {
            [Some(&account.binding.profile_name), account.shown.as_ref()].contains(&name)
        });
        if let (Some(&only), None) = (named.next(), named.next()) {
            return Some(only);
        }
        if devin || antigravity {
            return None;
        }
    }
    match known[..] {
        [only] => Some(only),
        _ => None,
    }
}

/// Whether the service has several accounts and none of them is this record's.
pub(super) fn needs_account(record: &Record, accounts: &[Account]) -> bool {
    record.bound()
        && accounts
            .iter()
            .filter(|account| account.service == record.provider)
            .nth(1)
            .is_some()
        && matched(record, accounts).is_none()
}

/// The accounts a record can be bound to: the ones in use, then any that only a saved record names.
pub(super) fn choices(records: &[Record], accounts: &[Account]) -> Vec<Account> {
    let mut choices = accounts.to_vec();
    for record in records.iter().filter(|record| record.bound()) {
        if !record.binding.is_empty()
            && matched(record, accounts).is_none()
            && !choices.iter().any(|account| {
                account.service == record.provider && account.binding == record.binding
            })
        {
            choices.push(Account {
                service: record.provider.clone(),
                binding: record.binding.clone(),
                ..Account::default()
            });
        }
    }
    choices
}

#[cfg(test)]
mod tests {
    use super::super::subscriptions::tests::{period, record, shared};
    use super::*;
    use serde_json::json;

    fn account(service: &str, key: &str, email: &str, name: &str) -> Account {
        Account {
            service: service.into(),
            binding: Binding {
                account_key: key.into(),
                account_email: email.into(),
                profile_name: name.into(),
                ..Binding::default()
            },
            ..Account::default()
        }
    }

    fn bound(service: &str, key: &str, email: &str, name: &str) -> Record {
        let mut value = shared("a", service, json!([period("per_1", "2026-01-01", 100)]));
        value["bindingMode"] = json!("account");
        value["binding"] = json!({"profileName": name, "accountKey": key, "accountEmail": email});
        record(value)
    }

    #[test]
    fn review_a_subscriptions_with_the_same_mask_and_mark_stay_distinct() {
        let mut accounts = [
            account("codex", "one", "alice@example.com", ""),
            account("codex", "two", "annie@example.com", ""),
        ];
        for account in &mut accounts {
            account.mark = Some("#1".to_owned());
        }
        let masked = limit_settings::mask_emails(&accounts[0].binding.account_email);
        assert_eq!(
            masked,
            limit_settings::mask_emails(&accounts[1].binding.account_email)
        );
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let first = accounts[0].masked_mark(ui, &accounts, &masked).unwrap();
            let second = accounts[1].masked_mark(ui, &accounts, &masked).unwrap();
            assert_ne!(first, second);
            let reversed = [accounts[1].clone(), accounts[0].clone()];
            assert_eq!(
                accounts[0].masked_mark(ui, &reversed, &masked).as_deref(),
                Some(first.as_str())
            );
        });
        output.textures_delta.clear();
    }

    #[test]
    fn services_are_the_ones_other_devices_know() {
        let shared = crate::hub::shared_settings::PROVIDERS;
        assert_eq!(SERVICES.map(|(id, _)| id)[..], shared[..]);
        assert_eq!(for_tool(Tool::Droid), index("factory"));
        assert_eq!(for_tool(Tool::Gemini), index("gemini"));
        assert_eq!(for_tool(Tool::Goose), None);
    }

    #[test]
    fn a_tile_shows_the_logo_or_the_first_letter_of_the_name() {
        let tile = |id: &str, name: &str| {
            let ctx = egui::Context::default();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let rect = egui::Rect::from_min_size(egui::pos2(8.0, 8.0), egui::Vec2::splat(36.0));
                paint_tile(ui, rect, id, name, Color32::RED);
            });
            output.textures_delta.clear();
            let logo = |shape: &egui::Shape| shape.texture_id() != egui::TextureId::default();
            let letter = output.shapes.iter().find_map(|draw| match &draw.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            });
            (output.shapes.iter().any(|draw| logo(&draw.shape)), letter)
        };
        assert_eq!(tile("codex", "Codex"), (true, None));
        assert_eq!(tile("factory", "Factory Droid"), (true, None));
        assert_eq!(tile(CUSTOM, "Harbor AI"), (false, Some("H".into())));
        // A logo of a tool that isn't a service in the list stays out.
        assert_eq!(tile("goose", "Goose"), (false, Some("G".into())));
    }

    #[test]
    fn a_record_finds_its_account_by_key_then_email_then_name() {
        let accounts = [
            account("codex", "one", "a@example.com", "Home"),
            account("codex", "two", "b@example.com", "Work"),
            account("claude", "three", "", ""),
        ];
        let found = |record: &Record| matched(record, &accounts).map(|a| &*a.binding.account_key);
        assert_eq!(
            found(&bound("codex", "two", "a@example.com", "")),
            Some("two")
        );
        assert_eq!(
            found(&bound("codex", "old", "A@example.com", "")),
            Some("one")
        );
        assert_eq!(found(&bound("codex", "old", "", "Work")), Some("two"));
        let lost = bound("codex", "old", "", "");
        assert_eq!(found(&lost), None);
        assert!(needs_account(&lost, &accounts));
        // The only account of a service leaves nothing to choose.
        let only = bound("claude", "old", "", "");
        assert_eq!(found(&only), Some("three"));
        assert!(!needs_account(&only, &accounts));
        assert_eq!(choices(&[lost, only], &accounts).len(), 4);

        // These services reuse emails or names, so a key that changed is not guessed at.
        let workbuddy = [account("workbuddy", "new", "a@example.com", "")];
        let old = bound("workbuddy", "old", "a@example.com", "");
        assert_eq!(matched(&old, &workbuddy), None);
        let devin = [account("devin", "new", "a@example.com", "Two")];
        let old = bound("devin", "old", "a@example.com", "One");
        assert_eq!(matched(&old, &devin), None);
    }
}
