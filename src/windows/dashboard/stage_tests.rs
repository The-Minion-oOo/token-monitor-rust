use super::*;
use crate::live_rate::{Counters, ModelRate, Velocity};
use crate::usage::{DailyModels, ModelReport, ModelUsage, OverviewCounts, core_counts};
use chrono::{Days, NaiveDate};
use egui::{Context, Event, Pos2, RawInput, Rect};
use std::time::Duration;

const SIZE: egui::Vec2 = egui::vec2(1280.0, 1500.0);

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 15).unwrap()
}

fn report(day: NaiveDate, scale: u64) -> ModelReport {
    let usage = |tokens: u64, unpriced: u64| ModelUsage {
        tokens: Tokens {
            input: tokens * scale,
            ..Default::default()
        },
        cost_usd: (tokens - unpriced) as f64 * scale as f64 / 1e6,
        unpriced_tokens: unpriced * scale,
    };
    let models = [
        (Tool::Codex, "gpt-5.5", usage(280_000, 0)),
        (Tool::Claude, "claude-sonnet-5", usage(150_000, 0)),
        (Tool::Claude, "house-model", usage(60_000, 60_000)),
    ];
    let mut report = ModelReport {
        unsorted: Default::default(),
        day,
        tools: [
            (Tool::Codex, usage(280_000, 0)),
            (Tool::Claude, usage(210_000, 60_000)),
        ]
        .into(),
        models: Default::default(),
        timing: None,
    };
    for (tool, model, usage) in models {
        let rows = report.models.entry(tool).or_default();
        rows.insert(model.to_owned(), usage);
    }
    report
}

fn trends() -> Arc<ModelTrends> {
    let first = today() - Days::new(369);
    let days = first.iter_days().take(370);
    let used = days.filter(|day| day.to_epoch_days() % 3 != 0);
    let pricing: BTreeMap<_, _> = used
        .map(|day| (day, report(day, 1 + day.to_epoch_days() as u64 * 7 % 11)))
        .collect();
    let counts = |report: &ModelReport| -> DailyModels {
        let rows = |models: &BTreeMap<String, ModelUsage>| {
            let rows = models.iter();
            rows.map(|(model, usage)| (model.clone(), usage.tokens.total()))
                .collect()
        };
        let tools = report.models.iter();
        tools.map(|(&tool, models)| (tool, rows(models))).collect()
    };
    Arc::new(ModelTrends {
        first,
        through: today(),
        days: pricing
            .iter()
            .map(|(&day, report)| (day, counts(report)))
            .collect(),
        pricing: Some(pricing),
        pricing_error: None,
    })
}

fn activity(trends: &Arc<ModelTrends>) -> activity_stage::Frame {
    let days = trends.first.iter_days().take(370).map(|date| ChartDay {
        other_tokens: 0,
        date,
        tokens: Some(trends.pricing.as_ref().unwrap().get(&date).map_or(
            core_counts(0, 0),
            |report| {
                let tokens = |tool| report.tools[&tool].tokens.total();
                core_counts(tokens(Tool::Codex), tokens(Tool::Claude))
            },
        )),
    });
    activity_stage::Frame::new(
        today(),
        days.collect(),
        Some(trends),
        &Default::default(),
        None,
        None,
    )
}

/// Every day of `trends` as one report.
fn combined(trends: &ModelTrends) -> ModelReport {
    let mut all = report(today(), 0);
    for day in trends.pricing.as_ref().unwrap().values() {
        let add = |sum: &mut ModelUsage, usage: &ModelUsage| {
            sum.tokens.add(usage.tokens).unwrap();
            sum.cost_usd += usage.cost_usd;
            sum.unpriced_tokens += usage.unpriced_tokens;
        };
        for (tool, usage) in &day.tools {
            add(all.tools.get_mut(tool).unwrap(), usage);
            for (model, usage) in &day.models[tool] {
                add(
                    all.models.get_mut(tool).unwrap().get_mut(model).unwrap(),
                    usage,
                );
            }
        }
    }
    all
}

fn summary(report: &ModelReport) -> Summary {
    let overview = crate::usage::LifetimeOverview {
        today: core_counts(0, 0),
        counts: OverviewCounts {
            messages: Some(4_321),
            active_ms: Some(480_004),
        },
        peak_tokens: 5_390_000,
        active_dates: vec![today(); 246].into(),
        dates_complete: true,
        date_tokens: Default::default(),
        current_streak: 2,
        favorite_model: Some("gpt-5.5".to_owned()),
        activity_prices: BTreeMap::new(),
        archive: None,
        year: Default::default(),
        days: None,
        recap_note: None,
    };
    Summary::new(&overview, report, &Default::default())
}

