use super::*;
use crate::desktop_look::rows::clicked as draw;
use crate::hub::{Hub, HubSettings};
use crate::hub_client::{Connection, Endpoint, Status};
use crate::windows::currency;
use crate::windows::subscriptions::tests::{period, record, shared as service};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::fs;
use std::path::Path;

type Answer = Result<wire::Document, Refused>;

fn plan(id: &str, amount: u64) -> Value {
    let mut value = service(id, "codex", json!([period("per_1", "2026-01-01", amount)]));
    value["updatedAt"] = "2026-01-01T00:00:00.000Z".into();
    value
}

fn list(updated_at: &str, records: &[Value]) -> wire::Document {
    wire::Document {
        updated_at: updated_at.into(),
        subscriptions: wire::normalize(records).unwrap(),
        ..wire::Document::default()
    }
}

fn save_local(directory: &Path, records: &[Value]) {
    let mut document = json!({"version": 2, "updatedAt": "", "subscriptions": records});
    // These Hubs were asked about before.
    document["shares"] = json!({"a": true, "b": true, "desktop": true, "remote": true});
    fs::write(directory.join("billing.json"), document.to_string()).unwrap();
}

fn link(hub: &str, version: &str) -> Option<Link> {
    Some(Link {
        hub: hub.into(),
        version: Some(version.into()),
        online: true,
        epoch: 1,
    })
}

/// Syncs until nothing is left to do. The Hub answers each request in turn.
fn talk(billing: &mut Billing, hub: &str, version: &str, answers: &[Answer]) -> Vec<Vec<Value>> {
    let (sent, next) = (RefCell::new(Vec::new()), Cell::new(0));
    for _ in 0..answers.len() * 2 + 2 {
        billing.sync(link(hub, version), &Context::default(), |exchange| {
            let answer = answers[next.replace(next.get() + 1)].clone();
            sent.borrow_mut()
                .extend(exchange.edit.map(|(list, _)| list));
            exchange.answer.send(answer).unwrap();
            true
        });
    }
    assert_eq!(next.get(), answers.len(), "requests");
    sent.into_inner()
}

fn ids(records: &[Record]) -> Vec<&str> {
    records.iter().map(|record| record.id.as_str()).collect()
}

fn local(records: &[Value]) -> (tempfile::TempDir, Billing) {
    let root = tempfile::tempdir().unwrap();
    save_local(root.path(), records);
    let billing = Billing::open(root.path());
    (root, billing)
}

#[test]
fn a_hub_gets_and_gives_the_list_only_after_a_yes() {
    let (root, mut billing) = local(&[plan("mine", 100)]);
    let ctx = Context::default();
    let silent = |billing: &mut Billing, hub: Option<Link>| {
        billing.sync(hub, &ctx, |_| panic!("nobody agreed"));
        assert_eq!(ids(billing.records())[0], "mine");
    };
    let theirs = || Ok(list("v1", &[plan("theirs", 1)]));
    silent(&mut billing, link("new", "v1"));
    assert_eq!(billing.unshared.as_deref(), Some("new"));
    // Until then, the list is changed here as without a Hub.
    let added = billing.put(None, record(plan("later", 1)), false);
    assert_eq!(added, Ok(Saved::Done));

    // A no is remembered for this Hub, and can be changed.
    draw(Some(KEEP), |ui| billing.banner(ui));
    for billing in [&mut billing, &mut Billing::open(root.path())] {
        silent(billing, link("new", "v1"));
        assert_eq!(billing.may_share("new"), Some(false));
        assert_eq!(billing.may_share("newer"), None);
    }
    draw(Some(SHARE), |ui| billing.banner(ui));
    talk(&mut billing, "new", "v1", &[theirs()]);
    assert_eq!(ids(billing.records()), ["theirs"]);
    assert_eq!(ids(billing.set_aside()), ["mine", "later"]);
    assert_eq!(billing.unshared, None);

    // A list that a Hub shared before there was a question stays shared, also after a change here.
    let (root, mut billing) = local(&[plan("mine", 100)]);
    let mut document = json!({"version": 2, "updatedAt": "v1", "hub": "old"});
    document["subscriptions"] = json!([plan("mine", 100)]);
    fs::write(root.path().join("billing.json"), document.to_string()).unwrap();
    billing.reload();
    billing.sync(None, &ctx, |_| false);
    billing.put(None, record(plan("later", 1)), false).unwrap();
    assert!(billing.document.hub.is_empty());
    talk(&mut Billing::open(root.path()), "old", "v1", &[theirs()]);

    // It also does after the list of another Hub has replaced it.
    fs::write(root.path().join("billing.json"), document.to_string()).unwrap();
    let mut billing = Billing::open(root.path());
    billing.sync(link("new", "v1"), &ctx, |_| panic!("nobody agreed"));
    billing.decide(true).unwrap();
    talk(&mut billing, "new", "v1", &[theirs()]);
    billing.discard().unwrap();
    for billing in [&billing, &Billing::open(root.path())] {
        assert_eq!(billing.document.hub, "new");
        assert_eq!(billing.may_share("old"), Some(true));
    }
}

