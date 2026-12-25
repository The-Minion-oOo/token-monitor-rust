use super::*;
use chrono::NaiveDateTime;
use serde_json::json;

fn day(text: &str) -> NaiveDate {
    text.parse().unwrap()
}

/// One device that used one tool and one model for some days.
fn run(from: &str, tokens: &[f64]) -> History {
    let days = tokens
        .iter()
        .zip(day(from).iter_days())
        .map(|(&tokens, date)| {
            json!({"date": date, "tokens": tokens, "perClient": {"codex": {"tokens": tokens}},
               "perModel": {"gpt-6": {"tokens": tokens}}})
        });
    let daily: Vec<_> = days.collect();
    History::read(&json!({"daily": daily, "dailyTotals": daily,
        "summary": {"activeDaysComplete": true}}))
}

fn snapshot(history: &History, today: &str) -> Option<Snapshot> {
    let options = Options {
        today: day(today),
        range: None,
        sessions: &[],
        values: &|_| None,
        notes: &BTreeMap::new(),
    };
    Snapshot::new(history, &options)
}

fn session(row: &Value) -> Session {
    let time = |field: &str| {
        let text = row[field].as_str()?;
        text.parse::<NaiveDateTime>().ok()
    };
    let started = time("startedAt");
    let text = |field: &str| row[field].as_str().unwrap_or_default().to_owned();
    Session {
        automated: row["backgroundReview"] == true,
        title: text("title"),
        tokens: number(&row["totalTokens"]),
        cost: number(&row["costUsd"]),
        day: started.or(time("lastUsedAt")).unwrap().date(),
        minute: started.map(|time| time.hour() * 60 + time.minute()),
        tool: text("client"),
        project: text("projectLabel"),
        subagents: row["subagentCount"].is_number(),
    }
}

/// The snapshot in the words of the original.
fn wire(snapshot: Option<&Snapshot>) -> Value {
    let Some(snap) = snapshot else {
        return json!({"hasData": false});
    };
    let range = |range: Range| match range {
        Range::Year(year) => json!({"id": year.to_string(), "kind": "year"}),
        Range::Rolling => json!({"id": "rolling365", "kind": "rolling365"}),
    };
    let month = |month: NaiveDate| month.format("%Y-%m").to_string();
    let share = |share: &Share| json!([share.name, share.tokens, share.cost, share.pct]);
    let peak = &snap.peak;
    let leader = |index: usize| snap.relay.leaders.get(index).map_or("", |(_, id)| id);
    json!({
        "hasData": true,
        "rangeId": range(snap.range)["id"],
        "isYear": snap.range.year().is_some(),
        "availableRanges": snap.available.iter().copied().map(range).collect::<Vec<_>>(),
        "startDate": snap.start,
        "endDate": snap.end,
        "days": snap.days.iter().map(|day| json!([day.date, day.tokens, day.cost])).collect::<Vec<_>>(),
        "firstActiveDate": snap.days[0].date,
        "lastActiveDate": snap.days[snap.days.len() - 1].date,
        "totalTokens": snap.tokens,
        "activeDays": snap.days.len(),
        "streak": snap.streak,
        "tools": snap.tools.iter().map(share).collect::<Vec<_>>(),
        "models": snap.models.iter().map(share).collect::<Vec<_>>(),
        "relay": {
            "leaders": snap.relay.leaders.iter()
                .map(|(when, id)| json!({"month": month(*when), "id": id})).collect::<Vec<_>>(),
            "switches": snap.relay.switches,
            "first": leader(0),
            "last": leader(snap.relay.leaders.len().wrapping_sub(1)),
        },
        "peak": {
            "date": peak.date, "tokens": peak.tokens, "cost": peak.cost, "ratio": peak.ratio,
            "medianTokens": peak.median,
            "beatenMonth": peak.beaten_month.map(|when| json!({"month": month(when), "tokens": snap.days.iter()
                .filter(|day| month_of(day.date) == when).map(|day| day.tokens).sum::<f64>()})),
            "sessionCount": peak.session_count,
            "sessions": peak.sessions.iter().map(|row| json!({"title": row.title,
                "tokens": row.tokens, "cost": row.cost, "client": row.tool})).collect::<Vec<_>>(),
        },
        "clock": snap.clock.as_ref().map(|clock| json!({
            "bins": clock.bins.to_vec(), "hours": clock.hours, "count": clock.count,
            "peakHour": clock.peak_hour, "peakCount": clock.hours[clock.peak_hour],
            "peakCost": clock.peak_cost, "quietHour": clock.quiet_hour,
            "quietCount": clock.hours[clock.quiet_hour], "nightPct": clock.night_pct,
        })),
        "sessionCount": snap.session_count,
        "projects": snap.projects.as_ref().map(|projects| json!({
            "top": projects.top.iter().map(|row| json!({"name": row.name, "tokens": row.tokens,
                "cost": row.cost, "pct": row.pct})).collect::<Vec<_>>(),
            "count": projects.count, "totalTokens": projects.tokens,
        })),
        "anatomy": snap.anatomy.map(|parts| json!({
            "read": parts.read, "write": parts.write, "output": parts.output,
            "fresh": parts.fresh, "classified": parts.classified,
            "outputPct": parts.output_pct, "cachePct": parts.cache_pct,
        })),
        "agent": snap.agent.map(|agent| json!({"hours": agent.hours,
            "maxConcurrent": agent.max_concurrent, "longestMs": agent.longest_ms})),
        "cost": snap.cost.map(|cost| json!({
            "total": cost.total, "unpricedPct": cost.unpriced_pct,
            "perMillion": cost.per_million, "usual": cost.usual,
            "dearest": {"date": cost.dearest.0, "cost": cost.dearest.1},
            "range": cost.months.map(|[high, low]| json!({
                "high": {"month": month(high.0), "perMillion": high.1},
                "low": {"month": month(low.0), "perMillion": low.1},
            })),
        })),
        "value": snap.value.map(|value| json!({"multiple": value.multiple,
            "paidUsd": value.paid, "usageUsd": value.usage})),
        "axes": snap.axes.iter().map(|axis| {
            let (id, first, second) = match axis.kind {
                AxisKind::Time => ("time", "night", "day"),
                AxisKind::Focus => ("focus", "broad", "focused"),
                AxisKind::Pace => ("pace", "burst", "steady"),
                AxisKind::Crew => ("crew", "solo", "delegate"),
            };
            json!({"id": id, "first": first, "second": second, "position": axis.position,
                "value": axis.value, "pole": if axis.position >= 0.5 { second } else { first }})
        }).collect::<Vec<_>>(),
        "chapterIds": snap.chapters.iter()
            .map(|chapter| format!("{chapter:?}").to_lowercase()).collect::<Vec<_>>(),
    })
}

