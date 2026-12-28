use super::super::billing_summary::{Frame, Key, Overview};
use super::super::subscriptions::tests::{day, period, record, records, shared, top_ups};
use super::*;
use serde_json::{Value, json};

const TODAY: &str = "2026-02-10";

/// Runs the form's save against these records.
fn key_on(today: NaiveDate) -> Key {
    let root = tempfile::tempdir().unwrap();
    Key {
        revision: 0,
        today,
        frame: Frame {
            day: today,
            rates: currency::Settings::open(root.path()).billing_rates(),
            month: None,
            year: None,
        },
    }
}

fn build(editor: &mut Editor, records: &[Record], accounts: &[Account]) -> Result<Record, String> {
    let key = key_on(day(TODAY));
    let data = Data {
        records,
        accounts,
        overview: &Overview::new(records, &key),
        key: &key,
    };
    let record = editor.record(data);
    record.map_err(|problem| problem.text(Language::English))
}

fn save(editor: &mut Editor) -> Result<Record, String> {
    build(editor, &[], &[])
}

fn plan(changes: Value) -> Record {
    let mut period = period("per_1", "2026-01-31", 2000);
    for (key, value) in changes.as_object().unwrap() {
        period[key] = value.clone();
    }
    record(shared("a", "codex", json!([period])))
}

fn edit(record: &Record) -> Editor {
    Editor::edit(record, Step::Form, day(TODAY))
}

fn dates(record: &Record) -> Vec<(String, Option<String>, bool)> {
    let plans = record.periods.iter();
    plans
        .map(|plan| {
            let end = plan.terms.end_date.map(|end| end.to_string());
            (plan.start_date.to_string(), end, plan.terms.auto_renew)
        })
        .collect()
}

#[test]
fn saving_without_a_change_keeps_every_kind_of_record() {
    let mut first = period("per_1", "2025-01-31", 2000);
    first["autoRenew"] = json!(false);
    let shared = [
        plan(json!({"nextRenewalOverride": "2026-02-20"})),
        plan(json!({"nextRenewalOverride": "2026-02-05"})),
        plan(json!({"autoRenew": false})),
        plan(
            json!({"autoRenew": false, "endDate": "2026-05-01", "nextRenewalOverride": "2026-02-20"}),
        ),
        // A plan that lapsed a while before the next one started.
        record(shared(
            "b",
            "claude",
            json!([first, period("per_2", "2026-01-01", 20_000)]),
        )),
        record(top_ups(
            "c",
            "deepseek",
            json!([{"id": "t1", "date": "2026-01-01", "amountMinor": 500,
                    "creditAmountMinor": 100, "creditCurrency": "CNY"}]),
        )),
    ];
    for record in &shared {
        let saved = save(&mut edit(record)).unwrap();
        let mut expected = record.clone();
        if record.periods.len() > 1 {
            // The end of a finished plan is now written out.
            expected.periods[0].terms.end_date = Some(day("2025-02-28"));
        }
        assert_eq!(saved, expected);
    }
}

#[test]
fn a_move_from_an_older_file_keeps_its_rule_until_it_changes() {
    let mut old = plan(json!({"nextRenewalOverride": "2026-02-20"}));
    old.periods[0].terms.renewal_move = RenewalMove::OneOff;
    old.settle();
    let mut editor = edit(&old);
    assert_eq!(save(&mut editor).unwrap(), old);
    editor.plans[0].date = "2026-02-21".into();
    let moved = save(&mut editor).unwrap();
    assert_eq!(moved.terms.renewal_move, RenewalMove::default());
}

#[test]
fn stopping_waits_for_the_next_charge_and_resuming_takes_it_back() {
    let today = day(TODAY);
    let moved = plan(json!({"nextRenewalOverride": "2026-02-20"}));
    let mut editor = edit(&moved);
    editor.set_renewing(false, today);
    let stopped = save(&mut editor).unwrap();
    assert_eq!(stopped.ends(), Some(day("2026-02-20")));
    assert!(!stopped.terms.auto_renew);
    editor.set_renewing(true, today);
    assert_eq!(save(&mut editor).unwrap(), moved);

    // A charge due today has been paid, so the plan runs to the one after it.
    let mut editor = Editor::edit(&plan(json!({})), Step::Form, day("2026-02-28"));
    editor.set_renewing(false, day("2026-02-28"));
    assert_eq!(editor.plans[0].date, "2026-03-31");
}

