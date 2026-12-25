use super::super::appearance::text_that_does_not_fit;
use super::super::collection_settings::tests::frame as draw;
use super::super::subscriptions::tests::{day, older_plan, period, record, shared, top_ups};
use super::super::{billing_calendar, dashboard_attribution, model_settings, subscriptions};
use super::*;
use crate::usage::{Tool, parse_lifetime};
use serde_json::json;
use std::fs;
use std::time::Instant;

fn rates(directory: &Path) -> currency::BillingRates {
    currency::Settings::open(directory).billing_rates()
}

const TODAY: &str = "2026-12-16";

/// Whatever day it is, the page shows `TODAY`.
fn open(directory: &Path) -> Billing {
    let mut billing = Billing::open(directory);
    billing.replay_day = Some(day(TODAY));
    billing
}

fn save_shared(directory: &Path, records: Value) {
    let document = json!({"version": 2, "updatedAt": "", "subscriptions": records});
    fs::write(directory.join("billing.json"), document.to_string()).unwrap();
}

fn plan(id: &str, provider: &str, start: &str, amount: u64) -> Value {
    shared(id, provider, json!([period("per_1", start, amount)]))
}

/// The overview for a day with these usage reports.
fn overview(
    billing: &mut Billing,
    today: &str,
    month: Option<&ModelReport>,
    year: Option<&YearUsage>,
) -> Overview {
    billing.replay_day = Some(day(today));
    let rates = rates(&billing.directory);
    let key = Key {
        revision: billing.revision,
        today: day(today),
        frame: billing.frame(day(today), rates, month, year),
    };
    Overview::new(billing.records(), &key)
}

#[test]
fn older_files_stay_as_they_are_until_and_after_the_new_one_is_saved() {
    let root = tempfile::tempdir().unwrap();
    let names = ["subscriptions.json", "top-ups.json"];
    let files = [
        json!([older_plan("codex", "Personal")]).to_string(),
        json!([{"tool": "claude", "account": "Mine", "currency": "USD", "day": "2026-01-01",
                "kind": "topUp", "hundredths": 500}])
        .to_string(),
    ];
    for (name, file) in names.iter().zip(&files) {
        fs::write(root.path().join(name), file).unwrap();
    }
    let unchanged = || {
        for (name, file) in names.iter().zip(&files) {
            assert_eq!(&fs::read_to_string(root.path().join(name)).unwrap(), file);
        }
    };
    let mut billing = Billing::open(root.path());
    assert_eq!(billing.records().len(), 2);
    assert!(!root.path().join("billing.json").exists());
    let shown = billing.records()[0].clone();
    let mut edited = shown.clone();
    edited.note = "Seat".into();
    billing.put(Some(&shown), edited, false).unwrap();
    unchanged();
    let again = Billing::open(root.path());
    assert_eq!(again.document, billing.document);
    assert_eq!(again.records()[0].note, "Seat");
    assert_eq!(again.records()[1].topped_up(), 500);
}

