use super::{appearance::Palette, model_settings};
use crate::{desktop_locale, profile_json, projects::Project, usage::Tool};
use eframe::egui::{self, Color32, Ui};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Mode {
    #[default]
    Tools,
    Models,
}

const SWITCHER_WIDTH: f32 = 72.0;
const CHOICE_WIDTH: f32 = 48.0;
const SETTINGS_WIDTH: f32 = 24.0;

fn button_text_width(ui: &Ui, label: &str) -> f32 {
    egui::WidgetText::from(label)
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Button,
        )
        .size()
        .x
}

fn choices(language: desktop_locale::Language) -> [(Mode, &'static str); 2] {
    use desktop_locale::Text;
    [
        (Mode::Tools, language.text(Text::Tools)),
        (Mode::Models, language.text(Text::Models)),
    ]
}

pub(super) fn picker_width(ui: &Ui) -> f32 {
    choices(desktop_locale::language(ui))
        .into_iter()
        .map(|(_, label)| {
            (button_text_width(ui, label) + ui.spacing().button_padding.x * 2.0).max(CHOICE_WIDTH)
        })
        .sum::<f32>()
        + 6.0
}

pub(super) fn fits_workspace_footer(ui: &Ui, picker_width: f32) -> bool {
    let gap = ui.spacing().item_spacing.x;
    let toolbar_name = desktop_locale::text(ui, desktop_locale::Text::Projects);
    let switcher = (button_text_width(ui, toolbar_name)
        + button_text_width(ui, "    ")
        + ui.spacing().button_padding.x * 2.0
        + gap)
        .max(SWITCHER_WIDTH);
    ui.available_width() >= switcher + picker_width + SETTINGS_WIDTH + gap * 3.0
}

#[derive(Default)]
pub(super) struct Preference {
    pub(super) mode: Mode,
    path: Option<PathBuf>,
    save_failed: bool,
}

impl Preference {
    pub(super) fn open(root: &Path) -> Self {
        let path = root.join("project-breakdown.json");
        Self {
            mode: profile_json::read(&path).unwrap_or_default(),
            path: Some(path),
            save_failed: false,
        }
    }

    fn choose(&mut self, mode: Mode) {
        self.mode = mode;
        self.save_failed = self
            .path
            .as_ref()
            .is_some_and(|path| profile_json::write(path, &mode).is_err());
    }

    pub(super) fn show(&mut self, ui: &mut Ui, width: f32) {
        let palette = Palette::workspace(ui);
        let scope = egui::Id::unique(("project-breakdown-footer", ui.ctx().viewport_id()));
        let choices = choices(desktop_locale::language(ui));
        let available = ui.available_width();
        let wrapped = width > available;
        let (height, layout) = if wrapped {
            (54.0, egui::Layout::top_down(egui::Align::Max))
        } else {
            (28.0, egui::Layout::left_to_right(egui::Align::Center))
        };
        let (_, rect) = ui.allocate_space(egui::vec2(width.min(available), height));
        let mut footer = ui.new_child(
            egui::UiBuilder::new()
                .scope_id(scope)
                .max_rect(rect)
                .layout(layout),
        );
        footer.set_clip_rect(ui.clip_rect().intersect(rect));
        egui::Frame::new()
            .stroke(egui::Stroke::new(
                1.0,
                palette.secondary.gamma_multiply(0.2),
            ))
            .corner_radius(5.0)
            .inner_margin(1)
            .show(&mut footer, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                for (mode, label) in choices {
                    let button = ui.add(
                        egui::Button::selectable(self.mode == mode, label)
                            .min_size(egui::vec2(CHOICE_WIDTH, 24.0)),
                    );
                    if button.clicked() && (self.mode != mode || self.save_failed) {
                        self.choose(mode);
                    }
                    if self.save_failed && self.mode == mode {
                        let message = "Could not save. Select this breakdown again to retry.";
                        ui.ctx().accesskit_node_builder(button.id, |node| {
                            node.set_description(message)
                        });
                        button.on_hover_text(message);
                    }
                }
            });
    }
}

pub(super) struct Share<'a> {
    pub(super) label: &'a str,
    pub(super) source: Option<&'a str>,
    pub(super) tokens: u64,
    pub(super) color: Color32,
}

impl<'a> Share<'a> {
    fn model(
        model: &'a str,
        tokens: u64,
        aliases: &'a model_settings::Aliases,
        palette: Palette,
    ) -> Self {
        let provider = model.to_ascii_lowercase();
        let openai_reasoning = matches!(provider.split('-').next(), Some("o1" | "o3" | "o4"));
        let color = if ["claude", "anthropic", "sonnet", "opus", "haiku"]
            .iter()
            .any(|name| provider.contains(name))
        {
            palette.tool_color(Tool::Claude)
        } else if openai_reasoning
            || ["gpt", "openai", "codex"]
                .iter()
                .any(|name| provider.contains(name))
        {
            palette.tool_color(Tool::Codex)
        } else {
            let mut hash = DefaultHasher::new();
            model.hash(&mut hash);
            palette.model_colors[(hash.finish() % palette.model_colors.len() as u64) as usize]
        };
        Self {
            label: model_settings::label(aliases, model),
            source: Some(model),
            tokens,
            color,
        }
    }
}