#[test]
fn a_list_that_cannot_be_read_is_asked_for_less_and_less_often() {
    let (_root, mut billing) = local(&[]);
    let asks = |billing: &mut Billing, epoch, waited: u64| {
        if let Some((_, at)) = &mut billing.shared.asked {
            *at -= Duration::from_secs(waited);
        }
        let asked = Cell::new(false);
        for _ in 0..2 {
            let link = link("a", "v1").map(|link| Link { epoch, ..link });
            billing.sync(link, &Context::default(), |exchange| {
                asked.set(true);
                let _ = exchange.answer.send(Err(Refused::Unreachable));
                true
            });
        }
        asked.get()
    };
    assert!(asks(&mut billing, 1, 0));
    assert!(!asks(&mut billing, 1, 55) && asks(&mut billing, 1, 10));
    assert!(!asks(&mut billing, 1, 70) && asks(&mut billing, 1, 60));
    for _ in 0..9 {
        asks(&mut billing, 1, 7_200);
    }
    assert!(!asks(&mut billing, 1, 3_500) && asks(&mut billing, 1, 200));
    // A new connection can be a Hub that works again.
    assert!(asks(&mut billing, 2, 0));
    assert!(asks(&mut billing, 2, 65));
}

#[test]
fn the_first_hub_gets_the_records_made_here() {
    let (root, mut billing) = local(&[plan("mine", 100)]);
    let answers = [Ok(list("", &[])), Ok(list("v1", &[plan("mine", 100)]))];
    let sent = talk(&mut billing, "a", "", &answers);
    assert_eq!(sent, [list("", &[plan("mine", 100)]).subscriptions]);
    assert_eq!(ids(billing.records()), ["mine"]);
    assert!(billing.set_aside().is_empty());
    assert_eq!(billing.document.hub, "a");

    // Another Hub never gets a list that belongs to this one, or shows it as its own.
    let mut other = Billing::open(root.path());
    other.sync(link("b", ""), &Context::default(), |_| true);
    assert!(other.records().is_empty() && other.set_aside().is_empty());
    let mut other = Billing::open(root.path());
    let sent = talk(&mut other, "b", "", &[Ok(list("", &[]))]);
    assert!(sent.is_empty() && other.records().is_empty());
    assert_eq!(ids(other.set_aside()), ["mine"]);
}

#[test]
fn a_list_of_another_hub_is_set_aside_before_a_new_one_replaces_it() {
    let start = || {
        let (root, mut billing) = local(&[]);
        let theirs = list("v1", &[plan("one", 1), plan("both", 2)]);
        talk(&mut billing, "a", "v1", &[Ok(theirs)]);
        (root, billing)
    };
    let other = [plan("other", 3), plan("both", 2)];
    let (root, mut billing) = start();
    talk(&mut billing, "b", "v7", &[Ok(list("v7", &other))]);
    for billing in [&mut billing, &mut Billing::open(root.path())] {
        billing.sync(link("b", "v7"), &Context::default(), |_| true);
        assert_eq!(ids(billing.records()), ["other", "both"]);
        assert_eq!(ids(billing.set_aside()), ["one"]);
    }
    // Also when the first thing that reaches the new Hub is a record from here.
    let (_root, mut billing) = start();
    billing.sync(link("b", ""), &Context::default(), |_| false);
    billing.put(None, record(plan("new", 1)), false).unwrap();
    let stored = Ok(list("v1", &[plan("new", 1)]));
    talk(&mut billing, "b", "", &[stored]);
    assert_eq!(ids(billing.records()), ["new"]);
    assert_eq!(ids(billing.set_aside()), ["one", "both"]);
}