#[test]
fn one_damaged_older_file_never_hides_the_other() {
    let plans = json!([older_plan("codex", "Personal")]).to_string();
    let ledger = json!([{"tool": "claude", "account": "Mine", "currency": "USD",
        "day": "2026-01-01", "kind": "topUp", "hundredths": 500}])
    .to_string();
    let broken = ["", "{", "[{\"tool\": \"codex\"}]", "null, "];
    for damaged in broken {
        for (first, second, service) in [
            (plans.as_str(), damaged, "codex"),
            (damaged, ledger.as_str(), "claude"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let files = [("subscriptions.json", first), ("top-ups.json", second)];
            for (name, file) in files {
                fs::write(root.path().join(name), file).unwrap();
            }
            let mut billing = Billing::open(root.path());
            assert_eq!(billing.records().len(), 1);
            assert_eq!(billing.records()[0].provider, service);
            assert_eq!(billing.problem, Some(DAMAGED));
            // Saving now would leave the damaged file behind for good.
            let added = record(plan("", "kimi", "2026-01-01", 100).tap_id("new"));
            assert_eq!(billing.put(None, added, false), Err(DAMAGED));
            let shown = billing.records()[0].clone();
            assert_eq!(billing.delete(&shown), Err(DAMAGED));
            assert_eq!(billing.records().len(), 1);
            assert!(!root.path().join("billing.json").exists());
            for (name, file) in files {
                assert_eq!(fs::read_to_string(root.path().join(name)).unwrap(), file);
            }
            // Repaired on disk, it can be read again.
            fs::write(root.path().join("subscriptions.json"), &plans).unwrap();
            fs::write(root.path().join("top-ups.json"), &ledger).unwrap();
            billing.reload();
            assert_eq!((billing.records().len(), billing.problem), (2, None));
        }
    }
}

trait TapId {
    fn tap_id(self, id: &str) -> Self;
}

impl TapId for Value {
    fn tap_id(mut self, id: &str) -> Self {
        self["id"] = json!(id);
        self
    }
}

#[test]
fn damaged_and_newer_lists_are_never_written_over() {
    let newer = json!({"version": 3, "subscriptions": []}).to_string();
    for (file, problem) in [
        ("{\"version\": 2", DAMAGED),
        ("null", DAMAGED),
        (&newer, NEWER),
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("billing.json");
        fs::write(&path, file).unwrap();
        let mut billing = Billing::open(root.path());
        assert_eq!(billing.problem, Some(problem));
        let added = record(plan("a", "codex", "2026-01-01", 100));
        assert_eq!(billing.put(None, added, false), Err(problem));
        assert_eq!(fs::read_to_string(&path).unwrap(), file);
        assert_eq!(
            billing.settings_summary(rates(root.path()), Language::English),
            "Unavailable"
        );
    }

    // A file damaged while the app runs keeps what is on screen, and is left alone.
    let root = tempfile::tempdir().unwrap();
    save_shared(root.path(), json!([plan("a", "codex", "2026-01-01", 100)]));
    let mut billing = Billing::open(root.path());
    fs::write(root.path().join("billing.json"), "damaged").unwrap();
    let shown = billing.records()[0].clone();
    assert_eq!(billing.delete(&shown), Err(DAMAGED));
    assert_eq!(billing.records(), [shown]);
    let file = fs::read_to_string(root.path().join("billing.json")).unwrap();
    assert_eq!(file, "damaged");
}

#[test]
fn a_failed_save_keeps_the_records_and_what_was_typed() {
    let root = tempfile::tempdir().unwrap();
    // The folder can't be made because a file has its name.
    let blocked = root.path().join("state");
    let mut billing = Billing::open(&blocked);
    fs::write(&blocked, "").unwrap();
    let today = day("2026-01-10");
    billing.editor = Some(Editor::add(Record::default(), today));
    billing.owner = Some(ViewportId::ROOT);
    let save = |billing: &mut Billing, record: Record| {
        let outcome = Outcome::Save {
            record: Box::new(record),
            restyled: false,
        };
        billing.finish(&Context::default(), Some(outcome));
    };
    let added = record(plan("a", "codex", "2026-01-01", 100));
    save(&mut billing, added.clone());
    assert!(billing.records().is_empty());
    let error = |billing: &Billing| billing.editor.as_ref().and_then(|e| e.error.clone());
    assert!(error(&billing).is_some());
    fs::remove_file(&blocked).unwrap();
    save(&mut billing, added);
    assert_eq!(billing.records().len(), 1);
    assert!(billing.editor.is_none() && billing.owner.is_none());

    // The same for a list that is already there.
    let path = blocked.join("billing.json");
    let before = fs::read(&path).unwrap();
    let read_only = |on: bool| {
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(on);
        fs::set_permissions(&path, permissions).unwrap();
    };
    read_only(true);
    let shown = billing.records()[0].clone();
    let result = billing.delete(&shown);
    read_only(false);
    assert_eq!(result, Err(WRITE_FAILED));
    assert_eq!(billing.records(), [shown]);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn a_change_made_elsewhere_is_never_written_over() {
    let root = tempfile::tempdir().unwrap();
    save_shared(
        root.path(),
        json!([
            plan("a", "codex", "2026-01-01", 100),
            plan("b", "claude", "2026-01-01", 200),
        ]),
    );
    let mut here = Billing::open(root.path());
    let mut there = Billing::open(root.path());
    let shown = here.records().to_vec();
    let mut edited = shown[1].clone();
    edited.note = "There".into();
    there.put(Some(&shown[1]), edited, false).unwrap();

    let mut mine = shown[0].clone();
    mine.note = "Here".into();
    assert_eq!(here.put(Some(&shown[0]), mine.clone(), false), Err(STALE));
    // The list was read again, so the same change now joins the other one.
    assert_eq!(here.records()[1].note, "There");
    here.put(Some(&shown[0]), mine.clone(), false).unwrap();
    let notes: Vec<_> = here.records().iter().map(|record| &record.note).collect();
    assert_eq!(notes, ["Here", "There"]);

    assert_eq!(here.put(Some(&shown[1]), mine, false), Err(CHANGED));
    let current = here.records()[1].clone();
    here.delete(&current).unwrap();
    assert_eq!(here.delete(&current), Err(GONE));
    assert!(here.document.updated_at > there.document.updated_at);
}

#[test]
fn a_custom_service_looks_the_same_on_every_record() {
    let root = tempfile::tempdir().unwrap();
    let custom = |id: &str, color: &str| {
        let mut value = plan(id, "custom", "2026-01-01", 100);
        value["customName"] = json!("Midjourney");
        value["customColor"] = json!(color);
        record(value)
    };
    let mut billing = Billing::open(root.path());
    billing.put(None, custom("a", "#10b981"), false).unwrap();
    billing.put(None, custom("b", "#6366f1"), false).unwrap();
    assert_eq!(billing.records()[1].custom_color, "#10b981");
    let shown = billing.records()[1].clone();
    let mut restyled = shown.clone();
    restyled.custom_color = "#f43f5e".into();
    billing.put(Some(&shown), restyled, true).unwrap();
    assert_eq!(billing.records()[0].custom_color, "#f43f5e");
}

/// A lifetime report for three tools, all of it this year.
fn lifetime() -> crate::usage::LifetimeReport {
    let days = [
        ("2026-01-05", "codex", "gpt-5.4", 0.1, true),
        ("2026-01-05", "claude", "claude-opus-4-6", 0.7, true),
        ("2026-02-03", "codex", "gpt-5.4", 0.2, true),
        ("2026-02-03", "droid", "gpt-5.4", 12.345, true),
        ("2026-02-10", "codex", "gpt-5.5", 40.05, true),
        ("2026-02-10", "claude", "unknown-model", 0.0, false),
    ];
    let mut entries: Vec<Value> = Vec::new();
    let mut contributions: Vec<Value> = Vec::new();
    for (date, client, model, cost, priced) in days {
        let tokens =
            json!({"input": 100, "output": 0, "cacheRead": 0, "cacheWrite": 0, "reasoning": 0});
        let kind = if priced { "estimated" } else { "unpriced" };
        let known = entries
            .iter_mut()
            .find(|entry| entry["client"] == client && entry["model"] == model);
        if let Some(entry) = known {
            entry["input"] = json!(entry["input"].as_u64().unwrap() + 100);
            entry["cost"] = json!(entry["cost"].as_f64().unwrap() + cost);
        } else {
            let mut entry = tokens.clone();
            entry["client"] = json!(client);
            entry["model"] = json!(model);
            entry["cost"] = json!(cost);
            entries.push(entry);
        }
        let row = json!({
            "client": client, "modelId": model, "cost": cost, "messages": 1,
            "costProvenance": {"kind": kind}, "tokens": tokens
        });
        match contributions.last_mut() {
            Some(day) if day["date"] == date => day["clients"].as_array_mut().unwrap().push(row),
            _ => contributions.push(json!({"date": date, "clients": [row]})),
        }
    }
    let models = json!({"groupBy": "client,model", "entries": entries}).to_string();
    let graph = json!({ "contributions": contributions }).to_string();
    parse_lifetime(models.as_bytes(), Some(graph.as_bytes()), day("2026-02-10")).unwrap()
}

#[test]
fn usage_worth_equals_the_dashboard_cost_of_the_same_tool_and_period() {
    let report = lifetime();
    // What the Dashboard lists for each tool in this report.
    let frame = dashboard_attribution::Frame::new(
        Some(report.models.tool_totals()),
        Some(&report.models),
        &model_settings::Aliases::default(),
    );
    let shown = |tool: Tool| {
        let row = frame.tools.iter().find(|row| row.tool == tool).unwrap();
        (row.usage.cost.unwrap(), row.usage.unpriced > 0)
    };
    let root = tempfile::tempdir().unwrap();
    save_shared(
        root.path(),
        json!([
            plan("a", "codex", "2025-12-01", 2000),
            plan("b", "claude", "2025-12-01", 2000),
            plan("c", "factory", "2025-12-01", 2000),
        ]),
    );
    let mut billing = Billing::open(root.path());
    let usage = report.overview.unwrap().year.unwrap();
    let today = day("2026-02-10");
    let years = summary::year_costs(billing.records(), today, &usage);
    let summed = overview(
        &mut billing,
        "2026-02-10",
        Some(&report.models),
        Some(&usage),
    );
    let mut total = 0.0;
    for (service, tool) in [
        ("codex", Tool::Codex),
        ("claude", Tool::Claude),
        ("factory", Tool::Droid),
    ] {
        let (cost, partial) = shown(tool);
        total += cost;
        let group = summed.groups.iter().find(|group| group.key == service);
        let month = group.unwrap().usage.unwrap();
        assert_eq!((month.usd, month.partial), (cost, partial), "{service}");
        let year = years[services::index(service).unwrap()];
        assert!((year.usd - cost).abs() < 1e-9, "{service}");
        assert_eq!(year.partial, partial, "{service}");
    }
    let year = summed.year_worth.unwrap();
    assert!((year.usage.usd - total).abs() < 1e-9);
    // One Claude model has no price, so the worth and its multiple say they are a minimum.
    assert!(year.usage.partial && year.multiple_text().starts_with('≥'));
    let month = summed.month_worth.unwrap();
    assert!((month.usage.usd - total).abs() < 1e-9);
    assert!((month.paid - 60.0).abs() < 1e-9);
    // Three charges on December 1 were last year's. January and February are this year's.
    assert_eq!(summed.paid_this_year, 120.0);
    assert_eq!(summed.paid, 180.0);

    // Usage from before the first payment is not something the plan paid for.
    save_shared(root.path(), json!([plan("a", "codex", "2026-02-05", 2000)]));
    billing.reload();
    let later = summary::year_costs(billing.records(), today, &usage);
    assert_eq!(later[services::index("codex").unwrap()].usd, 40.05);
    // The sum is kept until the records, the day or the usage change.
    billing.frame(today, rates(root.path()), None, Some(&usage));
    let kept = billing.year.unwrap();
    assert_eq!(kept.0, (billing.revision, today, usage.revision));
    assert_eq!(kept.1, later);
    // Without current reports there is no worth to show.
    let unknown = overview(&mut billing, "2026-02-10", None, None);
    assert!(unknown.month_worth.is_none() && unknown.year_worth.is_none());
}

#[test]
fn currencies_are_converted_before_they_are_added() {
    let root = tempfile::tempdir().unwrap();
    let mut yearly = plan("a", "codex", "2026-01-01", 120_000);
    let terms = &mut yearly["periods"][0];
    terms["currency"] = json!("HKD");
    terms["interval"] = json!("year");
    let mut ledger = top_ups(
        "c",
        "deepseek",
        json!([{"id": "t1", "date": "2026-01-05", "amountMinor": 300_000,
                "creditAmountMinor": null, "creditCurrency": ""}]),
    );
    ledger["currency"] = json!("JPY");
    save_shared(
        root.path(),
        json!([yearly, plan("b", "codex", "2026-01-01", 2000), ledger]),
    );
    let mut billing = Billing::open(root.path());
    let rates = rates(root.path());
    let hkd = rates.recorded_usd(120_000, "HKD").unwrap();
    let jpy = rates.recorded_usd(300_000, "JPY").unwrap();
    let summed = overview(&mut billing, "2026-01-20", None, None);
    assert!((summed.monthly - (hkd / 12.0 + 20.0 + jpy)).abs() < 1e-9);
    assert!((summed.paid - (hkd + 20.0 + jpy)).abs() < 1e-9);
    // The top-ups were January's, the plans go on.
    let next = overview(&mut billing, "2026-02-20", None, None);
    assert!((next.monthly - (hkd / 12.0 + 20.0)).abs() < 1e-9);
    assert!((next.paid - (hkd + 40.0 + jpy)).abs() < 1e-9);
}

#[test]
fn an_unknown_currency_is_kept_and_leaves_totals_unavailable() {
    let root = tempfile::tempdir().unwrap();
    let mut unknown = plan("a", "codex", "2026-01-01", 1240);
    unknown["periods"][0]["currency"] = json!("XYZ");
    save_shared(
        root.path(),
        json!([unknown, plan("b", "claude", "2026-01-01", 2000)]),
    );
    let mut billing = Billing::open(root.path());
    assert_eq!((billing.problem, billing.records().len()), (None, 2));
    let summed = overview(&mut billing, "2026-01-20", None, None);
    assert!(summed.monthly.is_nan() && summed.paid.is_nan() && summed.paid_this_year.is_nan());
    let claude = summed.groups.iter().find(|group| group.key == "claude");
    assert_eq!(claude.unwrap().monthly, 20.0);
    let rates = rates(root.path());
    assert_eq!(
        billing.settings_summary(rates, Language::English),
        "2 · Unavailable / mo"
    );
    let (_, details) = draw(None, |ui| {
        settings_text(ui, &billing.records()[0], day("2026-01-20"))
    });
    assert_eq!(details, "12.40 XYZ / mo · renews Feb 1");
}

#[test]
fn the_page_is_worked_out_once_and_then_rests() {
    let root = tempfile::tempdir().unwrap();
    let today = day(TODAY);
    save_shared(
        root.path(),
        json!([
            plan("a", "codex", "2020-01-01", 2000),
            plan("b", "claude", "2020-01-02", 2000)
        ]),
    );
    let mut billing = open(root.path());
    let frame = billing.frame(today, rates(root.path()), None, None);
    let mut view = DashboardView::default();
    let ctx = Context::default();
    let mut paint = |billing: &mut Billing, size: egui::Vec2| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            billing.dashboard(ui, frame, &mut view, false);
        });
        output.textures_delta.clear();
        output.viewport_output[&ViewportId::ROOT].repaint_delay
    };
    for width in [500.0, 1200.0] {
        // Long enough for the scroll bars to fade in.
        for _ in 0..30 {
            paint(&mut billing, egui::vec2(width, 900.0));
        }
        let groups = billing.overview.as_ref().unwrap().1.groups.as_ptr();
        let delay = paint(&mut billing, egui::vec2(width, 900.0));
        assert_eq!(
            delay,
            std::time::Duration::MAX,
            "{:?}",
            ctx.repaint_causes()
        );
        let same = billing.overview.as_ref().unwrap().1.groups.as_ptr();
        assert_eq!(groups, same);
    }
    for editor in [
        Editor::add(Record::default(), today),
        Editor::edit(&billing.records()[0], Step::Summary, today),
        Editor::edit(&billing.records()[0], Step::Form, today),
    ] {
        let step = editor.step();
        billing.editor = Some(editor);
        billing.owner = Some(ViewportId::ROOT);
        let delay = (0..60).map(|_| paint(&mut billing, egui::vec2(1200.0, 900.0)));
        assert_eq!(delay.last(), Some(std::time::Duration::MAX), "{step:?}");
    }
}

