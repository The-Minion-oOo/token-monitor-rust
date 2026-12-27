use super::*;
use serde_json::json;

pub(in crate::windows) fn day(text: &str) -> NaiveDate {
    date(text).unwrap()
}

/// A record as Javis v0.109.0 writes it.
pub(in crate::windows) fn shared(id: &str, provider: &str, periods: Value) -> Value {
    let mut record = json!({
        "id": id, "provider": provider, "customName": "", "customColor": "",
        "kind": "subscription", "bindingMode": "none",
        "binding": {"profileName": "", "accountKey": "", "accountEmail": ""},
        "periods": periods, "topUps": [], "note": "", "updatedAt": "2026-01-01T00:00:00.000Z"
    });
    let latest = record["periods"].as_array().unwrap().last().unwrap();
    for (key, value) in latest.as_object().unwrap().clone() {
        if key != "id" {
            record[key] = value;
        }
    }
    record
}

pub(in crate::windows) fn period(id: &str, start: &str, amount: u64) -> Value {
    json!({
        "id": id, "planName": "", "amountMinor": amount, "currency": "USD", "interval": "month",
        "intervalCount": 1, "startDate": start, "endDate": null, "autoRenew": true,
        "nextRenewalOverride": null
    })
}

pub(in crate::windows) fn top_ups(id: &str, provider: &str, entries: Value) -> Value {
    json!({
        "id": id, "provider": provider, "customName": "", "customColor": "", "kind": "topup",
        "bindingMode": "none",
        "binding": {"profileName": "", "accountKey": "", "accountEmail": ""},
        "periods": [], "planName": "", "amountMinor": 0, "currency": "USD", "interval": "month",
        "intervalCount": 1, "startDate": null, "topUps": entries, "autoRenew": true,
        "nextRenewalOverride": null, "endDate": null, "note": "",
        "updatedAt": "2026-01-01T00:00:00.000Z"
    })
}

pub(in crate::windows) fn records(shared: Value) -> Vec<Record> {
    let document = json!({"version": 2, "updatedAt": "", "subscriptions": shared});
    Document::parse(document).unwrap().subscriptions
}

pub(in crate::windows) fn record(shared: Value) -> Record {
    records(json!([shared])).remove(0)
}

/// One plan with some of its fields changed.
fn plan(start: &str, changes: Value) -> Record {
    let mut period = period("per_1", start, 2000);
    for (key, value) in changes.as_object().unwrap() {
        period[key] = value.clone();
    }
    record(shared("a", "codex", json!([period])))
}

#[test]
fn prices_are_exact_and_respect_currency_precision() {
    assert_eq!(amount(".05", 2), Some(5));
    assert_eq!(amount("123.4", 2), Some(12_340));
    assert_eq!(amount("1000", 0), Some(100_000));
    assert_eq!(amount("0", 2), Some(0));
    for invalid in ["", ".", "-1.00", "5.999", "9.99.1", "18446744073709551616"] {
        assert_eq!(amount(invalid, 2), None);
    }
    assert_eq!(amount("3000.01", 0), None);
    for minor in [0, 5, 2000, 12_340, 12_345] {
        assert_eq!(amount(&amount_text(minor), 2), Some(minor));
    }
}

#[test]
fn a_shared_document_survives_a_round_trip_with_fields_from_other_versions() {
    let mut old = period("per_1", "2025-01-31", 2000);
    old["endDate"] = json!("2025-06-30");
    old["autoRenew"] = json!(false);
    let mut new = period("per_2", "2025-06-30", 20_000);
    new["planName"] = json!("Pro");
    new["currency"] = json!("HKD");
    new["interval"] = json!("year");
    new["nextRenewalOverride"] = json!("2026-07-15");
    new["laterField"] = json!({"a": [1, 2.5]});
    let mut bound = shared("sub_a", "codex", json!([old, new]));
    bound.as_object_mut().unwrap().remove("laterField");
    bound["bindingMode"] = json!("account");
    bound["binding"] = json!({
        "profileName": "Work", "accountKey": "sha256:ab", "accountEmail": "a@example.com",
        "seat": 3
    });
    bound["sharedBy"] = json!("another device");
    let mut custom = shared("sub_b", "custom", json!([period("per_1", "2026-01-01", 0)]));
    custom["customName"] = json!("Midjourney");
    custom["customColor"] = json!("#10b981");
    custom["customIcon"] = json!("data:image/png;base64,AAAA");
    custom["customIconMonochrome"] = json!(true);
    custom["customAccountName"] = json!("Personal");
    let ledger = top_ups(
        "sub_c",
        "deepseek",
        json!([
            {"id": "t2", "date": "2026-02-01", "amountMinor": 1000, "creditAmountMinor": 7000,
             "creditCurrency": "CNY", "receipt": "x"},
            {"id": "t1", "date": "2026-01-01", "amountMinor": 500, "creditAmountMinor": null,
             "creditCurrency": ""}
        ]),
    );
    let document = json!({
        "version": 2, "updatedAt": "2026-02-01T00:00:00.000Z",
        "subscriptions": [bound, custom, ledger], "device": "desk"
    });
    let parsed = Document::parse(document.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), document);
    let again = Document::parse(serde_json::to_value(&parsed).unwrap()).unwrap();
    assert_eq!(again, parsed);
}