#[test]
fn switching_plans_ends_the_old_one_and_removing_the_new_one_undoes_it() {
    let today = day(TODAY);
    let before = plan(json!({"nextRenewalOverride": "2026-02-20"}));
    let mut editor = edit(&before);
    editor.switch(today);
    assert_eq!(save(&mut editor), Err("Enter the amount you pay.".into()));
    editor.plans[1].price = "200".into();
    let switched = save(&mut editor).unwrap();
    assert_eq!(
        dates(&switched),
        [
            ("2026-01-31".into(), Some(TODAY.into()), false),
            (TODAY.into(), None, true),
        ]
    );
    assert_eq!(switched.terms.amount_minor, 20_000);
    editor.remove_plan();
    assert_eq!(save(&mut editor).unwrap(), before);

    // A plan that had already run out keeps the day it did.
    let mut editor = edit(&plan(
        json!({"startDate": "2025-06-01", "autoRenew": false}),
    ));
    editor.switch(today);
    editor.plans[1].price = "5".into();
    let resubscribed = save(&mut editor).unwrap();
    assert_eq!(dates(&resubscribed)[0].1, Some("2025-07-01".into()));

    // Removing a plan saved earlier lets the one before it renew again.
    let mut editor = edit(&switched);
    editor.remove_plan();
    assert_eq!(
        dates(&save(&mut editor).unwrap()),
        [("2026-01-31".into(), None, true)]
    );
}

#[test]
fn an_earlier_plan_slots_in_before_the_first() {
    let mut editor = edit(&plan(json!({})));
    editor.add_earlier(day(TODAY));
    assert_eq!(editor.plans[0].start, "2025-12-31");
    editor.plans[0].price = "10".into();
    let saved = save(&mut editor).unwrap();
    let expected = [
        ("2025-12-31".into(), Some("2026-01-31".into()), false),
        ("2026-01-31".into(), None, true),
    ];
    assert_eq!(dates(&saved), expected);
    assert_eq!(saved.periods[0].id, "per_2");

    // Moved past the other plan, it becomes the one that renews.
    editor.plans[0].start = "2026-02-01".into();
    let saved = save(&mut editor).unwrap();
    let expected = [
        ("2026-01-31".into(), Some("2026-02-01".into()), false),
        ("2026-02-01".into(), None, true),
    ];
    assert_eq!(dates(&saved), expected);
}

#[test]
fn a_form_says_what_is_wrong_with_it() {
    let today = day(TODAY);
    let mut editor = Editor::add(Record::default(), today);
    assert_eq!(editor.step(), Step::Picker);
    assert_eq!(save(&mut editor), Err("Choose a service first.".into()));
    editor.pick(CUSTOM);
    let error = save(&mut editor).unwrap_err();
    assert!(error.contains("service name"));
    editor.pick("codex");
    type Change = fn(&mut Plan);
    let cases: [(Change, &str); 8] = [
        (|_| {}, "Enter the amount you pay."),
        (
            |plan| plan.price = "1.234".into(),
            "Enter the amount you pay.",
        ),
        (
            |plan| {
                plan.price = "9.50".into();
                plan.period.terms.currency = "JPY".into();
            },
            "Enter a whole-number amount for JPY.",
        ),
        (|plan| plan.period.terms.currency = "USD".into(), ""),
        (
            |plan| plan.start = "2026-02-30".into(),
            "Enter the date of the first charge.",
        ),
        (|plan| plan.start = "2026-02-11".into(), FUTURE),
        (
            |plan| {
                plan.start = TODAY.into();
                plan.date = TODAY.into();
            },
            "That date has to fall after the first charge.",
        ),
        (
            |plan| plan.renewing = false,
            "The end date must be after the start date.",
        ),
    ];
    for (change, expected) in cases {
        change(&mut editor.plans[0]);
        let error = save(&mut editor).err().unwrap_or_default();
        assert_eq!(error, expected);
    }
    editor.plans[0].date.clear();
    editor.switch(today);
    editor.plans[1].price = "1".into();
    let error = save(&mut editor).unwrap_err();
    assert_eq!(error, "Two plans can't start on the same day.");
    editor.plans[0].start = "2026-01-01".into();
    editor.plans[0].date = "2026-03-01".into();
    let error = save(&mut editor).unwrap_err();
    assert_eq!(error, "This plan ends after the next plan began.");
}