pub(crate) fn same(actual: &Value, expected: &Value, path: &str, off: f64) {
    match (actual, expected) {
        (Value::Object(a), Value::Object(b)) => {
            assert!(a.keys().eq(b.keys()), "{path}: {actual} is not {expected}");
            for (key, value) in a {
                same(value, &b[key], &format!("{path}.{key}"), off);
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len(), "{path}: {actual} is not {expected}");
            for (index, (a, b)) in a.iter().zip(b).enumerate() {
                same(a, b, &format!("{path}[{index}]"), off);
            }
        }
        (Value::Number(a), Value::Number(b)) => {
            let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
            let close = (a - b).abs() <= off * b.abs().max(1.0);
            assert!(close, "{path}: {a} is not {b}");
        }
        _ => assert_eq!(actual, expected, "{path}"),
    }
}

/// Generated histories with what Javis v0.114.0 made of them, or of more in a file named by
/// `RECAP_CASES`, and the snapshot of each of their ranges.
pub(crate) fn cases(mut check: impl FnMut(&str, &Value, &Value, Option<Snapshot>)) {
    let cases: Vec<Value> = match std::env::var_os("RECAP_CASES") {
        Some(file) => serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap(),
        None => serde_json::from_str(include_str!("../../benchmarks/recap_model.json")).unwrap(),
    };
    for (number, case) in cases.iter().enumerate() {
        let history = History::read(&case["history"]);
        let sessions: Vec<_> = case["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(session)
            .collect();
        let notes = serde_json::from_value(case["yearNotes"].clone()).unwrap();
        let values = |year: i32| {
            let value = case["values"].get(year.to_string())?;
            Some(YearValue {
                multiple: self::number(&value["multiple"]),
                paid: self::number(&value["paidUsd"]),
                usage: self::number(&value["usageUsd"]),
            })
        };
        let note: BTreeMap<i32, YearNote> = history.note().into_iter().collect();
        same(&json!(note), &case["note"], &format!("{number}.note"), 0.0);
        for (index, case_range) in case["cases"].as_array().unwrap().iter().enumerate() {
            let options = Options {
                today: day(case["today"].as_str().unwrap()),
                range: case_range["rangeId"].as_str().map(|id| match id.parse() {
                    Ok(year) => Range::Year(year),
                    Err(_) => Range::Rolling,
                }),
                sessions: &sessions,
                values: &values,
                notes: &notes,
            };
            let snapshot = Snapshot::new(&history, &options);
            check(&format!("{number}.{index}"), case, case_range, snapshot);
        }
    }
}

#[test]
fn every_figure_is_that_of_the_original() {
    cases(|name, _, range, snapshot| {
        same(&wire(snapshot.as_ref()), &range["expected"], name, 1e-9);
    });
}

#[test]
fn an_empty_or_unreadable_history_has_no_story_to_tell() {
    for history in [
        Value::Null,
        json!({}),
        json!({"daily": "x"}),
        json!({"daily": [{"date": "never", "tokens": 5}, {"date": "2026-02-01", "tokens": 0}]}),
    ] {
        assert_eq!(snapshot(&History::read(&history), "2026-12-06"), None);
    }
}

#[test]
fn model_names_lose_their_vendor_date_and_latest() {
    for (id, short) in [
        ("openai/gpt-6", "gpt-6"),
        ("anthropic/claude-opus-5-20260101", "claude-opus-5"),
        (" qwen4:LATEST ", "qwen4"),
        ("glm-2026", "glm-2026"),
        ("模型", "模型"),
    ] {
        assert_eq!(short_model(id), short);
    }
}

#[test]
fn devices_are_added_up_and_only_one_of_them_holds_the_record() {
    let mut first = run("2026-03-01", &[5.0; 10]);
    let mut second = run("2026-03-05", &[15.0; 10]);
    let records = |sessions, longest_ms| {
        Some(Records {
            sessions,
            longest_ms,
        })
    };
    first.records = records(4.0, 100.0);
    second.records = records(3.0, 900.0);
    let unused = run("2026-03-01", &[]);
    let devices = |first: &History, second: &History| {
        History::together([("a", first), ("b", second), ("idle", &unused)].into_iter())
    };
    let both = devices(&first, &second);
    assert_eq!(both.records, records(4.0, 900.0));
    let snap = snapshot(&both, "2026-04-01").unwrap();
    assert_eq!((snap.tokens, snap.days.len(), snap.streak), (200.0, 14, 14));
    assert_eq!(snap.devices, [("b".into(), 75.0), ("a".into(), 25.0)]);
    assert_eq!(snap.tools[0].tokens, 200.0);
    // The other device could have done better.
    second.records = None;
    assert_eq!(devices(&first, &second).records, None);
}

#[test]
fn this_computer_reads_the_same_from_the_scanner_as_from_a_hub() {
    let row = |tool: &str, model: &str, tokens: [u64; 4], kind: &str| {
        let [input, read, write, output] = tokens;
        json!({"client": tool, "modelId": model, "cost": 0.5, "messages": 1,
            "costProvenance": {"kind": kind},
            "tokens": {"input": input, "cacheRead": read, "cacheWrite": write,
                "output": output, "reasoning": 0}})
    };
    let graph = json!({
        "contributions": [{
            "date": "2026-05-02", "activeTimeMs": 7_200_000,
            "clients": [
                row("claude", "claude-opus-5-20260101", [10, 70, 5, 15], "estimated"),
                row("codex", "gpt-6", [40, 0, 0, 10], "unavailable"),
            ],
        }],
        "timeMetrics": {"totalActiveTimeMs": 7_200_000, "maxConcurrentSessions": 3,
            "longestContinuousMs": 60_000},
    });
    let local = History::local(&serde_json::from_value(graph).unwrap()).unwrap();
    let day = json!({"date": "2026-05-02", "tokens": 150, "cost": 0.5, "unpricedTokens": 50,
        "cacheReadTokens": 70, "cacheWriteTokens": 5, "outputTokens": 25,
        "unclassifiedTokens": 0, "activeTimeMs": 7_200_000,
        "perClient": {"claude": {"tokens": 100, "cost": 0.5}, "codex": {"tokens": 50}},
        "perModel": {"claude-opus-5": {"tokens": 100, "cost": 0.5}, "gpt-6": {"tokens": 50}}});
    let hub = History::read(
        &json!({"daily": [day], "summary": {"activeDaysComplete": true,
        "timeMetrics": {"maxConcurrentSessions": 3, "longestContinuousMs": 60_000}}}),
    );
    assert_eq!(local, hub);
    let agent = snapshot(&local, "2026-05-02").unwrap().agent.unwrap();
    assert_eq!((agent.hours, agent.max_concurrent), (2.0, 3.0));
}

#[test]
fn sessions_come_from_the_rows_of_the_session_list() {
    let (projects, scanned, sources) = crate::usage::dashboard_work_fixture::scan();
    let report = WorkReport::new(projects, scanned, sources, false);
    let mut rows = sessions(&report);
    rows.sort_by(|a, b| b.tokens.total_cmp(&a.tokens));
    let found: Vec<_> = rows
        .iter()
        .map(|row| (row.title.as_str(), row.tokens, row.automated, row.subagents))
        .collect();
    assert_eq!(
        found,
        [
            ("Ship the basket page", 3_000.0, false, true),
            ("", 1_550.0, false, false),
            ("", 60.0, true, false),
            ("", 40.0, true, false),
        ]
    );
}

#[test]
fn a_codex_session_starts_when_its_file_was_named() {
    let start = named_start("2026/12/rollout-2026-12-14T09-10-11-generated").unwrap();
    assert_eq!(
        start.naive_local(),
        day("2026-12-14").and_hms_opt(9, 10, 11).unwrap()
    );
    for id in ["rollout-fixture-1", "rollout-2026", "2026-12-14T09-10-11"] {
        assert_eq!(named_start(id), None);
    }
}
