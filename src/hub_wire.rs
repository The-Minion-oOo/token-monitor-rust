use crate::history::{DailyTotal, History};
use crate::usage::{Lifetime, Snapshot, Tokens, Tool};
use chrono::{DateTime, Datelike, NaiveDate, SecondsFormat, Utc};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone)]
pub struct Published {
    pub stats: Value,
    pub devices: Value,
    pub history: Value,
    pub subscriptions: Value,
}

// The archive retains totals by tool. Only the live observation has component counts.
struct Breakdown {
    totals: [u64; 2],
    components: Option<[Tokens; 2]>,
}

fn clients([codex, claude]: [u64; 2]) -> Value {
    json!({ "codex": codex, "claude": claude })
}

impl Breakdown {
    fn total(&self) -> Option<u64> {
        // Android reads JSON counters as signed Longs.
        self.totals[0]
            .checked_add(self.totals[1])
            .filter(|n| i64::try_from(*n).is_ok())
    }

    fn unclassified(&self) -> [u64; 2] {
        let known = self.components.unwrap_or_default();
        std::array::from_fn(|i| self.totals[i] - known[i].total())
    }

    fn period(&self) -> Option<Value> {
        let total = self.total()?;
        let components = self.components.unwrap_or_default();
        let reads = components.map(|c| c.cache_read);
        let writes = components.map(|c| c.cache_write);
        // The desktop Hub includes reasoning in output. The Rust scanner keeps it separate.
        let outputs = components.map(|c| c.output + c.reasoning);
        let unknown = self.unclassified();
        Some(json!({
            "totalTokens": total,
            "clients": clients(self.totals),
            "unpricedTokens": total,
            "clientUnpricedTokens": clients(self.totals),
            "capabilities": { "tokenComponents": unknown == [0, 0], "throughput": false },
            "cacheReadTokens": reads.iter().sum::<u64>(),
            "cacheWriteTokens": writes.iter().sum::<u64>(),
            "outputTokens": outputs.iter().sum::<u64>(),
            "unclassifiedTokens": unknown.iter().sum::<u64>(),
            "clientCacheReads": clients(reads),
            "clientCacheWrites": clients(writes),
            "clientOutputs": clients(outputs),
            "clientUnclassifiedTokens": clients(unknown),
        }))
    }

    fn history_point(&self, date: NaiveDate) -> Option<Value> {
        let total = self.total()?;
        let mut point = json!({ "date": date, "tokens": total, "unpricedTokens": total });
        for (i, name) in ["codex", "claude"].into_iter().enumerate() {
            let tokens = self.totals[i];
            let mut attribution = json!({ "tokens": tokens, "unpricedTokens": tokens });
            if let Some(known) = self.components {
                attribution["cacheReadTokens"] = known[i].cache_read.into();
                attribution["cacheWriteTokens"] = known[i].cache_write.into();
                attribution["outputTokens"] = (known[i].output + known[i].reasoning).into();
                attribution["tokenComponentsAvailable"] = true.into();
            }
            point["perClient"][name] = attribution;
        }
        if let Some(known) = self.components {
            point["cacheReadTokens"] = known.iter().map(|t| t.cache_read).sum::<u64>().into();
            point["cacheWriteTokens"] = known.iter().map(|t| t.cache_write).sum::<u64>().into();
            point["outputTokens"] = known
                .iter()
                .map(|t| t.output + t.reasoning)
                .sum::<u64>()
                .into();
        } else {
            point["unclassifiedTokens"] = total.into();
        }
        point["tokenComponentsAvailable"] = self.components.is_some().into();
        Some(point)
    }
}