#[test]
fn larger_text_fits_the_subscriptions_of_both_windows() {
    let root = tempfile::tempdir().unwrap();
    let credit = json!([{"id": "t", "date": "2026-03-02", "amountMinor": 500}]);
    save_shared(
        root.path(),
        json!([
            plan("a", "codex", "2020-01-01", 2000),
            plan("b", "claude", "2026-01-28", 10_000),
            top_ups("c", "deepseek", credit),
        ]),
    );
    let mut billing = open(root.path());
    let frame = billing.frame(day(TODAY), rates(root.path()), None, None);
    let mut view = DashboardView::default();
    for width in [500.0, 1200.0] {
        let size = egui::vec2(width, 1_600.0);
        let (fixed, overlaps) = text_that_does_not_fit(size, |ui| {
            billing.dashboard(ui, frame, &mut view, false);
        });
        // The figures at the top have a size of their own.
        let figures = fixed.iter().all(|text| text.starts_with('$'));
        assert!(figures, "{width}: {fixed:?}");
        assert!(overlaps.is_empty(), "{width}: {overlaps:#?}");
    }
    for width in [340.0, 430.0] {
        let size = egui::vec2(width, 1_600.0);
        let (fixed, overlaps) = text_that_does_not_fit(size, |ui| {
            billing.hero(ui, frame);
            billing.page(ui, frame, Kind::Subscription);
        });
        let figures = fixed.iter().all(|text| text.starts_with('$'));
        assert!(figures, "{width}: {fixed:?}");
        assert!(overlaps.is_empty(), "{width}: {overlaps:#?}");
    }
}

