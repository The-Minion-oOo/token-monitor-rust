//! What the dashboard shows, from the usage in the form that devices share it.

use super::scan::{Overview, SessionUse};
use crate::hub_wire::model_period;
use crate::language::Language;
use crate::scanner_report::{Graph, Tool};
use crate::vendors::{VENDORS, model_vendor, vendor_index};
use chrono::{DateTime, Datelike, Days, Local, Months, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::Value;

pub(super) const PERIODS: [&str; 3] = ["today", "month", "allTime"];

/// The part of a tool or model in a total.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Share {
    pub(super) id: Option<String>,
    pub(super) label: String,
    pub(super) tokens: u64,
    /// A black or white mark takes the color of the terminal's own text.
    pub(super) color: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Period {
    pub(super) total: u64,
    pub(super) cost: Option<f64>,
    pub(super) unpriced: u64,
    /// Input, cache read, cache write, output and what no source explains.
    pub(super) parts: [u64; 5],
    pub(super) messages: Option<u64>,
    pub(super) active_ms: Option<u64>,
    pub(super) tools: Vec<Share>,
    pub(super) models: Vec<Share>,
    pub(super) sessions: Vec<SessionUse>,
}

/// The color of a tool, a provider or a maker of models.
pub(super) fn color(vendor: &str) -> Option<u32> {
    let rgb = VENDORS[vendor_index(vendor)].2;
    let [_, r, g, b] = rgb.to_be_bytes();
    (r.max(g).max(b) - r.min(g).min(b) > 8).then_some(rgb)
}

pub(super) fn tool_color(tool: Tool) -> Option<u32> {
    color(tool.id())
}

/// The usual spelling of a model ID. Others stay as they are, so they can be recognized.
pub(super) fn model_name(id: &str) -> String {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let parts: Vec<_> = id.split('-').collect();
    match parts[..] {
        [
            "claude",
            family @ ("opus" | "sonnet" | "haiku"),
            major,
            minor,
        ] if digits(major) && digits(minor) => {
            let family = family[..1].to_uppercase() + &family[1..];
            format!("Claude {family} {major}.{minor}")
        }
        ["gemini", version, kind @ ("pro" | "flash")]
            if version.split('.').all(digits) && version.split('.').count() <= 2 =>
        {
            let kind = if kind == "pro" { "Pro" } else { "Flash" };
            format!("Gemini {version} {kind}")
        }
        ["gpt", version, ..] if version.starts_with(|c: char| c.is_ascii_digit()) => {
            format!("GPT-{}", &id[4..])
        }
        _ => id.to_owned(),
    }
}

fn shares(counts: &Value, share: impl Fn(&str) -> Option<(String, Option<u32>)>) -> Vec<Share> {
    let counts = counts.as_object().into_iter().flatten();
    counts
        .filter_map(|(id, tokens)| {
            let tokens = tokens.as_u64().filter(|&tokens| tokens > 0)?;
            let (label, color) = share(id)?;
            Some(Share {
                id: Some(id.clone()),
                label,
                tokens,
                color,
            })
        })
        .collect()
}

fn largest_first(rows: &mut [Share]) {
    rows.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.label.cmp(&b.label)));
}

impl Period {
    fn read(period: &Value, language: Language) -> Option<Self> {
        let count = |name| period[name].as_u64().unwrap_or(0);
        let total = period["totalTokens"].as_u64()?;
        let mut tools = shares(&period["clients"], |id| {
            let known = serde::de::value::StrDeserializer::<serde::de::value::Error>::new(id);
            match Tool::deserialize(known) {
                Ok(tool) => Some((tool.name().to_owned(), tool_color(tool))),
                // Usage that a sender could not give to a tool.
                Err(_) if id.starts_with("__") => None,
                // A newer device can know more tools.
                Err(_) => Some((id.to_owned(), color(id))),
            }
        });
        let named: u64 = tools
            .iter()
            .map(|tool| tool.tokens)
            .fold(0, u64::saturating_add);
        if named < total {
            tools.push(Share {
                id: None,
                label: super::words::Word::Unclassified.of(language).to_owned(),
                tokens: total - named,
                color: color("default"),
            });
        }
        largest_first(&mut tools);
        let mut models = shares(&period["models"], |id| {
            (!matches!(id, "" | "unknown"))
                .then(|| (model_name(id), color(model_vendor(id).unwrap_or("default"))))
        });
        largest_first(&mut models);
        models.truncate(5);
        let [read, write, output, unknown] = [
            "cacheReadTokens",
            "cacheWriteTokens",
            "outputTokens",
            "unclassifiedTokens",
        ]
        .map(count);
        let input = [read, write, output, unknown]
            .into_iter()
            .fold(total, u64::saturating_sub);
        Some(Self {
            total,
            cost: period["costUsd"].as_f64(),
            unpriced: count("unpricedTokens"),
            parts: [input, read, write, output, unknown],
            tools,
            models,
            ..Self::default()
        })
    }
}

