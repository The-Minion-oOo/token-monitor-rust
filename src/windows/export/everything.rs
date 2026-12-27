//! Today, This Month, All Time and the days together, in the files of the original app.

use super::super::all_devices::Origin;
use super::super::{UsageView, atomic_file};
use super::csv_text;
use crate::hub_wire::Usage;
use crate::usage::DailyUsage;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Map, Value, json};
use std::fmt::Write as _;
use std::io;
use std::path::Path;

const JSON_FILE: &str = "token-monitor-export.json";
const PERIODS: [&str; 3] = ["today", "month", "allTime"];

pub(super) struct Everything {
    periods: Value,
    history: Value,
    /// Set when other devices can be in it.
    origin: Option<Origin>,
}

/// Why there is nothing to write yet.
#[derive(Debug, PartialEq)]
pub(super) enum Missing {
    Usage,
    /// Another device didn't report all of its usage.
    Device,
}

/// The entries of an object by name.
fn entries(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten()
}

fn count(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

/// Starts a table. Excel only reads other scripts right with the mark at the start.
fn table(columns: &str) -> String {
    format!("\u{feff}{columns}\r\n")
}

/// Ends a row with its cost, which stays empty when it is unknown.
fn end_row(csv: &mut String, cost: &Value) {
    let cost = cost.as_f64().map(|cost| cost.to_string());
    let _ = write!(csv, ",{}\r\n", cost.unwrap_or_default());
}

impl Everything {
    /// All three ranges have to be known.
    pub(super) fn new(data: UsageView<'_>, days: Option<&DailyUsage>) -> Result<Self, Missing> {
        let usage = Usage {
            archive: None,
            snapshot: data.snapshot.ok_or(Missing::Usage)?,
            history: data.history,
            lifetime: data.lifetime,
            recent: data.recent,
            costs: None,
        };
        let [mut periods, mut history] = crate::hub_wire::export(usage, days);
        let complete = PERIODS.iter().all(|period| periods[*period].is_object());
        if !complete {
            return Err(Missing::Usage);
        }
        if let Some(all) = data.others
            && !all.add_to_file(&mut periods, &mut history)
        {
            return Err(Missing::Device);
        }
        let origin = data.others.map(|all| all.origin());
        Ok(Self {
            periods,
            history,
            origin,
        })
    }

    fn snapshot_table(&self) -> String {
        let mut csv = table("period,dimension,name,tokens,cost_usd");
        for period in PERIODS {
            for (dimension, tokens, costs) in [
                ("tool", "clients", "clientCosts"),
                ("model", "models", "modelCosts"),
            ] {
                let usage = &self.periods[period];
                for (name, tokens) in entries(&usage[tokens]) {
                    let tokens = count(tokens);
                    if tokens == 0 {
                        continue;
                    }
                    let _ = write!(csv, "{period},{dimension},");
                    csv_text(&mut csv, name);
                    let _ = write!(csv, ",{tokens}");
                    end_row(&mut csv, &usage[costs][name]);
                }
            }
        }
        csv
    }

    /// The date, name and usage of each entry of the days.
    fn daily(&self, breakdown: &str) -> impl Iterator<Item = (&str, &String, &Value)> {
        let days = self.history["daily"].as_array().into_iter().flatten();
        days.flat_map(move |day| {
            let date = day["date"].as_str().unwrap_or_default();
            let used = entries(&day[breakdown]).filter(|(_, row)| count(&row["tokens"]) > 0);
            used.map(move |(name, row)| (date, name, row))
        })
    }

    fn daily_table(&self) -> String {
        let mut csv = table("date,tool,tokens,cost_usd");
        for (date, tool, row) in self.daily("perClient") {
            let _ = write!(csv, "{date},");
            csv_text(&mut csv, tool);
            let _ = write!(csv, ",{}", count(&row["tokens"]));
            end_row(&mut csv, &row["cost"]);
        }
        csv
    }

    fn daily_model_table(&self) -> String {
        let mut csv = table(
            "date,model,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,unclassified_tokens,total_tokens,cost_usd",
        );
        for (date, model, row) in self.daily("perModel") {
            let total = count(&row["tokens"]);
            let [output, reads, writes, unknown] = [
                "outputTokens",
                "cacheReadTokens",
                "cacheWriteTokens",
                "unclassifiedTokens",
            ]
            .map(|name| count(&row[name]));
            let input = total.saturating_sub(output + reads + writes + unknown);
            let _ = write!(csv, "{date},");
            csv_text(&mut csv, model);
            let _ = write!(csv, ",{input},{output},{reads},{writes},{unknown},{total}");
            end_row(&mut csv, &row["cost"]);
        }
        csv
    }

    fn json(&self, generated: &str) -> io::Result<Vec<u8>> {
        let snapshot = PERIODS.map(|period| (period.to_owned(), self.periods[period].clone()));
        let mut file = json!({
            "generatedAt": generated,
            "app": {"name": "token-monitor", "version": env!("CARGO_PKG_VERSION")},
            "snapshot": Map::from_iter(snapshot),
            "daily": self.history["daily"],
            "monthly": self.history["monthly"],
        });
        if let Some(origin) = &self.origin {
            let origin = serde_json::to_value(origin)?;
            let fields = file.as_object_mut().into_iter();
            fields.for_each(|file| file.extend(origin.as_object().cloned().unwrap_or_default()));
        }
        let mut bytes = serde_json::to_vec_pretty(&file)?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    /// Returns whether any file changed. A new time alone changes none.
    pub(super) fn write(&self, folder: &Path, now: DateTime<Utc>) -> io::Result<bool> {
        let path = folder.join(JSON_FILE);
        let tables = [
            ("token-monitor-snapshot.csv", self.snapshot_table()),
            ("token-monitor-daily.csv", self.daily_table()),
            ("token-monitor-daily-models.csv", self.daily_model_table()),
        ]
        .map(|(name, table)| (folder.join(name), table.into_bytes()));
        let mut json = self.json(&now.to_rfc3339_opts(SecondsFormat::Millis, true))?;
        // Longer than any file of this app, but a stranger's file isn't read whole.
        let previous = (std::fs::metadata(&path).ok())
            .filter(|file| file.is_file() && file.len() <= 2 * json.len() as u64)
            .and_then(|_| std::fs::read(&path).ok())
            .and_then(|bytes| {
                let previous: Value = serde_json::from_slice(&bytes).ok()?;
                let same = self.json(previous["generatedAt"].as_str()?).ok()?;
                (same == bytes).then_some(same)
            });
        if let Some(previous) = previous {
            json = previous;
        }
        let mut files = vec![(path, json)];
        files.extend(tables);
        atomic_file::write_all_if_changed(&files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{DailyTotal, History};
    use crate::usage::{
        ModelReport, ModelUsage, RecentModelReports, Snapshot, Tokens, Tool, core_counts,
    };
    use crate::windows::all_devices::{
        AllDevices,
        tests::{laptop, of},
    };
    use chrono::{Days, NaiveDate};
    use std::collections::BTreeMap;

    fn usage(output: u64, cost_usd: f64, unpriced_tokens: u64) -> ModelUsage {
        ModelUsage {
            tokens: Tokens {
                input: 100,
                output,
                cache_read: 7,
                ..Tokens::default()
            },
            cost_usd,
            unpriced_tokens,
        }
    }

    fn report(day: NaiveDate, rows: &[(&str, ModelUsage)]) -> ModelReport {
        let mut total = ModelUsage::default();
        for (_, row) in rows {
            total.add(*row).unwrap();
        }
        let models = rows.iter().map(|(name, row)| (name.to_string(), *row));
        ModelReport {
            unsorted: Default::default(),
            day,
            tools: [(Tool::Codex, total)].into(),
            models: [(Tool::Codex, models.collect())].into(),
            timing: None,
        }
    }

    fn sample(check: impl FnOnce(&Everything)) {
        with_devices(None, |all| check(&all.unwrap()));
    }

    fn with_devices(others: Option<&AllDevices>, check: impl FnOnce(Result<Everything, Missing>)) {
        let today = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        let [first, yesterday] = [2, 1].map(|back| today - Days::new(back));
        let known = report(today, &[("gpt, \"six\"", usage(13, 0.5, 0))]);
        let month = report(
            today,
            &[
                ("gpt, \"six\"", usage(13, 0.5, 0)),
                ("=odd", usage(43, 0.0, 150)),
            ],
        );
        let lifetime = report(
            today,
            &[
                ("gpt, \"six\"", usage(913, 1.5, 0)),
                ("=odd", usage(43, 0.0, 150)),
            ],
        );
        let snapshot = Snapshot {
            day: today,
            total: 120,
            tools: [(Tool::Codex, usage(13, 0.0, 0).tokens)].into(),
            sessions: Vec::new(),
        };
        let history = History {
            untracked: Default::default(),
            through: today,
            days: vec![
                DailyTotal::new(first, core_counts(0, 0)),
                DailyTotal::new(yesterday, core_counts(150, 0)),
                DailyTotal::new(today, core_counts(120, 0)),
            ]
            .into(),
        };
        let recent = RecentModelReports {
            today: known,
            month,
            overview: BTreeMap::new(),
            ranges: Vec::new(),
            graph_matched: true,
        };
        let view = UsageView::current(
            today,
            Some(&snapshot),
            Some(&history),
            Some(&recent),
            Some(&lifetime),
        );
        let models: DailyUsage = BTreeMap::from([(
            yesterday,
            BTreeMap::from([((Tool::Codex, "=odd".to_owned()), usage(43, 0.0, 150))]),
        )]);
        check(Everything::new(UsageView { others, ..view }, Some(&models)));
        let view = UsageView::current(today, Some(&snapshot), Some(&history), Some(&recent), None);
        assert_eq!(Everything::new(view, None).err(), Some(Missing::Usage));
    }

    #[test]
    fn all_ranges_and_days_are_written_together() {
        sample(|all| {
            let start = "\u{feff}";
            assert_eq!(
                all.snapshot_table(),
                format!(
                    "{start}period,dimension,name,tokens,cost_usd\r\n\
                     today,tool,codex,120,0.5\r\n\
                     today,model,\"gpt, \"\"six\"\"\",120,0.5\r\n\
                     month,tool,codex,270,0.5\r\n\
                     month,model,'=odd,150,\r\n\
                     month,model,\"gpt, \"\"six\"\"\",120,0.5\r\n\
                     allTime,tool,codex,1170,1.5\r\n\
                     allTime,model,'=odd,150,\r\n\
                     allTime,model,\"gpt, \"\"six\"\"\",1020,1.5\r\n"
                )
            );
            assert_eq!(
                all.daily_table(),
                format!(
                    "{start}date,tool,tokens,cost_usd\r\n\
                     2026-12-02,codex,150,\r\n\
                     2026-12-03,codex,120,0.5\r\n"
                )
            );
            assert_eq!(
                all.daily_model_table(),
                format!(
                    "{start}date,model,input_tokens,output_tokens,cache_read_tokens,\
                     cache_write_tokens,unclassified_tokens,total_tokens,cost_usd\r\n\
                     2026-12-02,'=odd,100,43,7,0,0,150,\r\n\
                     2026-12-03,\"gpt, \"\"six\"\"\",100,13,7,0,0,120,0.5\r\n"
                )
            );
            let json: Value = serde_json::from_slice(&all.json("then").unwrap()).unwrap();
            assert_eq!(json["snapshot"]["allTime"]["totalTokens"], 1170);
            assert_eq!(json["daily"][1]["perModel"]["=odd"]["tokens"], 150);
            assert_eq!(json["monthly"][0]["tokens"], 270);
        });
    }

    #[test]
    fn the_other_devices_count_without_their_names() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        let all = of(&json!([laptop(day)]), day);
        with_devices(Some(&all), |file| {
            let file = file.unwrap();
            let snapshot = file.snapshot_table();
            for row in [
                "today,tool,claude,40,0.2",
                "today,model,claude-test,40,0.2",
                "today,tool,codex,120,0.5",
                "allTime,tool,claude,490,0.2",
            ] {
                assert!(
                    snapshot.contains(&format!("\r\n{row}\r\n")),
                    "{row}\n{snapshot}"
                );
            }
            assert!(
                file.daily_table()
                    .contains("\r\n2026-12-02,claude,30,0.1\r\n")
            );
            assert!(file.daily_table().contains("\r\n2026-12-02,codex,150,\r\n"));
            let models = file.daily_model_table();
            assert!(
                models.contains("\r\n2026-12-02,claude-test,25,5,0,0,0,30,0.1\r\n"),
                "{models}"
            );
            let json: Value = serde_json::from_slice(&file.json("then").unwrap()).unwrap();
            assert_eq!(json["snapshot"]["today"]["totalTokens"], 170);
            assert_eq!(json["snapshot"]["allTime"]["totalTokens"], 1670);
            assert_eq!(json["daily"][1]["tokens"], 180);
            assert_eq!(json["daily"][2]["tokens"], 170);
            assert_eq!(json["daily"][2]["perClient"]["claude"]["tokens"], 40);
            assert_eq!(json["devices"], 2);
            assert!(json["othersAsOf"].is_null());
            assert!(!json.to_string().to_lowercase().contains("laptop"));
        });
        // The days of a device that only sent its totals are missing in the tables.
        let mut old = laptop(day);
        old["historyAvailable"] = false.into();
        with_devices(Some(&of(&json!([old]), day)), |file| {
            assert_eq!(file.err(), Some(Missing::Device));
        });
        sample(|file| {
            let json: Value = serde_json::from_slice(&file.json("then").unwrap()).unwrap();
            assert!(json["devices"].is_null());
        });
    }

    #[test]
    fn export_keeps_compact_totals_and_filters_peer_history_labels_and_fields() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        let mut peer = laptop(day);
        let history = &mut peer["history"];
        history["daily"][0]["private-note"] = "fixture display name".into();
        history["daily"][0]["perModel"]["/fixture/private/profile"] =
            json!({"tokens": 3, "note":"fixture display name"});
        history["daily"][0]["perClient"]["fixture,tool"] = json!({"tokens": 3});
        history["dailyTotals"] = json!([{"date":"2026-12-01","tokens":20,"cost":0.01}]);
        let all = of(&json!([peer]), day);
        with_devices(Some(&all), |file| {
            let file = file.unwrap();
            let json: Value = serde_json::from_slice(&file.json("then").unwrap()).unwrap();
            assert_eq!(json["daily"][0]["tokens"], 20);
            assert_eq!(json["daily"][0]["unclassifiedTokens"], 20);
            assert_eq!(json["daily"][1]["perClient"]["other"]["tokens"], 3);
            let contents = json.to_string();
            for private in [
                "private-note",
                "fixture display name",
                "/fixture/private",
                "fixture,tool",
            ] {
                assert!(!contents.contains(private));
                assert!(!file.daily_table().contains(private));
            }
        });
    }

    #[test]
    fn a_later_export_of_the_same_usage_leaves_the_files_alone() {
        let folder = tempfile::tempdir().unwrap();
        let now = Utc::now();
        sample(|all| {
            assert!(all.write(folder.path(), now).unwrap());
            assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 4);
            let path = folder.path().join(JSON_FILE);
            let first = std::fs::read(&path).unwrap();
            let later = now + chrono::TimeDelta::minutes(5);
            assert!(!all.write(folder.path(), later).unwrap());
            assert_eq!(std::fs::read(&path).unwrap(), first);
            std::fs::remove_file(folder.path().join("token-monitor-daily.csv")).unwrap();
            assert!(all.write(folder.path(), later).unwrap());
            std::fs::write(&path, b"{}").unwrap();
            assert!(all.write(folder.path(), later).unwrap());
            assert_ne!(std::fs::read(&path).unwrap(), first);
        });
    }
}
