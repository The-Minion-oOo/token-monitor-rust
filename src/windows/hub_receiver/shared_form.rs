use crate::desktop_locale::phrase;
use crate::hub::shared_settings::{Kind, PROVIDERS, RATES};
use eframe::egui::{self, ComboBox, Grid, TextEdit, Ui};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub(super) enum Form {
    Aliases {
        grouping: String,
        rows: Vec<[String; 2]>,
    },
    Pricing(Vec<Rate>),
    Accounts(Vec<Group>),
}

#[derive(Default)]
pub(super) struct Rate {
    model: String,
    values: [String; 5],
}

#[derive(Default)]
pub(super) struct Group {
    provider: String,
    rows: Vec<Account>,
}

#[derive(Default)]
struct Account {
    key: String,
    label: String,
    plan: String,
    ordered: bool,
    has_label: bool,
    has_plan: bool,
}

const RATE_LABELS: [&str; 5] = [
    "Input",
    "Output",
    "Cache read",
    "Cache write",
    "1-hour cache write",
];

fn text(ui: &mut Ui, value: &mut String, hint: &str, width: f32) -> egui::Response {
    ui.add(
        TextEdit::singleline(value)
            .hint_text(hint)
            .char_limit(256)
            .desired_width(width),
    )
    .on_hover_text(hint)
}

fn string(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

impl Form {
    pub(super) fn read(kind: Kind, value: &Value) -> Self {
        match kind {
            Kind::ModelAliases => Self::Aliases {
                grouping: value["modelAliasGrouping"]
                    .as_str()
                    .unwrap_or("off")
                    .to_owned(),
                rows: value["modelAliases"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(source, target)| [source.clone(), string(target)])
                    .collect(),
            },
            Kind::CustomPricing => Self::Pricing(
                value
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|entry| Rate {
                        model: string(&entry["modelId"]),
                        values: RATES.map(|key| {
                            entry[key]
                                .as_f64()
                                .map(|n| n.to_string())
                                .unwrap_or_default()
                        }),
                    })
                    .collect(),
            ),
            Kind::LimitAccountPresentation => Self::Accounts(
                value
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(provider, group)| Group::read(provider, group))
                    .collect(),
            ),
        }
    }

    pub(super) fn wire(&self, kind: Kind) -> Result<Value, &'static str> {
        let value = match self {
            Self::Aliases { grouping, rows } => {
                let mut aliases = Map::new();
                for [source, target] in rows {
                    if aliases
                        .insert(source.clone(), target.as_str().into())
                        .is_some()
                    {
                        return Err("Each model can have one alias.");
                    }
                }
                json!({"modelAliases":aliases, "modelAliasGrouping":grouping})
            }
            Self::Pricing(rows) => {
                let mut entries = Vec::with_capacity(rows.len());
                for row in rows {
                    let mut item = json!({"modelId":row.model});
                    for (&key, field) in RATES.iter().zip(&row.values) {
                        if !field.trim().is_empty() {
                            let rate = field
                                .trim()
                                .parse::<f64>()
                                .ok()
                                .filter(|n| n.is_finite() && *n >= 0.0)
                                .ok_or("Use a non-negative price or leave the field blank.")?;
                            item[key] = json!(rate);
                        }
                    }
                    entries.push(item);
                }
                entries.into()
            }
            Self::Accounts(groups) => {
                let mut providers = Map::new();
                for group in groups {
                    if providers
                        .insert(group.provider.clone(), group.wire()?)
                        .is_some()
                    {
                        return Err("Each provider can have one account group.");
                    }
                }
                providers.into()
            }
        };
        kind.normalize(&value)
    }

    pub(super) fn ui(&mut self, ui: &mut Ui) {
        match self {
            Self::Aliases { grouping, rows } => {
                ComboBox::from_label(phrase(ui, "Model alias grouping"))
                    .selected_text(grouping.as_str())
                    .show_ui(ui, |ui| {
                        for (value, name) in [
                            ("off", "Off"),
                            ("duplicates", "Duplicates"),
                            ("prefix", "Prefix"),
                        ] {
                            ui.selectable_value(grouping, value.to_owned(), phrase(ui, name));
                        }
                    });
                let mut remove = None;
                for (index, [model, alias]) in rows.iter_mut().enumerate() {
                    ui.push_id(index, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            text(ui, model, "Model ID", 150.0);
                            text(ui, alias, "Alias", 150.0);
                            if ui.small_button(phrase(ui, "Remove")).clicked() {
                                remove = Some(index);
                            }
                        })
                    });
                }
                if let Some(index) = remove {
                    rows.remove(index);
                }
                if ui
                    .add_enabled(
                        rows.len() < 4096,
                        egui::Button::new(phrase(ui, "Add alias")),
                    )
                    .clicked()
                {
                    rows.push(Default::default());
                }
            }
            Self::Pricing(rows) => {
                ui.label(phrase(ui, "USD per million tokens"));
                let mut remove = None;
                for (index, row) in rows.iter_mut().enumerate() {
                    ui.push_id(index, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            text(ui, &mut row.model, "Model ID", 165.0);
                            if ui.small_button(phrase(ui, "Remove")).clicked() {
                                remove = Some(index);
                            }
                        });
                        Grid::new("rates").num_columns(2).show(ui, |ui| {
                            for (&label, value) in RATE_LABELS.iter().zip(&mut row.values) {
                                let label = ui.label(phrase(ui, label));
                                text(ui, value, "Per million", 95.0).labelled_by(label.id);
                                ui.end_row();
                            }
                        });
                        ui.separator();
                    });
                }
                if let Some(index) = remove {
                    rows.remove(index);
                }
                if ui
                    .add_enabled(
                        rows.len() < 4096,
                        egui::Button::new(phrase(ui, "Add model rate")),
                    )
                    .clicked()
                {
                    rows.push(Rate::default());
                }
            }
            Self::Accounts(groups) => {
                let mut remove = None;
                for (index, group) in groups.iter_mut().enumerate() {
                    ui.push_id(index, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ComboBox::from_label(phrase(ui, "Provider"))
                                .selected_text(&group.provider)
                                .show_ui(ui, |ui| {
                                    for &provider in PROVIDERS {
                                        ui.selectable_value(
                                            &mut group.provider,
                                            provider.to_owned(),
                                            provider,
                                        );
                                    }
                                });
                            if ui.small_button(phrase(ui, "Remove provider")).clicked() {
                                remove = Some(index);
                            }
                        });
                        group.ui(ui);
                        ui.separator();
                    });
                }
                if let Some(index) = remove {
                    groups.remove(index);
                }
                if let Some(&provider) = PROVIDERS
                    .iter()
                    .find(|&&name| groups.iter().all(|group| group.provider != name))
                    && ui.button(phrase(ui, "Add provider")).clicked()
                {
                    groups.push(Group {
                        provider: provider.to_owned(),
                        rows: Vec::new(),
                    });
                }
            }
        }
    }
}

