use super::panel::{Input, LedgerPresentation, Panel};
use super::scoped::{TrendAmount, TrendDay, TrendDays};
use super::*;
use crate::usage::{ModelReport, ModelUsage, Tokens, core_counts};
use crate::windows::dashboard_window::{DeviceMode, RetainedTrends};
use chrono::Days;
use eframe::egui::{Context, Event, FullOutput, Key, Modifiers, PointerButton, Pos2, RawInput};

const SONNET: &str = "claude-sonnet-4-5";
const GPT: &str = "gpt-5.4";

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 20).unwrap()
}

fn usage(tokens: u64, usd: f64, unpriced: u64) -> ModelUsage {
    ModelUsage {
        tokens: Tokens {
            input: tokens,
            ..Tokens::default()
        },
        cost_usd: usd,
        unpriced_tokens: unpriced,
    }
}

/// Every day has both tools. Every third day is partly priced, and every seventh has no usage.
fn local(count: u64, query: Query) -> Frame {
    let mut days = Vec::new();
    let mut models = BTreeMap::new();
    let mut pricing = BTreeMap::new();
    for back in (0..count).rev() {
        let date = today() - Days::new(back);
        if back % 7 == 5 {
            days.push(ChartDay { date, tokens: None });
            continue;
        }
        let (codex, claude) = (1_000 + back * 10, 4_000 - back % 300);
        let codex_usage = usage(codex, 0.25, if back % 3 == 0 { 400 } else { 0 });
        let claude_usage = usage(claude, 1.5, 0);
        days.push(ChartDay {
            date,
            tokens: Some(core_counts(codex, claude)),
        });
        models.insert(
            date,
            BTreeMap::from([
                (Tool::Codex, BTreeMap::from([(GPT.to_owned(), codex)])),
                (Tool::Claude, BTreeMap::from([(SONNET.to_owned(), claude)])),
            ]),
        );
        pricing.insert(
            date,
            ModelReport {
                day: date,
                tools: [(Tool::Codex, codex_usage), (Tool::Claude, claude_usage)].into(),
                models: [
                    (Tool::Codex, [(GPT.to_owned(), codex_usage)].into()),
                    (Tool::Claude, [(SONNET.to_owned(), claude_usage)].into()),
                ]
                .into(),
            },
        );
    }
    Frame {
        query,
        stamp: count,
        today: today(),
        days,
        before: None,
        history_error: None,
        extended_status: None,
        model_report: Some(Arc::new(ModelTrends {
            first: today() - Days::new(count),
            through: today(),
            days: models,
            pricing: Some(pricing),
            pricing_error: None,
        })),
        model_error: None,
        aliases: Aliases::default(),
        currency: usd(),
        tool_rows: ToolRows::default(),
    }
}

fn usd() -> currency::Display {
    let profile = tempfile::tempdir().unwrap();
    currency::Settings::open(profile.path()).display()
}

fn devices(days: TrendDays) -> scoped::Frame {
    scoped::Frame {
        scope: DeviceMode::All,
        today: today(),
        report: Some(RetainedTrends {
            days: Arc::new(days),
            partial: false,
            missing_detail: Arc::from([]),
        }),
        aliases: Aliases::default(),
        currency: usd(),
    }
}

fn many_days(count: u64) -> TrendDays {
    (0..count)
        .map(|back| {
            let amount = |tokens: u64| TrendAmount {
                tokens: tokens.into(),
                usd: tokens as f64 / 1e5,
                unpriced: 0,
            };
            let parts = [10, 20, 30, 40, 50].map(|size| amount(size * (1_000 + back % 97)));
            let mut day = TrendDay::default();
            for (index, part) in parts.into_iter().enumerate() {
                day.total.add(part);
                let tool = ["codex", "claude", "cursor", "gemini", "amp"][index];
                day.tools.insert(tool.into(), part);
                day.models.insert(format!("{tool}-model"), part);
            }
            (today() - Days::new(back), day)
        })
        .collect()
}

fn draw(
    ctx: &Context,
    view: &mut View,
    input: Option<Input<'_>>,
    events: Vec<Event>,
) -> FullOutput {
    let screen = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1_000.0, 900.0));
    let mut output = ctx.run_ui(
        RawInput {
            screen_rect: Some(screen),
            events,
            ..RawInput::default()
        },
        |ui| view.draw_window(ui, input, false),
    );
    output.textures_delta.clear();
    output
}

fn click(pos: Pos2) -> Vec<Event> {
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    vec![Event::PointerMoved(pos), button(true), button(false)]
}

