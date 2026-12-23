use super::super::billing_services::Account;
use super::super::billing_summary::{Frame, Overview, ServiceCosts};
use super::super::collection_settings::tests::frame as draw;
use super::super::subscriptions::Binding;
use super::super::subscriptions::tests::{day, period, records, shared, top_ups};
use super::*;
use crate::desktop_look::rows::drawn;
use serde_json::{Value, json};

struct Page {
    records: Vec<Record>,
    accounts: Vec<Account>,
    key: Key,
    overview: Overview,
}

impl Page {
    fn new(shared: Value, today: &str, month: Option<ServiceCosts>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let records = records(shared);
        let today = day(today);
        let key = Key {
            revision: 0,
            today,
            frame: Frame {
                day: today,
                rates: currency::Settings::open(root.path()).billing_rates(),
                month,
                year: None,
            },
        };
        Self {
            overview: Overview::new(&records, &key),
            accounts: Vec::new(),
            records,
            key,
        }
    }

    fn data(&self) -> Data<'_> {
        Data {
            records: &self.records,
            accounts: &self.accounts,
            overview: &self.overview,
            key: &self.key,
        }
    }

    fn rows(&self) -> Vec<RowText> {
        let mut rows = Vec::new();
        draw(None, |ui| {
            rows.clear();
            for group in &self.overview.groups {
                for member in &group.records {
                    rows.push(row_text(
                        ui,
                        self.data(),
                        group,
                        member.record,
                        member.status,
                    ));
                }
            }
        });
        rows
    }
}

fn plan(id: &str, provider: &str, changes: Value) -> Value {
    let mut period = period("per_1", "2026-01-31", 2000);
    for (key, value) in changes.as_object().unwrap() {
        period[key] = value.clone();
    }
    shared(id, provider, json!([period]))
}

fn costs(service: &str, usd: f64, partial: bool) -> ServiceCosts {
    let mut costs = ServiceCosts::from([Cost::default(); services::SERVICES.len()]);
    costs[services::index(service).unwrap()] = Cost { usd, partial };
    costs
}

#[test]
fn rows_say_where_each_record_stands() {
    let mut named = plan("a", "codex", json!({"planName": "Plus"}));
    named["customAccountName"] = json!("Work");
    named["note"] = json!("Team seat");
    let page = Page::new(
        json!([
            named,
            plan("b", "codex", json!({"autoRenew": false})),
            plan(
                "c",
                "codex",
                json!({"startDate": "2025-01-01", "autoRenew": false})
            ),
            plan(
                "d",
                "codex",
                json!({"startDate": "2026-03-01", "interval": "year"})
            ),
            top_ups(
                "e",
                "codex",
                json!([
                    {"id": "t2", "date": "2026-02-01", "amountMinor": 1050,
                     "creditAmountMinor": null, "creditCurrency": ""},
                    {"id": "t1", "date": "2025-12-01", "amountMinor": 500,
                     "creditAmountMinor": null, "creditCurrency": ""}
                ])
            ),
        ]),
        "2026-02-26",
        None,
    );
    let rows = page.rows();
    let titles: Vec<_> = rows.iter().map(|row| row.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "Work",
            "Top-ups",
            "Unnamed plan",
            "Unnamed plan",
            "Unnamed plan"
        ]
    );
    assert_eq!(rows[0].tags, ["Plus", "Not bound"]);
    assert_eq!(rows[0].detail, "renews February 28, 2026 · Team seat");
    assert_eq!(rows[0].days, Some(2));
    assert_eq!(
        (rows[0].price.as_str(), rows[0].unit.as_str()),
        ("$20", "/ mo")
    );
    assert_eq!(rows[1].detail, "$10.50 this month");
    assert_eq!(rows[1].price, "$15.50");
    assert_eq!(rows[2].detail, "ends February 28, 2026");
    assert_eq!(rows[3].detail, "Starts March 1, 2026");
    assert_eq!(rows[3].unit, "/ yr");
    assert_eq!(rows[4].detail, "Ended February 1, 2025");
}