#[test]
fn records_that_a_hub_does_not_have_are_set_aside_in_the_same_file() {
    // Another device wrote its list first, or while this one sent its own.
    let theirs = list("v1", &[plan("theirs", 200), plan("changed", 99)]);
    let race = Err(Refused::Stale(Some(theirs.clone())));
    for (version, answers) in [
        ("v1", vec![Ok(theirs.clone())]),
        ("", vec![Ok(list("", &[])), race]),
    ] {
        let (root, mut billing) = local(&[plan("mine", 100), plan("changed", 100)]);
        talk(&mut billing, "a", version, &answers);
        for billing in [&mut billing, &mut Billing::open(root.path())] {
            billing.sync(link("a", "v1"), &Context::default(), |_| true);
            assert_eq!(ids(billing.records()), ["theirs", "changed"]);
            assert_eq!(ids(billing.set_aside()), ["mine", "changed"]);
        }
        // They wait for this Hub only, and stay when there is none.
        billing.sync(link("b", ""), &Context::default(), |_| true);
        assert!(billing.set_aside().is_empty());
        billing.sync(None, &Context::default(), |_| true);
        assert!(billing.set_aside().is_empty());
        assert_eq!(billing.document.set_aside[0].records.len(), 2);
    }
    // A list that was cleared on purpose is not filled again.
    let (_root, mut billing) = local(&[plan("mine", 100)]);
    let sent = talk(&mut billing, "a", "cleared", &[Ok(list("cleared", &[]))]);
    assert!(sent.is_empty() && billing.records().is_empty());
    assert_eq!(ids(billing.set_aside()), ["mine"]);
}

#[test]
fn records_set_aside_for_two_hubs_are_both_kept() {
    let (root, mut billing) = local(&[plan("mine", 100)]);
    talk(&mut billing, "a", "v1", &[Ok(list("v1", &[plan("a", 1)]))]);
    // An edit without a Hub makes the list this computer's own again.
    billing.sync(None, &Context::default(), |_| false);
    let added = record(plan("later", 300));
    assert_eq!(billing.put(None, added, false), Ok(Saved::Done));
    assert_eq!(billing.document.hub, "");
    talk(&mut billing, "b", "v2", &[Ok(list("v2", &[plan("b", 2)]))]);
    assert_eq!(ids(billing.records()), ["b"]);
    assert_eq!(ids(billing.set_aside()), ["a", "later"]);
    let mut again = Billing::open(root.path());
    again.sync(link("a", "v1"), &Context::default(), |_| true);
    assert_eq!(ids(again.set_aside()), ["mine"]);
}

#[test]
fn an_answer_that_confirms_nothing_changes_nothing() {
    let refused = [
        Refused::Unreachable,
        Refused::Unconfirmed,
        Refused::Rejected,
        Refused::Outdated,
        Refused::Stale(None),
    ];
    for refused in refused {
        let (root, mut billing) = local(&[plan("mine", 100)]);
        let file = || fs::read(root.path().join("billing.json")).unwrap();
        let before = file();
        talk(&mut billing, "a", "", &[Err(refused.clone())]);
        talk(
            &mut Billing::open(root.path()),
            "a",
            "",
            &[Ok(list("", &[])), Err(refused)],
        );
        assert_eq!(ids(billing.records()), ["mine"]);
        assert_eq!(file(), before);
    }
    // A Hub that lost its list doesn't erase the last copy of it.
    let (root, mut billing) = local(&[]);
    talk(
        &mut billing,
        "a",
        "v1",
        &[Ok(list("v1", &[plan("theirs", 1)]))],
    );
    talk(&mut billing, "a", "", &[Ok(list("", &[]))]);
    for billing in [&mut billing, &mut Billing::open(root.path())] {
        billing.sync(link("a", ""), &Context::default(), |_| true);
        assert!(billing.records().is_empty());
        assert_eq!(ids(billing.set_aside()), ["theirs"]);
    }
    // Another device starts a new list, and later the earlier one is back.
    let mut billing = Billing::open(root.path());
    let new = Ok(list("v2", &[plan("new", 1)]));
    talk(&mut billing, "a", "v2", &[new]);
    assert_eq!(ids(billing.set_aside()), ["theirs"]);
    let back = Ok(list("v1", &[plan("theirs", 1)]));
    talk(&mut billing, "a", "v1", &[back]);
    assert_eq!(ids(billing.records()), ["theirs"]);
    assert!(billing.set_aside().is_empty());
}