fn find(output: &FullOutput, expected: &str) -> Option<Pos2> {
    fn visit(shape: &egui::Shape, expected: &str) -> Option<Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.job.text == expected => {
                Some(text.visual_bounding_rect().center())
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| visit(shape, expected)),
            _ => None,
        }
    }
    output
        .shapes
        .iter()
        .find_map(|clipped| visit(&clipped.shape, expected))
}

fn query(extended: Option<ExtendedRange>, breakdown: TrendBreakdown, pricing: bool) -> Query {
    Query {
        extended,
        breakdown,
        pricing,
        ..Query::default()
    }
}

fn prepared(ctx: &Context, view: &mut View, input: Input<'_>, query: Query) -> Panel {
    view.set_query(query);
    draw(ctx, view, Some(input), Vec::new());
    view.panel.take().unwrap()
}

#[test]
fn chart_legend_ledger_and_range_total_agree_with_partial_prices() {
    let ctx = Context::default();
    for (count, extended) in [
        (30, None),
        (90, Some(ExtendedRange::Last90)),
        (370, Some(ExtendedRange::All)),
    ] {
        let source = local(count, Query::default());
        let shared = devices(scoped::local_days(
            source.days.iter(),
            source.model_report.as_deref(),
        ));
        let headline: u128 = range_totals(
            &source
                .days
                .iter()
                .filter(|day| day.tokens.is_some())
                .cloned()
                .collect::<Vec<_>>(),
        )
        .unwrap()
        .into_iter()
        .sum();
        let recorded = source
            .days
            .iter()
            .filter(|day| day.tokens.is_some())
            .count();
        let headline_usd = recorded as f64 * 1.75;
        let mut ledgers = Vec::<LedgerPresentation>::new();
        for breakdown in [TrendBreakdown::Tool, TrendBreakdown::Model] {
            for pricing in [false, true] {
                let query = query(extended, breakdown, pricing);
                let source = local(count, query);
                for input in [Input::Local(&source), Input::Devices(&shared)] {
                    let mut view = View::default();
                    let panel = prepared(&ctx, &mut view, input, query);
                    let ledger = panel.ledger_presentation();
                    assert_eq!(ledger.rows.len(), recorded);
                    assert!(ledger.complete_days < recorded);
                    let tokens: u128 = ledger.rows.values().map(|day| day.tokens).sum();
                    assert_eq!(tokens, headline);
                    assert!((ledger.usd - headline_usd).abs() < 1e-6);
                    let (chart, legend) = panel.totals();
                    let expected = if pricing {
                        headline_usd
                    } else {
                        headline as f64
                    };
                    assert!((legend - expected).abs() < 1e-6, "{legend} {expected}");
                    for (date, bar) in chart {
                        let day = ledger.rows.get(&date);
                        let row = day.map_or(0.0, |day| {
                            if pricing {
                                day.usd.unwrap()
                            } else {
                                day.tokens as f64
                            }
                        });
                        assert!((bar - row).abs() < 1e-9, "{date}: {bar} {row}");
                    }
                    ledgers.push(ledger);
                }
            }
        }
        assert!(
            ledgers
                .windows(2)
                .all(|pair| pair[0].rows.len() == pair[1].rows.len())
        );
    }
}

#[test]
fn the_oldest_row_compares_with_the_day_before_the_range() {
    let ctx = Context::default();
    let query = Query {
        period: Period::Last7,
        ..Query::default()
    };
    let mut frame = local(7, query);
    let first = frame.days[0].clone();
    let half = u64::try_from(first.total().unwrap() / 2).unwrap();
    let mut view = View::default();
    view.set_query(query);
    let output = draw(&ctx, &mut view, Some(Input::Local(&frame)), Vec::new());
    assert!(find(&output, "+100%").is_none());
    frame.stamp += 1;
    frame.before = Some(Box::new(ChartDay {
        date: first.date - Days::new(1),
        tokens: Some(core_counts(half, 0)),
    }));
    let output = draw(&ctx, &mut view, Some(Input::Local(&frame)), Vec::new());
    assert!(find(&output, "+100%").is_some());
    assert!(find(&output, "6d").is_some());
}