#[test]
fn a_service_card_opens_the_drawer_and_the_drawer_saves() {
    let root = tempfile::tempdir().unwrap();
    save_shared(root.path(), json!([plan("a", "codex", "2020-01-01", 2000)]));
    let mut billing = open(root.path());
    let frame = billing.frame(day(TODAY), rates(root.path()), None, None);
    let mut view = DashboardView::default();
    let mut click = |billing: &mut Billing, name: &str| {
        draw(Some(name), |ui| {
            billing.dashboard(ui, frame, &mut view, false);
        });
    };
    let shown = billing.records()[0].clone();
    billing.press(
        &Context::default(),
        Some(Press::Open(0)),
        Kind::Subscription,
    );
    assert!(billing.plan_form_open());
    click(&mut billing, "Edit");
    assert_eq!(billing.editor.as_ref().unwrap().step(), Step::Form);
    click(&mut billing, "Cancel");
    assert_eq!(billing.editor.as_ref().unwrap().step(), Step::Summary);
    click(&mut billing, "Stop renewing");
    click(&mut billing, "Update subscription");
    assert!(billing.editor.is_none());
    let stopped = &Billing::open(root.path()).document.subscriptions[0];
    assert_ne!(*stopped, shown);
    assert_eq!(stopped.status(day(TODAY)), Status::Cancelling);
    click(&mut billing, "Add subscription");
    assert_eq!(billing.editor.as_ref().unwrap().step(), Step::Picker);
    click(&mut billing, "Close");
    assert!(!billing.plan_form_open());
}