/// Tokens by day and by month up to `end`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Trend {
    pub(super) days: [u64; 30],
    pub(super) months: [u64; 12],
    pub(super) end: NaiveDate,
}

impl Trend {
    /// The last column can be newer than the history, which arrives less often.
    fn new(
        end: NaiveDate,
        day: impl Fn(NaiveDate) -> u64,
        month: impl Fn(NaiveDate) -> u64,
        now: [u64; 2],
    ) -> Option<Self> {
        let first = end.with_day(1)?;
        let mut trend = Self {
            days: std::array::from_fn(|at| day(end - Days::new(29 - at as u64))),
            months: std::array::from_fn(|at| {
                first
                    .checked_sub_months(Months::new(11 - at as u32))
                    .map_or(0, &month)
            }),
            end,
        };
        trend.days[29] = trend.days[29].max(now[0]);
        trend.months[11] = trend.months[11].max(now[1]);
        // One value makes no line.
        let known = trend.days.iter().chain(&trend.months);
        known.copied().any(|tokens| tokens > 0).then_some(trend)
    }

    fn from_graph(graph: &Graph, end: NaiveDate, now: [u64; 2]) -> Option<Self> {
        let days: std::collections::BTreeMap<_, _> = graph
            .contributions
            .iter()
            .map(|day| {
                let tokens = day.clients.iter().filter_map(|row| {
                    let tokens = row.tokens.counts(row.client.tool).ok()?;
                    Some(tokens.total())
                });
                (day.date, tokens.fold(0, u64::saturating_add))
            })
            .collect();
        let month = |first: NaiveDate| {
            let next = first + Months::new(1);
            days.range(first..next)
                .map(|(_, tokens)| *tokens)
                .fold(0, u64::saturating_add)
        };
        Self::new(end, |day| days.get(&day).copied().unwrap_or(0), month, now)
    }

    fn from_history(history: &Value, end: NaiveDate, now: [u64; 2]) -> Option<Self> {
        let daily = history["daily"]
            .as_array()
            .filter(|rows| !rows.is_empty())?;
        let monthly = history["monthly"].as_array().map_or(&[][..], Vec::as_slice);
        let find = |rows: &[Value], field: &str, key: String| {
            let row = rows.iter().find(|row| row[field] == key.as_str());
            row.and_then(|row| row["tokens"].as_u64()).unwrap_or(0)
        };
        Self::new(
            end,
            |day| find(daily, "date", day.to_string()),
            |month| find(monthly, "month", month.format("%Y-%m").to_string()),
            now,
        )
    }
}

/// The usage of this computer after a scan.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Usage {
    pub(super) day: NaiveDate,
    pub(super) periods: [Period; 3],
    pub(super) trend: Option<Trend>,
}

impl Usage {
    pub(super) fn new(scan: Overview, language: Language) -> Option<Self> {
        let day = scan.reports[0].day;
        let mut sessions = scan.sessions.unwrap_or_default().into_iter();
        let mut periods = Vec::with_capacity(3);
        for (index, report) in scan.reports.iter().enumerate() {
            let mut period = Period::read(&model_period(report)?, language)?;
            let first = [Some(day), day.with_day(1), None][index];
            if let Some(graph) = &scan.graph {
                let days = || {
                    let days = graph.contributions.iter();
                    days.filter(|row| first.is_none_or(|first| (first..=day).contains(&row.date)))
                };
                let rows = days().flat_map(|day| &day.clients);
                period.messages = rows
                    .map(|row| row.messages)
                    .try_fold(0_u64, |sum, count| sum.checked_add(count?));
                let omitted = graph.omitted_daily_active_ms();
                period.active_ms = days()
                    .map(|day| day.active_ms(omitted))
                    .try_fold(0_u64, |sum, time| sum.checked_add(time?))
                    .filter(|&time| time > 0);
            }
            period.sessions = sessions.next().unwrap_or_default();
            periods.push(period);
        }
        let periods: [Period; 3] = periods.try_into().ok()?;
        let now = [periods[0].total, periods[1].total];
        let trend = scan
            .graph
            .and_then(|graph| Trend::from_graph(&graph, day, now));
        Some(Self {
            day,
            periods,
            trend,
        })
    }