#[test]
fn records_from_before_plan_history_become_one_plan() {
    let mut old = shared("a", "claude", json!([period("per_1", "2026-01-31", 2000)]));
    for field in ["periods", "bindingMode"] {
        old.as_object_mut().unwrap().remove(field);
    }
    let old = record(old);
    assert_eq!(old.periods.len(), 1);
    assert_eq!(old.periods[0].start_date, day("2026-01-31"));
    assert!(old.bound());
    assert_eq!(old.next_renewal(day("2026-02-01")), Some(day("2026-02-28")));
}

#[test]
fn a_document_that_cannot_be_read_whole_is_refused() {
    let good = shared("a", "codex", json!([period("per_1", "2026-01-01", 2000)]));
    let broken = |field: &str, value: Value| {
        let mut record = good.clone();
        record[field] = value;
        json!({"version": 2, "subscriptions": [good, record]})
    };
    for damaged in [
        Value::Null,
        json!([]),
        json!({"version": 2}),
        broken("note", json!("the same id")),
        broken("id", json!("")),
        broken("kind", json!("gift")),
        broken("periods", json!([period("per_1", "2026-02-31", 2000)])),
        broken("periods", json!([{"id": "per_1"}])),
        broken("currency", json!("$")),
        broken("amountMinor", json!(-1)),
        broken("intervalCount", json!(0)),
    ] {
        assert_eq!(Document::parse(damaged), Err(Unreadable::Damaged));
    }
    let newer = json!({"version": 3, "subscriptions": "in some other shape"});
    assert_eq!(Document::parse(newer), Err(Unreadable::Newer));
}

#[test]
fn plans_end_where_the_next_one_begins() {
    let switched = record(shared(
        "a",
        "codex",
        json!([
            period("per_2", "2026-03-10", 20_000),
            period("per_1", "2026-01-31", 2000),
        ]),
    ));
    assert_eq!(switched.periods[0].stop(), Some(day("2026-03-10")));
    assert_eq!(switched.terms.amount_minor, 20_000);
    assert_eq!(switched.start_date, Some(day("2026-03-10")));
    // The day before a switch, the next charge is the new plan's.
    let before = day("2026-03-09");
    assert_eq!(switched.status(before), Status::Active);
    assert_eq!(switched.next_renewal(before), Some(day("2026-03-10")));
    let charged = |from, through| {
        let events = events(std::slice::from_ref(&switched), from, through, through);
        events
            .iter()
            .map(|event| (event.day.to_string(), event.amount))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        charged(day("2026-01-01"), day("2026-04-10")),
        [
            ("2026-01-31".into(), 2000),
            ("2026-02-28".into(), 2000),
            ("2026-03-10".into(), 20_000),
            ("2026-04-10".into(), 20_000),
        ]
    );
    let mut settled = switched.clone();
    settled.settle();
    assert_eq!(settled, switched);
}

#[test]
fn each_state_has_its_dates_and_cycle() {
    let today = day("2026-02-10");
    let renewing = plan("2026-01-31", json!({}));
    assert_eq!(renewing.status(today), Status::Active);
    assert_eq!(renewing.next_renewal(today), Some(day("2026-02-28")));
    assert_eq!(renewing.cycle(today), Some((10, 28)));
    // On the day of a charge the cycle it paid for starts.
    let charged = day("2026-02-28");
    assert_eq!(renewing.next_renewal(charged), Some(charged));
    assert_eq!(renewing.cycle(charged), Some((0, 31)));

    let stopping = plan("2026-01-31", json!({"autoRenew": false}));
    assert_eq!(stopping.status(today), Status::Cancelling);
    assert_eq!(stopping.next_renewal(today), None);
    assert_eq!(stopping.covered_until(today), Some(charged));
    assert_eq!(stopping.status(charged), Status::Ended);

    let later = plan("2026-02-20", json!({}));
    assert_eq!(later.status(today), Status::Scheduled);
    assert_eq!(later.scheduled_start(today), Some(day("2026-02-20")));
    assert_eq!(later.cycle(today), None);

    let trial = plan("2026-01-31", json!({"amountMinor": 0}));
    assert_eq!(trial.status(today), Status::Active);
    assert_eq!(trial.next_charge(today), None);
    assert_eq!(trial.first_paid(today), None);
}

