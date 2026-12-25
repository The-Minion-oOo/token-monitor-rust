use super::super::billing_summary::{Cost, Frame, Overview, ServiceCosts};
use super::super::subscriptions::tests::{day, period, records, shared, top_ups};
use super::super::usage_rows::tests::{frame, galleys};
use super::*;
use eframe::egui::{Context, Event, PointerButton, Pos2, RawInput};
use serde_json::{Value, json};

const TODAY: &str = "2026-04-16";

struct Page {
    records: Vec<Record>,
    key: Key,
    overview: Overview,
}

impl Page {
    fn new(shared: Value) -> Self {
        let root = tempfile::tempdir().unwrap();
        let records = records(shared);
        let mut costs = ServiceCosts::from([Cost::default(); services::SERVICES.len()]);
        costs[services::index("codex").unwrap()].usd = 100.0;
        let key = Key {
            revision: 0,
            today: day(TODAY),
            frame: Frame {
                day: day(TODAY),
                rates: currency::Settings::open(root.path()).billing_rates(),
                month: Some(costs),
                year: None,
            },
        };
        Self {
            overview: Overview::new(&records, &key),
            records,
            key,
        }
    }

    fn data(&self) -> Data<'_> {
        Data {
            records: &self.records,
            accounts: &[],
            overview: &self.overview,
            key: &self.key,
        }
    }

    fn hero(&self, scope: Scope) -> Vec<String> {
        let (texts, _) = frame(&Context::default(), Vec::new(), |ui| {
            hero(ui, self.data(), scope);
        });
        texts.into_iter().map(|(text, _)| text).collect()
    }
}

fn plan(id: &str, provider: &str, start: &str, end: Option<&str>) -> Value {
    let mut plan = period("per_1", start, 2_000);
    if let Some(end) = end {
        plan["endDate"] = json!(end);
    }
    shared(id, provider, json!([plan]))
}

/// Three services in use, one with an ended record, and one that has ended.
fn sample() -> Page {
    let credit = json!([{"id": "t", "date": "2026-04-02", "amountMinor": 500}]);
    Page::new(json!([
        plan("a", "codex", "2025-12-20", None),
        plan("b", "codex", "2026-01-20", None),
        plan("c", "codex", "2025-01-10", Some("2025-03-10")),
        plan("d", "claude", "2026-04-18", None),
        top_ups("e", "deepseek", credit),
        plan("f", "cursor", "2025-01-10", Some("2025-02-10")),
    ]))
}

fn assert_shown(shown: &[String], wanted: &[&str]) {
    for wanted in wanted {
        assert!(
            shown.iter().any(|text| text == wanted),
            "{wanted}: {shown:?}"
        );
    }
}

#[test]
fn the_total_answers_the_chosen_range() {
    let page = sample();
    let month = page.hero(Scope::Month);
    let notes = "≈ $540 / yr · 2 subscriptions · 1 top-ups";
    assert_shown(
        &month,
        &["MONTHLY SPEND", "April 2026", "$45", "/ mo", notes],
    );

    // December's payment was made last year.
    let year = page.hero(Scope::Year);
    let notes = "2026 so far, top-ups included · 7 payments";
    assert_shown(&year, &["PAID THIS YEAR", "$125", notes]);
    assert!(!year.iter().any(|text| text == "/ mo"), "{year:?}");

    let all = page.hero(Scope::All);
    let notes = "since January 2025 · 11 payments";
    assert_shown(&all, &["PAID TO DATE", "$205", notes]);
}

#[test]
fn a_record_opens_from_its_card_and_the_ended_ones_unfold() {
    let page = sample();
    let ctx = Context::default();
    let mut view = View::default();
    let mut press = None;
    let mut draw = |events: Vec<Event>| {
        let mut input = RawInput {
            events,
            ..Default::default()
        };
        input.time = None;
        let (texts, _) = galleys(&ctx, input, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                // Everything is drawn, however low the window is.
                ui.set_clip_rect(Rect::EVERYTHING);
                press = super::page(ui, page.data(), &mut view).or(press.take());
            });
        });
        let texts = texts.into_iter();
        let texts = texts.map(|(galley, place)| (galley.text().to_owned(), place));
        (texts.collect::<Vec<_>>(), press.take())
    };
    let (shown, _) = draw(Vec::new());
    let words: Vec<_> = shown.iter().map(|(text, _)| text.clone()).collect();
    assert_shown(
        &words,
        &[
            "Usage at API prices",
            "$100",
            "2.5×",
            "Upcoming renewals",
            "Services",
            "3 services · 6 records",
            "3 accounts · 2.5× value · $180 to date",
            "Monthly spend history",
            "12M",
        ],
    );
    // One fold for the ended record of a service, one for the ended service.
    let ended = words.iter().filter(|text| *text == "1 ended").count();
    assert_eq!(ended, 2, "{words:?}");
    assert!(!words.iter().any(|text| text == "Cursor"), "{words:?}");

    let click = |at: Pos2| {
        [true, false].map(|pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        })
    };
    let mut view = View::default();
    let mut tap = |wanted: &str| {
        let ctx = Context::default();
        let mut found = None;
        let mut pressed = None;
        for step in 0..4 {
            let events = match (step, found) {
                (1, Some(at)) => vec![Event::PointerMoved(at)],
                (2, Some(at)) => click(at).to_vec(),
                _ => Vec::new(),
            };
            let (texts, _) = frame(&ctx, events, |ui| {
                pressed = service_list(ui, page.data(), &mut view).or(pressed.take());
            });
            let place = texts.iter().find(|(text, _)| text == wanted);
            found = place.map(|(_, place)| place.center());
        }
        pressed
    };
    assert_eq!(tap("Top-ups"), Some(Press::Open(4)));
    assert_eq!(tap("1 ended"), None);
    assert!(view.unfolded.contains("codex"));
}

#[test]
fn an_empty_page_offers_the_first_record() {
    let page = Page::new(json!([]));
    assert_shown(&page.hero(Scope::Month), &["$0"]);
    let mut view = View::default();
    let (texts, _) = frame(&Context::default(), Vec::new(), |ui| {
        super::page(ui, page.data(), &mut view);
    });
    let texts: Vec<_> = texts.into_iter().map(|(text, _)| text).collect();
    assert_shown(&texts, &["Track your AI subscriptions", "Add subscription"]);
}