#[test]
fn a_ledger_takes_what_was_typed_but_not_added() {
    let kind = Kind::TopUp;
    let ledger = Record {
        kind,
        provider: "deepseek".into(),
        ..Record::default()
    };
    let mut editor = Editor::add(ledger, day(TODAY));
    assert_eq!(save(&mut editor), Err("Add at least one top-up.".into()));
    editor.entry.paid = "0".into();
    assert_eq!(save(&mut editor), Err("Enter the amount you pay.".into()));
    editor.entry.paid = "10".into();
    editor.entry.credit = "70.5".into();
    editor.entry.credit_currency = "JPY".into();
    let error = save(&mut editor).unwrap_err();
    assert_eq!(error, "Enter a whole-number amount for JPY.");
    editor.entry.credit_currency = "CNY".into();
    editor.entry.balance = "4".into();
    let saved = save(&mut editor).unwrap();
    let entry = &saved.top_ups[0];
    assert_eq!(
        (entry.amount_minor, entry.credit_amount_minor),
        (1000, Some(7050))
    );
    assert_eq!(entry.credit_currency, "CNY");
    assert_eq!(saved.balances[0].amount_minor, 400);
    // Saving again does not add it twice.
    assert_eq!(save(&mut editor).unwrap(), saved);
    assert!(saved.periods.is_empty() && saved.start_date.is_none());

    // Only a currency without cents rejects them.
    editor.record.terms.currency = "JPY".into();
    editor.record.top_ups[0].amount_minor = 1050;
    let error = save(&mut editor).unwrap_err();
    assert_eq!(error, "Enter a whole-number amount for JPY.");
}

#[test]
fn the_total_of_a_ledger_counts_entries_dated_ahead() {
    let saved = record(top_ups(
        "c",
        "deepseek",
        json!([
            {"id": "t1", "date": "2026-01-01", "amountMinor": 500},
            {"id": "t2", "date": "2026-02-20", "amountMinor": 1250},
        ]),
    ));
    let key = key_on(day(TODAY));
    let records = std::slice::from_ref(&saved);
    let data = Data {
        records,
        accounts: &[],
        overview: &Overview::new(records, &key),
        key: &key,
    };
    let mut editor = edit(&saved);
    let ctx = egui::Context::default();
    let (texts, _) = super::super::usage_rows::tests::frame(&ctx, Vec::new(), |ui| {
        editor.head(ui, data);
    });
    let facts = texts.iter().map(|(text, _)| text.as_str());
    let facts = facts.filter(|text| text.contains("Topped up"));
    assert_eq!(
        facts.collect::<Vec<_>>(),
        ["Since Jan 1, 2026 · Topped up $17.50"]
    );
}

#[test]
fn an_account_holds_one_record_of_each_kind() {
    let account = |key: &str| Account {
        service: "codex".into(),
        binding: Binding {
            account_key: key.into(),
            ..Binding::default()
        },
        ..Account::default()
    };
    let mut held = shared("a", "codex", json!([period("per_1", "2026-01-01", 2000)]));
    held["bindingMode"] = json!("account");
    held["binding"]["accountKey"] = json!("one");
    let records = records(json!([held]));
    let accounts = [account("one"), account("two")];
    let mut editor = Editor::add(Record::default(), day(TODAY));
    editor.pick("codex");
    editor.plans[0].price = "20".into();
    editor.record.binding_mode = Some(BindingMode::Account);
    editor.record.binding = accounts[0].binding.clone();
    let error = build(&mut editor, &records, &accounts).unwrap_err();
    assert!(error.starts_with("This account already has a record."));
    editor.record.binding = accounts[1].binding.clone();
    assert!(build(&mut editor, &records, &accounts).is_ok());
    editor.record.binding = accounts[0].binding.clone();
    editor.record.kind = Kind::TopUp;
    editor.entry.paid = "5".into();
    assert!(build(&mut editor, &records, &accounts).is_ok());
    // An account with nothing but money is topped up, until the kind is chosen by hand.
    let topped_up = Account {
        only_money: true,
        ..account("three")
    };
    let mut editor = Editor::add(Record::default(), day(TODAY));
    assert_eq!(editor.kind_for(&topped_up), Kind::TopUp);
    editor.record.kind = Kind::TopUp;
    assert_eq!(editor.kind_for(&accounts[0]), Kind::Subscription);
    editor.kind = None;
    assert_eq!(editor.kind_for(&accounts[0]), Kind::TopUp);
    assert_eq!(edit(&records[0]).kind_for(&topped_up), Kind::Subscription);
    // The record itself does not stand in its own way.
    assert!(build(&mut edit(&records[0]), &records, &accounts).is_ok());
}

