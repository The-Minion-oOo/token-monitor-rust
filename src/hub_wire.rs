use crate::calendar::activity_start;
#[cfg(desktop)]
use crate::history::{DailyTotal, History};
#[cfg(desktop)]
use crate::hub::{LOCAL_DEVICE_ID, Published};
#[cfg(desktop)]
use crate::scanner_report::Counters;
use crate::scanner_report::{
    ByTool, Graph, ModelReport, ModelUsage, Tokens, Tool, empty_tool_counts,
};
#[cfg(desktop)]
use crate::this_system::{os, platform};
#[cfg(desktop)]
use crate::usage::{DailyUsage, RecentModelReports, Snapshot, YearDays, month_start};
use axum::body::Bytes;
#[cfg(desktop)]
use chrono::SecondsFormat;
use chrono::{DateTime, Datelike, Days, Local, MappedLocalTime, Months, NaiveDate, TimeZone, Utc};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Later days keep the kinds of tokens in an upload, as in Javis's app. Earlier ones have totals.
const COMPONENT_DAYS: u64 = 30;
/// The totals of the periods and the limits have to fit beside the history in an upload.
const MAX_HISTORY_BYTES: usize = 768 * 1024;
/// A little less than the 1 MiB that older Hubs and some proxies accept, as in Javis's app.
const SMALL_UPLOAD_BYTES: usize = 1024 * 1024 - 16 * 1024;
/// A server or proxy can change its upload limit without reconnecting.
const RECHECK_UPLOAD_LIMIT: Duration = Duration::from_secs(60 * 60);

// The archive retains totals by tool. Only the live observation has component counts.
struct Breakdown {
    totals: ByTool<u64>,
    components: Option<ByTool<Tokens>>,
    costs: ByTool<f64>,
    unpriced: ByTool<u64>,
}

fn clients<T: Default + PartialEq + serde::Serialize>(values: ByTool<T>) -> Value {
    Tool::ALL
        .into_iter()
        .zip(values)
        .filter(|(tool, value)| {
            matches!(tool, Tool::Codex | Tool::Claude) || *value != T::default()
        })
        .map(|(tool, value)| (tool.id().into(), json!(value)))
        .collect::<Map<_, _>>()
        .into()
}

impl Breakdown {
    #[cfg(any(test, desktop))]
    fn unpriced(totals: ByTool<u64>, components: Option<ByTool<Tokens>>) -> Self {
        Self {
            totals,
            components,
            costs: empty_tool_counts(),
            unpriced: totals,
        }
    }

    fn priced(usage: &ByTool<ModelUsage>) -> Self {
        let tokens = usage.map(|usage| usage.tokens);
        Self {
            totals: tokens.map(Tokens::total),
            components: Some(tokens),
            costs: usage.map(|usage| usage.cost_usd),
            unpriced: usage.map(|usage| usage.unpriced_tokens),
        }
    }

    /// Takes the costs of the tools whose tokens are the same in `day`, and the kinds of tokens if
    /// all are.
    #[cfg(desktop)]
    fn add_costs(&mut self, day: &BTreeMap<Tool, ModelUsage>) {
        let known = Self::priced(&usage_by_tool(day));
        for i in 0..self.totals.len() {
            if known.totals[i] == self.totals[i] {
                (self.costs[i], self.unpriced[i]) = (known.costs[i], known.unpriced[i]);
            }
        }
        if known.totals == self.totals {
            self.components = known.components;
        }
    }

    fn total(&self) -> Option<u64> {
        // Android reads JSON counters as signed Longs.
        self.totals
            .into_iter()
            .try_fold(0, u64::checked_add)
            .filter(|n| i64::try_from(*n).is_ok())
    }

    fn unclassified(&self) -> ByTool<u64> {
        let known = self.components.unwrap_or_else(empty_tool_counts);
        std::array::from_fn(|i| self.totals[i] - known[i].total())
    }

