use super::{appearance::Palette, model_settings, usage_rows};
use crate::{desktop_locale, profile_json, projects::Project};
use eframe::egui::{Color32, Ui};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Mode {
    #[default]
    Tools,
    Models,
}

#[derive(Default)]
pub(super) struct Preference {
    pub(super) mode: Mode,
    path: Option<PathBuf>,
}

impl Preference {
    pub(super) fn open(root: &Path) -> Self {
        let path = root.join("project-breakdown.json");
        Self {
            mode: profile_json::read(&path).unwrap_or_default(),
            path: Some(path),
        }
    }

    fn choose(&mut self, mode: Mode) {
        self.mode = mode;
        if let Some(path) = &self.path {
            // Without the file the choice still counts for this run.
            let _ = profile_json::write(path, &mode);
        }
    }

    /// The switch in the footer, no wider than `room`.
    pub(super) fn show(&mut self, ui: &mut Ui, room: f32) {
        use desktop_locale::Text;
        let names = [Text::Tools, Text::Models].map(|name| desktop_locale::text(ui, name));
        let models = self.mode == Mode::Models;
        if let Some(models) = usage_rows::switch(ui, names, models, room) {
            self.choose(if models { Mode::Models } else { Mode::Tools });
        }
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
        Self {
            label: model_settings::label(aliases, model),
            source: Some(model),
            tokens,
            color: palette.model_color(model),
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
        std::fs::remove_dir(&path).unwrap();
        settings.choose(Mode::Models);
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