pub fn snapshot(
    snapshot: &Snapshot,
    history: Option<&History>,
    lifetime: Option<&Lifetime>,
    observed: DateTime<Utc>,
) -> Published {
    let date = snapshot.day;
    let mut days = BTreeMap::new();
    if let Some(history) = history.filter(|h| h.through == date) {
        for &DailyTotal { day, codex, claude } in history.days.iter().filter(|row| row.day < date) {
            days.insert(
                day,
                Breakdown {
                    totals: [codex, claude],
                    components: None,
                },
            );
        }
    }
    let components = [Tool::Codex, Tool::Claude]
        .map(|tool| snapshot.tools.get(&tool).copied().unwrap_or_default());
    let today = Breakdown {
        totals: components.map(Tokens::total),
        components: Some(components),
    };
    let mut periods = json!({});
    if let Some(period) = today.period() {
        periods["today"] = period;
    }
    if let Some(lifetime) = lifetime.filter(|lifetime| lifetime.covers_today(snapshot)) {
        let usage = [Tool::Codex, Tool::Claude]
            .map(|tool| lifetime.tools.get(&tool).copied().unwrap_or_default());
        let components = usage.map(|usage| usage.tokens);
        let counts = Breakdown {
            totals: components.map(Tokens::total),
            components: Some(components),
        };
        if let Some(mut period) = counts.period() {
            let [codex, claude] = usage.map(|usage| usage.cost_usd);
            let unpriced = usage.map(|usage| usage.unpriced_tokens);
            period["costUsd"] = json!(codex + claude);
            period["clientCosts"] = json!({ "codex": codex, "claude": claude });
            period["unpricedTokens"] = unpriced.iter().sum::<u64>().into();
            period["clientUnpricedTokens"] = clients(unpriced);
            periods["allTime"] = period;
        }
    }
    days.insert(date, today);

    let month_start = date.with_day(1).expect("every month has a first day");
    let month = days.range(month_start..=date);
    if month.clone().count() == date.day() as usize {
        let totals = month
            .map(|(_, d)| d.totals)
            .try_fold([0_u64; 2], |[c, a], [codex, claude]| {
                Some([c.checked_add(codex)?, a.checked_add(claude)?])
            });
        if let Some(period) = totals.and_then(|totals| {
            Breakdown {
                totals,
                components: Some(components),
            }
            .period()
        }) {
            periods["month"] = period;
        }
    }

    let daily: Vec<_> = days
        .iter()
        .filter_map(|(&day, d)| d.history_point(day))
        .collect();
    let preview = &daily[daily.len().saturating_sub(30)..];
    let history = json!({ "daily": daily, "monthly": [] });
    let updated = observed.to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut device = json!({
        "deviceId": "rust-desktop", "hostname": "Token Monitor Rust",
        "platform": "win32", "osName": "Windows", "deviceKind": "desktop",
        "trackedClients": ["codex", "claude"], "updatedAt": updated, "receivedAt": updated,
        "historyAvailable": !daily.is_empty(), "periods": periods,
    });
    let stats = json!({
        "updatedAt": updated, "periods": periods, "devices": [&device],
        "projectsIncomplete": true, "historyPreview": { "daily": preview, "monthly": [] },
    });
    device["history"] = history.clone();
    Published {
        stats,
        devices: json!({ "devices": [device] }),
        history,
        subscriptions: json!({ "ok": true, "version": 1, "updatedAt": "", "subscriptions": [] }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{LifetimeUsage, Session};

    fn publish(prior: &[(&str, u64, u64)], lifetime: Option<&Lifetime>) -> Published {
        let day = "2026-12-03".parse().unwrap();
        let tokens = Tokens {
            input: 4,
            output: 3,
            reasoning: 2,
            cache_read: 1,
            cache_write: 1,
        };
        let today = Snapshot {
            day,
            total: tokens.total(),
            tools: BTreeMap::from([(Tool::Codex, tokens)]),
            sessions: vec![Session {
                tool: Tool::Codex,
                id: "private-session".into(),
                last_active_ms: None,
                tokens,
                models: BTreeMap::from([("private-model".into(), tokens)]),
            }],
        };
        let history = History {
            through: day,
            days: prior
                .iter()
                .map(|&(date, codex, claude)| DailyTotal {
                    day: date.parse().unwrap(),
                    codex,
                    claude,
                })
                .collect(),
        };
        snapshot(
            &today,
            Some(&history),
            lifetime,
            "2026-12-03T22:10:00Z".parse().unwrap(),
        )
    }

    #[test]
    fn publishes_only_aggregates_and_overlays_live_counts_on_retained_history() {
        let wire = publish(
            &[
                ("2026-12-01", 1, 6),
                ("2026-12-02", 0, 0),
                ("2026-12-03", 99, 99),
            ],
            None,
        );
        let periods = &wire.stats["periods"];
        assert_eq!(periods["today"]["totalTokens"], 11);
        assert_eq!(periods["today"]["clientOutputs"]["codex"], 5);
        assert_eq!(
            periods["month"]["clients"],
            json!({ "codex": 12, "claude": 6 })
        );
        assert_eq!(periods["month"]["unpricedTokens"], 18);
        assert_eq!(
            periods["month"]["clientUnclassifiedTokens"],
            clients([1, 6])
        );
        assert!(periods.get("allTime").is_none());
        assert_eq!(wire.history["daily"][1]["tokens"], 0);
        assert_eq!(wire.history["daily"][2]["tokens"], 11);
        assert_eq!(wire.stats["historyPreview"]["daily"], wire.history["daily"]);
        assert_eq!(wire.devices["devices"][0]["history"], wire.history);
        assert_eq!(wire.stats["devices"][0]["deviceId"], "rust-desktop");
        assert_eq!(wire.subscriptions["subscriptions"], json!([]));
        for payload in [wire.stats, wire.devices, wire.history, wire.subscriptions] {
            let body = payload.to_string();
            for private in [
                "private-session",
                "private-model",
                "\"sessions\"",
                "\"projects\"",
            ] {
                assert!(!body.contains(private));
            }
        }
    }

    #[test]
    fn gaps_and_out_of_range_android_counters_remain_unavailable() {
        let missing = publish(&[("2026-12-01", 0, 4)], None);
        assert!(missing.stats["periods"].get("month").is_none());
        assert_eq!(missing.history["daily"].as_array().unwrap().len(), 2);
        let too_large = publish(
            &[
                ("2026-12-01", i64::MAX as u64, 0),
                ("2026-12-02", u64::MAX, 2),
            ],
            None,
        );
        assert!(too_large.stats["periods"].get("month").is_none());
        assert_eq!(too_large.history["daily"].as_array().unwrap().len(), 2);
        assert_eq!(too_large.history["daily"][0]["tokens"], i64::MAX);
    }

    #[test]
    fn lifetime_subtotal_and_coverage_are_published_to_android_without_history_inference() {
        let mut lifetime = Lifetime {
            day: "2026-12-03".parse().unwrap(),
            tools: BTreeMap::from([
                (
                    Tool::Codex,
                    LifetimeUsage {
                        tokens: Tokens {
                            input: 400,
                            ..Tokens::default()
                        },
                        cost_usd: 0.03125,
                        unpriced_tokens: 0,
                    },
                ),
                (
                    Tool::Claude,
                    LifetimeUsage {
                        tokens: Tokens {
                            input: 1200,
                            ..Tokens::default()
                        },
                        cost_usd: 0.125,
                        unpriced_tokens: 300,
                    },
                ),
            ]),
        };
        let wire = publish(&[], Some(&lifetime));
        let all_time = &wire.stats["periods"]["allTime"];
        assert_eq!(all_time["totalTokens"], 1600);
        assert_eq!(all_time["costUsd"], 0.15625);
        assert_eq!(all_time["unpricedTokens"], 300);
        assert_eq!(
            all_time["clientCosts"],
            json!({ "codex": 0.03125, "claude": 0.125 })
        );
        assert_eq!(all_time["clientUnpricedTokens"], clients([0, 300]));
        assert_eq!(wire.stats["devices"][0]["periods"]["allTime"], *all_time);
        assert_eq!(wire.devices["devices"][0]["periods"]["allTime"], *all_time);
        assert_eq!(wire.history["daily"].as_array().unwrap().len(), 1);

        lifetime.day = lifetime.day.pred_opt().unwrap();
        let wire = publish(&[], Some(&lifetime));
        assert!(wire.stats["periods"].get("allTime").is_none());

        lifetime.day = lifetime.day.succ_opt().unwrap();
        lifetime.tools.get_mut(&Tool::Codex).unwrap().tokens.input = 10;
        let wire = publish(&[], Some(&lifetime));
        assert!(wire.stats["periods"].get("allTime").is_none());
    }
}