#[test]
fn a_change_is_kept_in_the_editor_until_the_hub_has_it() {
    let (_root, mut billing) = local(&[]);
    talk(
        &mut billing,
        "a",
        "v1",
        &[Ok(list("v1", &[plan("one", 100)]))],
    );
    let ctx = Context::default();
    let press = |billing: &mut Billing, amount| {
        let shown = billing.records()[0].clone();
        billing.editor = Some(Editor::edit(&shown, Step::Form, billing.today()));
        billing.owner = Some(ViewportId::ROOT);
        let record = Box::new(record(plan("one", amount)));
        let outcome = Outcome::Save {
            record,
            restyled: false,
        };
        billing.finish(&ctx, Some(outcome));
        assert!(billing.saving() && billing.editor.as_ref().unwrap().busy);
    };
    let error = |billing: &Billing| {
        let editor = billing.editor.as_ref().unwrap();
        assert!(!editor.busy);
        editor.error.as_ref().unwrap().text(Language::English)
    };
    for (refused, message) in [
        (Refused::Unreachable, UNREACHABLE),
        (Refused::Unconfirmed, UNREACHABLE),
        (Refused::Rejected, REJECTED),
        (Refused::Outdated, OUTDATED),
        (Refused::Stale(None), STALE),
    ] {
        press(&mut billing, 200);
        talk(&mut billing, "a", "v1", &[Err(refused)]);
        assert_eq!(error(&billing), message);
        assert_eq!(billing.records()[0].terms.amount_minor, 100);
    }
    // The winner of a conflict is shown at once.
    press(&mut billing, 200);
    let winner = list("v2", &[plan("one", 150), plan("two", 1)]);
    talk(
        &mut billing,
        "a",
        "v2",
        &[Err(Refused::Stale(Some(winner)))],
    );
    assert_eq!(error(&billing), STALE);
    assert_eq!(ids(billing.records()), ["one", "two"]);

    press(&mut billing, 200);
    talk(
        &mut billing,
        "a",
        "v3",
        &[Ok(list("v3", &[plan("one", 200)]))],
    );
    assert!(billing.editor.is_none() && billing.message.is_none() && !billing.saving());
    assert_eq!(billing.records()[0].terms.amount_minor, 200);

    // Choosing another Hub ends the wait, and nothing goes to the wrong one.
    press(&mut billing, 300);
    let sent = talk(&mut billing, "b", "", &[Ok(list("", &[]))]);
    assert!(sent.is_empty());
    assert_eq!(error(&billing), HUB_CHANGED);

    // Without the Hub, a change would fork the list.
    let offline = Link {
        online: false,
        ..link("b", "").unwrap()
    };
    billing.sync(Some(offline), &ctx, |_| unreachable!());
    let added = record(plan("new", 1));
    assert_eq!(billing.put(None, added, false), Err(UNREACHABLE));
}

#[test]
fn records_that_were_not_compared_yet_survive_a_conflict() {
    let (_root, mut billing) = local(&[plan("mine", 100)]);
    talk(&mut billing, "a", "v1", &[Err(Refused::Unreachable)]);
    billing.put(None, record(plan("new", 1)), false).unwrap();
    let winner = list("v1", &[plan("theirs", 200)]);
    talk(
        &mut billing,
        "a",
        "v1",
        &[Err(Refused::Stale(Some(winner)))],
    );
    assert_eq!(ids(billing.records()), ["theirs"]);
    assert_eq!(ids(billing.set_aside()), ["mine"]);
}