#[test]
fn an_account_is_chosen_by_what_a_person_knows_about_it() {
    let account = |key: &str, plan: &str, shown: Option<&str>| Account {
        service: "codex".into(),
        binding: Binding {
            account_key: key.into(),
            ..Binding::default()
        },
        shown: shown.map(str::to_owned),
        plan: Some(plan.into()),
        ..Account::default()
    };
    let accounts = [
        account("one", "Plus", None),
        account("two", "Pro", None),
        account("three", "Plus", Some("Work")),
        account("4444", "Pro", None),
    ];
    let mut editor = Editor::add(Record::default(), day(TODAY));
    editor.pick("codex");
    editor.choosing_account = true;
    let names = rows::clicked(None, |ui| {
        let named = accounts
            .each_ref()
            .map(|account| account.named(ui, &accounts));
        named.map(|named| named.join(" "))
    });
    let wanted = [
        "Codex Plus detected",
        "Codex Pro detected · Account two",
        "Work Plus detected",
        "Codex Pro detected · Account 4444",
    ];
    assert_eq!(names, wanted);
    let key = key_on(day(TODAY));
    let overview = Overview::new(&[], &key);
    let data = Data {
        records: &[],
        accounts: &accounts,
        overview: &overview,
        key: &key,
    };
    for (name, typed, [chosen, plan]) in [
        ("Work Plus detected", "", ["three", "Plus"]),
        ("Not bound to an account", "Plus", ["", ""]),
        ("Codex Pro detected · Account two", "", ["two", "Pro"]),
        ("Work Plus detected", "Mine", ["three", "Mine"]),
        ("Not bound to an account", "Mine", ["", "Mine"]),
    ] {
        editor.plans[0].period.terms.plan_name = typed.into();
        editor.choosing_account = true;
        rows::clicked(Some(name), |ui| {
            editor.accounts(ui, data);
        });
        // Its name stays on this computer.
        let binding = &editor.record.binding;
        assert_eq!(
            (&*binding.account_key, &*binding.profile_name),
            (chosen, "")
        );
        assert_eq!(editor.plans[0].period.terms.plan_name, plan);
        assert!(!editor.choosing_account);
    }
    editor.plans[0].period.terms.plan_name.clear();
    editor.choosing_account = true;
    rows::clicked(Some("Work Plus detected"), |ui| editor.accounts(ui, data));
    assert_eq!(editor.plans[0].period.terms.plan_name, "Plus");
    editor.pick("claude");
    assert!(editor.plans[0].period.terms.plan_name.is_empty());

    let top_up = Record {
        provider: "codex".into(),
        kind: Kind::TopUp,
        ..Record::default()
    };
    let mut editor = edit(&top_up);
    assert!(editor.plans.is_empty());
    editor.choosing_account = true;
    rows::clicked(Some("Work Plus detected"), |ui| editor.accounts(ui, data));
    assert_eq!(editor.record.binding.account_key, "three");
    assert_eq!(editor.record.kind, Kind::TopUp);
}

#[test]
fn masked_account_choices_keep_distinct_bindings_when_reordered() {
    let account = |key: &str, shown: &str, mark: Option<&str>| Account {
        service: "codex".into(),
        binding: Binding {
            account_key: key.into(),
            ..Binding::default()
        },
        shown: Some(shown.into()),
        mark: mark.map(str::to_owned),
        ..Account::default()
    };
    let first = account("fixture-first", "alex@example.test", Some("#1"));
    let second = account("fixture-second", "ajax@example.test", None);
    let accounts = [first.clone(), second.clone()];
    let masked = |accounts: &[Account]| {
        rows::clicked(None, |ui| {
            super::super::limit_settings::tests::mask(ui.ctx());
            [
                first.named(ui, accounts)[0].clone(),
                second.named(ui, accounts)[0].clone(),
            ]
        })
    };
    let [one, two] = masked(&accounts);
    assert_eq!(one, "a***x@example.test · #1");
    assert!(two.starts_with("a***x@example.test · #"));
    assert_ne!(one, two);

    let reversed = [second.clone(), first.clone()];
    assert_eq!(masked(&reversed), [one, two.clone()]);
    let key = key_on(day(TODAY));
    let overview = Overview::new(&[], &key);
    let data = Data {
        records: &[],
        accounts: &reversed,
        overview: &overview,
        key: &key,
    };
    let mut editor = Editor::add(Record::default(), day(TODAY));
    editor.pick("codex");
    editor.choosing_account = true;
    rows::clicked(Some(&two), |ui| {
        super::super::limit_settings::tests::mask(ui.ctx());
        editor.accounts(ui, data);
    });
    assert!(!editor.choosing_account);
    assert_eq!(editor.record.binding.account_key, "fixture-second");
    assert!(editor.record.binding.profile_name.is_empty());
    assert!(editor.record.binding.account_email.is_empty());
    let choices = services::choices(&[], &accounts);
    let held = services::matched(&editor.record, &choices).unwrap();
    assert_eq!(held.binding.account_key, "fixture-second");
}