#[test]
fn a_card_sets_what_it_costs_against_what_its_usage_is_worth() {
    let list = |page: &Page| {
        let mut view = View::default();
        drawn(|ui| {
            list(ui, page.data(), &mut view);
        })
    };
    let shared = || json!([plan("a", "codex", json!({}))]);
    let page = Page::new(shared(), "2026-02-10", Some(costs("codex", 50.0, false)));
    let shown = list(&page);
    assert!(
        shown.contains_key("Pays $20 · usage worth $50"),
        "{shown:?}"
    );
    assert!(shown.contains_key("2.5×"));
    assert!(shown.contains_key("$20 to date"));

    // Missing prices are marked, and a service without any gives no multiple.
    let page = Page::new(shared(), "2026-02-10", Some(costs("codex", 50.0, true)));
    let shown = list(&page);
    assert!(shown.contains_key("Pays $20 · usage worth $50 (partial)"));
    assert!(shown.contains_key("≥2.5×"));
    let page = Page::new(shared(), "2026-02-10", Some(costs("codex", 0.0, true)));
    let shown = list(&page);
    assert!(
        shown
            .keys()
            .any(|text| text.starts_with("Pays $20 · usage: "))
    );
    assert!(!shown.keys().any(|text| text.ends_with('×')));
    let page = Page::new(shared(), "2026-02-10", None);
    assert!(!list(&page).keys().any(|text| text.starts_with("Pays")));
}

#[test]
fn filters_count_services_and_give_way_when_they_empty() {
    let ended = json!({"startDate": "2025-01-01", "autoRenew": false});
    let shared = json!([
        plan("a", "codex", json!({})),
        plan("b", "codex", ended.clone()),
        plan("c", "claude", ended),
        plan("d", "kimi", json!({"amountMinor": 500})),
    ]);
    let page = Page::new(shared, "2026-02-10", None);
    let keys = |filter, sort: Sort| {
        let order = sort.order(&page.overview, filter, &page.records);
        let groups = &page.overview.groups;
        order
            .into_iter()
            .map(|index| groups[index].key.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(keys(Filter::All, Sort::Cost), ["codex", "kimi"]);
    assert_eq!(keys(Filter::Ended, Sort::Name), ["claude", "codex"]);
    assert_eq!(keys(Filter::Unbound, Sort::Cost).len(), 3);
    assert_eq!(keys(Filter::TopUps, Sort::Cost), [""; 0]);

    let mut view = View::filtered(Filter::TopUps);
    let shown = drawn(|ui| {
        list(ui, page.data(), &mut view);
    });
    assert_eq!(view.filter, Filter::All);
    assert!(shown.contains_key("Active 2") && shown.contains_key("Ended 2"));
    assert!(!shown.keys().any(|text| text.starts_with("Top-ups")));
    assert!(shown.contains_key("⏵ 1 ended"));
    assert!(shown.contains_key("2 services · 4 records"));
    draw(Some("⏵ 1 ended"), |ui| list(ui, page.data(), &mut view));
    assert!(view.unfolded.contains("codex"));
}

#[test]
fn accounts_of_one_service_are_told_apart() {
    let bound = |id: &str, key: &str, name: &str| {
        let mut value = plan(id, "codex", json!({}));
        value["bindingMode"] = json!("account");
        value["binding"] = json!({"profileName": name, "accountKey": key, "accountEmail": ""});
        value
    };
    let shared = json!([
        bound("a", "sha256:1234567890", ""),
        bound("b", "sha256:bbbb", "Work"),
        bound("c", "sha256:cccc", "Gone"),
    ]);
    let mut page = Page::new(shared, "2026-02-10", None);
    let account = |key: &str| Account {
        service: "codex".into(),
        binding: Binding {
            account_key: key.into(),
            ..Binding::default()
        },
    };
    page.accounts = vec![account("sha256:1234567890"), account("sha256:bbbb")];
    let ctx = egui::Context::default();
    let name = |index| payment_name(&ctx, index, page.data());
    assert_eq!(name(0), ("Account 12345678".into(), Some("Codex".into())));
    assert_eq!(name(1), ("Work".into(), Some("Codex".into())));
    let mut view = View::default();
    let shown = drawn(|ui| {
        list(ui, page.data(), &mut view);
    });
    assert!(shown.contains_key("Account not found · needs re-linking"));
    assert!(shown.contains_key("3 accounts · $60 to date"), "{shown:?}");
}

#[test]
fn an_empty_list_invites_the_first_subscription() {
    let page = Page::new(json!([]), "2026-02-10", None);
    let mut view = View::default();
    let press = draw(Some("Add subscription"), |ui| {
        list(ui, page.data(), &mut view)
    });
    assert_eq!(press, Some(Press::Add));
}