fn velocity(live: bool) -> Velocity {
    let now = Instant::now();
    // Ten seconds of use, with a hundred times as many tokens a minute as output a second.
    let usage = |per_second: u128| Counters {
        timed_tokens: per_second * 100 / 6,
        timed_output_tokens: per_second * 10,
        total_duration_ms: 10_000,
    };
    let history: Vec<_> = (0..30_u64)
        .map(|index| {
            let at = now.checked_sub(Duration::from_secs(4 * (30 - index)));
            (
                at.unwrap_or(now),
                usage(20 + u128::from(index * 7 % 13) * 3).into(),
            )
        })
        .collect();
    let row = |label: &str, value| ModelRate {
        label: label.to_owned(),
        model: label.to_owned(),
        usage: usage(value),
    };
    Velocity {
        current: live.then(|| (usage(42).into(), now + Duration::from_secs(600))),
        sampled: true,
        history,
        models: if live {
            vec![row("claude-sonnet-5", 30), row("gpt-5.5", 60)]
        } else {
            Vec::new()
        },
    }
}

fn frame(directory: &std::path::Path, live: bool) -> OverviewFrame {
    let trends = trends();
    let report = combined(&trends);
    let totals = report.tool_totals();
    let total = totals.into_iter().sum();
    let (usd, unpriced) = report.pricing_totals();
    OverviewFrame {
        period: Period::AllTime,
        totals: Some(total),
        by_tool: Some(totals),
        metrics: OverviewCounts {
            messages: Some(4_321),
            active_ms: Some(480_004),
        },
        metrics_dates_partial: false,
        parts: None,
        separate_parts: None,
        days: Vec::new(),
        model_report: None,
        projects: None,
        status: None,
        cost: Some((usd, total, unpriced)),
        currency: currency::Settings::open(directory).display(),
        velocity: velocity(live),
        rate_unit: RateUnit::TokensPerSecond,
        home_sessions: Arc::new([]),
        limits: (Vec::new(), false),
        history_summary: Some(summary(&report)),
        attribution: Some(dashboard_attribution::Frame::new(
            Some(totals),
            Some(&report),
            &Default::default(),
        )),
        aliases: Default::default(),
        activity: Some(Arc::new(activity(&trends))),
        work: None,
        work_error: false,
        scoped: None,
    }
}

struct Stage {
    ctx: Context,
    frame: OverviewFrame,
    overview: Overview,
    preferences: super::super::dashboard_window::Preferences,
    time: f64,
    _directory: tempfile::TempDir,
}

impl Stage {
    fn new(stage: activity_stage::Stage, live: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let mut preferences = super::super::dashboard_window::Preferences::default();
        preferences.activity_stage = stage;
        preferences.show_limits = false;
        Self {
            ctx: Context::default(),
            frame: frame(directory.path(), live),
            overview: Overview::default(),
            preferences,
            time: 0.0,
            _directory: directory,
        }
    }

    fn run(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.time += 1.0 / 60.0;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        self.ctx.run_ui(input, |ui| {
            Palette::active(ui.ctx()).workspace_style(ui, false);
            egui::Frame::new().inner_margin(20).show(ui, |ui| {
                let _ = self.frame.draw(
                    ui,
                    &mut self.overview,
                    false,
                    Some(self.preferences),
                    Default::default(),
                );
            });
        })
    }

    /// Draws until nothing asks for another frame and returns the last one.
    fn settle(&mut self) -> egui::FullOutput {
        for _ in 0..240 {
            let mut output = self.run(Vec::new());
            output.textures_delta.clear();
            if delay(&output) > Duration::from_secs(1) {
                return output;
            }
        }
        panic!("still drawing: {:?}", self.ctx.repaint_causes());
    }
}

fn delay(output: &egui::FullOutput) -> Duration {
    output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
}

fn texts(output: &egui::FullOutput) -> Vec<(String, Rect)> {
    fn walk(shape: &egui::Shape, found: &mut Vec<(String, Rect)>) {
        match shape {
            egui::Shape::Text(text) => {
                found.push((text.galley.text().to_owned(), text.visual_bounding_rect()))
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, found)),
            _ => (),
        }
    }
    let mut found = Vec::new();
    for shape in &output.shapes {
        walk(&shape.shape, &mut found);
    }
    found
}