/// Two records, with the first one open on `step`, and a plan name typed when `typed`.
fn editing(directory: &Path, step: Step, typed: bool) -> Billing {
    save_shared(
        directory,
        json!([
            plan("a", "codex", "2020-01-01", 2000),
            plan("b", "claude", "2020-01-01", 2000)
        ]),
    );
    let mut billing = open(directory);
    let editor = Editor::edit(&billing.records()[0], step, billing.today());
    billing.start(&Context::default(), editor);
    if typed {
        draw(Some("Stop renewing"), |ui| {
            let held = billing.overview(ui.ctx(), idle_frame(directory));
            billing.contents(ui, &held);
        });
        assert!(billing.editor.as_ref().unwrap().changed());
    }
    billing
}

fn idle_frame(directory: &Path) -> Frame {
    Frame {
        day: day(TODAY),
        rates: rates(directory),
        month: None,
        year: None,
    }
}

/// Lets the question wait long enough for a second press to count.
fn asked(billing: &mut Billing, at: Instant) {
    let (_, since) = billing.editor.as_mut().unwrap().leaving.0.as_mut().unwrap();
    *since = at;
}

fn waited(billing: &mut Billing) {
    let guard = super::super::billing_editor::DOUBLE_CLICK;
    asked(billing, Instant::now().checked_sub(guard).unwrap());
}

#[test]
fn the_drawer_asks_before_it_drops_what_was_typed() {
    let root = tempfile::tempdir().unwrap();
    let frame = idle_frame(root.path());
    // A drawer without changes closes at once.
    let mut billing = editing(root.path(), Step::Summary, false);
    let mut view = DashboardView::default();
    draw(Some("Close"), |ui| {
        billing.dashboard(ui, frame, &mut view, false);
    });
    assert!(billing.editor.is_none());

    for way in ["Close", "Cancel"] {
        let mut billing = editing(root.path(), Step::Summary, true);
        let mut click = |billing: &mut Billing, name| {
            draw(Some(name), |ui| {
                billing.dashboard(ui, frame, &mut view, false);
            });
        };
        click(&mut billing, way);
        assert!(billing.editor.as_ref().unwrap().changed(), "{way}");
        // The second half of a double-click, however slowly this test draws.
        let soon = Instant::now() + std::time::Duration::from_secs(5);
        asked(&mut billing, soon);
        click(&mut billing, "Discard changes?");
        assert!(billing.editor.as_ref().unwrap().changed(), "{way}");
        waited(&mut billing);
        click(&mut billing, "Discard changes?");
        // Cancelling goes back to the summary.
        let editor = billing.editor.as_ref().unwrap();
        assert!(editor.step() == Step::Summary && !editor.changed(), "{way}");
    }

    let mut billing = editing(root.path(), Step::Summary, true);
    let ctx = Context::default();
    let mut escape = |billing: &mut Billing, pressed| {
        let key = |pressed| egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 900.0),
            )),
            events: vec![key(pressed)],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            billing.dashboard(ui, frame, &mut view, false);
        });
        output.textures_delta.clear();
    };
    // A drawer takes the key once it has been drawn.
    escape(&mut billing, false);
    escape(&mut billing, true);
    assert!(billing.editor.as_ref().unwrap().asks(CLOSE));
    waited(&mut billing);
    // Still held down.
    escape(&mut billing, true);
    assert!(billing.editor.is_some());
    escape(&mut billing, false);
    escape(&mut billing, true);
    assert!(billing.editor.is_none());
}

#[test]
fn a_changed_form_waits_where_it_was_left() {
    let root = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    // Another page, another section of Settings, and a closed window.
    let mut billing = editing(root.path(), Step::Form, false);
    billing.close_dialogs(&ctx, ViewportId::ROOT);
    assert!(billing.editor.is_none() && billing.owner.is_none());
    let mut billing = editing(root.path(), Step::Summary, true);
    billing.close_dialogs(&ctx, ViewportId::ROOT);
    assert!(billing.editor.as_ref().unwrap().changed());
    draw(Some("Update subscription"), |ui| {
        billing.settings_ui(ui, rates(root.path()));
    });
    assert!(billing.editor.is_none());
    let today = billing.today();
    assert_eq!(billing.records()[0].status(today), Status::Cancelling);
}