#[test]
fn a_filter_sums_what_is_known_and_unattributed_usage_stays_visible() {
    let ctx = Context::default();
    let query = query(None, TrendBreakdown::Model, false);
    let mut frame = local(1, query);
    // Forty more tokens than the models explain.
    let day = &mut frame.days[0];
    let [codex, claude, ..] = day.tokens.unwrap();
    day.tokens = Some(core_counts(codex + 40, claude));
    let mut view = View::default();
    let panel = prepared(&ctx, &mut view, Input::Local(&frame), query);
    let all = panel.ledger_presentation().rows[&today()].tokens;
    assert_eq!(all, u128::from(codex + claude + 40));
    let day = panel.day(29).unwrap();
    assert_eq!(day.series.iter().map(|row| row.2.tokens).sum::<u128>(), all);
    assert!(day.by_model && day.series.iter().any(|row| row.0 == "Model unavailable"));

    view.controls.models.insert(GPT.into());
    let panel = prepared(&ctx, &mut view, Input::Local(&frame), query);
    let tokens = panel.ledger_presentation().rows[&today()].tokens;
    assert_eq!(tokens, u128::from(codex));

    view.controls.models = [String::from("another-model")].into();
    let output = draw(&ctx, &mut view, Some(Input::Local(&frame)), Vec::new());
    assert!(find(&output, "No usage for this selection").is_some());
    assert!(find(&output, "DATE").is_none());
}

#[test]
fn legend_rows_isolate_one_series_by_pointer_and_keyboard() {
    let ctx = Context::default();
    ctx.enable_accesskit();
    let frame = local(30, Query::default());
    let input = Some(Input::Local(&frame));
    let mut view = View::default();
    let output = draw(&ctx, &mut view, input, Vec::new());
    let tree = format!("{:?}", output.platform_output.accesskit_update);
    assert!(tree.contains("Claude Code, "), "{tree}");
    let at = find(&output, "Codex").unwrap();
    draw(&ctx, &mut view, input, click(at));
    assert_eq!(view.solo.as_deref(), Some("Codex"));
    draw(&ctx, &mut view, input, click(at));
    assert_eq!(view.solo, None);

    let press = |key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let reached = (0..40).any(|_| {
        draw(&ctx, &mut view, input, vec![press(Key::Tab)]);
        ctx.memory(|memory| memory.focused())
            .and_then(|id| ctx.read_response(id))
            .is_some_and(|response| response.rect.contains(at) && response.rect.height() < 40.0)
    });
    assert!(reached);
    for (key, solo) in [(Key::Enter, Some("Codex")), (Key::Space, None)] {
        draw(&ctx, &mut view, input, vec![press(key)]);
        assert_eq!(view.solo.as_deref(), solo, "{key:?}");
    }

    draw(&ctx, &mut view, input, click(at));
    assert!(view.solo.is_some());
    view.controls.tools.insert("codex".into());
    draw(&ctx, &mut view, input, Vec::new());
    assert_eq!(view.solo, None);
}

#[test]
fn the_filter_clears_and_closes() {
    let ctx = Context::default();
    let frame = local(30, Query::default());
    let input = Some(Input::Local(&frame));
    let mut view = View::default();
    let output = draw(&ctx, &mut view, input, Vec::new());
    let trigger = find(&output, "All tools ⌄").unwrap();
    draw(&ctx, &mut view, input, click(trigger));
    let output = draw(&ctx, &mut view, input, Vec::new());
    assert!(find(&output, "Search options").is_some());
    // The search box took the keyboard.
    draw(&ctx, &mut view, input, vec![Event::Text("zzz".into())]);
    let output = draw(&ctx, &mut view, input, Vec::new());
    assert!(find(&output, "No matching entries").is_some());

    view.controls.tools.insert("codex".into());
    let output = draw(&ctx, &mut view, input, Vec::new());
    let clear = find(&output, "Clear selection").unwrap();
    draw(&ctx, &mut view, input, click(clear));
    assert!(view.controls.tools.is_empty());
    let output = draw(&ctx, &mut view, input, Vec::new());
    draw(
        &ctx,
        &mut view,
        input,
        click(find(&output, "Done").unwrap()),
    );
    let output = draw(&ctx, &mut view, input, Vec::new());
    assert!(find(&output, "Done").is_none());
    assert!(view.controls.tool_query.is_empty());
}

#[test]
fn the_ledger_pages_and_starts_again_when_the_range_changes() {
    let ctx = Context::default();
    let frame = devices(many_days(150));
    let input = Some(Input::Devices(&frame));
    let mut view = View::default();
    view.controls.extended = Some(ExtendedRange::All);
    draw(&ctx, &mut view, input, Vec::new());
    // The scroll area learns its size in the first pass.
    let output = draw(&ctx, &mut view, input, Vec::new());
    assert!(find(&output, "150d").is_some());
    assert!(find(&output, "1–60 of 150").is_some());
    assert!(find(&output, "12/20").is_some());
    let next = find(&output, "Next page").unwrap();
    draw(&ctx, &mut view, input, click(next));
    let output = draw(&ctx, &mut view, input, Vec::new());
    assert!(find(&output, "61–120 of 150").is_some());
    view.controls.extended = Some(ExtendedRange::Last90);
    let output = draw(&ctx, &mut view, input, Vec::new());
    assert!(find(&output, "1–60 of 90").is_some());
    view.controls.extended = None;
    let output = draw(&ctx, &mut view, input, Vec::new());
    assert!(find(&output, "30d").is_some());
    assert!(find(&output, "Next page").is_none());
}