#[test]
fn records_set_aside_join_the_list_or_are_discarded() {
    let start = || {
        let (root, mut billing) = local(&[plan("mine", 100)]);
        talk(
            &mut billing,
            "a",
            "v1",
            &[Ok(list("v1", &[plan("theirs", 1)]))],
        );
        (root, billing)
    };
    let (_root, mut billing) = start();
    billing.adopt().unwrap();
    let both = [plan("theirs", 1), plan("mine", 100)];
    let sent = talk(&mut billing, "a", "v2", &[Ok(list("v2", &both))]);
    assert_eq!(sent, [list("", &both).subscriptions]);
    assert_eq!(ids(billing.records()), ["theirs", "mine"]);
    assert!(billing.document.set_aside.is_empty());

    // The Hub stored something else, so they stay.
    let (root, mut billing) = start();
    billing.adopt().unwrap();
    talk(
        &mut billing,
        "a",
        "v2",
        &[Ok(list("v2", &[plan("mine", 7)]))],
    );
    assert_eq!(billing.message, Some(STALE));
    assert_eq!(ids(billing.set_aside()), ["mine"]);

    billing.discard().unwrap();
    assert!(billing.set_aside().is_empty());
    assert!(Billing::open(root.path()).document.set_aside.is_empty());
}

#[test]
fn what_a_hub_does_not_store_stays_on_this_computer() {
    let mut ledger = json!({"id":"top","provider":"kimi","kind":"topup","currency":"USD",
        "updatedAt":"2026-01-01T00:00:00.000Z",
        "topUps":[{"id":"1","date":"2026-01-01","amountMinor":500}]});
    ledger["balances"] = json!([{"date":"2026-01-02","amountMinor":300}]);
    let (_root, mut billing) = local(&[ledger.clone()]);
    let stored = Ok(list("v1", &[ledger.clone()]));
    let sent = talk(&mut billing, "a", "", &[Ok(list("", &[])), stored]);
    assert!(!sent[0][0].to_string().contains("balances"));
    assert!(billing.set_aside().is_empty());
    assert_eq!(billing.records()[0].balances.len(), 1);

    let shown = billing.records()[0].clone();
    let mut edited = shown.clone();
    edited
        .balances
        .push(serde_json::from_value(json!({"date":"2026-01-03","amountMinor":200})).unwrap());
    billing.put(Some(&shown), edited, false).unwrap();
    talk(
        &mut billing,
        "a",
        "v2",
        &[Ok(list("v2", &[ledger.clone()]))],
    );
    assert_eq!(billing.records()[0].balances.len(), 2);
    // A change on another device leaves them alone too.
    ledger["note"] = "Theirs".into();
    talk(&mut billing, "a", "v3", &[Ok(list("v3", &[ledger]))]);
    assert_eq!(billing.records()[0].note, "Theirs");
    assert_eq!(billing.records()[0].balances.len(), 2);
}

#[test]
fn a_file_that_cannot_be_read_is_never_replaced_by_a_hub() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("billing.json");
    fs::write(&path, "damaged").unwrap();
    let mut billing = Billing::open(root.path());
    talk(&mut billing, "a", "v1", &[]);
    assert_eq!(fs::read_to_string(&path).unwrap(), "damaged");
    // Damaged while the Hub answers.
    save_local(root.path(), &[plan("mine", 1)]);
    let mut billing = Billing::open(root.path());
    let answer = RefCell::new(None);
    billing.sync(link("a", "v1"), &Context::default(), |exchange| {
        *answer.borrow_mut() = Some(exchange.answer);
        true
    });
    fs::write(&path, "damaged").unwrap();
    let theirs = list("v1", &[plan("theirs", 1)]);
    answer.take().unwrap().send(Ok(theirs)).unwrap();
    billing.sync(link("a", "v1"), &Context::default(), |_| unreachable!());
    assert_eq!(billing.problem, Some(DAMAGED));
    assert_eq!(fs::read_to_string(&path).unwrap(), "damaged");
}

#[test]
fn a_hub_accepts_every_currency_a_record_can_be_entered_in() {
    let codes: Vec<_> = currency::codes().collect();
    assert_eq!(codes, wire::CURRENCIES);
}