#[test]
fn settings_ask_before_another_record_replaces_a_changed_form() {
    let root = tempfile::tempdir().unwrap();
    let rates = rates(root.path());
    let click = |billing: &mut Billing, name: &str| {
        draw(Some(name), |ui| billing.settings_ui(ui, rates));
    };
    let shown = |billing: &Billing| {
        let editor = billing.editor.as_ref()?;
        Some(editor.saved.as_ref()?.id.clone())
    };
    // The row of the open record has Cancel, so Edit is the other one's.
    for (way, opened) in [("Edit", Some("b")), ("Add subscription", None)] {
        let mut billing = editing(root.path(), Step::Form, false);
        click(&mut billing, way);
        assert!(billing.editor.is_some() && shown(&billing).as_deref() == opened);

        let mut billing = editing(root.path(), Step::Summary, true);
        click(&mut billing, way);
        assert_eq!(shown(&billing).as_deref(), Some("a"), "{way}");
        waited(&mut billing);
        click(&mut billing, "Discard changes?");
        assert!(billing.editor.is_some() && shown(&billing).as_deref() == opened);
    }

    let mut billing = editing(root.path(), Step::Summary, true);
    let open = |billing: &mut Billing| {
        billing.finish(&Context::default(), Some(Outcome::Open("b".into())));
    };
    open(&mut billing);
    assert_eq!(shown(&billing).as_deref(), Some("a"));
    waited(&mut billing);
    open(&mut billing);
    assert_eq!(shown(&billing).as_deref(), Some("b"));
}

#[test]
fn settings_keep_the_form_of_a_record_deleted_elsewhere() {
    let root = tempfile::tempdir().unwrap();
    let rates = rates(root.path());
    let click = |billing: &mut Billing, name: &str| {
        draw(Some(name), |ui| billing.settings_ui(ui, rates));
    };
    let mut billing = editing(root.path(), Step::Form, false);
    save_shared(
        root.path(),
        json!([plan("b", "claude", "2020-01-01", 2000)]),
    );
    click(&mut billing, "Update subscription");
    assert_eq!(billing.records().len(), 1);
    let error = |billing: &Billing| {
        let error = billing.editor.as_ref()?.error.as_ref()?;
        Some(error.text(Language::English))
    };
    assert_eq!(error(&billing).as_deref(), Some(STALE));
    click(&mut billing, "Update subscription");
    assert_eq!(error(&billing).as_deref(), Some(GONE));
    click(&mut billing, "Cancel");
    assert!(billing.editor.is_none() && billing.owner.is_none());
}

#[test]
fn settings_edit_one_plan_and_delete_on_the_second_click() {
    let root = tempfile::tempdir().unwrap();
    save_shared(
        root.path(),
        json!([
            plan("a", "codex", "2026-01-31", 2000),
            plan("b", "claude", "2026-01-31", 10_000),
        ]),
    );
    let rates = rates(root.path());
    let mut billing = Billing::open(root.path());
    let click = |billing: &mut Billing, name: &str| {
        draw(Some(name), |ui| billing.settings_ui(ui, rates));
    };
    let ids = |billing: &Billing| {
        let records = Billing::open(&billing.directory);
        let ids = records.records().iter().map(|record| record.id.clone());
        ids.collect::<Vec<_>>()
    };
    click(&mut billing, "Edit");
    assert!(billing.plan_form_open());
    click(&mut billing, "Update subscription");
    assert!(billing.editor.is_none() && billing.owner.is_none());

    click(&mut billing, "Delete");
    // The second half of a double-click does not delete, however slowly this test draws.
    let armed = |billing: &mut Billing, since| {
        billing.armed.0 = Some(("a".into(), since));
    };
    armed(
        &mut billing,
        Instant::now() + std::time::Duration::from_secs(5),
    );
    click(&mut billing, "Click again to delete");
    assert_eq!(ids(&billing), ["a", "b"]);
    let ago = |time| Instant::now().checked_sub(time).unwrap();
    armed(
        &mut billing,
        ago(super::super::billing_editor::DELETE_CONFIRMATION),
    );
    click(&mut billing, "Delete");
    assert_eq!(ids(&billing), ["a", "b"]);
    armed(
        &mut billing,
        ago(super::super::billing_editor::DOUBLE_CLICK),
    );
    click(&mut billing, "Click again to delete");
    assert_eq!(ids(&billing), ["b"]);
}

#[test]
fn the_settings_summary_counts_active_records_and_drawing_saves_nothing() {
    let root = tempfile::tempdir().unwrap();
    let rates = rates(root.path());
    let show = |billing: &mut Billing| draw(None, |ui| billing.settings_ui(ui, rates));
    let mut billing = Billing::open(root.path());
    assert_eq!(
        billing.settings_summary(rates, Language::English),
        "None yet"
    );
    assert!(!show(&mut billing));
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);

    let today = day(TODAY);
    let older = |account: &str, renews: bool| {
        json!({
            "tool": "codex", "account": account, "name": "", "currency": "USD",
            "hundredths": 24000, "interval": "year", "count": 1,
            "first_charge": "2020-01-15", "auto_renew": renews, "custom_date": null
        })
    };
    let plans = json!([older("Active", true), older("Ended", false)]);
    let ledger = json!([{
        "tool": "claude", "account": "Personal", "currency": "USD",
        "day": today, "kind": "topUp", "hundredths": 500
    }]);
    for (name, value) in [("subscriptions.json", &plans), ("top-ups.json", &ledger)] {
        fs::write(root.path().join(name), value.to_string()).unwrap();
    }
    let mut billing = open(root.path());
    assert_eq!(
        billing.settings_summary(rates, Language::English),
        "2 · $25.00 / mo"
    );
    assert!(!show(&mut billing));
    assert!(!root.path().join("billing.json").exists());
    assert!(draw(Some("Edit top-ups"), |ui| billing.settings_ui(ui, rates)));
}