#[test]
fn a_date_is_picked_from_a_month_and_clearing_it_means_auto() {
    let today = day(TODAY);
    let saved = plan(json!({"nextRenewalOverride": "2026-02-20"}));
    let mut editor = edit(&saved);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let draw = |editor: &mut Editor, events| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(420.0, 900.0))),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| editor.plans[0].ui(ui, true, today));
        output.textures_delta.clear();
        output.platform_output.accesskit_update.unwrap().nodes
    };
    let act = |nodes: &[(egui::accesskit::NodeId, egui::accesskit::Node)], name: &str, action| {
        let mut named = nodes.iter().filter(|(_, node)| node.label() == Some(name));
        let (target, node) = named.next_back().unwrap_or_else(|| panic!("no {name}"));
        assert!(!node.is_disabled(), "{name}");
        vec![egui::Event::AccessKitActionRequest(
            egui::accesskit::ActionRequest {
                action,
                target_tree: egui::accesskit::TreeId::ROOT,
                target_node: *target,
                data: None,
            },
        )]
    };
    let click = egui::accesskit::Action::Click;
    draw(&mut editor, Vec::new());
    let nodes = draw(&mut editor, Vec::new());
    // The last one belongs to the next charge.
    draw(&mut editor, act(&nodes, "Pick a date", click));
    let nodes = draw(&mut editor, Vec::new());
    let next = Language::English.date(day("2026-02-23"));
    draw(&mut editor, act(&nodes, &next, click));
    assert_eq!(editor.plans[0].date, "2026-02-23");
    let picked = save(&mut editor).unwrap();
    assert_eq!(picked.next_renewal(today), Some(day("2026-02-23")));

    let nodes = draw(&mut editor, Vec::new());
    assert!(!nodes.iter().any(|(_, node)| node.label() == Some(&next)));
    let field = nodes.iter().filter(|(_, node)| {
        node.role() == egui::accesskit::Role::TextInput && node.value() == Some("Feb 23, 2026")
    });
    let field = field.map(|(id, _)| *id).next().unwrap();
    let focus = egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::Focus,
        target_tree: egui::accesskit::TreeId::ROOT,
        target_node: field,
        data: None,
    };
    draw(
        &mut editor,
        vec![egui::Event::AccessKitActionRequest(focus)],
    );
    let key = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    draw(
        &mut editor,
        vec![
            key(egui::Key::A, egui::Modifiers::COMMAND),
            key(egui::Key::Backspace, egui::Modifiers::NONE),
        ],
    );
    let plan = &editor.plans[0];
    assert_eq!(
        (plan.date.as_str(), plan.dated, plan.moved),
        ("", true, None)
    );
    let cleared = save(&mut editor).unwrap();
    assert_eq!(cleared.periods[0].terms.next_renewal_override, None);
    assert_eq!(cleared.next_renewal(today), Some(day("2026-02-28")));
}

#[test]
fn a_typed_date_follows_the_language() {
    for language in crate::desktop_locale::Language::CHOICES {
        let format = language.typed_date();
        let written = day("2026-02-03").format(format).to_string();
        assert_eq!(typed_day(&written, format), Some(day("2026-02-03")));
    }
    assert_eq!(typed_day("2/3/2026", "%m/%d/%Y"), Some(day("2026-02-03")));
    assert_eq!(
        typed_day("2026. 2. 3", "%Y. %m. %d."),
        Some(day("2026-02-03"))
    );
    for text in ["2/3/26", "2/30/2026", "2026-02-03", ""] {
        assert_eq!(typed_day(text, "%m/%d/%Y"), None, "{text}");
    }
}