impl Mode {
    pub(super) fn shares<'a>(
        self,
        project: &'a Project,
        aliases: &'a model_settings::Aliases,
        palette: Palette,
    ) -> Vec<Share<'a>> {
        let mut shares: Vec<_> = match self {
            Self::Tools => project
                .tools
                .iter()
                .map(|(&tool, tokens)| Share {
                    label: tool.name(),
                    source: Some(tool.name()),
                    tokens: tokens.total(),
                    color: palette.tool_color(tool),
                })
                .collect(),
            Self::Models if project.models.len() == 1 => project
                .models
                .values()
                .flatten()
                .map(|(model, tokens)| Share::model(model, tokens.total(), aliases, palette))
                .collect(),
            Self::Models => {
                let mut model_totals = BTreeMap::<&str, u64>::new();
                for (model, tokens) in project.models.values().flatten() {
                    let total = model_totals.entry(model).or_default();
                    *total = total.saturating_add(tokens.total());
                }
                model_totals
                    .into_iter()
                    .map(|(model, tokens)| Share::model(model, tokens, aliases, palette))
                    .collect()
            }
        };
        let mut remaining = project.tokens.total();
        shares.retain_mut(|share| {
            share.tokens = share.tokens.min(remaining);
            remaining -= share.tokens;
            share.tokens > 0
        });
        if remaining != 0 {
            shares.push(Share {
                label: "Unknown",
                source: None,
                tokens: remaining,
                color: palette.secondary,
            });
        }
        shares.sort_unstable_by(|a, b| {
            b.tokens
                .cmp(&a.tokens)
                .then_with(|| a.label.cmp(b.label))
                .then_with(|| a.source.cmp(&b.source))
        });
        shares
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{Tokens, Tool};

    #[test]
    fn compact_footer_reserves_space_for_large_localized_controls() {
        let root = tempfile::tempdir().unwrap();
        for language in [
            desktop_locale::Language::Spanish,
            desktop_locale::Language::Portuguese,
        ] {
            let ctx = egui::Context::default();
            profile_json::write(
                &root.path().join("desktop-language.json"),
                &serde_json::json!({ "language": language }),
            )
            .unwrap();
            let _locale = desktop_locale::Settings::open(root.path(), &ctx, false);
            for width in [180.0, 310.0, 870.0] {
                let viewport =
                    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 340.0));
                let mut mode = Preference::default();
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(viewport),
                        ..Default::default()
                    },
                    |ui| {
                        for font in ui.style_mut().text_styles.values_mut() {
                            font.size *= 1.2;
                        }
                        let picker = picker_width(ui);
                        assert_eq!(fits_workspace_footer(ui, picker), width > 400.0);
                        mode.show(ui, picker);
                    },
                );
                output.textures_delta.clear();
                for (_, label) in choices(language) {
                    assert!(
                        output.shapes.iter().any(|draw| {
                            if let egui::epaint::Shape::Text(text) = &draw.shape {
                                let rect = text.galley.rect.translate(text.pos.to_vec2());
                                text.galley.text() == label
                                    && viewport.intersect(draw.clip_rect).contains_rect(rect)
                            } else {
                                false
                            }
                        }),
                        "{label} was clipped at {width} in {language:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn model_markers_follow_known_claude_and_openai_families() {
        let aliases = Default::default();
        let palette = Palette::for_dark(false);
        for (model, tool) in [
            ("anthropic/latest", Tool::Claude),
            ("o3", Tool::Codex),
            ("o4-mini", Tool::Codex),
        ] {
            assert_eq!(
                Share::model(model, 1, &aliases, palette).color,
                palette.tool_color(tool)
            );
        }
    }

    #[test]
    fn share_mode_defaults_can_be_reopened_and_failed_saves_can_be_retried() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("project-breakdown.json");
        let mut settings = Preference::open(folder.path());
        assert_eq!(settings.mode, Mode::Tools);
        assert!(!path.exists());

        std::fs::create_dir(&path).unwrap();
        settings.choose(Mode::Models);
        assert!(settings.save_failed);
        std::fs::remove_dir(&path).unwrap();
        settings.choose(Mode::Models);
        assert!(!settings.save_failed);
        assert_eq!(
            profile_json::read::<serde_json::Value>(&path).unwrap(),
            serde_json::json!("models")
        );
        assert_eq!(Preference::open(folder.path()).mode, Mode::Models);
    }

    #[test]
    fn aliased_model_shares_remain_distinct_and_total_to_the_project() {
        let mut project = Project::new(None, "mixed".into());
        for (tool, model, amount) in [
            (Tool::Claude, "claude-opus", 150),
            (Tool::Claude, "claude-sonnet", 60),
            (Tool::Codex, "codex", 140),
            (Tool::Codex, "claude-opus", 30),
        ] {
            project
                .add(
                    tool,
                    model.into(),
                    None,
                    Tokens {
                        input: amount,
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        project.tokens.input += 20;
        let aliases = BTreeMap::from([
            ("claude-opus".into(), "Claude".into()),
            ("claude-sonnet".into(), "Claude".into()),
        ]);
        let palette = Palette::for_dark(false);
        let tool = Mode::Tools.shares(&project, &aliases, palette);
        let model = Mode::Models.shares(&project, &aliases, palette);
        let amounts = |shares: &[Share<'_>]| shares.iter().map(|s| s.tokens).collect::<Vec<_>>();
        assert_eq!(amounts(&tool), [210, 170, 20]);
        assert_eq!(amounts(&model), [180, 140, 60, 20]);
        assert_eq!(model[0].label, model[2].label);
        assert_ne!(model[0].source, model[2].source);
        assert_eq!(model[3].label, "Unknown");
    }
}