#[test]
fn a_row_in_settings_shows_the_plan_price_and_next_date() {
    let today = day("2026-02-10");
    let mut value = plan("a", "codex", "2026-01-31", 2000);
    value["customAccountName"] = json!("first.last@example.com");
    let (title, details) = draw(None, |ui| settings_text(ui, &record(value.clone()), today));
    assert_eq!(title, "Codex · first.last@example.com");
    assert_eq!(details, "$20.00 USD / mo · renews Feb 28");
    let terms = &mut value["periods"][0];
    terms["planName"] = json!("Plus");
    terms["intervalCount"] = json!(3);
    terms["autoRenew"] = json!(false);
    let (title, details) = draw(None, |ui| {
        limit_settings::tests::mask(ui.ctx());
        settings_text(ui, &record(value.clone()), today)
    });
    assert_eq!(title, "Codex · f***t@example.com");
    assert_eq!(details, "Plus · $20.00 USD / 3 mo · ends Apr 30");
    let mut line = |renews: bool, start: &str, end: &str| {
        let plan = &mut value["periods"][0];
        plan["autoRenew"] = json!(renews);
        plan["startDate"] = json!(start);
        plan["endDate"] = json!(end);
        let list = record(value.clone());
        draw(None, |ui| settings_text(ui, &list, today)).1
    };
    // The end date counts, whether or not the plan was renewing.
    assert!(line(true, "2025-12-31", "2026-03-20").ends_with(" · ends Mar 20"));
    assert!(line(true, "2025-12-31", "2026-02-01").ends_with(" · Ended Feb 1"));
    assert!(line(true, "2026-02-20", "2026-05-20").ends_with(" · Starts Feb 20"));
}

#[test]
fn entries_dated_ahead_count_in_their_month() {
    let today = day("2026-02-10");
    let mut value = top_ups(
        "a",
        "deepseek",
        json!([{"id": "t2", "date": "2026-02-20", "amountMinor": 900},
               {"id": "t1", "date": "2026-02-01", "amountMinor": 500}]),
    );
    value["balances"] = json!([
        {"date": "2026-02-05", "amountMinor": 300, "source": "account"},
        {"date": "2026-02-25", "amountMinor": 100}
    ]);
    let ledger = record(value.clone());
    let root = tempfile::tempdir().unwrap();
    // As in Javis, the month's figures cover the whole month and the total covers every entry.
    assert_eq!(
        (ledger.topped_up_in_month(today), ledger.topped_up()),
        (1400, 1400)
    );
    assert_eq!(ledger.topped_up_in_month(day("2026-03-01")), 0);
    assert_eq!(ledger.last_top_up().unwrap().id, "t2");
    // The calendar adds up the same entries.
    let list = [ledger.clone()];
    let month = subscriptions::events(&list, day("2026-02-01"), day("2026-02-28"), today);
    let rates_now = rates(root.path());
    assert_eq!(
        month
            .iter()
            .map(|event| event.usd(&list, rates_now))
            .sum::<f64>(),
        14.0
    );
    assert_eq!(list[0].monthly_usd(today, rates_now), 14.0);
    let reading = ledger.balance(today, rates(root.path())).unwrap();
    assert_eq!((reading.balance, reading.day), (300, day("2026-02-05")));
    let (_, details) = draw(None, |ui| settings_text(ui, &ledger, today));
    assert_eq!(details, "$14.00 USD this month · last Feb 20");
    // What another version wrote beside a balance stays.
    let saved = serde_json::to_value(&ledger).unwrap();
    assert_eq!(saved["balances"][0], value["balances"][0]);
}

#[test]
fn an_ending_plan_without_a_rate_leaves_the_calendar_total_alone() {
    let today = day("2026-02-10");
    let root = tempfile::tempdir().unwrap();
    let mut ending = plan("a", "codex", "2026-01-15", 2000);
    ending["periods"][0]["currency"] = json!("XYZ");
    ending["periods"][0]["autoRenew"] = json!(false);
    let list = [
        record(ending),
        record(plan("b", "claude", "2026-01-20", 1500)),
    ];
    let total = |from, through| {
        let entries = subscriptions::events(&list, day(from), day(through), today);
        let ends = entries
            .iter()
            .filter(|entry| entry.kind == subscriptions::EventKind::Ends)
            .count();
        (
            ends,
            billing_calendar::payments_usd(&entries, &list, rates(root.path())),
        )
    };
    assert_eq!(total("2026-02-01", "2026-02-28"), (1, 15.0));
    // A payment that can't be converted still leaves no total.
    assert!(total("2026-01-01", "2026-01-31").1.is_nan());
}