#[test]
fn an_empty_history_keeps_the_page_shape() {
    let ctx = Context::default();
    let frame = devices(TrendDays::new());
    let mut view = View::default();
    for graph in [Graph::Bars, Graph::Candles] {
        view.controls.graph = graph;
        let output = draw(&ctx, &mut view, Some(Input::Devices(&frame)), Vec::new());
        for text in ["No usage history yet", "TOP TOOL", "DELTA", "11/21"] {
            assert!(find(&output, text).is_some(), "{text}");
        }
        assert!(find(&output, "0d").is_none());
    }
    // Waiting for data makes no claim about it.
    let output = draw(&ctx, &mut view, None, Vec::new());
    assert!(find(&output, "Reading daily usage…").is_some());
    assert!(find(&output, "No usage history yet").is_none());
}

#[test]
fn an_idle_page_prepares_nothing_and_asks_for_no_frames() {
    let ctx = Context::default();
    let frame = devices(many_days(30));
    let input = Some(Input::Devices(&frame));
    let mut view = View::default();
    for _ in 0..30 {
        draw(&ctx, &mut view, input, Vec::new());
    }
    let shapes = view.panel.as_ref().unwrap().drawn_from();
    let output = draw(&ctx, &mut view, input, Vec::new());
    assert_eq!(view.panel.as_ref().unwrap().drawn_from(), shapes);
    let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    assert_eq!(
        delay,
        std::time::Duration::MAX,
        "{:?}",
        ctx.repaint_causes()
    );
}

#[test]
fn candles_keep_a_slot_for_days_without_usage() {
    let ctx = Context::default();
    let mut days = many_days(30);
    let quiet = today() - Days::new(20);
    days.retain(|date, _| *date > today() - Days::new(9) || *date < quiet);
    let frame = devices(days);
    let mut view = View::default();
    view.controls.graph = Graph::Candles;
    draw(&ctx, &mut view, Some(Input::Devices(&frame)), Vec::new());
    let candles = view.panel.as_ref().unwrap().candle_slots();
    assert_eq!(candles.len(), 10);
    assert_eq!(candles.iter().filter(|drawn| !**drawn).count(), 4);
    assert!(candles[0] && candles[9]);
}

#[test]
fn all_covers_every_saved_day() {
    let ctx = Context::default();
    let frame = devices(many_days(1_461));
    let mut view = View::default();
    let query = query(Some(ExtendedRange::All), TrendBreakdown::Tool, false);
    let panel = prepared(&ctx, &mut view, Input::Devices(&frame), query);
    assert_eq!(panel.ledger_presentation().rows.len(), 1_461);
}

#[test]
#[ignore = "prints timings"]
fn measure_several_years() {
    for years in [1, 3, 10] {
        let count = years * 365;
        let ctx = Context::default();
        let frame = devices(many_days(count));
        let input = Some(Input::Devices(&frame));
        let mut view = View::default();
        view.controls.extended = Some(ExtendedRange::All);
        draw(&ctx, &mut view, input, Vec::new());
        let mut build = std::time::Duration::ZERO;
        for _ in 0..20 {
            view.panel = None;
            let start = std::time::Instant::now();
            draw(&ctx, &mut view, input, Vec::new());
            build += start.elapsed();
        }
        let mut idle = std::time::Duration::ZERO;
        let mut paint = std::time::Duration::ZERO;
        let mut vertices = 0;
        for _ in 0..50 {
            let start = std::time::Instant::now();
            let output = draw(&ctx, &mut view, input, Vec::new());
            idle += start.elapsed();
            let start = std::time::Instant::now();
            let meshes = ctx.tessellate(output.shapes, 1.0);
            paint += start.elapsed();
            vertices = meshes
                .iter()
                .map(|clipped| match &clipped.primitive {
                    egui::epaint::Primitive::Mesh(mesh) => mesh.vertices.len(),
                    _ => 0,
                })
                .sum();
        }
        println!(
            "{count} days: prepare and draw {:?}, draw {:?}, tessellate {:?}, {vertices} vertices, {} KiB",
            build / 20,
            idle / 50,
            paint / 50,
            view.panel.as_ref().unwrap().heap_size() / 1024,
        );
    }
}
