use super::profile_json::{read, write};
use crate::desktop_locale::{self, Language, Text, fill, phrase};
use crate::desktop_look::{Look, rows};
use crate::hub::shared_settings::{Kind as SharedKind, RATES as SHARED_RATES};
use crate::usage::{Config, KnownPrice, ModelReport, OTHER_MODELS, shared_model_label};
use eframe::egui::{self, RichText, Ui};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, MapAccess, Visitor},
};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

mod aliases;
use aliases::Grouping;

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

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct AliasSettings {
    model_aliases: Aliases,
    model_alias_grouping: Grouping,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum AliasFile {
    Settings(AliasSettings),
    Legacy(Aliases),
}

impl Default for AliasFile {
    fn default() -> Self {
        Self::Legacy(Aliases::new())
    }
}

impl AliasFile {
    fn read(path: &Path) -> Result<AliasSettings, &'static str> {
        let settings =
            match read::<Self>(path).map_err(|_| "Could not read the Windows aliases.")? {
                Self::Settings(settings) => settings,
                Self::Legacy(model_aliases) => AliasSettings {
                    model_aliases,
                    ..Default::default()
                },
            };
        Ok(settings)
    }
}

pub(super) enum Change {
    None,
    Alias,
    Price,
}

pub(super) fn label<'a>(aliases: &'a Aliases, model: &'a str) -> &'a str {
    aliases
        .get(model)
        .or_else(|| {
            aliases
                .iter()
                .find(|(key, _)| same_model(key, model))
                .map(|(_, alias)| alias)
        })
        .map_or(model, String::as_str)
}