    fn period(&self) -> Option<Value> {
        let total = self.total()?;
        let components = self.components.unwrap_or_else(empty_tool_counts);
        let reads = components.map(|c| c.cache_read);
        let writes = components.map(|c| c.cache_write);
        // The desktop Hub includes reasoning in output. The Rust scanner keeps it separate.
        let outputs = components.map(|c| c.output + c.reasoning);
        let unknown = self.unclassified();
        Some(json!({
            "totalTokens": total,
            "clients": clients(self.totals),
            "unpricedTokens": self.unpriced.iter().sum::<u64>(),
            "clientUnpricedTokens": clients(self.unpriced),
            "capabilities": { "tokenComponents": unknown == empty_tool_counts::<u64>(), "throughput": false },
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
        let mut point = json!({ "date": date, "tokens": total });
        let (cost, unpriced) = (self.costs.iter().sum(), self.unpriced.iter().sum());
        add_price(&mut point, cost, unpriced);
        for tool in Tool::ALL {
            let i = tool.index();
            let tokens = self.totals[i];
            if tokens == 0 && !matches!(tool, Tool::Codex | Tool::Claude) {
                continue;
            }
            let mut attribution = json!({ "tokens": tokens });
            add_price(&mut attribution, self.costs[i], self.unpriced[i]);
            if let Some(known) = self.components {
                attribution["cacheReadTokens"] = known[i].cache_read.into();
                attribution["cacheWriteTokens"] = known[i].cache_write.into();
                attribution["outputTokens"] = (known[i].output + known[i].reasoning).into();
                attribution["tokenComponentsAvailable"] = true.into();
            }
            point["perClient"][tool.id()] = attribution;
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

fn usage_by_tool(tools: &BTreeMap<Tool, ModelUsage>) -> ByTool<ModelUsage> {
    Tool::ALL.map(|tool| tools.get(&tool).copied().unwrap_or_default())
}

fn add_price(row: &mut Value, cost: f64, unpriced: u64) {
    row["unpricedTokens"] = unpriced.into();
    if row["tokens"]
        .as_u64()
        .is_some_and(|tokens| unpriced < tokens)
        || cost > 0.0
    {
        row["cost"] = json!(cost);
    }
}

/// The rows of the days. Only the recent ones keep the kinds of tokens.
fn daily_rows(days: BTreeMap<NaiveDate, Breakdown>, today: NaiveDate) -> Vec<Value> {
    let recent = today - Days::new(COMPONENT_DAYS - 1);
    let rows = days.into_iter().filter_map(|(date, mut day)| {
        day.components = day.components.filter(|_| date >= recent);
        day.history_point(date)
    });
    rows.collect()
}

/// How large an update one Hub accepts. It is unknown, or 0, until the Hub refuses one.
#[derive(Clone, Default)]
pub(crate) struct UploadLimit(Arc<Mutex<Option<(usize, Instant)>>>);

impl UploadLimit {
    /// The update itself, or one with fewer days if the Hub refused such a large one before.
    pub(crate) fn fit(&self, bytes: Bytes) -> Bytes {
        self.fit_at(bytes, Instant::now())
    }

    fn fit_at(&self, bytes: Bytes, now: Instant) -> Bytes {
        let remembered = *self.0.lock().expect("Hub upload limit");
        let Some((limit, _)) =
            remembered.filter(|&(limit, until)| now < until && bytes.len() > limit)
        else {
            return bytes;
        };
        with_fewer_days(&bytes, limit).unwrap_or(bytes)
    }

    /// What to send after the Hub refused this update as too large, if it can be smaller.
    pub(crate) fn refused(&self, bytes: &Bytes) -> Option<Bytes> {
        self.refused_at(bytes, Instant::now())
    }

    fn refused_at(&self, bytes: &Bytes, now: Instant) -> Option<Bytes> {
        let limit = if bytes.len() > SMALL_UPLOAD_BYTES {
            SMALL_UPLOAD_BYTES
        } else {
            bytes.len() / 2
        };
        let smaller = with_fewer_days(bytes, limit)?;
        let mut remembered = self.0.lock().expect("Hub upload limit");
        let limit = remembered
            .filter(|&(_, until)| now < until)
            .map_or(limit, |(previous, _)| limit.min(previous));
        *remembered = Some((limit, now + RECHECK_UPLOAD_LIMIT));
        Some(smaller)
    }
}

/// Takes the sessions out of the totals. A Hub has them in its pages too.
pub(crate) fn leave_out_sessions(body: &mut Value) -> bool {
    let mut any = false;
    for period in ["today", "month"] {
        let fields = body["periods"].get_mut(period);
        let fields = fields.and_then(Value::as_object_mut);
        let Some(rows) = fields.and_then(|fields| fields.remove("sessions")) else {
            continue;
        };
        any = true;
        let more = body["sessionDetailsOmitted"][period].as_u64().unwrap_or(0);
        let count = more + rows.as_object().map_or(0, Map::len) as u64;
        if count > 0 {
            body["sessionDetailsOmitted"][period] = count.into();
        }
    }
    any
}

/// An update without sessions and with the recent days that fit, or without a history. A Hub then
/// keeps the one it has.
fn with_fewer_days(bytes: &[u8], limit: usize) -> Option<Bytes> {
    let mut body: Value = serde_json::from_slice(bytes).ok()?;
    if leave_out_sessions(&mut body) {
        let smaller = serde_json::to_vec(&body).ok()?;
        if smaller.len() <= limit {
            return Some(smaller.into());
        }
    }
    let fields = body.as_object_mut()?;
    let history = fields.remove("history")?;
    fields.remove("historyAvailable");
    // The names of the two fields need some room too.
    let room = limit.saturating_sub(serde_json::to_vec(&body).ok()?.len() + 64);
    let today = history["daily"]
        .as_array()?
        .last()
        .and_then(|row| row["date"].as_str()?.parse().ok());
    if let Some(history) = today.and_then(|today| history_within(history, today, room)) {
        body["history"] = history;
        body["historyAvailable"] = true.into();
    }
    Some(serde_json::to_vec(&body).ok()?.into())
}

/// The daily history as a Hub reads it. A very large one starts later.
fn upload_history(daily: Vec<Value>, today: NaiveDate) -> Option<Value> {
    let wire = crate::hub::history::upload_parts(daily, today, false)?;
    history_within(wire, today, MAX_HISTORY_BYTES)
}

fn history_within(mut history: Value, today: NaiveDate, limit: usize) -> Option<Value> {
    let reported_time = history["summary"]["activeTimeMs"]
        .as_u64()
        .and_then(wire_counter);
    while !history["daily"].as_array()?.is_empty() {
        crate::hub::history::summarize_upload(&mut history, today);
        if let Some(ms) = reported_time {
            history["summary"]["activeTimeMs"] = ms.into();
        }
        if serde_json::to_vec(&history).ok()?.len() <= limit {
            return Some(history);
        }
        let daily = history["daily"].as_array_mut()?;
        if daily.len() > 1 {
            daily.drain(..daily.len().div_ceil(2));
        } else {
            history.as_object_mut()?.remove("dailyTotals")?;
        }
    }
    None
}

/// Dated usage reconciled with All Time. Contains only shareable counters and model labels.
pub(crate) struct ArchiveHistory {
    through: NaiveDate,
    prior: Value,
    today: Option<ArchiveDay>,
    prior_tokens: ByTool<Tokens>,
    #[cfg(desktop)]
    retained: BTreeMap<NaiveDate, ByTool<u64>>,
    active_ms: Option<u64>,
}

struct ArchiveDay {
    tools: ByTool<ModelUsage>,
    models: BTreeMap<String, ModelUsage>,
    messages: ByTool<Option<u64>>,
    active_ms: Option<u64>,
}

impl ArchiveDay {
    fn add_details(&self, point: &mut Value, components: bool) {
        point["perModel"] = self
            .models
            .iter()
            .map(|(model, row)| (model.clone(), history_model(*row, components)))
            .collect::<Map<_, _>>()
            .into();
        let mut tools = Tool::ALL.into_iter().filter(|tool| *tool != Tool::Reasonix);
        for tool in tools.clone() {
            if let Some(messages) = self.messages[tool.index()]
                && (messages > 0 || point["perClient"].get(tool.id()).is_some())
            {
                if point["perClient"].get(tool.id()).is_none() {
                    point["perClient"][tool.id()]["tokens"] = 0.into();
                }
                point["perClient"][tool.id()]["messages"] = messages.into();
            }
        }
        let messages = tools.try_fold(0_u64, |sum, tool| {
            sum.checked_add(self.messages[tool.index()]?)
        });
        if let Some(messages) = messages.and_then(wire_counter) {
            point["messages"] = messages.into();
        }
        if let Some(ms) = self.active_ms.and_then(wire_counter) {
            point["activeTimeMs"] = ms.into();
        }
    }
}

fn wire_counter(value: u64) -> Option<u64> {
    i64::try_from(value).ok().map(|_| value)
}

impl ArchiveHistory {
    pub(crate) fn read(graph: &Graph, all: &ModelReport) -> Option<Self> {
        if graph.partial() {
            return None;
        }
        let omitted = graph.omitted_daily_active_ms();
        let mut days = BTreeMap::new();
        let mut total = empty_tool_counts::<ModelUsage>();
        let mut prior_tokens = empty_tool_counts::<Tokens>();
        for contribution in &graph.contributions {
            if contribution.date > all.day {
                return None;
            }
            let mut day = ArchiveDay {
                tools: empty_tool_counts(),
                models: BTreeMap::new(),
                messages: Tool::ALL.map(|_| Some(0)),
                active_ms: contribution.active_ms(omitted),
            };
            for client in &contribution.clients {
                let tool = client.client.tool;
                let i = tool.index();
                let usage = client.usage().ok()?;
                day.tools[i].add(usage).ok()?;
                total[i].add(usage).ok()?;
                if contribution.date < all.day {
                    prior_tokens[i].add(usage.tokens).ok()?;
                }
                let label = tool.shared_model(&client.model_id).into_owned();
                day.models.entry(label).or_default().add(usage).ok()?;
                day.messages[i] = day.messages[i]
                    .zip(client.messages.and_then(wire_counter))
                    .and_then(|(sum, n)| wire_counter(sum.checked_add(n)?));
            }
            if days.insert(contribution.date, day).is_some() {
                return None;
            }
        }
        let aligned = total
            .iter()
            .zip(usage_by_tool(&all.tools))
            .all(|(actual, expected)| {
                actual.tokens == expected.tokens
                    && actual.unpriced_tokens == expected.unpriced_tokens
                    && (actual.cost_usd - expected.cost_usd).abs()
                        <= 1e-10 * actual.cost_usd.max(expected.cost_usd)
            });
        if !aligned {
            return None;
        }
        let day = all.day;
        let recent = day - Days::new(COMPONENT_DAYS - 1);
        let first = days.keys().next().copied().unwrap_or(day).with_day(1)?;
        let today = days.remove(&day);
        #[cfg(desktop)]
        let retained = days
            .iter()
            .map(|(&date, row)| (date, row.tools.map(|usage| usage.tokens.total())))
            .collect();
        let mut points = BTreeMap::new();
        for (date, row) in days {
            let mut usage = Breakdown::priced(&row.tools);
            usage.components = usage.components.filter(|_| date >= recent);
            let mut point = usage.history_point(date)?;
            row.add_details(&mut point, date >= recent);
            points.insert(date, point);
        }
        let mut empty = Breakdown::priced(&empty_tool_counts());
        for date in first
            .max(activity_start(day))
            .iter_days()
            .take_while(|date| *date < day)
        {
            if let std::collections::btree_map::Entry::Vacant(entry) = points.entry(date) {
                empty.components = (date >= recent).then(empty_tool_counts);
                entry.insert(empty.history_point(date)?);
            }
        }
        let prior = crate::hub::history::upload_parts(points.into_values().collect(), day, true)?;
        Some(Self {
            through: day,
            prior,
            today,
            prior_tokens,
            #[cfg(desktop)]
            retained,
            active_ms: graph.reported_active_ms(),
        })
    }

    fn history(
        &self,
        day: NaiveDate,
        current: &Breakdown,
        models: Option<&ModelReport>,
        all: Option<&ModelReport>,
    ) -> Option<Value> {
        if day != self.through {
            return None;
        }
        let today = self.today.as_ref();
        let components = current.components?;
        let scanned = today.map_or_else(empty_tool_counts, |row| row.tools.map(|tool| tool.tokens));
        let aligned = scanned == components;
        let complete = aligned
            || all
                .filter(|report| report.day == day)
                .is_some_and(|report| {
                    Tool::ALL.into_iter().all(|tool| {
                        let index = tool.index();
                        let mut combined = self.prior_tokens[index];
                        combined.add(components[index]).is_ok()
                            && combined
                                == report
                                    .tools
                                    .get(&tool)
                                    .map_or(Tokens::default(), |row| row.tokens)
                    })
                });
        let mut point = if aligned && models.is_none() {
            today.map_or_else(
                || current.history_point(day),
                |row| Breakdown::priced(&row.tools).history_point(day),
            )?
        } else {
            current.history_point(day)?
        };
        if let Some(today) = today.filter(|_| aligned) {
            today.add_details(&mut point, true);
        }
        if let Some(models) = models {
            point["perModel"] = model_points(models.models.values().flatten()).into();
        }
        let mut wire = self.prior.clone();
        crate::hub::history::append_today(&mut wire, point, complete)?;
        if let Some(ms) = self.active_ms.filter(|_| aligned).and_then(wire_counter) {
            wire["summary"]["activeTimeMs"] = ms.into();
        }
        history_within(wire, day, MAX_HISTORY_BYTES)
    }

    #[cfg(desktop)]
    fn covers_retained(&self, live: &BTreeMap<NaiveDate, Breakdown>, today: NaiveDate) -> bool {
        live.range(..today).all(|(date, row)| {
            self.retained
                .get(date)
                .copied()
                .unwrap_or_else(empty_tool_counts)
                == row.totals
        })
    }
}

/// The history of a scan, with today as its period shows it, because a Hub compares the two.
pub(crate) fn scanned_history(
    graph: &Graph,
    today: &ModelReport,
    all: &ModelReport,
) -> Option<Value> {
    let current = Breakdown::priced(&usage_by_tool(&today.tools));
    ArchiveHistory::read(graph, all)?.history(today.day, &current, Some(today), Some(all))
}

/// The established agent history for destinations without lifetime sharing.
pub(crate) fn rolling_history(graph: &Graph, today: &ModelReport) -> Option<Value> {
    if graph.partial() {
        return None;
    }
    let day = today.day;
    let first = graph
        .contributions
        .iter()
        .map(|row| row.date)
        .min()
        .unwrap_or(day)
        .min(day)
        .with_day(1)?
        .max(activity_start(day));
    let mut days: BTreeMap<_, _> = first
        .iter_days()
        .take_while(|date| *date < day)
        .map(|date| (date, empty_tool_counts::<ModelUsage>()))
        .collect();
    for row in &graph.contributions {
        if let Some(usage) = days.get_mut(&row.date) {
            for client in &row.clients {
                usage[client.client.tool.index()]
                    .add(client.usage().ok()?)
                    .ok()?;
            }
        }
    }
    days.insert(day, usage_by_tool(&today.tools));
    let days = days
        .into_iter()
        .map(|(date, usage)| (date, Breakdown::priced(&usage)))
        .collect();
    upload_history(daily_rows(days, day), day)
}

#[derive(Default)]
struct ModelFields {
    tokens: Map<String, Value>,
    costs: Map<String, Value>,
    unpriced: Map<String, Value>,
    cache_reads: Map<String, Value>,
    cache_writes: Map<String, Value>,
    outputs: Map<String, Value>,
}

impl ModelFields {
    fn insert(&mut self, model: &str, usage: &ModelUsage) {
        let tokens = usage.tokens.total();
        self.tokens.insert(model.into(), tokens.into());
        if usage.unpriced_tokens < tokens || usage.cost_usd > 0.0 {
            self.costs.insert(model.into(), json!(usage.cost_usd));
        }
        if usage.unpriced_tokens > 0 {
            self.unpriced
                .insert(model.into(), usage.unpriced_tokens.into());
        }
        self.cache_reads
            .insert(model.into(), usage.tokens.cache_read.into());
        self.cache_writes
            .insert(model.into(), usage.tokens.cache_write.into());
        self.outputs.insert(
            model.into(),
            (usage.tokens.output + usage.tokens.reasoning).into(),
        );
    }
}

fn add_model_fields(period: &mut Value, report: &ModelReport) {
    let mut totals = BTreeMap::<&str, ModelUsage>::new();
    let mut client_models = Map::new();
    let mut client_costs = Map::new();
    let mut client_unpriced = Map::new();
    for (tool, rows) in &report.models {
        let client = tool.id();
        let mut fields = ModelFields::default();
        for (model, usage) in rows {
            if totals.entry(model).or_default().add(*usage).is_err() {
                return;
            }
            fields.insert(model, usage);
        }
        if !fields.tokens.is_empty() {
            client_models.insert(client.into(), fields.tokens.into());
        }
        if !fields.costs.is_empty() {
            client_costs.insert(client.into(), fields.costs.into());
        }
        if !fields.unpriced.is_empty() {
            client_unpriced.insert(client.into(), fields.unpriced.into());
        }
    }
    let mut fields = ModelFields::default();
    for (model, usage) in totals {
        fields.insert(model, &usage);
    }
    period["models"] = fields.tokens.into();
    period["modelCosts"] = fields.costs.into();
    period["modelUnpricedTokens"] = fields.unpriced.into();
    period["modelCacheReads"] = fields.cache_reads.into();
    period["modelCacheWrites"] = fields.cache_writes.into();
    period["modelOutputs"] = fields.outputs.into();
    period["clientModels"] = client_models.into();
    period["clientModelCosts"] = client_costs.into();
    period["clientModelUnpricedTokens"] = client_unpriced.into();
}

pub(crate) fn model_period(report: &ModelReport) -> Option<Value> {
    let counts = Breakdown::priced(&usage_by_tool(&report.tools));
    let mut period = counts.period()?;
    period["costUsd"] = json!(counts.costs.iter().sum::<f64>());
    period["clientCosts"] = clients(counts.costs);
    add_model_fields(&mut period, report);
    Some(period)
}

/// What the app knows of the usage of this computer.
#[cfg(desktop)]
#[derive(Clone, Copy)]
pub(crate) struct Usage<'a> {
    pub snapshot: &'a Snapshot,
    pub history: Option<&'a History>,
    pub lifetime: Option<&'a ModelReport>,
    pub recent: Option<&'a RecentModelReports>,
    /// The verified ones of this year. The history has none.
    pub costs: Option<&'a Arc<YearDays>>,
    pub archive: Option<&'a Arc<ArchiveHistory>>,
}

/// An update of more than 1 MiB with 366 days.
#[cfg(test)]
pub(crate) fn large_update(device: &str) -> Value {
    let day: NaiveDate = "2026-12-03".parse().unwrap();
    let days = (day - Days::new(365)).iter_days().take(366);
    let rows = days.map(|date| {
        let used = |tool: Tool| tool.index().is_multiple_of(2);
        let totals = Tool::ALL.map(|tool| if used(tool) { 100_000_000_000_000 } else { 0 });
        (date, Breakdown::unpriced(totals, None))
    });
    json!({
        "deviceId": device,
        "models": "m".repeat(700 * 1024),
        "history": upload_history(daily_rows(rows.collect(), day), day).unwrap(),
        "historyAvailable": true,
    })
}

/// A Hub that accepts updates of up to `limit` bytes. It gives the size and days of each it gets.
#[cfg(test)]
pub(crate) async fn small_hub(
    limit: usize,
) -> (String, tokio::sync::mpsc::Receiver<(usize, usize)>) {
    use axum::{Json, Router, http::StatusCode, routing::post};
    let (seen, received) = tokio::sync::mpsc::channel(8);
    let ingest = move |bytes: Bytes| {
        let seen = seen.clone();
        async move {
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            let days = body["history"]["daily"].as_array();
            assert_eq!(body["historyAvailable"] == true, days.is_some());
            if let Some(last) = days.and_then(|days| days.last()) {
                assert_eq!(last["date"], "2026-12-03");
            }
            let seen = seen.send((bytes.len(), days.map_or(0, Vec::len))).await;
            seen.unwrap();
            let status = if bytes.len() > limit {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::OK
            };
            (
                status,
                Json(json!({"ok": true, "deviceId": body["deviceId"]})),
            )
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .route("/api/ingest", post(ingest))
        .layer(axum::extract::DefaultBodyLimit::disable());
    tokio::spawn(async move { axum::serve(listener, router).await });
    (address, received)
}

#[cfg(all(test, desktop))]
impl<'a> Usage<'a> {
    pub(crate) fn of(snapshot: &'a Snapshot) -> Self {
        Self {
            snapshot,
            history: None,
            lifetime: None,
            recent: None,
            costs: None,
            archive: None,
        }
    }
}

#[cfg(desktop)]
pub(crate) fn snapshot(usage: Usage<'_>, observed: DateTime<Utc>) -> Published {
    let day = usage.snapshot.day;
    let LocalReport { mut device, days } = local_report(LOCAL_DEVICE_ID, usage, observed);
    let history = usage.archived(&days).map_or_else(
        || crate::hub::history::local(&daily_rows(days, day), day),
        |wire| crate::hub::history::local_preview(&wire, day),
    );
    device["receivedAt"] = device["updatedAt"].clone();
    device["historyAvailable"] = (!history["daily"].as_array().is_none_or(Vec::is_empty)).into();
    let mut stats = json!({
        "updatedAt": device["updatedAt"], "periods": device["periods"], "devices": [&device],
        "projectsIncomplete": true,
    });
    crate::hub::history::decorate_stats(&mut stats, &history);
    crate::hub::history::keep_local_preview_attribution(&mut stats, &history);
    device["history"] = history.clone();
    let mut devices = json!({"devices": [device]});
    crate::hub::history::decorate_device_revision(&mut stats, &mut devices);
    Published {
        stats,
        devices,
        history,
    }
}

/// The periods and the days of this computer for a file, with the models of each day.
#[cfg(desktop)]
pub(crate) fn export(usage: Usage<'_>, models: Option<&DailyUsage>) -> [Value; 2] {
    let mut costs = YearDays::new();
    for (&date, rows) in models.into_iter().flatten() {
        let mut tools = BTreeMap::<_, ModelUsage>::new();
        let mut rows = rows.iter();
        let sums = rows.try_for_each(|((tool, _), row)| tools.entry(*tool).or_default().add(*row));
        if sums.is_ok() {
            costs.insert(date, tools);
        }
    }
    let costs = Arc::new(costs);
    let usage = Usage {
        costs: Some(&costs),
        ..usage
    };
    let today = usage.snapshot.day;
    let recent = usage.recent.map(|reports| &reports.today);
    let live = recent.filter(|report| report.matches_today(usage.snapshot));
    let LocalReport { mut device, days } = local_report(LOCAL_DEVICE_ID, usage, Utc::now());
    let daily = days
        .range(activity_start(today)..)
        .filter_map(|(&date, day)| {
            let mut point = day.history_point(date)?;
            let rows: Vec<_> = match live.filter(|_| date == today) {
                Some(live) => live.models.values().flatten().collect(),
                None => {
                    let rows = models.and_then(|days| days.get(&date)).into_iter();
                    rows.flatten()
                        .map(|((_, model), row)| (model, row))
                        .collect()
                }
            };
            point["perModel"] = model_points(rows).into();
            Some(point)
        });
    let daily: Vec<_> = daily.collect();
    let history = crate::hub::history::local(&daily, today);
    [device["periods"].take(), history]
}

/// Adds what another device used to a period of `export`.
#[cfg(desktop)]
pub(crate) fn add_device(period: &mut Value, day: NaiveDate, more: &crate::hub::DeviceReport) {
    let cost = period["costUsd"].as_f64().unwrap_or_default() + more.price.0;
    let unpriced = u128::from(period["unpricedTokens"].as_u64().unwrap_or_default()) + more.price.1;
    let components = [
        ("cacheReadTokens", more.components.cache_read),
        ("cacheWriteTokens", more.components.cache_write),
        (
            "outputTokens",
            more.components.output + more.components.reasoning,
        ),
    ];
    let components = components.map(|(name, value)| {
        (
            name,
            value.saturating_add(period[name].as_u64().unwrap_or_default()),
        )
    });
    let report = ModelReport {
        day,
        tools: more.tools.clone(),
        models: more.models.clone(),
        timing: None,
        unsorted: Default::default(),
    };
    if let Some(more) = model_period(&report) {
        add(period, &more);
    }
    let mut fields = ModelFields::default();
    for (model, usage) in &more.unsorted.models {
        fields.insert(model, usage);
    }
    let rest = more.unsorted.rest;
    let more = json!({
        "totalTokens": rest.tokens.total(),
        "costUsd": rest.cost_usd,
        "unpricedTokens": rest.unpriced_tokens,
        "cacheReadTokens": rest.tokens.cache_read,
        "cacheWriteTokens": rest.tokens.cache_write,
        "outputTokens": rest.tokens.output + rest.tokens.reasoning,
        "models": fields.tokens,
        "modelCosts": fields.costs,
        "modelUnpricedTokens": fields.unpriced,
        "modelCacheReads": fields.cache_reads,
        "modelCacheWrites": fields.cache_writes,
        "modelOutputs": fields.outputs,
    });
    add(period, &more);
    period["costUsd"] = json!(cost);
    period["unpricedTokens"] = u64::try_from(unpriced).unwrap_or(u64::MAX).into();
    for (name, count) in components {
        period[name] = count.into();
    }
}

/// A history row for an export, from a device's current period report.
#[cfg(desktop)]
pub(crate) fn export_device_day(
    day: NaiveDate,
    report: &crate::hub::DeviceReport,
    accounting: &crate::hub::DeviceAccounting,
) -> Option<Value> {
    let usage = Breakdown::priced(&usage_by_tool(&report.tools));
    let mut row = usage.history_point(day)?;
    row["tokens"] = accounting.tokens.into();
    row.as_object_mut()?.remove("cost");
    let unpriced = accounting.unpriced_tokens.unwrap_or_else(|| {
        if accounting.cost_usd.is_some() {
            0
        } else {
            accounting.tokens
        }
    });
    add_price(&mut row, accounting.usd(), unpriced);
    let unknown = accounting.unknown_components();
    row["unclassifiedTokens"] = unknown.into();
    row["tokenComponentsAvailable"] = accounting.token_components.into();
    let components = [
        ("cacheReadTokens", accounting.cache_read),
        ("cacheWriteTokens", accounting.cache_write),
        ("outputTokens", accounting.output),
    ];
    for (name, value) in components {
        match value {
            Some(value) => row[name] = value.into(),
            None => {
                row.as_object_mut()?.remove(name);
            }
        }
    }
    let models = report.models.values().flat_map(|rows| rows.iter());
    let loose = report.unsorted.models.iter();
    row["perModel"] = model_points(models.chain(loose)).into();
    if unknown != 0 || !accounting.token_components {
        for kind in ["perClient", "perModel"] {
            for entry in row[kind]
                .as_object_mut()
                .into_iter()
                .flat_map(Map::values_mut)
            {
                for (name, _) in components {
                    entry.as_object_mut()?.remove(name);
                }
                entry["tokenComponentsAvailable"] = false.into();
                entry["unclassifiedTokens"] = entry["tokens"].clone();
            }
        }
    }
    Some(row)
}

/// Adds every number, and keeps a capability only if both have it.
#[cfg(desktop)]
fn add(sum: &mut Value, more: &Value) {
    match (sum, more) {
        (Value::Object(sum), Value::Object(more)) => {
            for (key, more) in more {
                match sum.get_mut(key) {
                    Some(sum) => add(sum, more),
                    None => _ = sum.insert(key.clone(), more.clone()),
                }
            }
        }
        (Value::Bool(sum), Value::Bool(more)) => *sum &= more,
        (sum, more) => {
            if let (Some(a), Some(b)) = (sum.as_u64(), more.as_u64()) {
                *sum = a.saturating_add(b).into();
            } else if let (Some(a), Some(b)) = (sum.as_f64(), more.as_f64()) {
                *sum = json!(a + b);
            }
        }
    }
}

/// What each model used on a day, with the usage of all its tools together.
fn model_points<'a>(
    rows: impl IntoIterator<Item = (&'a String, &'a ModelUsage)>,
) -> Map<String, Value> {
    let mut models = BTreeMap::<&str, ModelUsage>::new();
    for (model, row) in rows {
        // A sum that doesn't fit would be wrong anyway, and the tools keep their own.
        let _ = models.entry(model).or_default().add(*row);
    }
    models
        .into_iter()
        .map(|(model, row)| (model.to_owned(), history_model(row, true)))
        .collect()
}

fn history_model(row: ModelUsage, components: bool) -> Value {
    let tokens = row.tokens;
    let mut point = json!({ "tokens": tokens.total() });
    if components {
        point["cacheReadTokens"] = tokens.cache_read.into();
        point["cacheWriteTokens"] = tokens.cache_write.into();
        point["outputTokens"] = (tokens.output + tokens.reasoning).into();
        point["tokenComponentsAvailable"] = true.into();
    }
    add_price(&mut point, row.cost_usd, row.unpriced_tokens);
    point
}

#[cfg(desktop)]
pub(crate) fn sender_device(
    id: &str,
    usage: Usage<'_>,
    observed: DateTime<Utc>,
    interval: std::time::Duration,
) -> Value {
    let LocalReport { mut device, days } = local_report(id, usage, observed);
    let day = usage.snapshot.day;
    let history = if usage.archive.is_some() {
        usage.archived(&days)
    } else if usage.history.is_some_and(|history| history.through == day) {
        upload_history(daily_rows(days, day), day)
    } else {
        None
    };
    if let Some(history) = history {
        device["history"] = history;
        device["historyAvailable"] = true.into();
    }
    add_interval(&mut device, interval);
    device
}

#[cfg(desktop)]
impl Usage<'_> {
    fn archived(&self, days: &BTreeMap<NaiveDate, Breakdown>) -> Option<Value> {
        let archive = self.archive?;
        let day = self.snapshot.day;
        self.history.filter(|history| history.through == day)?;
        if !archive.covers_retained(days, day) {
            return None;
        }
        let models = self
            .recent
            .map(|recent| &recent.today)
            .filter(|today| today.matches_today(self.snapshot));
        archive.history(day, days.get(&day)?, models, self.lifetime)
    }
}

#[cfg(desktop)]
pub(crate) fn sender_periods(
    id: &str,
    usage: Usage<'_>,
    observed: DateTime<Utc>,
    interval: std::time::Duration,
) -> Value {
    let mut device = local_report(id, usage, observed).device;
    add_interval(&mut device, interval);
    device
}

#[cfg(desktop)]
fn add_interval(device: &mut Value, interval: std::time::Duration) {
    device["syncUploadIntervalMs"] = json!(match interval.as_secs() {
        0..=300 => 0,
        301..=600 => 600_000,
        601..=1200 => 1_200_000,
        _ => 1_800_000,
    });
}

/// Says which tools the device tracks. A Hub keeps the usage of any other tool until the device's
/// day or month ends, but only while the report has no number for it, not even zero.
pub(crate) fn name_tracked(device: &mut Value, tracks: impl Fn(Tool) -> bool) {
    let (tracked, others): (Vec<_>, Vec<_>) = Tool::ALL.into_iter().partition(|tool| tracks(*tool));
    let periods = device["periods"].as_object_mut();
    for period in periods.into_iter().flatten().map(|(_, period)| period) {
        let maps = period.as_object_mut().into_iter().flatten();
        for (_, map) in maps.filter(|(key, _)| key.starts_with("client")) {
            for tool in &others {
                if let Some(map) = map.as_object_mut()
                    && map.get(tool.id()).and_then(Value::as_f64) == Some(0.0)
                {
                    map.remove(tool.id());
                }
            }
        }
    }
    device["trackedClients"] = tracked.into_iter().map(Tool::id).collect();
}

/// The names of projects have to fit beside the history, the limits and the totals.
#[cfg(desktop)]
const MAX_PROJECT_BYTES: usize = 192 * 1024;

/// Adds the projects of all time, with the most used first if not all of them fit. Those of today
/// and the month come with the sessions. Without the details of sessions, only the tokens are sent.
#[cfg(desktop)]
pub(crate) fn add_projects(
    device: &mut Value,
    projects: Option<&crate::hub::projects::ProjectReport>,
    details: bool,
) {
    add_project_period(device, "allTime", projects, details, MAX_PROJECT_BYTES);
}

/// The same for today or this month.
#[cfg(desktop)]
pub(crate) fn add_recent_projects(
    device: &mut Value,
    period: &str,
    projects: &crate::hub::projects::ProjectReport,
    details: bool,
) {
    add_project_period(
        device,
        period,
        Some(projects),
        details,
        MAX_PROJECT_BYTES / 2,
    );
}

#[cfg(windows)]
pub(crate) fn add_agent_projects(
    device: &mut Value,
    projects: Option<&[crate::hub::projects::ProjectReport; 3]>,
) {
    let periods = ["today", "month", "allTime"];
    for (index, period) in periods.into_iter().enumerate() {
        let known = projects.map(|projects| &projects[index]);
        add_project_period(
            device,
            period,
            known,
            false,
            MAX_PROJECT_BYTES / periods.len(),
        );
    }
}

#[cfg(desktop)]
fn add_project_period(
    device: &mut Value,
    key: &str,
    projects: Option<&crate::hub::projects::ProjectReport>,
    details: bool,
    mut room: usize,
) {
    device["projectsEnabled"] = true.into();
    let Some(period) = device["periods"]
        .get_mut(key)
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    let mut incomplete = projects.is_none_or(|projects| projects.incomplete);
    let mut rows: Vec<_> = projects.iter().flat_map(|all| &all.rows).collect();
    rows.sort_by(|a, b| b.1.tokens.cmp(&a.1.tokens).then_with(|| a.0.cmp(b.0)));
    let mut sent = Map::new();
    let total_rows = rows.len();
    for (key, project) in rows {
        let row = if details {
            json!(project)
        } else {
            json!({
                "label": project.label, "tokens": project.tokens, "costUsd": 0,
                "unpricedTokens": project.tokens, "clients": project.clients, "models": {},
            })
        };
        let left = room.checked_sub(row.to_string().len() + key.len() + 8);
        let Some(left) = left else {
            incomplete = true;
            break;
        };
        room = left;
        sent.insert(key.clone(), row);
    }
    let omitted = total_rows.saturating_sub(sent.len());
    period.insert("projects".into(), sent.into());
    if incomplete {
        if key == "allTime" {
            device["allTimeProjectsIncomplete"] = true.into();
        } else {
            device["periodProjectsOmitted"][key] = omitted.max(1).into();
        }
    }
}

#[cfg(desktop)]
struct LocalReport {
    device: Value,
    days: BTreeMap<NaiveDate, Breakdown>,
}

/// The timed part of one model, as a Hub reads it.
#[cfg(desktop)]
fn speed((model, timed): (&String, &Counters)) -> Option<(String, Value)> {
    let part = |value: u128| u64::try_from(value).ok();
    let ms = part(timed.total_duration_ms).filter(|ms| *ms > 0)?;
    let value = json!({
        "timedTokens": part(timed.timed_tokens)?,
        "timedOutputTokens": part(timed.timed_output_tokens)?,
        "timedDurationMs": ms,
    });
    Some((model.clone(), value))
}

#[cfg(desktop)]
fn local_report(id: &str, usage: Usage<'_>, observed: DateTime<Utc>) -> LocalReport {
    let Usage {
        snapshot,
        history,
        lifetime,
        recent,
        costs,
        archive: _,
    } = usage;
    let date = snapshot.day;
    let mut days = BTreeMap::new();
    if let Some(history) = history.filter(|h| h.through == date) {
        for &DailyTotal { day, tokens, .. } in history.days.iter().filter(|row| row.day < date) {
            let mut row = Breakdown::unpriced(tokens, None);
            if let Some(known) = costs.and_then(|costs| costs.get(&day)) {
                row.add_costs(known);
            }
            days.insert(day, row);
        }
    }
    let components = Tool::ALL.map(|tool| snapshot.tools.get(&tool).copied().unwrap_or_default());
    let mut today = Breakdown::unpriced(components.map(Tokens::total), Some(components));
    let mut periods = json!({});
    let recent = recent.filter(|reports| reports.today.matches_today(snapshot));
    let today_models = recent.map(|recent| &recent.today).and_then(model_period);
    if let Some(mut period) = today_models.or_else(|| today.period()) {
        if let Some(timing) = recent.and_then(|recent| recent.today.timing.as_ref()) {
            let sample = timing.all;
            let total = period["totalTokens"].as_u64().unwrap_or_default();
            let output = period["outputTokens"].as_u64().unwrap_or_default();
            if sample.total_duration_ms > 0
                && sample.total_duration_ms <= i64::MAX as u128
                && sample.timed_tokens <= u128::from(total)
                && sample.timed_output_tokens <= sample.timed_tokens.min(u128::from(output))
            {
                period["timedTokens"] = (sample.timed_tokens as u64).into();
                period["timedOutputTokens"] = (sample.timed_output_tokens as u64).into();
                period["timedDurationMs"] = (sample.total_duration_ms as u64).into();
                period["capabilities"]["throughput"] = true.into();
                let models: Map<_, _> = timing.models.iter().filter_map(speed).collect();
                if !models.is_empty() {
                    period["modelThroughput"] = models.into();
                }
            }
        }
        periods["today"] = period;
    }
    if let Some(recent) = recent {
        today.add_costs(&recent.today.tools);
    }
    let lifetime = lifetime.filter(|row| row.covers_today(snapshot));
    if let Some(period) = lifetime.and_then(model_period) {
        periods["allTime"] = period;
    }
    days.insert(date, today);

    let month = days.range(month_start(date)..=date);
    if month.clone().count() == date.day() as usize {
        let totals =
            month
                .map(|(_, d)| d.totals)
                .try_fold(empty_tool_counts::<u64>(), |mut sum, totals| {
                    for (value, more) in sum.iter_mut().zip(totals) {
                        *value = value.checked_add(more)?;
                    }
                    Some(sum)
                });
        if let Some(period) = totals.and_then(|totals| {
            let models = recent
                .map(|recent| &recent.month)
                .filter(|report| report.matches_totals(date, totals.map(u128::from)))
                .and_then(model_period);
            models.or_else(|| Breakdown::unpriced(totals, Some(components)).period())
        }) {
            periods["month"] = period;
        }
    }

    let updated = observed.to_rfc3339_opts(SecondsFormat::Millis, true);
    let tracked: Vec<_> = Tool::ALL
        .into_iter()
        .filter(|tool| {
            matches!(tool, Tool::Codex | Tool::Claude)
                || days.values().any(|day| day.totals[tool.index()] > 0)
                || lifetime.is_some_and(|report| report.tools.contains_key(tool))
        })
        .map(Tool::id)
        .collect();
    let (system, version) = os();
    // One chosen in Settings stands for the name of the computer.
    let own = id == LOCAL_DEVICE_ID || crate::this_computer::random_id(id);
    let name = if own {
        crate::windows::devices::computer_name()
    } else {
        id
    };
    let kind = crate::device_kind::host().id();
    let device = json!({
        "deviceId": id, "hostname": name,
        "platform": platform(), "osName": system, "osVersion": version, "deviceKind": kind,
        "agentVersion": env!("CARGO_PKG_VERSION"),
        "trackedClients": tracked, "updatedAt": updated,
        "projectsEnabled": false, "periods": periods,
        "periodWindows": period_windows(date),
    });
    LocalReport { device, days }
}

pub(crate) fn period_windows(date: NaiveDate) -> Value {
    let [today, month] = usage_window_ends(date);
    let mut windows = json!({"today": {"key": date, "endsAt": today}, "month": {"endsAt": month}});
    if let Some(zone) = local_zone().filter(|zone| valid_time_zone_name(zone)) {
        windows["timeZone"] = zone.into();
    }
    windows
}

/// The name of the zone `Local` uses, so scans, dates and uploads agree on a day.
pub(crate) fn local_zone() -> Option<String> {
    // `Local` reads TZ only on Unix. Windows always uses the system zone.
    let named = if cfg!(unix) {
        std::env::var("TZ")
            .ok()
            .and_then(|value| named_zone(&value))
    } else {
        None
    };
    named.or_else(|| iana_time_zone::get_timezone().ok())
}

/// TZ can hold a zone name, or the path of a zone file such as `:/etc/localtime`.
fn named_zone(value: &str) -> Option<String> {
    let value = value.strip_prefix(':').unwrap_or(value);
    let name = value
        .rsplit_once("/zoneinfo/")
        .map_or(value, |(_, name)| name);
    (!name.is_empty() && name != "localtime" && !name.starts_with('/')).then(|| name.to_owned())
}

pub(crate) fn valid_time_zone_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'_' | b'+' | b'-'))
}

pub(crate) fn usage_window_ends(date: NaiveDate) -> [Option<DateTime<Utc>>; 2] {
    let next_month = date
        .with_day(1)
        .and_then(|day| day.checked_add_months(Months::new(1)));
    [date.succ_opt(), next_month].map(|day| day_start(&Local, day?))
}

fn day_start<Z: TimeZone>(zone: &Z, day: NaiveDate) -> Option<DateTime<Utc>> {
    let midnight = day.and_hms_opt(0, 0, 0)?;
    if let MappedLocalTime::Single(start) = zone.from_local_datetime(&midnight) {
        return Some(start.with_timezone(&Utc));
    }
    // Some zones change their clocks at midnight, so it is skipped or repeated.
    // Find the first second that falls on the day.
    let middle = midnight.and_utc().timestamp();
    let [mut before, mut start] = [middle - 15 * 3600, middle + 15 * 3600];
    while start - before > 1 {
        let next = before + (start - before) / 2;
        if zone.timestamp_opt(next, 0).single()?.date_naive() >= day {
            start = next;
        } else {
            before = next;
        }
    }
    DateTime::from_timestamp(start, 0)
}

#[cfg(all(test, desktop))]
mod tests {
    use super::*;

    #[test]
    fn review_a_a_hub_retries_full_history_after_the_reduction_expires() {
        let payload: Bytes = serde_json::to_vec(&json!({
            "history": {"daily":[{"date":"2026-12-28","tokens":500}],"monthly":[]},
            "historyAvailable": true,
            "status": "example",
        }))
        .unwrap()
        .into();
        let limit = UploadLimit::default();
        let sender = limit.clone();
        let other_hub = UploadLimit::default();
        let refused_at = Instant::now();
        let later = |seconds| refused_at + std::time::Duration::from_secs(seconds);
        let shorter = sender.refused_at(&payload, refused_at).unwrap();
        assert!(shorter.len() < payload.len());
        assert_eq!(limit.fit_at(payload.clone(), later(1)), shorter);
        assert_eq!(other_hub.fit_at(payload.clone(), later(1)), payload);
        assert_eq!(limit.fit_at(payload.clone(), later(3_600)), payload);
    }

    #[test]
    fn a_hub_with_a_small_limit_loses_the_sessions_before_the_history() {
        let sessions: Map<_, _> = (0..50)
            .map(|id| (format!("codex:{id}"), json!({})))
            .collect();
        let body = json!({
            "history": {"daily":[{"date":"2026-12-28","tokens":500}],"monthly":[]},
            "periods": {"today": {"totalTokens": 9, "sessions": sessions}},
            "sessionDetailsOmitted": {"today": 2},
        });
        let bytes = serde_json::to_vec(&body).unwrap();
        let smaller = with_fewer_days(&bytes, bytes.len() / 2).unwrap();
        let smaller: Value = serde_json::from_slice(&smaller).unwrap();
        assert_eq!(smaller["history"], body["history"]);
        assert_eq!(smaller["periods"]["today"], json!({"totalTokens": 9}));
        assert_eq!(smaller["sessionDetailsOmitted"]["today"], 52);
    }

    #[test]
    fn raw_upload_does_not_promote_an_incomplete_month_after_a_retry() {
        let today: NaiveDate = "2027-01-15".parse().unwrap();
        let first: NaiveDate = "2026-12-20".parse().unwrap();
        let daily = first
            .iter_days()
            .take_while(|day| *day <= today)
            .map(|day| json!({"date":day, "tokens":10}))
            .collect();
        let wire = upload_history(daily, today).unwrap();
        assert_eq!(wire["monthly"], json!([{"month":"2027-01", "tokens":150}]));
        let body = serde_json::to_vec(&json!({"history":wire,"historyAvailable":true})).unwrap();
        let retry: Value = serde_json::from_slice(&with_fewer_days(&body, 400).unwrap()).unwrap();
        assert!(retry["history"]["daily"].as_array().unwrap().len() < 27);
        assert_eq!(retry["history"]["monthly"], wire["monthly"]);
    }

    #[test]
    fn january_upload_keeps_previous_year_prices_and_lifetime_activity_after_a_retry() {
        let row = |model, input, cost, messages| {
            json!({
                "client": "codex", "modelId": model, "cost": cost, "messages": messages,
                "tokens": {"input":input,"output":0,"cacheRead":0,"cacheWrite":0,"reasoning":0},
                "costProvenance": {"kind":"estimated"},
            })
        };
        let model = "gpt-5";
        let graph: Graph = serde_json::from_value(json!({
            "timeMetrics":{"totalActiveTimeMs":5500},
            "contributions":[
                {"date":"2025-12-25","clients":[row("C:/local/generated/model", 500, 0.5, 5)],"activeTimeMs":500},
                {"date":"2026-12-31","clients":[row(model, 45, 0.125, 2)],"activeTimeMs":2000},
                {"date":"2027-01-01","clients":[row(model, 80, 0.25, 3)],"activeTimeMs":3000},
            ],
        })).unwrap();
        let day = "2027-01-01".parse().unwrap();
        let priced = |input, cost_usd| ModelUsage {
            tokens: Tokens {
                input,
                ..Tokens::default()
            },
            cost_usd,
            unpriced_tokens: 0,
        };
        let today_usage = priced(80, 0.25);
        let today = ModelReport {
            day,
            tools: BTreeMap::from([(Tool::Codex, today_usage)]),
            models: BTreeMap::from([(Tool::Codex, BTreeMap::from([(model.into(), today_usage)]))]),
            timing: None,
            unsorted: Default::default(),
        };
        let mut all = today.clone();
        all.tools.insert(Tool::Codex, priced(625, 0.875));
        let wire = scanned_history(&graph, &today, &all).unwrap();
        assert_eq!(wire["daily"].as_array().unwrap().len(), 370);
        let first = &wire["monthly"][0];
        assert_eq!(first["month"], "2025-12");
        assert_eq!(first["cost"], 0.5);
        assert_eq!(wire["dailyTotals"][0]["date"], "2025-12-25");
        assert_eq!(
            wire["daily"].as_array().unwrap().last().unwrap()["perModel"][model]["tokens"],
            80
        );
        assert_eq!(
            wire["summary"],
            json!({
                "activeDaysComplete":true,"totalTokens":625,"totalCost":0.875,
                "activeDays":3,"currentStreak":2,"longestStreak":2,"peakDayTokens":500,
                "activeTimeMs":5500,"messages":10,"favoriteModel":"Other models",
            })
        );
        assert!(!wire.to_string().contains("C:/local/"));
        let body = serde_json::to_vec(&json!({"history":wire,"historyAvailable":true})).unwrap();
        let retry: Value =
            serde_json::from_slice(&with_fewer_days(&body, 8 * 1024).unwrap()).unwrap();
        assert_eq!(retry["history"]["monthly"], wire["monthly"]);
        assert_eq!(retry["history"]["summary"]["totalCost"], 0.875);
        assert_eq!(retry["history"]["summary"]["activeDaysComplete"], false);
        assert_eq!(
            retry["history"]["daily"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()["date"],
            "2027-01-01"
        );
        let omitted: Value = serde_json::from_slice(&with_fewer_days(&body, 256).unwrap()).unwrap();
        assert!(omitted.get("history").is_none());
        let mut live = today.clone();
        live.tools.insert(Tool::Codex, priced(81, 0.25));
        live.models
            .get_mut(&Tool::Codex)
            .unwrap()
            .insert(model.into(), priced(81, 0.25));
        let mut advanced = all.clone();
        advanced.tools.insert(Tool::Codex, priced(626, 0.875));
        let sent = ArchiveHistory::read(&graph, &all)
            .unwrap()
            .history(
                day,
                &Breakdown::priced(&usage_by_tool(&live.tools)),
                Some(&live),
                Some(&advanced),
            )
            .unwrap();
        assert_eq!(sent["summary"]["activeDaysComplete"], true);
        assert_eq!(sent["summary"]["totalTokens"], 626);
        assert_eq!(sent["summary"]["activeTimeMs"], 2500);
        let last = sent["dailyTotals"].as_array().unwrap().last().unwrap();
        assert_eq!(last["tokens"], 81);
        assert!(last.get("activeTimeMs").is_none());
        #[cfg(desktop)]
        {
            let previous = day.pred_opt().unwrap();
            let archive = Arc::new(ArchiveHistory::read(&graph, &all).unwrap());
            let snapshot = Snapshot {
                day,
                total: today_usage.tokens.total(),
                tools: BTreeMap::from([(Tool::Codex, today_usage.tokens)]),
                sessions: Vec::new(),
            };
            let send = |yesterday| {
                let retained = History {
                    untracked: Default::default(),
                    through: day,
                    days: [DailyTotal::new(
                        previous,
                        crate::usage::core_counts(yesterday, 0),
                    )]
                    .into(),
                };
                let usage = Usage {
                    history: Some(&retained),
                    archive: Some(&archive),
                    ..Usage::of(&snapshot)
                };
                sender_device(
                    "generated-sender",
                    usage,
                    Utc::now(),
                    std::time::Duration::ZERO,
                )
            };
            let sent = send(45);
            assert_eq!(sent["history"]["summary"], wire["summary"]);
            assert_eq!(sent["history"]["monthly"], wire["monthly"]);
            assert!(send(50).get("history").is_none());
        }
        all.tools.insert(Tool::Codex, priced(626, 0.875));
        assert!(scanned_history(&graph, &today, &all).is_none());
    }
    use crate::usage::Session;

    fn sample() -> Snapshot {
        let day = "2026-12-03".parse().unwrap();
        let tokens = Tokens {
            input: 4,
            output: 3,
            reasoning: 2,
            cache_read: 1,
            cache_write: 1,
        };
        Snapshot {
            day,
            total: tokens.total(),
            tools: BTreeMap::from([(Tool::Codex, tokens)]),
            sessions: vec![Session {
                tool: Tool::Codex,
                id: "private-session".into(),
                last_active_ms: None,
                tokens,
                models: BTreeMap::from([("private-model".into(), tokens)]),
                projects: ["private-project".into()].into(),
                local_cost: Default::default(),
                native_total: None,
                recorded_calls: None,
                metadata: Default::default(),
            }],
        }
    }

    fn publish(prior: &[(&str, u64, u64)], lifetime: Option<&ModelReport>) -> Published {
        let today = sample();
        let day = today.day;
        let history = History {
            untracked: Default::default(),
            through: day,
            days: prior
                .iter()
                .map(|&(date, codex, claude)| {
                    DailyTotal::new(
                        date.parse().unwrap(),
                        crate::usage::core_counts(codex, claude),
                    )
                })
                .collect(),
        };
        let usage = Usage {
            history: Some(&history),
            lifetime,
            ..Usage::of(&today)
        };
        snapshot(usage, "2026-12-03T22:10:00Z".parse().unwrap())
    }

    #[cfg(windows)]
    #[test]
    fn the_most_used_projects_are_sent_when_not_all_of_them_fit() {
        let mut all = crate::hub::projects::ProjectReport::default();
        for index in 0..400_u64 {
            let label = format!("Project {index} {}", "x".repeat(900));
            let mut project = crate::hub::projects::Project::of(&label).unwrap();
            project.tokens = index + 1;
            project.cost_usd = 1.0;
            project.models.insert("generated".into(), index + 1);
            all.add(project);
        }
        let mut device = json!({"projectsEnabled": false, "periods": {"allTime": {}}});
        let mut plain = device.clone();
        add_projects(&mut plain, Some(&all), false);
        for (key, project) in plain["periods"]["allTime"]["projects"].as_object().unwrap() {
            let full = &all.rows[key];
            assert!(full.cost_usd > 0.0 && !full.models.is_empty());
            assert_eq!(project["tokens"], full.tokens);
            assert_eq!(project["unpricedTokens"], full.tokens);
            assert!(project["costUsd"] == 0 && project["models"] == json!({}));
        }
        add_projects(&mut device, Some(&all), true);
        let rows = device["periods"]["allTime"]["projects"]
            .as_object()
            .unwrap();
        assert!(device.to_string().len() < MAX_PROJECT_BYTES + 1024);
        assert!(rows.len() < 400);
        assert_eq!(device["projectsEnabled"], true);
        assert_eq!(device["allTimeProjectsIncomplete"], true);
        let least = rows
            .values()
            .map(|row| row["tokens"].as_u64().unwrap())
            .min();
        assert_eq!(least, Some(401 - rows.len() as u64));
    }

    #[test]
    fn a_day_starts_when_the_clock_first_shows_it() {
        for (zone, day, start) in [
            (
                chrono_tz::Europe::Paris,
                "2026-12-04",
                "2026-12-03T23:00:00Z",
            ),
            // Midnight is skipped, so these days start at 01:00.
            (
                chrono_tz::America::Santiago,
                "2026-09-06",
                "2026-09-06T04:00:00Z",
            ),
            (
                chrono_tz::America::Havana,
                "2026-03-08",
                "2026-03-08T05:00:00Z",
            ),
            // The evening before repeats its last hour.
            (
                chrono_tz::America::Santiago,
                "2026-04-05",
                "2026-04-05T04:00:00Z",
            ),
            // Midnight comes twice, and the day starts at the first one.
            (
                chrono_tz::America::Havana,
                "2026-11-01",
                "2026-11-01T04:00:00Z",
            ),
        ] {
            let start: DateTime<Utc> = start.parse().unwrap();
            let day: NaiveDate = day.parse().unwrap();
            assert_eq!(day_start(&zone, day), Some(start), "{zone} {day}");
            let before = start - chrono::TimeDelta::seconds(1);
            assert_eq!(start.with_timezone(&zone).date_naive(), day);
            assert!(before.with_timezone(&zone).date_naive() < day);
        }
    }

    #[test]
    fn a_zone_setting_can_be_a_name_or_a_file() {
        for (value, name) in [
            ("Europe/Paris", Some("Europe/Paris")),
            (":Pacific/Kiritimati", Some("Pacific/Kiritimati")),
            ("/usr/share/zoneinfo/Asia/Tokyo", Some("Asia/Tokyo")),
            (":/etc/localtime", None),
            ("localtime", None),
            ("", None),
        ] {
            assert_eq!(named_zone(value).as_deref(), name, "{value}");
        }
    }

    #[test]
    fn sender_includes_fresh_aggregate_periods_without_local_detail() {
        let today = sample();
        let reading = "2026-12-03T22:10:00Z".parse().unwrap();
        let mut wire = sender_device(
            "generated-sender",
            Usage::of(&today),
            reading,
            std::time::Duration::from_secs(15 * 60),
        );
        name_tracked(&mut wire, |tool| tool != Tool::Hermes);
        assert_eq!(wire["deviceId"], "generated-sender");
        // A tool without usage is still tracked, so a Hub doesn't bring back what it had.
        let tracked: Vec<_> = Tool::ALL
            .into_iter()
            .filter(|tool| *tool != Tool::Hermes)
            .collect();
        assert_eq!(
            wire["trackedClients"],
            tracked.into_iter().map(Tool::id).collect::<Value>()
        );
        assert_eq!(wire["syncUploadIntervalMs"], 1_200_000);
        assert_eq!(wire["projectsEnabled"], false);
        assert_eq!(wire["periods"]["today"]["totalTokens"], today.total);
        assert!(wire["periods"]["month"].is_null());
        assert!(wire["periods"]["allTime"].is_null());
        assert!(wire["history"].is_null());
        assert!(wire["receivedAt"].is_null());
        assert!(!wire.to_string().contains("private-"));
    }

    #[test]
    fn sender_shares_only_timing_that_fits_the_current_snapshot() {
        let today = sample();
        let mut timing = crate::scanner_report::Timing::default();
        let counters = Counters {
            timed_tokens: 8,
            timed_output_tokens: 4,
            total_duration_ms: 2000,
        };
        timing.add("gpt-5.4", counters);
        let models = ModelReport {
            day: today.day,
            tools: today
                .tools
                .iter()
                .map(|(&tool, &tokens)| {
                    (
                        tool,
                        ModelUsage {
                            tokens,
                            ..Default::default()
                        },
                    )
                })
                .collect(),
            models: Default::default(),
            timing: Some(timing),
            unsorted: Default::default(),
        };
        let mut recent = RecentModelReports {
            today: models.clone(),
            month: models,
            overview: Default::default(),
            ranges: Default::default(),
            graph_matched: true,
        };
        let send = |recent: &RecentModelReports| {
            sender_device(
                "generated-sender",
                Usage {
                    recent: Some(recent),
                    ..Usage::of(&today)
                },
                "2026-12-03T22:10:00Z".parse().unwrap(),
                std::time::Duration::from_secs(300),
            )
        };
        let ready = send(&recent);
        let period = &ready["periods"]["today"];
        assert_eq!(period["capabilities"]["throughput"], true);
        assert_eq!(period["timedTokens"], 8);
        assert_eq!(period["timedOutputTokens"], 4);
        assert_eq!(period["timedDurationMs"], 2000);
        assert_eq!(
            period["modelThroughput"],
            json!({"gpt-5.4": {"timedTokens": 8, "timedOutputTokens": 4, "timedDurationMs": 2000}})
        );
        recent
            .today
            .timing
            .as_mut()
            .unwrap()
            .all
            .timed_output_tokens = 6;
        let invalid = send(&recent);
        assert_eq!(
            invalid["periods"]["today"]["capabilities"]["throughput"],
            false
        );
        assert!(invalid["periods"]["today"]["timedOutputTokens"].is_null());
    }

    #[test]
    fn the_history_that_the_app_sends_ends_with_the_today_of_the_same_upload() {
        let today = sample();
        let before = today.day.pred_opt().unwrap();
        // The archive has other tokens for Claude, so its cost isn't the one of this day.
        let known = |input, cost_usd| ModelUsage {
            tokens: Tokens {
                input,
                ..Tokens::default()
            },
            cost_usd,
            unpriced_tokens: 1,
        };
        let day = BTreeMap::from([(Tool::Codex, known(5, 0.25)), (Tool::Claude, known(7, 9.0))]);
        let costs = Arc::new(BTreeMap::from([(before, day)]));
        let send = |through: NaiveDate| {
            let history = History {
                untracked: Default::default(),
                through,
                days: [DailyTotal::new(before, crate::usage::core_counts(5, 6))].into(),
            };
            let observed = "2026-12-03T22:10:00Z".parse().unwrap();
            let interval = std::time::Duration::from_secs(300);
            let usage = Usage {
                history: Some(&history),
                costs: Some(&costs),
                ..Usage::of(&today)
            };
            sender_device("generated-sender", usage, observed, interval)
        };
        let wire = send(today.day);
        assert_eq!(wire["historyAvailable"], true);
        let daily = wire["history"]["daily"].as_array().unwrap();
        assert_eq!(daily.len(), 2);
        let tools = json!({
            "codex": {"tokens": 5, "cost": 0.25, "unpricedTokens": 1},
            "claude": {"tokens": 6, "unpricedTokens": 6},
        });
        assert_eq!(daily[0]["perClient"], tools);
        assert_eq!(
            (&daily[0]["cost"], &daily[0]["unpricedTokens"]),
            (&json!(0.25), &json!(7))
        );
        assert_eq!(daily[1]["tokens"], wire["periods"]["today"]["totalTokens"]);
        assert!(!wire.to_string().contains("private-"));
        // The history of yesterday isn't sent as the one of today.
        assert!(send(before)["history"].is_null());
    }

    #[test]
    fn a_very_large_history_starts_later_and_still_reaches_today() {
        let day: NaiveDate = "2026-12-03".parse().unwrap();
        let daily: Vec<_> = activity_start(day)
            .iter_days()
            .take_while(|date| *date <= day)
            .map(|date| {
                let totals = Tool::ALL.map(|_| 100_000_000_000_000);
                Breakdown::unpriced(totals, Some(Tool::ALL.map(|_| Tokens::default())))
                    .history_point(date)
                    .unwrap()
            })
            .collect();
        assert!(serde_json::to_vec(&daily).unwrap().len() > MAX_HISTORY_BYTES);
        let history = upload_history(daily, day).unwrap();
        assert!(serde_json::to_vec(&history).unwrap().len() <= MAX_HISTORY_BYTES);
        let daily = history["daily"].as_array().unwrap();
        assert!(daily.len() > 30);
        assert_eq!(daily.last().unwrap()["date"], json!(day));
    }

    #[test]
    fn an_untracked_tool_has_no_zero_that_would_hide_what_the_hub_keeps() {
        let mut device = json!({"periods": {"today":
            Breakdown::unpriced(crate::usage::core_counts(12, 0), None).period()
        }});
        name_tracked(&mut device, |tool| tool != Tool::Claude);
        let today = &device["periods"]["today"];
        assert_eq!(today["clients"], json!({"codex": 12}));
        assert_eq!(today["clientOutputs"], json!({"codex": 0}));
        assert_eq!(
            device["trackedClients"].as_array().unwrap().len(),
            Tool::ALL.len() - 1
        );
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
            clients(crate::usage::core_counts(1, 6))
        );
        assert!(periods.get("allTime").is_none());
        assert_eq!(wire.history["daily"][1]["tokens"], 0);
        assert_eq!(wire.history["daily"][2]["tokens"], 11);
        assert_eq!(wire.stats["historyPreview"]["daily"], wire.history["daily"]);
        assert_eq!(wire.devices["devices"][0]["history"], wire.history);
        assert_eq!(wire.stats["devices"][0]["deviceId"], "rust-desktop");
        for payload in [wire.stats, wire.devices, wire.history] {
            let body = payload.to_string();
            for private in [
                "private-session",
                "private-model",
                "private-project",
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
        let mut lifetime = ModelReport {
            unsorted: Default::default(),
            day: "2026-12-03".parse().unwrap(),
            models: BTreeMap::new(),
            tools: BTreeMap::from([
                (
                    Tool::Codex,
                    ModelUsage {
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
                    ModelUsage {
                        tokens: Tokens {
                            input: 1200,
                            ..Tokens::default()
                        },
                        cost_usd: 0.125,
                        unpriced_tokens: 300,
                    },
                ),
            ]),
            timing: None,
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
        assert_eq!(
            all_time["clientUnpricedTokens"],
            clients(crate::usage::core_counts(0, 300))
        );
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

    #[test]
    fn model_costs_merge_across_tools_and_keep_unpriced_and_free_distinct() {
        let usage = |tokens, cost_usd, unpriced_tokens| ModelUsage {
            tokens: Tokens {
                input: tokens,
                ..Tokens::default()
            },
            cost_usd,
            unpriced_tokens,
        };
        let mut lifetime = ModelReport {
            unsorted: Default::default(),
            day: "2026-12-03".parse().unwrap(),
            tools: BTreeMap::new(),
            models: BTreeMap::from([
                (
                    Tool::Codex,
                    BTreeMap::from([
                        ("shared".into(), usage(10, 0.25, 0)),
                        ("free".into(), usage(5, 0.0, 0)),
                    ]),
                ),
                (
                    Tool::Claude,
                    BTreeMap::from([
                        ("shared".into(), usage(20, 0.0, 20)),
                        ("unknown".into(), usage(4, 0.0, 4)),
                    ]),
                ),
            ]),
            timing: None,
        };
        for (tool, rows) in &lifetime.models {
            let mut total = ModelUsage::default();
            for usage in rows.values() {
                total.add(*usage).unwrap();
            }
            lifetime.tools.insert(*tool, total);
        }
        let wire = publish(&[], Some(&lifetime));
        let period = &wire.stats["periods"]["allTime"];
        assert_eq!(period["models"], json!({"shared":30,"free":5,"unknown":4}));
        assert_eq!(period["modelCosts"], json!({"shared":0.25,"free":0.0}));
        assert_eq!(
            period["modelUnpricedTokens"],
            json!({"shared":20,"unknown":4})
        );
        assert_eq!(
            period["clientModels"]["claude"],
            json!({"shared":20,"unknown":4})
        );
        assert!(period["clientModelCosts"].get("claude").is_none());
        assert_eq!(
            period["clientModelCosts"]["codex"],
            json!({"shared":0.25,"free":0.0})
        );
        assert_eq!(
            period["clientModelUnpricedTokens"]["claude"],
            json!({"shared":20,"unknown":4})
        );
        assert_eq!(wire.devices["devices"][0]["periods"]["allTime"], *period);
        assert!(wire.stats["periods"]["today"].get("models").is_none());
    }

    #[test]
    fn month_rollover_keeps_daily_history_and_excludes_old_pricing() {
        let previous_day = "2026-12-31".parse().unwrap();
        let day = "2027-01-01".parse().unwrap();
        let make_report = |day, model: &str, count, cost_usd| {
            let usage = ModelUsage {
                tokens: Tokens {
                    input: count,
                    ..Tokens::default()
                },
                cost_usd,
                unpriced_tokens: 0,
            };
            ModelReport {
                unsorted: Default::default(),
                day,
                tools: BTreeMap::from([(Tool::Codex, usage)]),
                models: BTreeMap::from([(Tool::Codex, BTreeMap::from([(model.into(), usage)]))]),
                timing: None,
            }
        };
        let today = Snapshot {
            day,
            total: 50,
            tools: BTreeMap::from([(
                Tool::Codex,
                Tokens {
                    input: 50,
                    ..Tokens::default()
                },
            )]),
            sessions: vec![],
        };
        let history = History {
            untracked: Default::default(),
            through: day,
            days: vec![DailyTotal::new(
                previous_day,
                crate::usage::core_counts(900, 0),
            )]
            .into(),
        };
        let observed = "2027-01-01T15:00:00Z".parse().unwrap();
        let stale = RecentModelReports {
            #[cfg(desktop)]
            graph_matched: true,
            ranges: Vec::new(),
            overview: Default::default(),
            today: make_report(previous_day, "old-model", 50, 9.0),
            month: make_report(previous_day, "old-model", 900, 9.0),
        };
        let send = |snapshot_of: &Snapshot, recent: &RecentModelReports| {
            let usage = Usage {
                history: Some(&history),
                recent: Some(recent),
                ..Usage::of(snapshot_of)
            };
            snapshot(usage, observed)
        };
        let fallback = send(&today, &stale);
        for key in ["today", "month"] {
            let period = &fallback.stats["periods"][key];
            assert_eq!(period["totalTokens"], 50);
            assert!(period.get("models").is_none());
        }
        assert_eq!(fallback.history["daily"][0]["tokens"], 900);

        let mut recent = RecentModelReports {
            #[cfg(desktop)]
            graph_matched: true,
            ranges: Vec::new(),
            overview: Default::default(),
            today: make_report(day, "new-model", 50, 0.5),
            month: make_report(day, "new-model", 50, 0.5),
        };
        let aligned = send(&today, &recent);
        for key in ["today", "month"] {
            let period = &aligned.stats["periods"][key];
            assert_eq!(period["models"], json!({"new-model": 50}));
            assert_eq!(period["costUsd"], 0.5);
        }
        recent.month = make_report(day, "new-model", 49, 0.49);
        let mismatch = send(&today, &recent);
        assert_eq!(mismatch.stats["periods"]["today"]["costUsd"], 0.5);
        assert_eq!(mismatch.stats["periods"]["month"]["totalTokens"], 50);
        assert!(
            mismatch.stats["periods"]["month"]
                .get("modelCosts")
                .is_none()
        );

        recent.month = make_report(day, "new-model", 50, 0.5);
        let mut corrected = today;
        *corrected.tools.get_mut(&Tool::Codex).unwrap() = Tokens {
            output: 50,
            ..Tokens::default()
        };
        let wire = send(&corrected, &recent);
        for key in ["today", "month"] {
            let period = &wire.stats["periods"][key];
            assert_eq!(period["outputTokens"], 50);
            assert!(period.get("modelCosts").is_none());
        }
    }
}