    /// What a new scan says about the one before, if there is any news.
    pub(super) fn news(&self, before: Option<&Self>) -> Option<News> {
        let before = before.filter(|before| before.day == self.day);
        let Some(before) = before.map(|before| &before.periods[0]) else {
            return Some(News::Read);
        };
        let today = &self.periods[0];
        if today.total == before.total {
            return None;
        }
        let Some(added) = today.total.checked_sub(before.total) else {
            return Some(News::Revised);
        };
        let old = |tool: &Share| {
            let old = before.tools.iter().find(|row| row.id == tool.id);
            old.map_or(0, |old| old.tokens)
        };
        let mut changed = today.tools.iter().filter(|tool| tool.tokens != old(tool));
        let only = changed.next().filter(|_| changed.next().is_none());
        // A tool can have less than before while another way of counting raised the total.
        let more = |tool: &Share| tool.tokens.checked_sub(old(tool));
        let tool = only.filter(|tool| tool.id.is_some() && more(tool) == Some(added));
        Some(News::Added {
            tokens: added,
            tool: tool.map(|tool| (tool.label.clone(), tool.color)),
        })
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum News {
    Read,
    Revised,
    Added {
        tokens: u64,
        /// The tool that used all of them.
        tool: Option<(String, Option<u32>)>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Status {
    Live,
    /// A closed laptop is not broken.
    Idle,
    /// Silent for a day.
    Offline,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Device {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) status: Status,
    pub(super) system: String,
    pub(super) detail: Vec<String>,
    pub(super) time: Option<DateTime<Utc>>,
    day: Option<String>,
    pub(super) periods: [Period; 3],
}

/// Everything that a Hub has.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Fleet {
    pub(super) devices: Vec<Device>,
    pub(super) periods: [Period; 3],
    pub(super) trend: Option<Trend>,
}

impl Fleet {
    pub(super) fn read(stats: &Value, now: DateTime<Utc>, language: Language) -> Self {
        let read = |periods: &Value| {
            PERIODS.map(|key| Period::read(&periods[key], language).unwrap_or_default())
        };
        let devices = stats["devices"].as_array().into_iter().flatten();
        let devices = devices.map(|device| {
            let text = |name: &str| device[name].as_str().unwrap_or_default().trim().to_owned();
            let time = [device["receivedAt"].as_str(), device["updatedAt"].as_str()];
            let time = time.into_iter().flatten().find_map(instant);
            let recent = time.is_some_and(|time| now - time < chrono::Duration::days(1));
            let (platform, arch) = text("platform")
                .split_once('-')
                .map_or((text("platform"), String::new()), |(platform, arch)| {
                    (platform.to_owned(), arch.to_owned())
                });
            let known = match platform.as_str() {
                "win32" | "windows" => "Windows",
                "darwin" | "macos" => "macOS",
                "linux" => "Linux",
                "" => "—",
                other => other,
            };
            let version = text("agentVersion");
            let detail = [
                text("osVersion"),
                arch,
                if version.is_empty() {
                    version
                } else {
                    format!("v{version}")
                },
            ];
            let mut periods = read(&device["periods"]);
            // What was used until midnight there is not today's any more.
            for (period, key) in periods.iter_mut().zip(PERIODS) {
                let end = device["periodWindows"][key]["endsAt"].as_str();
                if end.and_then(instant).is_some_and(|end| end <= now) {
                    *period = Period::default();
                }
            }
            let name = text("hostname");
            Device {
                id: text("deviceId"),
                name: if name.is_empty() {
                    text("deviceId")
                } else {
                    name
                },
                status: match (device["stale"].as_bool(), recent) {
                    (Some(false) | None, _) => Status::Live,
                    (_, true) => Status::Idle,
                    _ => Status::Offline,
                },
                system: Some(text("osName"))
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| known.to_owned()),
                detail: detail.into_iter().filter(|text| !text.is_empty()).collect(),
                time,
                day: device["periodWindows"]["today"]["key"]
                    .as_str()
                    .map(str::to_owned),
                periods,
            }
        });
        let devices = devices.collect();
        let periods = read(&stats["periods"]);
        let now = [periods[0].total, periods[1].total];
        let today = Local::now().date_naive();
        Self {
            devices,
            trend: Trend::from_history(&stats["historyPreview"], today, now),
            periods,
        }
    }

    /// The largest user of the period first.
    pub(super) fn ordered(&self, tab: usize) -> Vec<&Device> {
        let mut devices: Vec<_> = self.devices.iter().collect();
        devices.sort_by(|a, b| {
            let tokens = |device: &Device| device.periods[tab].total;
            tokens(b)
                .cmp(&tokens(a))
                .then_with(|| b.time.cmp(&a.time))
                .then_with(|| a.id.cmp(&b.id))
        });
        devices
    }

    /// One line at most for each device. An upload that changes nothing is no news.
    pub(super) fn news(&self, before: &Self) -> Vec<(String, Change)> {
        let changes = self.devices.iter().filter_map(|device| {
            let old = before.devices.iter().find(|old| old.id == device.id);
            let Some(old) = old else {
                return Some((device.name.clone(), Change::Joined));
            };
            let live = [old.status, device.status].map(|status| status == Status::Live);
            let tokens = device.periods[0].total.checked_sub(old.periods[0].total);
            let change = match (live, tokens) {
                ([false, true], _) => Change::Back,
                ([true, false], _) => Change::Quiet,
                (_, Some(tokens @ 1..)) if device.day.is_some() && device.day == old.day => {
                    Change::Added(tokens)
                }
                _ => return None,
            };
            Some((device.name.clone(), change))
        });
        changes.collect()
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Change {
    Joined,
    Back,
    Quiet,
    Added(u64),
}

fn instant(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.to_utc())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn period(clients: Value) -> Value {
        let total: u64 = clients
            .as_object()
            .unwrap()
            .values()
            .map(|tokens| tokens.as_u64().unwrap())
            .sum();
        json!({"totalTokens": total, "clients": clients, "models": {}})
    }

    fn device(id: &str, tokens: u64) -> Value {
        let today = period(json!({"codex": tokens}));
        json!({
            "deviceId": id, "hostname": format!("name of {id}"), "platform": "linux-arm64",
            "agentVersion": "1.2.3", "stale": false, "receivedAt": "2026-12-24T12:00:00Z",
            "periodWindows": {"today": {"key": "2026-12-24", "endsAt": "2026-12-25T00:00:00Z"}},
            "periods": {"today": today, "month": today, "allTime": today},
        })
    }

    fn fleet(devices: &[Value], now: &str) -> Fleet {
        let stats = json!({"devices": devices, "periods": {"today": period(json!({"codex": 5}))}});
        Fleet::read(&stats, instant(now).unwrap(), Language::English)
    }

    #[test]
    fn a_period_names_its_tools_models_and_kinds_of_tokens() {
        let period = json!({
            "totalTokens": 1_000, "costUsd": 1.5, "unpricedTokens": 10,
            "cacheReadTokens": 600, "cacheWriteTokens": 50, "outputTokens": 100,
            "clients": {"claude": 300, "codex": 600, "a-new-tool": 40, "opencode": 0, "__unattributed": 60},
            "models": {
                "gpt-5.4": 500, "claude-sonnet-4-6": 300, "unknown": 9, "gemini-3.5-pro": 100,
                "grok-4": 50, "my-gpt-alias": 5, "small": 4
            },
        });
        let period = Period::read(&period, Language::English).unwrap();
        let rows = |rows: &[Share]| {
            let rows = rows.iter().map(|row| (row.label.clone(), row.tokens));
            rows.collect::<Vec<_>>()
        };
        assert_eq!(period.parts, [250, 600, 50, 100, 0]);
        assert_eq!(
            rows(&period.tools),
            [
                ("Codex".into(), 600),
                ("Claude".into(), 300),
                ("Unclassified".into(), 60),
                ("a-new-tool".into(), 40)
            ]
        );
        assert_eq!(
            rows(&period.models),
            [
                ("GPT-5.4".into(), 500),
                ("Claude Sonnet 4.6".into(), 300),
                ("Gemini 3.5 Pro".into(), 100),
                ("grok-4".into(), 50),
                ("my-gpt-alias".into(), 5)
            ]
        );
        // Codex has a color of its own. Grok's mark is black, so it takes that of the text.
        assert_eq!(period.tools[0].color, Some(0x49a3b0));
        assert_eq!(period.models[3].color, None);
        assert_eq!(Period::read(&json!({}), Language::English), None);
    }

    #[test]
    fn devices_are_live_idle_or_offline_and_old_days_do_not_count() {
        let mut quiet = device("b", 900);
        quiet["stale"] = true.into();
        let devices = [device("a", 100), quiet];
        let now = fleet(&devices, "2026-12-24T12:01:00Z");
        assert_eq!(
            now.devices.iter().map(|d| d.status).collect::<Vec<_>>(),
            [Status::Live, Status::Idle]
        );
        assert_eq!(now.devices[0].name, "name of a");
        assert_eq!(now.devices[0].system, "Linux");
        assert_eq!(now.devices[0].detail, ["arm64", "v1.2.3"]);
        let order = |fleet: &Fleet, tab| {
            let ids = fleet.ordered(tab).into_iter().map(|d| d.id.clone());
            ids.collect::<Vec<_>>()
        };
        assert_eq!(order(&now, 0), ["b", "a"]);
        let later = fleet(&devices, "2026-12-25T12:00:00Z");
        assert_eq!(later.devices[1].status, Status::Offline);
        assert_eq!(later.devices[1].periods[0].total, 0);
        assert_eq!(later.devices[1].periods[2].total, 900);
        assert_eq!(order(&later, 0), ["a", "b"]);
    }

    #[test]
    fn only_a_change_is_news() {
        let now = "2026-12-24T12:01:00Z";
        let mut away = device("a", 100);
        away["stale"] = true.into();
        let mut tomorrow = device("a", 500);
        tomorrow["periodWindows"]["today"]["key"] = "2026-12-25".into();
        let first = fleet(&[device("a", 100)], now);
        for (next, news) in [
            (vec![device("a", 100)], vec![]),
            (vec![device("a", 130)], vec![Change::Added(30)]),
            (vec![device("a", 90)], vec![]),
            (vec![tomorrow], vec![]),
            (vec![away.clone()], vec![Change::Quiet]),
            (vec![device("a", 100), device("b", 1)], vec![Change::Joined]),
        ] {
            let found = fleet(&next, now).news(&first).into_iter();
            assert_eq!(found.map(|(_, change)| change).collect::<Vec<_>>(), news);
        }
        let back = fleet(&[device("a", 200)], now).news(&fleet(&[away], now));
        assert_eq!(back, [("name of a".into(), Change::Back)]);

        let usage = |day: &str, clients| Usage {
            day: day.parse().unwrap(),
            periods: [
                Period::read(&period(clients), Language::English).unwrap(),
                Period::default(),
                Period::default(),
            ],
            trend: None,
        };
        let old = usage("2026-12-24", json!({"codex": 10, "claude": 5}));
        assert_eq!(old.news(None), Some(News::Read));
        assert_eq!(old.news(Some(&old)), None);
        let one = usage("2026-12-24", json!({"codex": 17, "claude": 5}));
        assert_eq!(
            one.news(Some(&old)),
            Some(News::Added {
                tokens: 7,
                tool: Some(("Codex".into(), Some(0x49a3b0)))
            })
        );
        let both = usage("2026-12-24", json!({"codex": 17, "claude": 6}));
        assert_eq!(
            both.news(Some(&old)),
            Some(News::Added {
                tokens: 8,
                tool: None
            })
        );
        assert_eq!(old.news(Some(&one)), Some(News::Revised));
        // The total can grow although the only tool that changed has less.
        let mut fewer = usage("2026-12-24", json!({"codex": 9, "claude": 5}));
        fewer.periods[0].total = 20;
        assert_eq!(
            fewer.news(Some(&old)),
            Some(News::Added {
                tokens: 5,
                tool: None
            })
        );
        let next = usage("2026-12-25", json!({"codex": 1}));
        assert_eq!(next.news(Some(&one)), Some(News::Read));
    }

    #[test]
    fn a_trend_ends_with_what_is_known_now() {
        let end = "2026-01-31".parse().unwrap();
        let history = json!({
            "daily": [{"date": "2026-01-30", "tokens": 7}, {"date": "2025-12-01", "tokens": 9}],
            "monthly": [{"month": "2025-02", "tokens": 3}, {"month": "2026-01", "tokens": 7}],
        });
        let trend = Trend::from_history(&history, end, [5, 12]).unwrap();
        assert_eq!(trend.days[28..], [7, 5]);
        assert_eq!(trend.days[..28], [0; 28]);
        assert_eq!((trend.months[0], trend.months[11]), (3, 12));
        assert_eq!(Trend::from_history(&json!({}), end, [5, 12]), None);
    }
}