/// Some tools write `4-5` for the `4.5` of others.
fn same_model(one: &str, other: &str) -> bool {
    fn parts(name: &str) -> impl Iterator<Item = &str> {
        let split = |letter: char| ".-_".contains(letter) || letter.is_whitespace();
        name.split(split).filter(|part| !part.is_empty())
    }
    let (mut one, mut other) = (parts(one), parts(other));
    loop {
        match (one.next(), other.next()) {
            (None, None) => return true,
            (Some(one), Some(other)) if one.eq_ignore_ascii_case(other) => {}
            _ => return false,
        }
    }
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

fn saved_rate(row: &Value, per_m: &str, per_token: &str) -> Option<f64> {
    row.get(per_m).and_then(Value::as_f64).or_else(|| {
        row.get(per_token)
            .and_then(Value::as_f64)
            .map(|rate| rate * 1_000_000.0)
    })
}

fn write_model_rates(row: &mut Map<String, Value>, amounts: [Option<f64>; 5]) {
    for ((_, per_m, per_token), amount) in RATES.into_iter().zip(amounts) {
        row.remove(per_m);
        row.remove(per_token);
        if let Some(amount) = amount {
            row.insert(per_m.into(), Value::from(amount));
        }
    }
}

#[derive(Default)]
struct Editor {
    model: String,
    alias: String,
    extra_ids: String,
    rates: [String; 5],
    original_rates: Option<Value>,
    /// What the catalogs said about the price.
    hint: Option<String>,
}

/// The rates of a model, in the order of [`RATES`].
type Rates = [Option<f64>; 5];

fn rates_of(row: &Value) -> Rates {
    RATES.map(|(_, per_m, per_token)| saved_rate(row, per_m, per_token))
}

fn rates_by_model(pricing: Pricing) -> BTreeMap<String, Rates> {
    let models = pricing.models.into_iter();
    models.map(|(model, row)| (model, rates_of(&row))).collect()
}

/// The rates in one line, as in "Input $3 · Output $15".
fn summary(ui: &Ui, rates: Rates) -> String {
    let parts = RATES.iter().zip(rates).filter_map(|((name, ..), rate)| {
        let rate = rate?;
        Some(format!("{} ${rate}", phrase(ui, name)))
    });
    parts.collect::<Vec<_>>().join(" · ")
}

pub(super) struct Settings {
    pub(super) aliases: Aliases,
    local_aliases: AliasSettings,
    model_ids: BTreeSet<String>,
    pub(super) sync_revisions: [u64; 2],
    alias_path: PathBuf,
    pricing_path: PathBuf,
    ranking_path: PathBuf,
    rank_by_cost: bool,
    ranking_error: Option<&'static str>,
    saved_models: Option<BTreeMap<String, Rates>>,
    /// Where the scanner and its catalogs are.
    catalogs: Option<Config>,
    lookup: Option<Receiver<Option<KnownPrice>>>,
    model: String,
    editor: Option<Editor>,
    message: Option<&'static str>,
}

impl Settings {
    pub(super) fn shared_draft(&self, kind: SharedKind) -> Result<Value, &'static str> {
        let value = match kind {
            SharedKind::ModelAliases => serde_json::to_value(AliasFile::read(&self.alias_path)?)
                .map_err(|_| "Could not read the Windows aliases.")?,
            SharedKind::CustomPricing => {
                let pricing: Pricing =
                    read(&self.pricing_path).map_err(|_| "Could not read the Windows rates.")?;
                let rows = pricing
                    .models
                    .iter()
                    .filter_map(|(model, rules)| {
                        let mut row = serde_json::json!({"modelId":model});
                        for ((_, per_m, per_token), key) in RATES.into_iter().zip(SHARED_RATES) {
                            if let Some(rate) = saved_rate(rules, per_m, per_token) {
                                row[key] = serde_json::json!(rate);
                            }
                        }
                        (!row["inputPerM"].is_null() || !row["outputPerM"].is_null()).then_some(row)
                    })
                    .collect::<Vec<_>>();
                rows.into()
            }
            SharedKind::LimitAccountPresentation => {
                return Err("Account labels are edited on the Hub.");
            }
        };
        kind.normalize(&value)
    }

    pub(super) fn apply_shared(
        &mut self,
        kind: SharedKind,
        value: &Value,
    ) -> Result<Change, &'static str> {
        self.apply_shared_changes(kind, value, &kind.empty())
    }

    /// `before` is the transferable part of the current local file. Other rows and tier
    /// rules are local, so a Hub deletion only clears the fields included in that snapshot.
    pub(super) fn apply_shared_changes(
        &mut self,
        kind: SharedKind,
        value: &Value,
        before: &Value,
    ) -> Result<Change, &'static str> {
        let normalized = kind.normalize(value)?;
        match kind {
            SharedKind::ModelAliases => {
                let mut previous = AliasFile::read(&self.alias_path)?;
                if let Some(rows) = before["modelAliases"].as_object() {
                    previous
                        .model_aliases
                        .retain(|model, _| !rows.contains_key(model));
                }
                let mut next: AliasSettings = serde_json::from_value(normalized)
                    .map_err(|_| "Could not read the Hub aliases.")?;
                if !next
                    .model_aliases
                    .iter()
                    .all(|(model, alias)| aliases::is_model(model) && valid_alias(alias))
                {
                    return Err("A shared alias does not fit Windows model settings.");
                }
                let incoming: BTreeSet<_> = next
                    .model_aliases
                    .keys()
                    .map(|model| crate::hub::shared_settings::alias_key(model))
                    .collect();
                next.model_aliases
                    .extend(previous.model_aliases.into_iter().filter(|(model, _)| {
                        !incoming.contains(&crate::hub::shared_settings::alias_key(model))
                    }));
                self.write_aliases(next)?;
                Ok(Change::Alias)
            }
            SharedKind::CustomPricing => {
                let mut pricing: Pricing =
                    read(&self.pricing_path).map_err(|_| "Could not read the Windows rates.")?;
                let mut models = BTreeSet::new();
                let old = before.as_array().into_iter().flatten();
                let next = normalized.as_array().expect("validated pricing");
                let kept: BTreeSet<_> = next
                    .iter()
                    .filter_map(|item| item["modelId"].as_str())
                    .map(str::to_ascii_lowercase)
                    .collect();
                for model in old.filter_map(|item| item["modelId"].as_str()) {
                    if kept.contains(&model.to_ascii_lowercase()) {
                        continue;
                    }
                    let Some(key) = pricing.key(model).map(str::to_owned) else {
                        continue;
                    };
                    let row = pricing
                        .models
                        .get_mut(&key)
                        .and_then(Value::as_object_mut)
                        .ok_or("A saved Windows model rate is unreadable.")?;
                    write_model_rates(row, [None; 5]);
                    if row.is_empty() {
                        pricing.models.remove(&key);
                    }
                }
                for item in next {
                    let model = item["modelId"].as_str().expect("validated model ID");
                    if shared_model_label(model) != model
                        || model == OTHER_MODELS
                        || !models.insert(model.to_lowercase())
                    {
                        return Err(
                            "The shared rates have model IDs that Windows cannot apply together.",
                        );
                    }
                    let key = pricing.key(model).unwrap_or(model).to_owned();
                    let row = pricing
                        .models
                        .entry(key)
                        .or_insert_with(|| Value::Object(Map::new()))
                        .as_object_mut()
                        .ok_or("A saved Windows model rate is unreadable.")?;
                    write_model_rates(row, SHARED_RATES.map(|key| item[key].as_f64()));
                }
                write(&self.pricing_path, &pricing)
                    .map_err(|_| "Could not save the Windows rates.")?;
                self.saved_models = Some(rates_by_model(pricing));
                self.sync_revisions[1] = self.sync_revisions[1].wrapping_add(1);
                Ok(Change::Price)
            }
            SharedKind::LimitAccountPresentation => Err("Account labels are edited on the Hub."),
        }
    }

    pub(super) fn open(state: &Path, cache: &Path) -> Self {
        let alias_path = state.join("model-aliases.json");
        let mut local_aliases = AliasFile::read(&alias_path).unwrap_or_default();
        local_aliases
            .model_aliases
            .retain(|model, alias| aliases::is_model(model) && valid_alias(alias));
        let aliases = local_aliases.model_aliases.clone();
        let ranking_path = state.join("model-ranking.json");
        let (rank_by_cost, ranking_error) = match read(&ranking_path) {
            Ok(rank_by_cost) => (rank_by_cost, None),
            Err(_) => (false, Some("Could not read the saved model ranking.")),
        };
        Self {
            aliases,
            local_aliases,
            model_ids: BTreeSet::new(),
            sync_revisions: [0; 2],
            alias_path,
            pricing_path: crate::usage::tokscale_inputs::managed_prices(cache)
                .unwrap_or_else(|_| cache.join("custom-pricing.local.json")),
            ranking_path,
            rank_by_cost,
            ranking_error,
            saved_models: None,
            catalogs: None,
            lookup: None,
            model: String::new(),
            editor: None,
            message: None,
        }
    }

    /// Looks up the price of a chosen model in the catalogs of `config`.
    pub(super) fn with_catalogs(self, config: Config) -> Self {
        let catalogs = Some(config);
        Self { catalogs, ..self }
    }

    pub(super) fn ranks_by_cost(&self) -> bool {
        self.rank_by_cost
    }

    fn ranking_error(&self) -> Option<&'static str> {
        self.ranking_error
    }

    pub(super) fn set_ranking(&mut self, rank_by_cost: bool) {
        if rank_by_cost == self.rank_by_cost && self.ranking_error.is_none() {
            return;
        }
        if write(&self.ranking_path, &rank_by_cost).is_err() {
            self.ranking_error = Some("Could not save the model ranking.");
            return;
        }
        self.rank_by_cost = rank_by_cost;
        self.ranking_error = None;
    }

    pub(super) fn ranking_ui(&mut self, ui: &mut Ui) {
        let language = desktop_locale::language(ui);
        let mut by_cost = self.rank_by_cost;
        let undo = (self.rank_by_cost || self.ranking_error.is_some())
            .then(|| language.text(Text::ResetModelRanking));
        let options = [
            (false, language.text(Text::RankTokens)),
            (true, language.text(Text::RankCost)),
        ];
        let title = language.text(Text::ModelRanking);
        let (chosen, reset) = rows::choices_with_reset(ui, title, undo, &mut by_cost, &options);
        if reset {
            self.set_ranking(false);
        } else if chosen {
            self.set_ranking(by_cost);
        }
        if let Some(error) = self.ranking_error() {
            rows::note(ui, error);
        }
    }

    #[cfg(test)]
    pub(super) fn edit(&mut self, model: &str) {
        self.model = model.into();
        self.load_model().unwrap();
    }

    fn load_model(&mut self) -> Result<(), &'static str> {
        self.editor = None;
        let model = self.model.trim();
        if shared_model_label(model) != model || model.is_empty() || model == OTHER_MODELS {
            return Err("Enter a model ID from the usage report.");
        }
        let pricing: Pricing =
            read(&self.pricing_path).map_err(|_| "Could not read custom rates.")?;
        let saved = pricing.key(model).and_then(|key| pricing.models.get(key));
        let rates = saved.map_or_else(Default::default, rates_of);
        let rates = rates.map(|rate| rate.map_or_else(String::new, |rate| rate.to_string()));
        self.editor = Some(Editor {
            model: model.to_owned(),
            alias: self
                .local_aliases
                .model_aliases
                .get(model)
                .cloned()
                .unwrap_or_default(),
            extra_ids: String::new(),
            rates,
            original_rates: saved.cloned(),
            hint: None,
        });
        Ok(())
    }

    /// Loads the model and asks the catalogs for its price when it has no custom rates.
    fn choose(&mut self, ctx: &egui::Context) {
        self.lookup = None;
        self.message = self.load_model().err();
        let new = |editor: &Editor| editor.original_rates.is_none();
        let Some(editor) = self.editor.as_mut().filter(|editor| new(editor)) else {
            return;
        };
        let Some(config) = self.catalogs.clone() else {
            return;
        };
        let (answer, lookup) = mpsc::channel();
        let (model, ctx) = (editor.model.clone(), ctx.clone());
        let ask = move || {
            _ = answer.send(KnownPrice::find(&config, &model));
            ctx.request_repaint();
        };
        let started = std::thread::Builder::new().name("price".into()).spawn(ask);
        if started.is_ok() {
            self.lookup = Some(lookup);
        }
    }

    /// Fills the rates that are still blank with the prices found.
    fn fill_rates(&mut self, language: Language) {
        let found = match self.lookup.as_ref().map(Receiver::try_recv) {
            Some(Ok(found)) => found,
            // The lookup ended without an answer.
            Some(Err(TryRecvError::Disconnected)) => None,
            Some(Err(TryRecvError::Empty)) | None => return,
        };
        self.lookup = None;
        let Some(editor) = &mut self.editor else {
            return;
        };
        let Some(found) = found.filter(|found| found.per_million().iter().any(Option::is_some))
        else {
            let none = "No current price found; enter the vendor price.";
            editor.hint = Some(language.phrase(none).to_owned());
            return;
        };
        for (field, rate) in editor.rates.iter_mut().zip(found.per_million()) {
            if let Some(rate) = rate.filter(|_| field.is_empty()) {
                *field = rate.to_string();
            }
        }
        let key = match found.matched_key.as_str() {
            "" => &editor.model,
            key => key,
        };
        let text =
            "Available prices pre-filled ({key}, {source}). Review blank fields before saving.";
        let gaps: [(&str, &dyn std::fmt::Display); 2] = [("key", &key), ("source", &found.source)];
        editor.hint = Some(language.fill(text, &gaps));
    }

    /// Every model with custom rates. Returns the one to open and whether to remove its rates.
    fn saved_list(&self, ui: &mut Ui) -> Option<(String, bool)> {
        let look = Look::of(ui);
        let saved = self.saved_models.as_ref()?;
        let count = match saved.len() {
            0 => phrase(ui, "None").to_owned(),
            count => fill(ui, "{count} override(s)", &[("count", &count)]),
        };
        let width = rows::text_width(ui, &count) + 2.0;
        rows::row(ui, "Custom model pricing", None, width, |ui, _| {
            ui.add_space(2.0);
            ui.add(egui::Label::new(RichText::new(count).color(look.muted)).extend());
        });
        if saved.is_empty() {
            rows::note(ui, "No overrides yet.");
            return None;
        }
        let mut chosen = None;
        for (model, rates) in saved {
            ui.push_id(model, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 34.0).max(0.0));
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.add(egui::Label::new(model).truncate());
                        rows::note(ui, summary(ui, *rates));
                    });
                    let label = fill(ui, "Actions for {model}", &[("model", model)]);
                    rows::more_menu(ui, &label, |ui| {
                        for (name, remove) in [("Edit", false), ("Remove", true)] {
                            if ui.button(phrase(ui, name)).clicked() {
                                chosen = Some((model.clone(), remove));
                            }
                        }
                    });
                });
            });
        }
        chosen
    }

    fn save_alias(&mut self) -> Result<&'static str, &'static str> {
        let editor = self.editor.as_ref().ok_or("Choose a model first.")?;
        let alias = editor.alias.trim();
        let mut settings = AliasFile::read(&self.alias_path)?;
        let ids = editor
            .extra_ids
            .split([',', '\n'])
            .map(str::trim)
            .filter(|id| !id.is_empty());
        aliases::changes(
            &mut settings.model_aliases,
            std::iter::once(editor.model.as_str()).chain(ids),
            alias,
        )?;
        self.write_aliases(settings)?;
        Ok("Display name saved.")
    }

    fn write_aliases(&mut self, settings: AliasSettings) -> Result<(), &'static str> {
        let saved = if settings.model_alias_grouping == Grouping::Off {
            AliasFile::Legacy(settings.model_aliases.clone())
        } else {
            AliasFile::Settings(AliasSettings {
                model_aliases: settings.model_aliases.clone(),
                ..settings
            })
        };
        write(&self.alias_path, &saved).map_err(|_| "Could not save the display name.")?;
        self.local_aliases = settings;
        self.resolve_aliases();
        self.sync_revisions[0] = self.sync_revisions[0].wrapping_add(1);
        Ok(())
    }

    fn resolve_aliases(&mut self) {
        self.aliases = aliases::resolve(
            &self.local_aliases.model_aliases,
            &self.model_ids,
            self.local_aliases.model_alias_grouping,
        );
    }

    pub(super) fn automatic_aliases(&self) -> bool {
        self.local_aliases.model_alias_grouping != Grouping::Off
    }

    pub(super) fn observe_models<'a>(
        &mut self,
        reports: impl Iterator<Item = &'a ModelReport>,
    ) -> bool {
        if !self.automatic_aliases() {
            return false;
        }
        let model_ids = reports
            .flat_map(|report| {
                report
                    .models
                    .values()
                    .flat_map(BTreeMap::keys)
                    .chain(report.unsorted.models.keys())
            })
            .filter(|id| aliases::is_model(id))
            .cloned()
            .collect();
        if self.model_ids == model_ids {
            return false;
        }
        self.model_ids = model_ids;
        let before = std::mem::take(&mut self.aliases);
        self.resolve_aliases();
        self.aliases != before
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
            write_model_rates(row, amounts);
        }
        write(&self.pricing_path, &pricing).map_err(|_| "Could not save custom rates.")?;
        editor.original_rates = pricing
            .key(&editor.model)
            .and_then(|key| pricing.models.get(key))
            .cloned();
        self.saved_models = Some(rates_by_model(pricing));
        self.sync_revisions[1] = self.sync_revisions[1].wrapping_add(1);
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
        if self.saved_models.is_none() {
            let pricing = read::<Pricing>(&self.pricing_path);
            self.saved_models = Some(pricing.map(rates_by_model).unwrap_or_default());
        }
        let listed = self.saved_list(ui);
        let mut grouping = self.local_aliases.model_alias_grouping;
        let caption = Grouping::CHOICES
            .iter()
            .find(|(mode, _)| *mode == grouping)
            .map_or("Off", |(_, label)| *label);
        let mut grouped = false;
        rows::menu_with(ui, "Model alias grouping", caption, |ui| {
            for (mode, label) in Grouping::CHOICES {
                if ui
                    .selectable_value(&mut grouping, mode, phrase(ui, label))
                    .changed()
                {
                    grouped = true;
                }
            }
        });
        let suggestions: BTreeSet<_> = reports
            .flat_map(|report| report.models.values().flat_map(BTreeMap::keys))
            .map(String::as_str)
            .chain(
                self.saved_models
                    .iter()
                    .flat_map(BTreeMap::keys)
                    .map(String::as_str),
            )
            .chain(self.local_aliases.model_aliases.keys().map(String::as_str))
            .filter(|model| *model != OTHER_MODELS && shared_model_label(model) == *model)
            .collect();
        let mut select = None;
        rows::menu_with(ui, "Model pricing", "Choose a model", |ui| {
            for &model in &suggestions {
                if ui.selectable_label(self.model == model, model).clicked() {
                    select = Some(model.to_owned());
                }
            }
        });
        if let Some(model) = select {
            self.model = model;
            self.choose(ui.ctx());
        }
        self.fill_rates(desktop_locale::language(ui));
        let model_label = ui.label(phrase(ui, "Model ID"));
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(
                    rows::text_edit(&mut self.model)
                        .hint_text(phrase(ui, "Model ID"))
                        .desired_width(220.0)
                        .char_limit(96),
                )
                .labelled_by(model_label.id)
                .changed()
            {
                self.editor = None;
                self.message = None;
            }
            if ui.button(phrase(ui, "Load model")).clicked() {
                self.choose(ui.ctx());
            }
        });
        let mut alias = false;
        let mut rates = None;
        if let Some(editor) = &mut self.editor {
            ui.add_space(8.0);
            let name_label = ui.label(phrase(ui, "Model display name"));
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    rows::text_edit(&mut editor.alias)
                        .hint_text(phrase(ui, "Display name"))
                        .desired_width(200.0)
                        .char_limit(64),
                )
                .labelled_by(name_label.id);
                alias = ui
                    .button(phrase(ui, "Save name"))
                    .on_hover_text(phrase(ui, "Leave blank to use the model ID."))
                    .clicked();
            });
            let extra = ui.label(phrase(ui, "Other model IDs"));
            ui.add(
                rows::text_edit(&mut editor.extra_ids)
                    .hint_text(phrase(ui, "Comma-separated IDs"))
                    .desired_width(220.0)
                    .char_limit(4096),
            )
            .labelled_by(extra.id);
            ui.add_space(10.0);
            rows::note(ui, "USD per million tokens");
            egui::Grid::new("model-rate-fields")
                .spacing([10.0, 5.0])
                .show(ui, |ui| {
                    for ((name, _, _), field) in RATES.iter().zip(&mut editor.rates) {
                        let rate_label = ui.label(phrase(ui, name));
                        ui.add(rows::text_edit(field).desired_width(95.0).char_limit(32))
                            .labelled_by(rate_label.id);
                        ui.end_row();
                    }
                });
            if self.lookup.is_some() {
                rows::note(ui, "Looking up current price…");
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            } else if let Some(hint) = &editor.hint {
                rows::note(ui, hint);
            }
            rows::note(ui, "Blank uses Tokscale’s default behavior. Zero is free.");
            ui.horizontal_wrapped(|ui| {
                if ui.button(phrase(ui, "Save rates")).clicked() {
                    rates = Some(false);
                }
                if ui
                    .add_enabled(
                        editor.original_rates.is_some(),
                        egui::Button::new(phrase(ui, "Remove custom rates")),
                    )
                    .clicked()
                {
                    rates = Some(true);
                }
            });
        }
        if let Some((model, remove)) = listed {
            self.model = model;
            self.choose(ui.ctx());
            if remove && self.editor.is_some() {
                rates = Some(true);
            }
        }
        let (change, result) = if alias {
            (Change::Alias, Some(self.save_alias()))
        } else if grouped {
            let result = AliasFile::read(&self.alias_path).and_then(|mut settings| {
                settings.model_alias_grouping = grouping;
                self.write_aliases(settings)?;
                Ok("Model grouping saved.")
            });
            (Change::Alias, Some(result))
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
            rows::note(ui, message);
        }
        if saved { change } else { Change::None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn an_alias_counts_for_every_way_to_write_the_model() {
        let aliases = Aliases::from([("Model-4.5".to_owned(), "Name".to_owned())]);
        for model in ["Model-4.5", "model-4-5", "model_4 5"] {
            assert_eq!(label(&aliases, model), "Name", "{model}");
        }
        for model in ["model-45", "model-4.5-mini", "model"] {
            assert_eq!(label(&aliases, model), model);
        }
    }

    #[test]
    fn models_keep_the_current_ranking_when_the_preference_cannot_be_written() {
        let temp = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(temp.path(), temp.path());
        assert!(!settings.ranks_by_cost());
        assert_eq!(settings.ranking_error(), None);
        fs::create_dir(&settings.ranking_path).unwrap();
        settings.set_ranking(true);
        assert!(!settings.ranks_by_cost());
        assert_eq!(
            settings.ranking_error(),
            Some("Could not save the model ranking.")
        );
        assert_eq!(
            Settings::open(temp.path(), temp.path()).ranking_error(),
            Some("Could not read the saved model ranking.")
        );
        fs::remove_dir(&settings.ranking_path).unwrap();
        settings.set_ranking(true);
        assert_eq!(settings.ranking_error(), None);
        assert!(Settings::open(temp.path(), temp.path()).ranks_by_cost());
    }

    #[test]
    fn resetting_a_broken_ranking_preference_repairs_the_file() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("model-ranking.json");
        fs::write(&path, "invalid").unwrap();
        let mut settings = Settings::open(temp.path(), temp.path());
        assert!(!settings.ranks_by_cost());
        assert!(settings.ranking_error().is_some());

        settings.set_ranking(false);

        assert_eq!(settings.ranking_error(), None);
        assert!(!read::<bool>(&path).unwrap());
    }

    #[test]
    fn failed_reset_preserves_cost_until_it_can_be_saved() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("model-ranking.json");
        write(&path, &true).unwrap();
        let mut settings = Settings::open(temp.path(), temp.path());
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();

        settings.set_ranking(false);

        assert!(settings.ranks_by_cost());
        assert!(settings.ranking_error().is_some());
        fs::remove_dir(&path).unwrap();
        settings.set_ranking(false);

        assert!(!settings.ranks_by_cost());
        assert_eq!(settings.ranking_error(), None);
        assert!(!read::<bool>(&path).unwrap());
    }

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

    #[test]
    fn a_price_from_the_catalogs_fills_only_blank_rates() {
        let temp = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(temp.path(), temp.path());
        settings.edit("gpt-5.4");
        settings.editor.as_mut().unwrap().rates[1] = "9".into();
        let answer = |settings: &mut Settings, found| {
            let (sender, lookup) = mpsc::channel();
            settings.lookup = Some(lookup);
            settings.fill_rates(Language::English);
            assert!(settings.lookup.is_some());
            sender.send(found).unwrap();
            settings.fill_rates(Language::English);
            assert!(settings.lookup.is_none());
            let editor = settings.editor.as_ref().unwrap();
            (editor.rates.clone(), editor.hint.clone().unwrap())
        };
        let found = json!({"matchedKey": "openai/gpt-5.4", "source": "LiteLLM", "pricing": {
            "inputCostPerToken": 0.0000025, "outputCostPerToken": 0.000015,
            "cacheReadInputTokenCost": 2.5e-7, "cacheCreationInputTokenCost": null
        }});
        let found = serde_json::from_value(found).unwrap();
        let (rates, hint) = answer(&mut settings, Some(found));
        assert_eq!(rates, ["2.5", "9", "0.25", "", ""]);
        assert!(hint.contains("(openai/gpt-5.4, LiteLLM)"));
        let (rates, hint) = answer(&mut settings, None);
        assert_eq!(rates[0], "2.5");
        assert!(hint.starts_with("No current price found"));
        settings.editor.as_mut().unwrap().hint = None;
        settings.lookup = Some(mpsc::channel().1);
        settings.fill_rates(Language::English);
        let hint = settings.editor.as_ref().unwrap().hint.as_ref().unwrap();
        assert!(settings.lookup.is_none() && hint.starts_with("No current price found"));

        settings.save_rates(false).unwrap();
        let saved = settings.saved_models.as_ref().unwrap();
        assert_eq!(saved["gpt-5.4"][..3], [Some(2.5), Some(9.0), Some(0.25)]);
    }

    #[test]
    fn all_saved_rate_columns_keep_explicit_zero_and_missing_distinct() {
        let rules = json!({
            "input_cost_per_token":0.000002,
            "output_cost_per_million_tokens":5,
            "cache_read_input_token_cost_per_million_tokens":0,
            "cache_creation_input_token_cost_per_million_tokens":1.25,
            "cache_creation_input_token_cost_per_million_tokens_above_1hr":2
        });
        assert_eq!(
            rates_of(&rules),
            [Some(2.0), Some(5.0), Some(0.0), Some(1.25), Some(2.0)]
        );
        assert_eq!(
            rates_of(&json!({"input_cost_per_million_tokens":0})),
            [Some(0.0), None, None, None, None]
        );
    }

    #[test]
    fn copying_shared_entries_keeps_other_windows_models_and_tier_rules() {
        let root =
            std::env::temp_dir().join(format!("token-monitor-copy-rates-{}", uuid::Uuid::new_v4()));
        let mut settings = Settings::open(&root, &root);
        write(&settings.pricing_path, &json!({"notes":"kept", "models":{
            "gpt-5.4":{"input_cost_per_token":0.000003,"output_cost_per_million_tokens_above_200k_tokens":20},
            "untouched":{"input_cost_per_million_tokens":2}
        }})).unwrap();
        write(&settings.alias_path, &json!({"untouched":"Local only"})).unwrap();
        settings.model = "gpt-5.4".into();
        settings.load_model().unwrap();
        settings.editor.as_mut().unwrap().alias = "Unsaved alias".into();
        settings.editor.as_mut().unwrap().rates[1] = "14".into();
        let prices = SharedKind::CustomPricing;
        let aliases = SharedKind::ModelAliases;
        assert!(matches!(
            settings.apply_shared(prices, &json!([{"modelId":"gpt-5.4","inputPerM":0}])),
            Ok(Change::Price)
        ));
        assert!(matches!(
            settings.apply_shared(
                aliases,
                &json!({"modelAliases":{"gpt-5.4":"Daily Codex"},"modelAliasGrouping":"prefix"})
            ),
            Ok(Change::Alias)
        ));
        let rules: Value = read(&settings.pricing_path).unwrap();
        assert_eq!(rules["notes"], "kept");
        assert_eq!(
            rules["models"]["untouched"]["input_cost_per_million_tokens"],
            2
        );
        assert_eq!(
            rules["models"]["gpt-5.4"]["input_cost_per_million_tokens"],
            0.0
        );
        assert_eq!(
            rules["models"]["gpt-5.4"]["output_cost_per_million_tokens_above_200k_tokens"],
            20
        );
        assert!(
            !rules["models"]["gpt-5.4"]
                .as_object()
                .unwrap()
                .contains_key("input_cost_per_token")
        );
        let draft = settings.shared_draft(aliases).unwrap();
        assert_eq!(draft["modelAliases"]["untouched"], "Local only");
        assert_eq!(draft["modelAliasGrouping"], "prefix");
        let editor = settings.editor.as_ref().unwrap();
        assert_eq!(editor.alias, "Unsaved alias");
        assert_eq!(editor.rates[1], "14");
        assert_eq!(
            settings.save_rates(false),
            Err("The saved rates changed. Load this model again.")
        );
        fs::remove_file(settings.pricing_path).unwrap();
        fs::remove_file(settings.alias_path).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