#[test]
fn totals_say_when_a_rate_comes_with_the_app() {
    let root = tempfile::tempdir().unwrap();
    let mut euro = plan("a", "codex", "2020-01-01", 2000);
    euro["periods"][0]["currency"] = json!("EUR");
    let dollar = plan("b", "claude", "2020-01-01", 2000);
    let (both, dollar) = ([record(euro), record(dollar.clone())], [record(dollar)]);
    let estimated = |records: &[Record]| summary::estimated(records, rates(root.path()));
    assert!(estimated(&both) && !estimated(&dollar));
    // A rate of one's own is no estimate, and showing dollars in another currency needs one too.
    let path = root.path().join("display-currency.json");
    fs::write(&path, r#"{"currency":"USD","overrides":{"EUR":0.9}}"#).unwrap();
    assert!(!estimated(&both));
    fs::write(&path, r#"{"currency":"JPY","overrides":{"EUR":0.9}}"#).unwrap();
    assert!(estimated(&dollar));
}

#[test]
fn emails_are_masked_wherever_the_page_shows_them() {
    let root = tempfile::tempdir().unwrap();
    let email = "first.last@example.com";
    let mut records = Vec::new();
    for id in ["a", "b"] {
        let mut periods = json!([
            period("per_1", "2020-01-01", 2000),
            period(
                "per_2",
                &(day(TODAY) - chrono::Days::new(40)).to_string(),
                2000
            )
        ]);
        for plan in periods.as_array_mut().unwrap() {
            plan["planName"] = json!(format!("Team {email}"));
        }
        let mut value = shared(id, "codex", periods);
        value["bindingMode"] = json!("account");
        value["binding"]["accountKey"] = json!(id);
        value["note"] = json!(email);
        records.push(value);
    }
    save_shared(root.path(), json!(records));
    let mut billing = open(root.path());
    let frame = idle_frame(root.path());
    let mut view = DashboardView::default();
    let ctx = Context::default();
    ctx.enable_accesskit();
    limit_settings::tests::mask(&ctx);
    for step in [None, Some(Step::Summary)] {
        if let Some(step) = step {
            let editor = Editor::edit(&billing.records()[0], step, billing.today());
            billing.start(&ctx, editor);
        }
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 1600.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                billing.dashboard(ui, frame, &mut view, false);
            });
            output.textures_delta.clear();
            let shown = format!("{:?}", output.shapes);
            let named = format!("{:?}", output.platform_output.accesskit_update);
            assert!(shown.contains("f***t@example.com") && named.contains("f***t@example.com"));
            assert!(!shown.contains(email) && !named.contains(email));
        }
    }
}

#[test]
fn home_shows_the_next_payments_and_merges_close_ones() {
    let root = tempfile::tempdir().unwrap();
    assert!(Billing::open(root.path()).is_empty());
    let days = [
        "2026-03-02",
        "2026-03-03",
        "2026-03-04",
        "2026-03-04",
        "2026-03-20",
    ];
    let records = days.iter().enumerate().map(|(index, start)| {
        let provider = ["codex", "claude", "cursor", "gemini", "kimi"][index];
        plan(provider, provider, start, 1_000)
    });
    save_shared(root.path(), records.collect());
    let mut billing = Billing::open(root.path());
    assert!(!billing.is_empty());
    billing.replay_day = Some(day("2026-04-01"));
    let rates = rates(root.path());
    let frame = billing.frame(day("2026-04-01"), rates, None, None);
    let ctx = eframe::egui::Context::default();
    let texts = |billing: &mut Billing| {
        let (texts, _) = super::super::usage_rows::tests::frame(&ctx, Vec::new(), |ui| {
            assert!(!billing.home(ui, frame));
        });
        texts.into_iter().map(|(text, _)| text).collect::<Vec<_>>()
    };
    let shown = texts(&mut billing);
    for wanted in [
        "SUBSCRIPTIONS",
        "$50 / mo",
        "Today",
        "Apr 16",
        "May 1",
        "Codex",
        "Cursor",
    ] {
        assert!(
            shown.iter().any(|text| text == wanted),
            "{wanted}: {shown:?}"
        );
    }
    // Three payments are listed. The first four share a pin with three tiles and a count, and
    // the last one has its own.
    assert!(!shown.iter().any(|text| text == "Kimi"), "{shown:?}");
    assert!(shown.iter().any(|text| text == "+1"), "{shown:?}");

    save_shared(root.path(), json!([top_ups("codex", "codex", json!([]))]));
    let mut idle = Billing::open(root.path());
    idle.replay_day = Some(day("2026-04-01"));
    let shown = texts(&mut idle);
    assert_eq!(shown, ["SUBSCRIPTIONS", "$0 / mo", "No upcoming renewals"]);
}

#[test]
fn a_year_of_the_recap_is_worth_what_its_days_cost_after_the_first_payment() {
    let root = tempfile::tempdir().unwrap();
    save_shared(root.path(), json!([plan("a", "codex", "2025-11-01", 2000)]));
    let billing = Billing::open(root.path());
    let days = |from: &str, cost: f64| {
        let days: Vec<_> = (day(from).iter_days().take(10))
            .map(|date| {
                json!({"date": date, "tokens": 9, "cost": cost + 5.0, "perClient": {
                    "codex": {"tokens": 5, "cost": cost}, "claude": {"tokens": 4, "cost": 5}}})
            })
            .collect();
        crate::recap::History::read(&json!({"daily": days})).days
    };
    let value = |year: i32, days: &[crate::recap::Day]| {
        billing.year_value(rates(root.path()), year, day("2026-02-10"), days)
    };
    // Two payments in 2025, and the days before the first don't count.
    let past = value(2025, &days("2025-10-27", 8.0)).unwrap();
    assert!((past.paid - 40.0).abs() < 1e-9 && (past.usage - 40.0).abs() < 1e-9);
    assert!((past.multiple - 1.0).abs() < 1e-9);
    // This year ends today.
    let now = value(2026, &days("2026-02-05", 20.0)).unwrap();
    assert!((now.paid - 40.0).abs() < 1e-9 && (now.usage - 120.0).abs() < 1e-9);
    assert_eq!(
        value(2024, &days("2024-02-05", 20.0)).map(|value| value.paid),
        None
    );
}