impl Group {
    fn read(provider: &str, group: &Value) -> Self {
        let labels = group["labels"].as_object();
        let plans = group["planLabels"].as_object();
        let order: Vec<_> = group["order"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let mut keys: BTreeSet<&str> = labels
            .into_iter()
            .flatten()
            .map(|(key, _)| key.as_str())
            .chain(plans.into_iter().flatten().map(|(key, _)| key.as_str()))
            .collect();
        for key in &order {
            keys.remove(key);
        }
        let rows = order
            .iter()
            .copied()
            .chain(keys)
            .map(|key| Account {
                key: key.to_owned(),
                label: string(&group["labels"][key]),
                plan: string(&group["planLabels"][key]),
                ordered: order.contains(&key),
                has_label: labels.is_some_and(|labels| labels.contains_key(key)),
                has_plan: plans.is_some_and(|plans| plans.contains_key(key)),
            })
            .collect();
        Self {
            provider: provider.to_owned(),
            rows,
        }
    }

    fn wire(&self) -> Result<Value, &'static str> {
        let mut labels = Map::new();
        let mut plans = Map::new();
        let mut order = Vec::new();
        let mut seen = BTreeSet::new();
        for row in &self.rows {
            if !seen.insert(&row.key) {
                return Err("An account key appears more than once.");
            }
            if row.has_label || !row.label.is_empty() {
                labels.insert(row.key.clone(), row.label.as_str().into());
            }
            if (row.has_plan || !row.plan.is_empty()) && self.provider == "antigravity" {
                plans.insert(row.key.clone(), row.plan.as_str().into());
            }
            if row.ordered {
                order.push(&row.key);
            }
        }
        let mut value = json!({"labels":labels,"order":order});
        if !plans.is_empty() {
            value["planLabels"] = plans.into();
        }
        Ok(value)
    }

    fn ui(&mut self, ui: &mut Ui) {
        let size = self.rows.len();
        let mut remove = None;
        let mut moved = None;
        for (index, row) in self.rows.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                ui.horizontal_wrapped(|ui| {
                    text(ui, &mut row.key, "Account key", 100.0);
                    if text(ui, &mut row.label, "Account label", 100.0).changed() {
                        row.has_label = true;
                    }
                    if self.provider == "antigravity"
                        && text(ui, &mut row.plan, "Plan label", 100.0).changed()
                    {
                        row.has_plan = true;
                    }
                    ui.checkbox(&mut row.ordered, phrase(ui, "Order"));
                    if ui
                        .add_enabled(index > 0, egui::Button::new(phrase(ui, "Up")))
                        .clicked()
                    {
                        moved = Some((index, index - 1));
                    }
                    if ui
                        .add_enabled(index + 1 < size, egui::Button::new(phrase(ui, "Down")))
                        .clicked()
                    {
                        moved = Some((index, index + 1));
                    }
                    if ui.small_button(phrase(ui, "Remove")).clicked() {
                        remove = Some(index);
                    }
                })
            });
        }
        if let Some(index) = remove {
            self.rows.remove(index);
        } else if let Some((first, second)) = moved {
            self.rows.swap(first, second);
        }
        if ui
            .add_enabled(
                self.rows.len() < 200,
                egui::Button::new(phrase(ui, "Add account")),
            )
            .clicked()
        {
            self.rows.push(Account {
                ordered: true,
                ..Account::default()
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_forms_preserve_explicit_empty_plan_labels() {
        let kind = Kind::LimitAccountPresentation;
        let shared =
            json!({"antigravity":{"labels":{"key":""},"order":["key"],"planLabels":{"key":""}}});
        let form = Form::read(kind, &shared);
        assert_eq!(form.wire(kind).unwrap(), shared);
    }
}
