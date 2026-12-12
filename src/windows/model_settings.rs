use super::SECONDARY;
use crate::usage::{ModelReport, shared_model_label};
use eframe::egui::{self, RichText, Ui};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, DeserializeOwned, MapAccess, Visitor},
};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const FILE_LIMIT: u64 = 16 * 1024 * 1024;
const RATES: [(&str, &str, &str); 5] = [
    (
        "Input",
        "input_cost_per_million_tokens",
        "input_cost_per_token",
    ),
    (
        "Output",
        "output_cost_per_million_tokens",
        "output_cost_per_token",
    ),
    (
        "Cache read",
        "cache_read_input_token_cost_per_million_tokens",
        "cache_read_input_token_cost",
    ),
    (
        "Cache write",
        "cache_creation_input_token_cost_per_million_tokens",
        "cache_creation_input_token_cost",
    ),
    (
        "1-hour cache write",
        "cache_creation_input_token_cost_per_million_tokens_above_1hr",
        "cache_creation_input_token_cost_above_1hr",
    ),
];

pub(super) type Aliases = BTreeMap<String, String>;

pub(super) enum Change {
    None,
    Alias,
    Price,
}

pub(super) fn label<'a>(aliases: &'a Aliases, model: &'a str) -> &'a str {
    aliases.get(model).map_or(model, String::as_str)
}

#[derive(Default, Deserialize, Serialize)]
struct Pricing {
    #[serde(default, deserialize_with = "read_models")]
    models: BTreeMap<String, Value>,
    #[serde(flatten)]
    other: Map<String, Value>,
}

impl Pricing {
    fn key(&self, model: &str) -> Option<&str> {
        self.models
            .keys()
            .find(|key| key.eq_ignore_ascii_case(model))
            .map(String::as_str)
    }
}

// Tokscale resolves duplicate model IDs using file order. A sorted map may
// only rewrite files in which each case-insensitive ID appears once.
fn read_models<'de, D: Deserializer<'de>>(input: D) -> Result<BTreeMap<String, Value>, D::Error> {
    struct UniqueModels;

    impl<'de> Visitor<'de> for UniqueModels {
        type Value = BTreeMap<String, Value>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("an object with unique model IDs")
        }

        fn visit_map<M: MapAccess<'de>>(self, mut input: M) -> Result<Self::Value, M::Error> {
            let mut models = BTreeMap::new();
            let mut ids = BTreeSet::new();
            while let Some((id, rules)) = input.next_entry::<String, Value>()? {
                if !ids.insert(id.to_lowercase()) {
                    return Err(de::Error::custom("duplicate model IDs in custom pricing"));
                }
                models.insert(id, rules);
            }
            Ok(models)
        }
    }

    input.deserialize_map(UniqueModels)
}

fn read<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
        Err(error) => return Err(error),
    };
    let mut data = Vec::new();
    file.take(FILE_LIMIT + 1).read_to_end(&mut data)?;
    if data.len() as u64 > FILE_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&data).map_err(io::Error::other)
}

fn write(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // The app owns the profile lock while editing these files.
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn valid_alias(value: &str) -> bool {
    value.chars().count() <= 64 && !value.chars().any(char::is_control)
}

fn values(fields: &[String; 5]) -> Result<[Option<f64>; 5], &'static str> {
    let mut result = [None; 5];
    for (slot, field) in result.iter_mut().zip(fields) {
        let field = field.trim();
        if !field.is_empty() {
            *slot = Some(
                field
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite() && *value >= 0.0)
                    .ok_or("Enter non-negative amounts in USD or leave the field blank.")?,
            );
        }
    }
    if result[0].is_none() && result[1].is_none() {
        return Err("Enter an input or output price to save custom rates.");
    }
    Ok(result)
}

#[derive(Default)]
struct Editor {
    model: String,
    alias: String,
    rates: [String; 5],
    original_rates: Option<Value>,
}

pub(super) struct Settings {
    pub(super) aliases: Aliases,
    alias_path: PathBuf,
    pricing_path: PathBuf,
    saved_models: Option<BTreeSet<String>>,
    model: String,
    editor: Option<Editor>,
    message: Option<&'static str>,
}

impl Settings {
    pub(super) fn open(state: &Path, cache: &Path) -> Self {
        let alias_path = state.join("model-aliases.json");
        let mut aliases: Aliases = read(&alias_path).unwrap_or_default();
        aliases.retain(|model, alias| shared_model_label(model) == model && valid_alias(alias));
        Self {
            aliases,
            alias_path,
            pricing_path: cache.join("custom-pricing.json"),
            saved_models: None,
            model: String::new(),
            editor: None,
            message: None,
        }
    }