#[test]
fn two_computers_share_their_list_through_a_running_hub() {
    let settings = HubSettings::new("127.0.0.1:0", "test-secret".into()).unwrap();
    let hub = Hub::start(settings).unwrap();
    let endpoint = Endpoint::new(&format!("http://{}", hub.address), "test-secret").unwrap();
    // A Hub without any usage has no stream yet.
    let day = Local::now().date_naive();
    let usage = crate::usage::Snapshot {
        day,
        total: 0,
        tools: Default::default(),
        sessions: Vec::new(),
    };
    hub.publish_and_wait(&usage, Utc::now(), false);
    let mut connection = Connection::start(endpoint, || {}).unwrap();
    let (_first, mut hosting) = local(&[plan("desk", 100)]);
    let (_second, mut client) = local(&[plan("laptop", 200)]);
    let ctx = Context::default();
    let mut until =
        |done: &dyn Fn(&Billing, &Billing) -> bool, hosting: &mut Billing, client: &mut Billing| {
            let end = Instant::now() + Duration::from_secs(10);
            while !done(hosting, client) {
                assert!(Instant::now() < end, "timed out");
                let link = Link::hosted(hub.subscriptions_version());
                hosting.sync(Some(link), &ctx, |exchange| {
                    hub.exchange_subscriptions(exchange, || {});
                    true
                });
                if hosting.document.hub.is_empty() {
                    continue;
                }
                let state = connection.state();
                let snapshot = state.snapshot.as_ref();
                let link = Link {
                    hub: "remote".into(),
                    version: snapshot.and_then(|snapshot| snapshot.subscriptions_version.clone()),
                    online: state.status == Status::Connected,
                    epoch: snapshot.map_or(0, |snapshot| snapshot.connection_epoch),
                };
                let send = |exchange| connection.exchange_subscriptions(exchange);
                client.sync(Some(link), &ctx, send);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
    until(
        &|_, client| !client.set_aside().is_empty(),
        &mut hosting,
        &mut client,
    );
    assert_eq!(ids(client.records()), ["desk"]);
    assert_eq!(ids(client.set_aside()), ["laptop"]);
    client.adopt().unwrap();
    until(
        &|hosting, _| hosting.records().len() == 2,
        &mut hosting,
        &mut client,
    );
    assert_eq!(ids(hosting.records()), ["desk", "laptop"]);

    let shown = hosting.records()[0].clone();
    hosting.delete(&shown).unwrap();
    until(
        &|_, client| ids(client.records()) == ["laptop"],
        &mut hosting,
        &mut client,
    );
    assert!(client.set_aside().is_empty() && client.message.is_none());
}

#[test]
fn a_typed_account_name_never_reaches_the_hub() {
    let bound = |id: &str, provider: &str, name: &str| {
        let mut value = plan(id, 100);
        value["provider"] = provider.into();
        value["bindingMode"] = json!("account");
        value["binding"] = json!({"profileName": name, "accountKey": "", "accountEmail": ""});
        value
    };
    let account = |own: &str, name: &str| Account {
        service: "kimi".into(),
        binding: Binding {
            account_key: own.into(),
            ..Binding::default()
        },
        shown: Some(name.into()),
        plan: None,
        own: own.into(),
        ..Account::default()
    };
    let accounts = vec![account("sha256:a", "sk-typed"), account("sha256:b", "Home")];
    let names = |list: &[Value]| -> Vec<_> {
        let part = |value: &Value| value["binding"]["profileName"].as_str().unwrap().to_owned();
        list.iter().map(part).collect()
    };

    // An earlier version put the name in the file. The first list of a Hub is made from it.
    let before = [
        bound("one", "kimi", "sk-typed"),
        bound("two", "kimi", "gone"),
    ];
    let (root, mut billing) = local(&before);
    billing.set_limit_accounts(accounts.clone());
    let found = |billing: &Billing, index: usize| {
        let record = &billing.records()[index];
        let account = crate::windows::billing_services::matched(record, &billing.accounts);
        account.map(|account| account.own.clone())
    };
    assert_eq!(found(&billing, 0).as_deref(), Some("sha256:a"));
    let empty = Ok(wire::Document::default());
    let mut clean = before.clone();
    for (value, key) in clean.iter_mut().zip(["sha256:a", ""]) {
        value["binding"] = json!({"profileName": "", "accountKey": key, "accountEmail": ""});
    }
    let sent = talk(&mut billing, "a", "v1", &[empty, Ok(list("v1", &clean))]);
    assert_eq!(names(&sent[0]), ["", ""]);
    let file = fs::read_to_string(root.path().join("billing.json")).unwrap();
    assert!(!file.contains("sk-typed") && !file.contains("gone"));
    assert!(billing.set_aside().is_empty());
    assert_eq!(found(&billing, 0).as_deref(), Some("sha256:a"));

    // One that is in the Hub's list already leaves it with the next change. What another device
    // named stays, and so does a name of the app itself.
    let shared = [
        bound("one", "kimi", "sk-typed"),
        bound("two", "kimi", "theirs"),
        bound("three", "zai", "Z.ai"),
    ];
    let (_root, mut billing) = local(&[]);
    let mut zai = account("", "Z.ai");
    zai.service = "zai".into();
    zai.binding.profile_name = "Z.ai".into();
    billing.set_limit_accounts([accounts, vec![zai]].concat());
    talk(&mut billing, "b", "v1", &[Ok(list("v1", &shared))]);
    let records = billing.records().to_vec();
    assert_eq!(billing.save(records), Ok(Saved::Sent));
    let sent = talk(&mut billing, "b", "v1", &[Ok(list("v2", &shared))]);
    assert_eq!(names(&sent[0]), ["", "theirs", "Z.ai"]);
    assert_eq!(sent[0][0]["binding"]["accountKey"], "sha256:a");
}

/// A folder that iCloud Drive shows to two Macs.
struct Drive(std::path::PathBuf);

impl crate::icloud_subscriptions::Folder for Drive {
    fn names(&self) -> std::io::Result<Vec<String>> {
        let entries = fs::read_dir(&self.0)?;
        Ok(entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect())
    }

    fn read(&self, name: &str) -> std::io::Result<Vec<u8>> {
        fs::read(self.0.join(name))
    }

    fn write(&self, name: &str, bytes: &[u8]) -> std::io::Result<()> {
        fs::write(self.0.join(name), bytes)
    }
}

#[test]
fn two_macs_share_their_list_through_a_folder() {
    use crate::icloud_subscriptions::{ICLOUD, Subscriptions};

    let folders = [(); 3].map(|()| tempfile::tempdir().unwrap());
    let [drive, one, two] = folders.each_ref().map(|folder| folder.path());
    let drive = Drive(drive.into());
    fs::write(
        one.join("billing.json"),
        json!({"version": 2, "updatedAt": "", "subscriptions": [plan("mine", 100)]}).to_string(),
    )
    .unwrap();
    let mac = |profile: &Path, writer| {
        let mut billing = Billing::open(profile);
        // Sharing has a switch of its own there.
        billing.agree(ICLOUD);
        (billing, RefCell::new(Subscriptions::new(profile, writer)))
    };
    let (mut first, mut second) = (mac(one, "mac-1"), mac(two, "mac-2"));
    let settle = |(billing, app): &mut (Billing, RefCell<Subscriptions>)| {
        for _ in 0..4 {
            let look = app.borrow_mut().look(&drive);
            if !look.lost.is_empty() {
                assert!(billing.keep_lost(ICLOUD, &look.lost));
                app.borrow_mut().kept(&look.lost);
            }
            let mut link = link(ICLOUD, &look.version).unwrap();
            link.online = look.readable;
            billing.sync(Some(link), &Context::default(), |exchange| {
                app.borrow_mut().exchange(&drive, exchange);
                true
            });
        }
    };
    settle(&mut first);
    settle(&mut second);
    assert_eq!(ids(second.0.records()), ["mine"]);

    // An edit and a deletion on the second Mac reach the first one.
    let shown = second.0.records()[0].clone();
    let mut edited = shown.clone();
    edited.note = "Edited".into();
    assert_eq!(second.0.put(Some(&shown), edited, false), Ok(Saved::Sent));
    settle(&mut second);
    settle(&mut first);
    assert_eq!(first.0.records()[0].note, "Edited");
    assert!(first.0.set_aside().is_empty());
    let shown = first.0.records()[0].clone();
    assert_eq!(first.0.delete(&shown), Ok(Saved::Sent));
    settle(&mut first);
    settle(&mut second);
    // Nothing says that the first Mac knew the edit, so the second one asks before it is gone.
    assert!(second.0.records().is_empty());
    assert_eq!(ids(second.0.set_aside()), ["mine"]);
    second.0.discard().unwrap();
    settle(&mut second);
    assert!(second.0.set_aside().is_empty());

    // A record that the list lost waits for a decision, also after a restart.
    let lost = [plan("lost", 200)];
    assert!(first.0.keep_lost(ICLOUD, &lost));
    let mut first = mac(one, "mac-1");
    settle(&mut first);
    assert_eq!(ids(first.0.set_aside()), ["lost"]);
    first.0.adopt().unwrap();
    settle(&mut first);
    settle(&mut second);
    assert_eq!(ids(second.0.records()), ["lost"]);
}