fn painted(output: &egui::FullOutput, value: &str) -> usize {
    texts(output)
        .iter()
        .filter(|(text, _)| text == value)
        .count()
}

#[test]
fn hero_strip_and_days_agree_on_the_cost() {
    let mut stage = Stage::new(activity_stage::Stage::Activity2d, true);
    let language = Language::default();
    let display = stage.frame.currency;
    let by_day = trends()
        .pricing
        .iter()
        .flat_map(BTreeMap::values)
        .map(|report| report.pricing_totals().0)
        .sum();
    let expected = display.dashboard_cost(language, by_day);
    // The hero and the strip under the stage.
    assert_eq!(painted(&stage.settle(), &expected), 2);

    // Nothing has a price.
    let unpriced = Some((0.0, 10, 10));
    assert_eq!(hero_cost(language, display, unpriced), "—");
    assert_eq!(hero_cost(language, display, None), "—");
    let zero = hero_cost(language, display, Some((0.0, 0, 0)));
    assert_eq!(zero, display.dashboard_cost(language, 0.0));
}

#[test]
fn a_still_pointer_and_an_idle_velocity_ask_for_no_frames() {
    use activity_stage::Stage as Kind;
    for kind in [Kind::Flow, Kind::Activity2d, Kind::Activity3d] {
        let mut stage = Stage::new(kind, false);
        assert_eq!(delay(&stage.settle()), Duration::MAX, "{kind:?}");
        for position in [egui::pos2(640.0, 330.0), egui::pos2(520.0, 390.0)] {
            stage
                .run(vec![Event::PointerMoved(position)])
                .textures_delta
                .clear();
            stage.settle();
            let mut still = stage.run(Vec::new());
            still.textures_delta.clear();
            assert_eq!(delay(&still), Duration::MAX, "{kind:?}");
        }
        stage.run(vec![Event::PointerGone]).textures_delta.clear();
        assert_eq!(delay(&stage.settle()), Duration::MAX, "{kind:?}");
    }
}

#[test]
fn the_velocity_figure_shows_the_reading_and_switches_its_unit() {
    let mut stage = Stage::new(activity_stage::Stage::Flow, true);
    let output = stage.settle();
    // The card of this PC in Live Flow shows it too.
    assert_eq!(painted(&output, "42 tok/s"), 2);
    assert_eq!(painted(&output, "≈ 4.2K TPM"), 1);
    assert_eq!(painted(&output, "60 tok/s"), 1);
    let figure = texts(&output)
        .into_iter()
        .find(|(text, _)| text == "42 tok/s")
        .unwrap()
        .1;
    for pressed in [true, false] {
        let button = Event::PointerButton {
            pos: figure.center(),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        stage
            .run(vec![Event::PointerMoved(figure.center()), button])
            .textures_delta
            .clear();
    }
    assert!(stage.overview.switches_rate_unit());
    assert!(!stage.overview.switches_rate_unit());
    stage.frame.rate_unit = RateUnit::TokensPerMinute;
    let output = stage.settle();
    assert_eq!(painted(&output, "4.2K TPM"), 1);
    assert_eq!(painted(&output, "≈ 42 tok/s"), 1);
    assert_eq!(painted(&output, "6.0K TPM"), 1);
}

#[test]
fn velocity_says_whether_it_is_idle_or_waiting() {
    let shown = |velocity: &Velocity, live, running| {
        let ctx = Context::default();
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            velocity::card(
                ui,
                velocity,
                live,
                RateUnit::TokensPerSecond,
                running,
                false,
            );
        });
        output.textures_delta.clear();
        texts(&output)
            .into_iter()
            .map(|(text, _)| text)
            .collect::<Vec<_>>()
    };
    let has = |texts: &[String], value: &str| texts.iter().any(|text| text == value);
    let idle = shown(&velocity(false), false, 0);
    assert!(has(&idle, "Idle") && has(&idle, "0 tok/s"));
    // The reading expired before the next frame arrived.
    let expired = shown(&velocity(true), false, 0);
    assert!(has(&expired, "Idle") && !has(&expired, "gpt-5.5"));
    let first = shown(&Velocity::default(), false, 0);
    assert!(has(&first, "Waiting") && has(&first, "— tok/s"));
    let running = shown(&velocity(false), false, 2);
    assert!(has(&running, "2 active") && has(&running, "≈ 0 TPM"));
}