    fn load_model(&mut self) -> Result<(), &'static str> {
        self.editor = None;
        let model = self.model.trim();
        if shared_model_label(model) != model || model.is_empty() || model == super::OTHER_MODELS {
            return Err("Enter a model ID from the usage report.");
        }
        let pricing: Pricing =
            read(&self.pricing_path).map_err(|_| "Could not read custom rates.")?;
        let saved = pricing.key(model).and_then(|key| pricing.models.get(key));
        let rates = RATES.map(|(_, per_m, per_token)| {
            saved
                .and_then(|row| {
                    row.get(per_m).and_then(Value::as_f64).or_else(|| {
                        row.get(per_token)
                            .and_then(Value::as_f64)
                            .map(|v| v * 1_000_000.0)
                    })
                })
                .map_or_else(String::new, |value| value.to_string())
        });
        self.editor = Some(Editor {
            model: model.to_owned(),
            alias: self.aliases.get(model).cloned().unwrap_or_default(),
            rates,
            original_rates: saved.cloned(),
        });
        Ok(())
    }

    fn save_alias(&mut self) -> Result<&'static str, &'static str> {
        let editor = self.editor.as_ref().ok_or("Choose a model first.")?;
        let alias = editor.alias.trim();
        if !valid_alias(alias) {
            return Err("Use up to 64 characters for the display name.");
        }
        let mut aliases: Aliases =
            read(&self.alias_path).map_err(|_| "Could not read saved display names.")?;
        if alias.is_empty() {
            aliases.remove(&editor.model);
        } else {
            aliases.insert(editor.model.clone(), alias.into());
        }
        write(&self.alias_path, &aliases).map_err(|_| "Could not save the display name.")?;
        self.aliases = aliases;
        Ok("Display name saved.")
    }

    fn save_rates(&mut self, clear: bool) -> Result<&'static str, &'static str> {
        let editor = self.editor.as_mut().ok_or("Choose a model first.")?;
        let mut pricing: Pricing =
            read(&self.pricing_path).map_err(|_| "Could not read custom rates.")?;
        let existing = pricing.key(&editor.model).map(str::to_owned);
        if existing.as_ref().and_then(|key| pricing.models.get(key))
            != editor.original_rates.as_ref()
        {
            return Err("The saved rates changed. Load this model again.");
        }
        if clear {
            if let Some(key) = existing {
                pricing.models.remove(&key);
            }
        } else {
            let amounts = values(&editor.rates)?;
            let entry = pricing
                .models
                .entry(existing.unwrap_or_else(|| editor.model.clone()));
            let row = entry
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .ok_or("The saved override for this model is unreadable.")?;
            for ((_, per_m, per_token), amount) in RATES.into_iter().zip(amounts) {
                row.remove(per_m);
                row.remove(per_token);
                if let Some(amount) = amount {
                    row.insert(per_m.into(), Value::from(amount));
                }
            }
        }
        write(&self.pricing_path, &pricing).map_err(|_| "Could not save custom rates.")?;
        editor.original_rates = pricing
            .key(&editor.model)
            .and_then(|key| pricing.models.get(key))
            .cloned();
        self.saved_models = Some(pricing.models.into_keys().collect());
        if clear {
            editor.rates = Default::default();
        }
        Ok(if clear {
            "Custom rates removed."
        } else {
            "Custom rates saved."
        })
    }

    pub(super) fn ui<'a>(
        &mut self,
        ui: &mut Ui,
        reports: impl Iterator<Item = &'a ModelReport>,
    ) -> Change {
        ui.heading("Model pricing");
        let saved = self.saved_models.get_or_insert_with(|| {
            read::<Pricing>(&self.pricing_path)
                .map(|pricing| pricing.models.into_keys().collect())
                .unwrap_or_default()
        });
        let suggestions: BTreeSet<_> = reports
            .flat_map(|report| report.models.values().flat_map(BTreeMap::keys))
            .map(String::as_str)
            .chain(saved.iter().map(String::as_str))
            .chain(self.aliases.keys().map(String::as_str))
            .filter(|model| *model != super::OTHER_MODELS && shared_model_label(model) == *model)
            .collect();
        let mut select = None;
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("pricing-model")
                .selected_text("Choose a model")
                .show_ui(ui, |ui| {
                    for &model in &suggestions {
                        if ui.selectable_label(self.model == model, model).clicked() {
                            select = Some(model.to_owned());
                        }
                    }
                });
        });
        if let Some(model) = select {
            self.model = model;
            self.message = self.load_model().err();
        }
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.model)
                        .hint_text("Model ID")
                        .desired_width(220.0)
                        .char_limit(96),
                )
                .changed()
            {
                self.editor = None;
                self.message = None;
            }
            if ui.button("Load model").clicked() {
                self.message = self.load_model().err();
            }
        });
        let mut alias = false;
        let mut rates = None;
        if let Some(editor) = &mut self.editor {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut editor.alias)
                        .hint_text("Display name")
                        .desired_width(200.0)
                        .char_limit(64),
                );
                alias = ui
                    .button("Save name")
                    .on_hover_text("Leave blank to use the model ID.")
                    .clicked();
            });
            ui.add_space(10.0);
            ui.label(RichText::new("USD per million tokens").color(SECONDARY));
            egui::Grid::new("model-rate-fields")
                .spacing([10.0, 5.0])
                .show(ui, |ui| {
                    for ((name, _, _), field) in RATES.iter().zip(&mut editor.rates) {
                        ui.label(*name);
                        ui.add(
                            egui::TextEdit::singleline(field)
                                .desired_width(95.0)
                                .char_limit(32),
                        );
                        ui.end_row();
                    }
                });
            ui.label(
                RichText::new("Blank uses Tokscale’s default behavior. Zero is free.")
                    .color(SECONDARY),
            );
            ui.horizontal(|ui| {
                if ui.button("Save rates").clicked() {
                    rates = Some(false);
                }
                if ui
                    .add_enabled(
                        editor.original_rates.is_some(),
                        egui::Button::new("Remove custom rates"),
                    )
                    .clicked()
                {
                    rates = Some(true);
                }
            });
        }
        let (change, result) = if alias {
            (Change::Alias, Some(self.save_alias()))
        } else if let Some(clear) = rates {
            (Change::Price, Some(self.save_rates(clear)))
        } else {
            (Change::None, None)
        };
        let saved = result.is_some_and(|result| result.is_ok());
        if let Some(result) = result {
            self.message = Some(result.unwrap_or_else(|error| error));
        }
        if let Some(message) = self.message {
            ui.label(RichText::new(message).color(SECONDARY));
        }
        if saved { change } else { Change::None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn rejects_ambiguous_model_ids_without_reordering_manual_rates() {
        for duplicate in ["gpt-5.4", "GPT-5.4"] {
            let file = format!(r#"{{"models":{{"gpt-5.4":{{}},"{duplicate}":{{}}}}}}"#);
            assert!(serde_json::from_str::<Pricing>(&file).is_err());
        }
    }

    #[test]
    fn model_settings_keep_zero_and_preserve_other_scanner_rates() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "token-monitor-pricing-{}-{nonce}",
            std::process::id()
        ));
        let mut settings = Settings::open(&root, &root);
        write(
            &settings.pricing_path,
            &json!({
                "notes": "local rates",
                "models": {
                    "gpt-5.4": {
                        "input_cost_per_token": 0.000003,
                        "output_cost_per_million_tokens_above_200k_tokens": 20
                    },
                    "untouched": {"input_cost_per_million_tokens": 2}
                }
            }),
        )
        .unwrap();
        settings.model = "gpt-5.4".into();
        settings.load_model().unwrap();
        let editor = settings.editor.as_mut().unwrap();
        assert_eq!(editor.rates[0], "3");
        editor.alias = "Daily Codex".into();
        editor.rates[0] = "NaN".into();
        assert!(settings.save_rates(false).is_err());
        settings.editor.as_mut().unwrap().rates[0] = "0".into();
        settings.save_rates(false).unwrap();
        settings.save_alias().unwrap();
        let file: Value = read(&settings.pricing_path).unwrap();
        assert_eq!(
            file["models"]["gpt-5.4"]["input_cost_per_million_tokens"],
            0.0
        );
        assert!(
            file["models"]["gpt-5.4"]
                .get("input_cost_per_token")
                .is_none()
        );
        assert_eq!(
            file["models"]["gpt-5.4"]["output_cost_per_million_tokens_above_200k_tokens"],
            20
        );
        assert_eq!(
            file["models"]["untouched"]["input_cost_per_million_tokens"],
            2
        );
        assert_eq!(file["notes"], "local rates");
        assert_eq!(
            label(&Settings::open(&root, &root).aliases, "gpt-5.4"),
            "Daily Codex"
        );
        let mut edited = file;
        edited["models"]["gpt-5.4"]["output_cost_per_million_tokens"] = json!(12);
        write(&settings.pricing_path, &edited).unwrap();
        assert_eq!(
            settings.save_rates(false),
            Err("The saved rates changed. Load this model again.")
        );
        assert_eq!(read::<Value>(&settings.pricing_path).unwrap(), edited);
        settings.load_model().unwrap();
        settings.save_rates(true).unwrap();
        let file: Pricing = read(&settings.pricing_path).unwrap();
        assert_eq!(file.models.into_keys().collect::<Vec<_>>(), ["untouched"]);
        fs::remove_file(settings.pricing_path).unwrap();
        fs::remove_file(settings.alias_path).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