#[test]
fn a_plan_that_stops_is_listed_once_and_only_ahead() {
    let stopping = [plan("2026-01-31", json!({"autoRenew": false}))];
    let month = |today| {
        events(&stopping, day("2026-02-01"), day("2026-02-28"), day(today))
            .iter()
            .map(|event| (event.day.to_string(), event.kind))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        month("2026-02-10"),
        [("2026-02-28".into(), EventKind::Ends)]
    );
    assert_eq!(month("2026-02-28"), []);
}

fn write(directory: &Path, name: &str, value: &Value) {
    std::fs::write(directory.join(name), value.to_string()).unwrap();
}

/// The older plans file with one plan for this tool.
pub(in crate::windows) fn older_plan(tool: &str, account: &str) -> Value {
    json!({
        "tool": tool, "account": account, "name": "Plus", "currency": "USD",
        "hundredths": 2000, "interval": "month", "count": 1, "first_charge": "2025-01-31",
        "auto_renew": true, "custom_date": null
    })
}

#[test]
fn older_plans_and_top_ups_load_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let mut moved = older_plan("codex", "Personal");
    moved["custom_date"] = json!("2026-02-25");
    let mut ending = older_plan("claude", "Work");
    ending["auto_renew"] = json!(false);
    ending["custom_date"] = json!("2026-04-01");
    let entry = |kind: &str, day: &str, hundredths: u64| {
        json!({"tool": "goose", "account": "Mine", "currency": "JPY", "day": day,
               "kind": kind, "hundredths": hundredths})
    };
    write(root.path(), "subscriptions.json", &json!([moved, ending]));
    write(
        root.path(),
        "top-ups.json",
        &json!([
            entry("topUp", "2026-01-01", 300_000),
            entry("balance", "2026-01-11", 200_000),
            entry("topUp", "2026-02-01", 100_000),
        ]),
    );
    let (document, complete) = Document::import(root.path());
    assert!(complete);
    assert_eq!(Document::import(root.path()).0, document);
    let [codex, claude, goose] = &document.subscriptions[..] else {
        panic!("three records");
    };

    // A move saved before later renewals followed it changes one renewal only.
    assert_eq!(
        codex.next_renewal(day("2026-02-24")),
        Some(day("2026-02-25"))
    );
    assert_eq!(
        codex.next_renewal(day("2026-02-28")),
        Some(day("2026-03-31"))
    );
    assert_eq!((codex.provider.as_str(), codex.bound()), ("codex", false));
    assert_eq!(codex.custom_account_name, "Personal");
    assert_eq!(codex.terms.plan_name, "Plus");
    assert_eq!(claude.ends(), Some(day("2026-04-01")));
    assert_eq!(claude.next_renewal(day("2026-02-24")), None);

    // Tools without a service of their own keep their name on a custom one.
    assert!(goose.is_custom());
    assert_eq!(goose.custom_name, crate::usage::Tool::Goose.name());
    assert_eq!(goose.topped_up(), 400_000);
    assert_eq!(goose.topped_up_in_month(day("2026-02-10")), 100_000);
    let rates = super::super::currency::Settings::open(root.path()).billing_rates();
    let reading = goose.balance(day("2026-01-20"), rates, None).unwrap();
    assert_eq!((reading.balance, reading.day), (200_000, day("2026-01-11")));
    // ¥1,000 went in 10 days, so ¥2,000 lasts 20 more.
    assert!((reading.share.unwrap() - 2.0 / 3.0).abs() < 1e-9);
    assert_eq!(reading.runs_out, Some(day("2026-01-31")));
    let on = |today| goose.balance(day(today), rates, None);
    assert_eq!(on("2026-01-31").unwrap().runs_out, reading.runs_out);
    // The next top-up adds to the balance, so the one noted before it no longer holds.
    assert_eq!(on("2026-02-01"), None);
    // What the provider says does, and it can be in another currency than the ledger.
    let live = |currency: &str, left| {
        let live = (currency.to_owned(), left);
        goose
            .balance(day("2026-02-10"), rates, Some(&live))
            .unwrap()
    };
    let same = live(&goose.terms.currency, 1000.0);
    assert_eq!((same.balance, same.day), (100_000, day("2026-02-10")));
    // ¥3,000 went in 40 days.
    assert_eq!(same.per_day, Some(7500));
    assert_eq!(same.runs_out, Some(day("2026-02-23")));
    let other = live("USD", 1.0);
    assert_eq!((other.balance, &*other.currency), (100, "USD"));
    let share = usd(rates, 100, "USD") / usd(rates, goose.topped_up(), &goose.terms.currency);
    assert!((other.share.unwrap() - share).abs() < 1e-9);
    // Without a rate only the balance is known.
    let unknown = live("XYZ", -1.0);
    assert_eq!(
        (unknown.balance, unknown.share, unknown.per_day),
        (0, None, None)
    );

    let saved = serde_json::to_value(&document).unwrap();
    assert_eq!(Document::parse(saved), Ok(document));
}

/// Checked against `shared/subscriptionDisplay.js` of Javis v0.109.0.
#[test]
fn records_from_other_apps_are_read_the_way_javis_reads_them() {
    let today = day("2026-02-10");
    let entry = json!({"id": "t1", "date": "2026-01-05", "amountMinor": 500,
                       "creditAmountMinor": 0, "creditCurrency": "EUR"});
    let through = |list: &Record| {
        let list = [list.clone()];
        let found = events(&list, day("2026-01-01"), day("2026-04-30"), today);
        let found = found
            .iter()
            .map(|event| (event.day.to_string(), event.kind));
        found.collect::<Vec<_>>()
    };

    // An end date stops a plan that also says it renews.
    let ending = plan("2026-01-31", json!({"endDate": "2026-03-20"}));
    assert!(ending.terms.auto_renew);
    assert_eq!(ending.status(today), Status::Cancelling);
    assert_eq!(ending.covered_until(today), Some(day("2026-03-20")));
    assert_eq!(
        through(&ending),
        [
            ("2026-01-31".into(), EventKind::Charge),
            ("2026-02-28".into(), EventKind::Charge),
            ("2026-03-20".into(), EventKind::Ends)
        ]
    );

    // Each kind counts only its own entries. The others stay in the file.
    let mut mixed = shared("a", "codex", json!([period("per_1", "2026-01-31", 2000)]));
    mixed["topUps"] = json!([entry]);
    let subscription = record(mixed.clone());
    assert_eq!(subscription.first_paid(today), Some(day("2026-01-31")));
    assert!(
        through(&subscription)
            .iter()
            .all(|(_, kind)| *kind == EventKind::Charge)
    );
    mixed["kind"] = json!("topup");
    let ledger = record(mixed);
    assert_eq!(ledger.next_charge(today), None);
    assert_eq!(through(&ledger), [("2026-01-05".into(), EventKind::TopUp)]);
    for record in [&subscription, &ledger] {
        let saved = serde_json::to_value(record).unwrap();
        assert_eq!(saved["topUps"][0], entry);
        assert_eq!(saved["periods"][0]["startDate"], "2026-01-31");
    }

    // A credit of zero means none was given, so the amount paid counts.
    let mut value = top_ups("b", "deepseek", json!([entry]));
    value["balances"] = json!([{"date": "2026-01-15", "amountMinor": 250}]);
    let root = tempfile::tempdir().unwrap();
    let rates = super::super::currency::Settings::open(root.path()).billing_rates();
    let on = |today| {
        record(value.clone())
            .balance(day(today), rates, None)
            .unwrap()
    };
    let reading = on("2026-01-25");
    assert_eq!(
        (reading.share, reading.runs_out),
        (Some(0.5), Some(day("2026-01-25")))
    );
    // A date that has passed says nothing about when the balance runs out.
    assert_eq!(
        (on("2026-01-26").balance, on("2026-01-26").runs_out),
        (250, None)
    );
}

#[test]
fn the_time_a_plan_ran_leaves_out_the_gaps() {
    let one = plan("2026-01-31", json!({}));
    assert_eq!(one.ran(day("2026-02-27")), (0, 27));
    assert_eq!(one.ran(day("2026-03-31")), (2, 59));
    assert_eq!(one.ran(day("2026-01-01")), (0, 0));
    let mut first = period("per_1", "2026-01-01", 2000);
    first["autoRenew"] = json!(false);
    first["endDate"] = json!("2026-02-16");
    let again = period("per_2", "2026-06-01", 2000);
    let two = record(shared("a", "codex", json!([first, again])));
    assert_eq!(two.ran(day("2026-03-01")), (1, 46));
    assert_eq!(two.ran(day("2026-06-16")), (2, 61));
}
