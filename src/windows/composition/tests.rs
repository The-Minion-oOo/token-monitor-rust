use super::*;
use crate::desktop_locale::Language;
use crate::desktop_look::rows::drawn;
use crate::desktop_ui::{Compact, Units};
use crate::live_rate::Reading;
use crate::windows::{
    appearance::Palette,
    limit_providers::CATALOG,
    limit_readings::tests::quota,
    surface_facts::tests::{with_facts, with_partial_facts},
};
use egui::Color32;
use std::collections::BTreeSet;
use std::rc::Rc;

/// Draws a picture on a plain background. Set `TOKEN_MONITOR_PICTURES` to a folder to keep it.
fn keep(name: &str, picture: &Picture, background: Color32) {
    #[cfg(windows)]
    crate::windows::surface::tests::picture(name, (picture.width, picture.height), |dc| {
        picture.paint(dc, 0, 0, background);
    });
    #[cfg(not(windows))]
    if let Some(folder) = std::env::var_os("TOKEN_MONITOR_PICTURES") {
        let pixels = picture.pixels.iter().flat_map(|&[r, g, b, a]| {
            let color = Color32::from_rgba_unmultiplied(r, g, b, a);
            let [r, g, b, _] = background.blend(color).to_array();
            [r, g, b]
        });
        let pixels: Vec<u8> = pixels.collect();
        let file = std::path::Path::new(&folder).join(format!("{name}.png"));
        let (width, height) = (picture.width as u32, picture.height as u32);
        image::save_buffer(file, &pixels, width, height, image::ExtendedColorType::Rgb8).unwrap();
    }
}

/// Reads the generated facts, with other quotas when given.
pub(in crate::windows) fn resolved(
    drawn: Drawn,
    items: &[Item],
    show_used: bool,
    wide: bool,
    quotas: Option<&[Quota]>,
) -> Resolved {
    let rate = Reading {
        tokens_per_second: 42.4,
        tokens_per_minute: 12_345.0,
        expires: Instant::now() + Duration::from_secs(8),
    };
    let root = tempfile::tempdir().unwrap();
    with_facts(Some(rate), |facts| {
        let reader = Reader {
            facts: &Facts {
                quotas: quotas.unwrap_or(facts.quotas),
                ..*facts
            },
            currency: currency::Settings::open(root.path()).display(),
            show_used,
            now: Utc::now(),
        };
        reader.resolve(drawn, items, wide)
    })
}

pub(in crate::windows) fn every_style() -> Vec<Item> {
    let styles = Style::GROUPS.iter().flat_map(|(_, styles)| *styles);
    styles.map(|(style, _)| Item::new(*style)).collect()
}

fn look(dark: bool) -> Look {
    Look::on_card(Palette::for_dark(dark))
}

fn texts(parts: &[Part]) -> Vec<String> {
    let mut texts = Vec::new();
    for part in parts {
        match part {
            Part::Text(text, _) => texts.push(text.text.clone()),
            Part::Stack { rows, .. } => {
                texts.push(format!("{}/{}", rows[0].text, rows[1].text));
            }
            _ => (),
        }
    }
    texts
}

fn text(item: Item) -> String {
    texts(&resolved(Drawn::Custom, &[item], false, true, None).parts).remove(0)
}

#[test]
fn a_preset_shows_the_windows_of_one_account() {
    let provider = Provider::find("deepseek").unwrap();
    let read = |session, weekly| {
        let windows = [(300, session), (10_080, weekly)];
        let windows = windows.map(|(minutes, used)| Window::timed(minutes, used, None));
        quota(provider, windows.into())
    };
    let quotas = [read(10.0, 90.0), read(50.0, 20.0)];
    let first = "DeepSeek · 5h 90% left · 7d 10% left";
    let second = "DeepSeek · 5h 50% left · 7d 80% left";
    for (drawn, row) in [
        (Drawn::Limits, second),
        (Drawn::FirstBars, second),
        (Drawn::SessionBars, second),
        (Drawn::WeeklyBars, first),
        (Drawn::LowestBars, first),
    ] {
        let shown = resolved(drawn, &[], false, true, Some(&quotas));
        assert_eq!(shown.rows, [row]);
    }
}

#[test]
fn a_partial_cost_is_not_shown_as_complete() {
    let root = tempfile::tempdir().unwrap();
    let mut item = Item::new(Style::Cost);
    item.rows[0].period = TokenPeriod::AllTime;
    let cost = |facts: &Facts<'_>| {
        let reader = Reader {
            facts,
            currency: currency::Settings::open(root.path()).display(),
            show_used: false,
            now: Utc::now(),
        };
        texts(&reader.resolve(Drawn::Custom, &[item.clone()], true).parts).remove(0)
    };
    with_facts(None, |facts| assert_eq!(cost(facts), "$12.34"));
    with_partial_facts(|facts| assert_eq!(cost(facts), "≥$12.34"));
}

#[test]
fn counts_and_costs_follow_the_chosen_units() {
    let root = tempfile::tempdir().unwrap();
    let mut tokens = Item::new(Style::Tokens);
    tokens.rows[0].period = TokenPeriod::AllTime;
    let currency = currency::Settings::open(root.path()).display();
    for (units, count, cost, short) in [
        (Units::Western, "1.2M", "$1.2K", "$34.6K"),
        (Units::Localized, "124万", "$1,234.50", "$3.46万"),
    ] {
        let compact = Compact {
            units,
            language: Language::Japanese,
        };
        with_facts(None, |facts| {
            let reader = Reader {
                facts: &Facts { compact, ..*facts },
                currency,
                show_used: false,
                now: Utc::now(),
            };
            let parts = reader.resolve(Drawn::Custom, &[tokens.clone()], true).parts;
            assert_eq!(texts(&parts), [count]);
        });
        assert_eq!(currency.layout_cost(1_234.5, false, None, compact), cost);
        assert_eq!(currency.short_cost(34_567.0, compact), short);
        // The dock rail has no room for more.
        assert_eq!(currency.short_cost(1_234.5, compact), "$1235");
        assert_eq!(currency.short_cost(1.005, compact), "$1.01");
    }
}

#[test]
fn a_short_cost_keeps_the_chosen_decimals() {
    let root = tempfile::tempdir().unwrap();
    let currency = currency::Settings::open(root.path()).display();
    let cost = |usd, digits, units| {
        let language = Language::Japanese;
        currency.layout_cost(usd, false, Some(digits), Compact { units, language })
    };
    for (usd, digits, western, localized) in [
        (999.996, 2, "$1,000.00", "$1,000.00"),
        (1_234.5, 0, "$1K", "$1,235"),
        (1_234.5, 2, "$1.23K", "$1,234.50"),
        (12_000.0, 3, "$12.000K", "$1.200万"),
        (999_600.0, 0, "$1M", "$100万"),
        (2_500_000_000.0, 1, "$2.5B", "$25.0億"),
    ] {
        assert_eq!(cost(usd, digits, Units::Western), western);
        assert_eq!(cost(usd, digits, Units::Localized), localized);
    }
}

#[test]
fn every_item_reads_its_own_metric() {
    for (style, expected) in [
        (Style::Percent, "64%"),
        (Style::PercentReset, "64% · 3h 00m"),
        (Style::Reset, "3h 00m"),
        (Style::DoublePercent, "64%/9%"),
        (Style::DoubleReset, "3h 00m/--"),
        (Style::DoubleInfo, "64%/3h 00m"),
        (Style::Tokens, "400"),
        (Style::Cost, "--"),
        (Style::LiveRate, "42 tok/s"),
        (Style::CustomText, "Text"),
        (Style::DoubleCustomText, "Text/Text"),
    ] {
        assert_eq!(text(Item::new(style)), expected, "{style:?}");
    }
    let with = |style, change: &dyn Fn(&mut Row)| {
        let mut item = Item::new(style);
        change(&mut item.rows[0]);
        text(item)
    };
    let all_time = |row: &mut Row| row.period = TokenPeriod::AllTime;
    assert_eq!(with(Style::Tokens, &all_time), "1.2M");
    assert_eq!(with(Style::Cost, &all_time), "$12.34");
    let whole = |row: &mut Row| {
        row.period = TokenPeriod::AllTime;
        row.decimals = Some(0);
    };
    assert_eq!(with(Style::Cost, &whole), "$12");
    assert_eq!(
        with(Style::LiveRate, &|row| row.per_minute = true),
        "12.3K TPM"
    );
    let claude = |row: &mut Row| row.provider = Some(Provider::CLAUDE);
    assert_eq!(with(Style::Percent, &claude), "78%");
    assert_eq!(with(Style::Percent, &|row| row.value = Value::Used), "36%");
    assert_eq!(
        with(Style::Percent, &|row| row.window = Choice::Billing),
        "--"
    );
    assert_eq!(with(Style::CustomText, &|row| row.text = " ".into()), "--");
}

#[test]
fn presets_pick_tools_by_what_is_left_in_both_directions() {
    let read = |drawn, show_used, wide| resolved(drawn, &[], show_used, wide, None).parts;
    let bars = |provider: Option<Provider>, rows: [f64; 2]| {
        vec![Part::Bars {
            icon: provider.map(Mark::Tool),
            rows: rows.map(Some).to_vec(),
        }]
    };
    let codex = Some(Provider::CODEX);
    for drawn in [Drawn::SessionBars, Drawn::WeeklyBars, Drawn::LowestBars] {
        assert_eq!(read(drawn, false, true), bars(codex, [64.0, 9.0]));
        assert_eq!(read(drawn, true, false), bars(None, [36.0, 91.0]));
    }
    assert_eq!(
        read(Drawn::FirstBars, false, true),
        bars(None, [64.0, 78.0])
    );
    let limits = read(Drawn::Limits, false, true);
    assert_eq!(limits.len(), 5);
    assert_eq!(texts(&limits), ["64%", "78%"]);
    assert_eq!(texts(&read(Drawn::Limits, true, false)), ["36%/22%"]);
    assert_eq!(texts(&read(Drawn::LiveRate, false, true)), ["42 tok/s"]);
    assert_eq!(texts(&read(Drawn::LiveRate, false, false)), ["42/tok/s"]);

    let one = [quota(
        Provider::CLAUDE,
        vec![
            Window::timed(300, 22.0, None),
            Window::timed(10080, 100.0, None),
        ],
    )];
    let read = |drawn, quotas| resolved(drawn, &[], false, true, Some(quotas));
    // An empty week stops the whole account.
    assert_eq!(texts(&read(Drawn::Limits, &one).parts), ["0%", "0%"]);
    let claude = Some(Provider::CLAUDE);
    assert_eq!(read(Drawn::FirstBars, &one).parts, bars(claude, [0.0, 0.0]));
    for (drawn, _) in Drawn::PRESETS {
        let empty = read(drawn, &[]);
        assert_eq!(empty.parts.is_empty(), drawn != Drawn::LiveRate);
        assert_eq!(empty.next.is_some(), drawn == Drawn::LiveRate);
        assert!(read(drawn, &one).next.is_some());
    }
}

#[test]
fn presets_say_what_they_draw() {
    let rows = |drawn, show_used| resolved(drawn, &[], show_used, false, None).rows;
    let codex = "Codex · 5h 64% left · 7d 9% left";
    assert_eq!(
        rows(Drawn::Limits, false),
        [codex, "Claude · 5h 78% left · 7d 57% left"]
    );
    assert_eq!(rows(Drawn::WeeklyBars, false), [codex]);
    assert_eq!(
        rows(Drawn::SessionBars, true),
        ["Codex · 5h 36% used · 7d 91% used"]
    );
    assert_eq!(rows(Drawn::LiveRate, false), ["Live rate · 42 tok/s"]);
    assert!(rows(Drawn::Custom, false).is_empty());
    let empty = resolved(Drawn::Limits, &[], false, false, Some(&[]));
    assert_eq!(empty.rows, ["No recent limit reading"]);
    let root = tempfile::tempdir().unwrap();
    let compact = Compact {
        language: Language::Japanese,
        ..Compact::default()
    };
    with_facts(None, |facts| {
        let reader = Reader {
            facts: &Facts { compact, ..*facts },
            currency: currency::Settings::open(root.path()).display(),
            show_used: false,
            now: Utc::now(),
        };
        let rows = |drawn| reader.resolve(drawn, &[], false).rows;
        assert_eq!(
            rows(Drawn::LiveRate),
            ["リアルタイム速度 · アクティビティ待ち"]
        );
        assert_eq!(
            rows(Drawn::WeeklyBars),
            ["Codex · 5h 64% 残り · 7d 9% 残り"]
        );
    });
}

#[test]
fn a_square_fits_every_display_at_each_icon_size() {
    let mut shown: Vec<_> = Drawn::PRESETS.iter().map(|(drawn, _)| *drawn).collect();
    shown.push(Drawn::Custom);
    let every = every_style();
    for size in [16, 20, 24, 32, 40, 48] {
        for (index, drawn) in shown.iter().enumerate() {
            for items in [1, 4, MAX_ITEMS] {
                let parts = resolved(*drawn, &every[..items], false, false, None).parts;
                let look = Look::on_taskbar(Palette::for_dark(true), false);
                let icon = fit(&parts, size, look).unwrap();
                assert_eq!((icon.width, icon.height), (size, size));
                assert!(icon.pixels.iter().any(|pixel| pixel[3] > 100));
                let name = format!("tray-{index}-{items}-{size}");
                keep(&name, &icon, Color32::from_gray(28));
            }
        }
    }
    assert!(fit(&[], 16, look(true)).is_none());
}

#[test]
fn a_countdown_changes_when_its_text_does() {
    let minute = 60;
    let (hour, day) = (60 * minute, 24 * 60 * minute);
    for (seconds, text, wait) in [
        (1, "1m", 2),
        (59 * minute, "59m", 61),
        (hour, "1h 00m", 61),
        (hour + 1, "1h 01m", 2),
        (3 * hour - 30, "3h 00m", 31),
        (day, "1d 0h", 61),
        (2 * day + 5 * hour + 90, "2d 5h", 90 + 61),
    ] {
        let read = countdown(Duration::from_secs(seconds));
        assert_eq!(read, (text.to_owned(), Duration::from_secs(wait)));
        let later = countdown(Duration::from_secs(seconds.saturating_sub(wait)));
        assert!(later.0 != text || seconds < wait);
        let before = countdown(Duration::from_secs(seconds + 2 - wait.min(seconds + 2)));
        assert!(before.0 == text || seconds < minute, "{seconds}");
    }
}

#[test]
fn saved_items_drop_unknown_styles_and_keep_known_choices() {
    #[derive(Deserialize)]
    struct Saved {
        #[serde(default, deserialize_with = "known_drawn")]
        drawn: Option<Drawn>,
        #[serde(default, deserialize_with = "read_items")]
        items: Option<Vec<Item>>,
    }
    let read = |value: serde_json::Value| serde_json::from_value::<Saved>(value).unwrap();
    let saved = read(serde_json::json!({
        "drawn": "hologram",
        "items": [
            {"style": "hologram"},
            {"style": "percent", "typeface": "gothic", "rows": [
                {"provider": "claude", "window": "fortnight", "value": "guess", "decimals": 9},
                {},
            ]},
            {"style": "percent", "rows": [{"provider": "from-2030"}, {}]},
            {"style": "customText", "rows": [{"text": "a\nb".repeat(40)}, {}]},
            "dot",
            {"style": "dot", "size": "vast", "sparkle": true},
        ],
    }));
    assert_eq!(saved.drawn, None);
    let items = saved.items.unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].rows[0].provider, Some(Provider::CLAUDE));
    assert_eq!(items[0].rows[0].decimals, Some(4));
    assert_eq!(items[0].typeface, Typeface::Normal);
    assert_eq!(items[1].rows[0].text, "ab".repeat(20));
    assert_eq!(items[2].size, Size::Regular);
    for value in [
        serde_json::json!({}),
        serde_json::json!({"items": 4, "drawn": []}),
    ] {
        let saved = read(value);
        assert!(saved.items.is_none() && saved.drawn.is_none());
    }
    let every = every_style();
    let copy = read(serde_json::json!({"drawn": "custom", "items": &every}));
    assert_eq!(copy.drawn, Some(Drawn::Custom));
    assert_eq!(copy.items.unwrap(), every[..MAX_ITEMS]);
}

#[test]
fn only_shown_readings_are_wanted() {
    let wants = |style| Drawn::Custom.wants(&[Item::new(style)]);
    assert_eq!(wants(Style::AppIcon), [false; 3]);
    assert_eq!(wants(Style::Tokens), [false; 3]);
    assert_eq!(wants(Style::LiveRate), [false, false, true]);
    assert_eq!(wants(Style::DoubleBar), [true, true, false]);
    let mut fixed = Item::new(Style::ToolIcon);
    fixed.rows[0].provider = Some(Provider::CODEX);
    assert_eq!(Drawn::Custom.wants(&[fixed]), [true, false, false]);
    let mut busy = Item::new(Style::ToolIcon);
    busy.rule = Rule::Tokens;
    assert_eq!(Drawn::Custom.wants(&[busy]), [false; 3]);
}

#[test]
fn an_icon_and_a_count_follow_the_tool_in_use() {
    let shown = |item: Item| resolved(Drawn::Custom, &[item], false, true, None).parts;
    let icon = |rule, period| {
        let mut item = Item::new(Style::ToolIcon);
        (item.rule, item.rows[0].period) = (rule, period);
        shown(item)
    };
    let of = |provider| vec![Part::Icon(Mark::Tool(provider))];
    let (claude, codex) = (of(Provider::CLAUDE), of(Provider::CODEX));
    assert_eq!(icon(Rule::Recent, TokenPeriod::Today), claude);
    assert_eq!(icon(Rule::Tokens, TokenPeriod::Today), claude);
    assert_eq!(icon(Rule::Tokens, TokenPeriod::AllTime), codex);
    assert_eq!(icon(Rule::Cost, TokenPeriod::AllTime), codex);

    let count = |style, period| {
        let mut item = Item::new(style);
        (item.rows[0].recent, item.rows[0].period) = (true, period);
        text(item)
    };
    assert_eq!(count(Style::Tokens, TokenPeriod::Today), "260");
    assert_eq!(count(Style::Cost, TokenPeriod::AllTime), "$2.34");
    let mut both = Item::new(Style::DoubleInfo);
    (both.rows[0].metric, both.rows[0].recent) = (Metric::Tokens, true);
    let parts = shown(both);
    assert!(
        matches!(&parts[..], [Part::Stack { icon: Some(Mark::Tool(tool)), .. }] if *tool == Provider::CLAUDE)
    );

    // A tool without limits has its own logo as well.
    let tools = Tool::ALL.into_iter().map(Mark::of);
    let other = tools.filter(|mark| matches!(mark, Mark::Usage(_)));
    for mark in other.take(3) {
        let picture = fit(&[Part::Icon(mark)], 16, look(true)).unwrap();
        assert!(picture.pixels.iter().any(|pixel| pixel[3] > 0));
    }
}

#[test]
fn an_item_shows_the_chosen_window_of_a_fresh_reading() {
    let provider = Provider::CODEX;
    // Session and week, with an empty week that replaces the session in a preset.
    let windows = vec![
        Window::timed(300, 28.0, None),
        Window::timed(10_080, 100.0, None),
    ];
    let mut quotas = [quota(provider, windows)];
    let read = |quotas: &[Quota], window| {
        let mut item = Item::new(Style::Percent);
        item.rows[0].window = window;
        texts(&resolved(Drawn::Custom, &[item], false, true, Some(quotas)).parts).remove(0)
    };
    assert_eq!(read(&quotas, Choice::Primary), "72%");
    assert_eq!(read(&quotas, Choice::Secondary), "0%");
    let preset = resolved(Drawn::Limits, &[], false, true, Some(&quotas));
    assert!(
        texts(&preset.parts)[0].starts_with("0%"),
        "{:?}",
        texts(&preset.parts)
    );
    quotas[0].stale = true;
    assert_eq!(read(&quotas, Choice::Primary), "--");
}

#[test]
fn a_custom_pair_skips_missing_and_non_metered_windows() {
    let mut hidden = Window::timed(300, 99.0, None);
    hidden.note_only = true;
    let unavailable = Window::named("5h".into(), Some(300.0), None, None, None);
    let pool = Window::timed(300, 98.0, None).pool(Some("Spark"));
    let windows = vec![
        hidden,
        unavailable,
        pool,
        Window::timed(300, 28.0, None),
        Window::timed(300, 25.0, None),
        Window::timed(10080, 100.0, None),
    ];
    let quotas = [quota(Provider::CODEX, windows)];
    let mut item = Item::new(Style::DoublePercent);
    item.rows[1].window = Choice::Secondary;
    let custom = resolved(Drawn::Custom, &[item], false, false, Some(&quotas));
    assert_eq!(texts(&custom.parts), ["72%/75%"]);
}

#[test]
fn custom_bars_count_a_zero_balance_and_ignore_reported_spend() {
    let provider = Provider::find("typesafe").unwrap();
    let amount = |name: &str, number: &str, spent| {
        let mut window = Window::named(name.into(), None, None, Some(format!("${number}")), None);
        window.money = Some(("USD".into(), number.into()));
        window.spent = spent;
        window
    };
    let balance = amount("Credit balance", "0.00", false);
    let spent = amount("Reported spend", "0.01", true);
    let api = quota(provider, vec![balance, spent]);
    let codex = quota(Provider::CODEX, vec![Window::timed(300, 20.0, None)]);
    let quotas = [api, codex];
    let mut bars = Item::new(Style::DoubleBar);
    bars.rows[0].provider = None;
    bars.rows[1].provider = Some(provider);
    bars.rows[1].window = Choice::Secondary;
    for (used, first) in [(false, 0.0), (true, 100.0)] {
        let parts = resolved(Drawn::Custom, &[bars.clone()], used, false, Some(&quotas)).parts;
        assert!(matches!(&parts[..], [Part::Bars { rows, .. }] if rows == &[Some(first), None]));
    }
    let mut text = Item::new(Style::DoublePercent);
    text.rows[0].provider = Some(provider);
    text.rows[1].provider = Some(provider);
    text.rows[1].window = Choice::Secondary;
    let parts = resolved(Drawn::Custom, &[text], false, false, Some(&quotas)).parts;
    assert!(texts(&parts)[0].ends_with("$0.00/--"));
}

#[test]
fn only_the_tray_editor_can_substitute_quota_samples() {
    let root = tempfile::tempdir().unwrap();
    let currency = currency::Settings::open(root.path()).display();
    with_facts(None, |facts| {
        for stale in [false, true] {
            let mut old = facts.quotas[0].clone();
            old.stale = stale;
            let old = [old];
            let quotas = if stale { old.as_slice() } else { &[] };
            let facts = Facts { quotas, ..*facts };
            let reader = Reader {
                facts: &facts,
                currency,
                show_used: false,
                now: Utc::now(),
            };
            let mut quota = Item::new(Style::Percent);
            quota.rows[0].provider = Some(Provider::CODEX);
            let items = [quota.clone(), Item::new(Style::Tokens)];
            let live = reader.resolve(Drawn::Custom, &items, false);
            let sample = reader
                .quota_preview(Drawn::Custom, &items, &live.parts)
                .unwrap();
            assert_eq!(texts(&sample)[0], "64%");
            assert_eq!(texts(&live.parts)[0], "--");
            assert_eq!(live.parts[1], sample[1]);
            let preset = reader.resolve(Drawn::Limits, &[], false);
            if !stale {
                assert_eq!(preset.rows, ["No recent limit reading"]);
            }
            assert!(
                reader
                    .quota_preview(Drawn::Limits, &[], &preset.parts)
                    .is_some()
            );
            quota.rows[0].account = AccountChoice::One(831);
            let live = reader.resolve(Drawn::Custom, &[quota.clone()], false);
            assert!(
                reader
                    .quota_preview(Drawn::Custom, &[quota], &live.parts)
                    .is_none()
            );
        }
        let live = Reader {
            facts,
            currency,
            show_used: true,
            now: Utc::now(),
        };
        let preset = live.resolve(Drawn::Limits, &[], false);
        assert!(
            live.quota_preview(Drawn::Limits, &[], &preset.parts)
                .is_none()
        );
        let facts = Facts {
            quotas: &[],
            ..*facts
        };
        let used = Reader {
            facts: &facts,
            ..live
        };
        let mut quota = Item::new(Style::Percent);
        quota.rows[0].provider = Some(Provider::CODEX);
        let current = used.resolve(Drawn::Custom, &[quota.clone()], false);
        let sample = used
            .quota_preview(Drawn::Custom, &[quota], &current.parts)
            .unwrap();
        assert_eq!(texts(&sample), ["36%"]);
    });
}

#[test]
fn an_item_reads_the_chosen_account() {
    let account = |id, left: f64, away| {
        let mut quota = quota(
            Provider::CODEX,
            vec![Window::timed(300, 100.0 - left, None)],
        );
        quota.owner = limit_readings::Owner {
            id,
            name: (id == 7).then(|| "ada@example.com".into()),
            mark: None,
            away,
        };
        quota
    };
    let quotas = [account(7, 80.0, false), account(8, 20.0, true)];
    let read = |choice| {
        let mut item = Item::new(Style::Percent);
        item.rows[0].provider = Some(Provider::CODEX);
        item.rows[0].account = choice;
        let copy: Item = serde_json::from_str(&serde_json::to_string(&item).unwrap()).unwrap();
        assert_eq!(copy, item);
        let labels = drawn(|ui| item.clone().options(ui, &quotas));
        assert!(labels.contains_key("Specific account"));
        assert_eq!(
            labels.contains_key("Choose account"),
            matches!(choice, AccountChoice::One(_))
        );
        texts(&resolved(Drawn::Custom, &[item], false, true, Some(&quotas)).parts).remove(0)
    };
    assert_eq!(read(AccountChoice::Lowest), "20%");
    assert_eq!(read(AccountChoice::Current), "80%");
    assert_eq!(read(AccountChoice::One(8)), "20%");
    assert_eq!(read(AccountChoice::One(9)), "--");
}

#[test]
fn the_editor_lists_the_options_of_each_style() {
    for item in every_style() {
        let labels = drawn(|ui| {
            let mut edited = item.clone();
            edited.options(ui, &[]);
            assert_eq!(edited, item, "Showing options changes nothing");
        });
        let shows = |label: &str| labels.contains_key(label);
        let double = item.style.is_double();
        assert_eq!(
            shows("Value 2") || shows("Bar 2"),
            double,
            "{:?}",
            item.style
        );
        assert_eq!(shows("Typeface"), item.style.is_text());
        assert_eq!(
            shows("AI tool"),
            item.shown_rows()[..]
                .iter()
                .any(|row| row.metric.is_limit())
        );
        assert_eq!(shows("Decimal places"), item.style == Style::Cost);
    }
    let full = vec![Item::new(Style::Dot); MAX_ITEMS];
    let labels = drawn(|ui| {
        assert_eq!(
            editor(ui, "test", "Live preview", &full, &[], &[], Look::on_card),
            None
        )
    });
    assert!(!labels["Add display item"]);
}

#[test]
fn every_option_fits_a_narrow_window_in_every_language() {
    use crate::desktop_locale::{Language, Settings};
    let root = tempfile::tempdir().unwrap();
    for language in Language::CHOICES {
        let ctx = egui::Context::default();
        let mut locale = Settings::open(root.path(), &ctx, true);
        assert!(locale.choose(language, &ctx));
        // A 340-point window less the margins around a card's own rows.
        let size = egui::vec2(250.0, 4000.0);
        for item in every_style() {
            for _ in 0..2 {
                let mut width = 0.0;
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    item.clone().options(ui, &[]);
                    editor(
                        ui,
                        "fit",
                        "Sample quota readings",
                        std::slice::from_ref(&item),
                        &[],
                        &[],
                        Look::on_card,
                    );
                    width = ui.min_rect().right();
                });
                output.textures_delta.clear();
                assert!(width <= size.x + 0.5, "{language:?} {item:?} {width}");
            }
        }
    }
}

/// A list of three texts edited with the pointer and the keyboard.
struct Typed {
    ctx: egui::Context,
    items: Vec<Item>,
}

impl Typed {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let items = ["one", "two", "three"].map(|text| {
            let mut item = Item::new(Style::CustomText);
            item.rows[0].text = text.into();
            item
        });
        Self {
            ctx,
            items: items.into(),
        }
    }

    /// Draws one frame and returns the centers of the nodes that match.
    fn frame(&mut self, events: Vec<egui::Event>, name: &str) -> Vec<egui::Pos2> {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 600.0));
        let input = egui::RawInput {
            events,
            focused: true,
            screen_rect: Some(screen),
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| {
            if let Some(edited) = editor(
                ui,
                "typed",
                "Live preview",
                &self.items,
                &[],
                &[],
                Look::on_card,
            ) {
                self.items = edited;
            }
        });
        output.textures_delta.clear();
        let tree = output.platform_output.accesskit_update.unwrap();
        let field = |node: &egui::accesskit::Node| {
            name.is_empty() && node.role() == egui::accesskit::Role::TextInput
        };
        let nodes = tree.nodes.iter().map(|(_, node)| node);
        let nodes = nodes.filter(|node| field(node) || node.label() == Some(name));
        let mut centers: Vec<_> = nodes
            .filter_map(|node| node.bounds())
            .map(|at| egui::pos2((at.x0 + at.x1) as f32 / 2.0, (at.y0 + at.y1) as f32 / 2.0))
            .collect();
        centers.sort_by(|a, b| a.x.total_cmp(&b.x));
        centers
    }

    fn drag(&mut self, from: egui::Pos2, to: egui::Pos2) {
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(
            vec![egui::Event::PointerMoved(from), button(from, true)],
            "",
        );
        self.frame(vec![egui::Event::PointerMoved(to)], "");
        self.frame(vec![button(to, false)], "");
        self.frame(vec![], "");
    }

    /// Clicks the item, its button or, without a name, the text field.
    fn click(&mut self, name: &str, index: usize) {
        self.frame(vec![], name);
        let at = self.frame(vec![], name)[index];
        self.drag(at, at);
    }

    fn type_letter(&mut self, letter: &str) {
        let end = egui::Event::Key {
            key: egui::Key::End,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![end, egui::Event::Text(letter.into())], "");
    }

    fn texts(&self) -> Vec<&str> {
        self.items.iter().map(|item| &*item.rows[0].text).collect()
    }
}

#[test]
fn an_item_can_be_duplicated_until_the_list_is_full() {
    let mut list = Typed::new();
    list.click("Custom text", 1);
    list.click("Duplicate", 0);
    assert_eq!(list.texts(), ["one", "two", "three", "two"]);
    // The copy is open now.
    list.click("Remove", 0);
    assert_eq!(list.texts(), ["one", "two", "three"]);
    list.items = vec![list.items[0].clone(); MAX_ITEMS];
    list.click("Custom text", 0);
    assert!(list.frame(vec![], "Duplicate").is_empty());
}

/// A context whose text field has the focus.
pub(in crate::windows) fn typing() -> egui::Context {
    let mut list = Typed::new();
    list.click("Custom text", 0);
    list.click("", 0);
    list.ctx
}

#[test]
fn typed_text_stays_with_its_item_wherever_the_next_click_lands() {
    let start = || {
        let mut list = Typed::new();
        list.click("Custom text", 1);
        list.click("", 0);
        list.type_letter("!");
        assert_eq!(list.texts(), ["one", "two!", "three"]);
        list
    };
    for index in 0..3 {
        let mut list = start();
        list.click("Custom text", index);
        assert_eq!(list.texts(), ["one", "two!", "three"], "{index}");
        // The next text starts from its own item.
        if index != 1 {
            list.click("", 0);
            list.type_letter("?");
            let mut expected = ["one", "two!", "three"].map(String::from);
            expected[index].push('?');
            assert_eq!(list.texts(), expected);
        }
    }
    let mut list = start();
    list.click("Remove", 0);
    assert_eq!(list.texts(), ["one", "three"]);
    list.click("Custom text", 1);
    list.click("", 0);
    let undo = egui::Event::Key {
        key: egui::Key::Z,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    };
    list.frame(vec![undo], "");
    assert_eq!(list.texts(), ["one", "three"], "Undo stays in the item");

    let mut list = start();
    list.frame(vec![], "");
    let grips = list.frame(vec![], "Custom text");
    list.drag(grips[1], grips[2] + egui::vec2(3.0, 0.0));
    assert_eq!(list.texts(), ["one", "three", "two!"]);
}

#[test]
fn typed_text_is_written_after_a_pause() {
    let mut pending = Typing::default();
    let idle = egui::Context::default();
    assert!(!pending.wait(&idle) && !pending.due(&idle) && !pending.take());
    let ctx = typing();
    let before = Instant::now();
    assert!(pending.wait(&ctx));
    let pause = Duration::from_millis(500);
    assert!((before + pause..=Instant::now() + pause).contains(&pending.0.unwrap()));
    pending.end_in(Duration::from_secs(600));
    assert!(!pending.due(&ctx));
    pending.end_in(Duration::ZERO);
    assert!(pending.due(&ctx));
    assert!(!pending.due(&ctx));
}

#[test]
fn pictures_keep_their_height_and_leave_no_handles() {
    let parts = resolved(Drawn::Custom, &every_style(), false, true, None).parts;
    for (height, dark) in [(16, true), (24, true), (36, false), (48, true), (72, false)] {
        let look = look(dark);
        let drawn = picture(&parts, height, look).unwrap();
        assert_eq!(drawn.height, height);
        assert_eq!(drawn.pixels.len() as i32, drawn.width * height);
        assert!(drawn.pixels.iter().any(|pixel| pixel[3] == 0));
        for part in &parts {
            let one = picture(std::slice::from_ref(part), height, look).unwrap();
            let empty = one.pixels.iter().all(|pixel| pixel[3] == 0);
            assert_eq!(
                empty,
                matches!(part, Part::Space(_)),
                "{part:?} at {height}"
            );
        }
        let name = format!("composition-{height}");
        keep(&name, &drawn, look.palette.card);
    }
    assert!(picture(&[], 24, look(true)).is_none());

    // The filled share of a bar follows the reading.
    let filled = |percent| {
        let bar = Part::Bars {
            icon: None,
            rows: vec![Some(percent)],
        };
        let look = Look {
            ink: Color32::WHITE,
            strength: 1.0,
            ..look(true)
        };
        let drawn = picture(&[bar], 100, look).unwrap();
        let middle = &drawn.pixels[(drawn.width * 50) as usize..][..drawn.width as usize];
        let full = middle.iter().filter(|pixel| pixel[3] > 200).count();
        (100 * full) as f64 / f64::from(drawn.width)
    };
    assert_eq!(filled(0.0), 0.0);
    for percent in [25.0, 64.0, 100.0] {
        assert!((filled(percent) - percent).abs() < 2.0, "{percent}");
    }

    #[cfg(windows)]
    {
        use crate::windows::surface::tests::handles;
        let before = handles();
        for _ in 0..40 {
            picture(&parts, 24, look(true)).unwrap();
        }
        let after = handles();
        // Each picture uses dozens of objects. Other tests hold a few of their own.
        assert!(after[0] < before[0] + 100, "{before:?} to {after:?}");
    }
}

/// Every provider's mark as the only icon on the taskbar.
#[test]
fn a_logo_fills_the_tray_and_keeps_its_colors() {
    let palette = Palette::for_dark(true);
    let icon = |id, size, look| {
        let part = [Part::Icon(Mark::Tool(Provider::find(id).unwrap()))];
        fit(&part, size, look).unwrap()
    };
    let look = Look::on_taskbar(palette, false);
    let inks = |picture: &draw::Picture| -> BTreeSet<[u8; 3]> {
        let solid = picture.pixels.iter().filter(|pixel| pixel[3] > 250);
        solid.map(|&[r, g, b, _]| [r, g, b]).collect()
    };
    let [ink, black] = [[255; 3], [0; 3]];
    for size in [16, 24, 32] {
        let claude = icon("claude", size, look);
        assert_eq!(inks(&claude), [[0xd9, 0x77, 0x57]].into(), "{size}");
        // It reaches both sides.
        let [left, _, right, _] = claude.bounds();
        assert_eq!((left, right), (0, size));
        assert!(inks(&icon("codex", size, look)).len() > 3, "a gradient");
        // One color follows the taskbar.
        assert_eq!(inks(&icon("cursor", size, look)), [ink].into());
        let light = Look::on_taskbar(palette, true);
        assert_eq!(inks(&icon("cursor", size, light)), [black].into());
        let kimi = [[0x17, 0x83, 0xff], black];
        assert!(inks(&icon("kimi", size, light)).is_subset(&kimi.into()));
    }
    // In the settings and on the Edge Dock every logo has the color of the text.
    let text = palette.text.to_array();
    let card = icon("claude", 32, Look::on_card(palette));
    assert_eq!(inks(&card), [[text[0], text[1], text[2]]].into());
    // Beside bars a logo leaves some room.
    let mark = [Part::Icon(Mark::Tool(Provider::find("cursor").unwrap()))];
    let [_, top, _, bottom] = picture(&mark, 32, look).unwrap().bounds();
    assert!((24..=26).contains(&(bottom - top)), "{top} {bottom}");
}

#[test]
fn a_logo_is_measured_once() {
    let look = look(true);
    let (name, svg) = marks::Mark::Tray("cursor").logo().unwrap();
    let side = draw::side((name, svg), look);
    assert!((1.0..1.5).contains(&side), "{side}");
    // Without its lines it couldn't be measured again.
    assert_eq!(draw::side((name, ""), look), side);
}

#[test]
fn a_logo_is_drawn_once_for_each_size_and_color() {
    let look = look(true);
    let (name, svg) = marks::Mark::Tray("cursor").logo().unwrap();
    let drawn = draw::shape((name, svg), 24, look);
    // Without its lines it couldn't be drawn again.
    assert!(Rc::ptr_eq(&drawn, &draw::shape((name, ""), 24, look)));
    let ink = Color32::RED;
    let red = draw::shape((name, svg), 24, Look { ink, ..look });
    assert_ne!(red.pixels, drawn.pixels);
    assert_eq!(draw::shape((name, svg), 30, look).width, 30);
}

#[test]
fn the_badge_covers_one_corner_and_lets_the_background_through_its_mark() {
    let palette = Palette::for_dark(true);
    let icon = |mark, look| picture(&[Part::Icon(mark)], 44, look).unwrap();
    let marks = [Mark::App, Mark::Tool(Provider::CODEX)];
    let [app, codex] = marks.map(|mark| icon(mark, Look::on_card(palette)));
    let [own, badged] = marks.map(|mark| icon(mark, Look::badged_card(palette)));
    assert_eq!(app, own);
    assert_ne!(codex, badged);
    let alpha = |x: i32, y: i32| badged.pixels[(y * badged.width + x) as usize][3];
    // The square, the upper line of its Σ, and the corner outside of it.
    assert_eq!(alpha(26, 33), 255);
    assert!(alpha(33, 29) < 60, "{}", alpha(33, 29));
    assert!(alpha(43, 43) < 128);
}

#[test]
fn an_arc_starts_at_the_top_and_goes_clockwise() {
    let arc = |share| {
        let mut picture = draw::Picture::new(40, 40);
        picture.arc([20.0; 2], 15.0, share, 4.0, (Color32::WHITE, 1.0));
        [[30, 9], [30, 30], [9, 30], [9, 9]].map(|[x, y]| picture.pixels[y * 40 + x][3] > 200)
    };
    assert_eq!(arc(0.25), [true, false, false, false]);
    assert_eq!(arc(0.75), [true, true, true, false]);
    assert_eq!(arc(1.0), [true; 4]);
}

#[test]
fn every_provider_has_a_readable_mark_at_the_smallest_tray_size() {
    for light in [false, true] {
        let look = Look::on_taskbar(Palette::for_dark(!light), light);
        for size in [16, 20, 24, 32] {
            let mut sheet = draw::Picture::new((size + 8) * 9, (size + 8) * 4);
            for (index, entry) in CATALOG.iter().enumerate() {
                let id = entry.adapters.first().unwrap_or(&entry.id);
                let provider = Provider::find(id).unwrap();
                let icon = fit(&[Part::Icon(Mark::Tool(provider))], size, look).unwrap();
                let ink: u32 = icon.pixels.iter().map(|pixel| u32::from(pixel[3])).sum();
                assert!(ink > 255 * (size * size) as u32 / 12, "{} {size}", entry.id);
                let at = |place: usize| place as i32 * (size + 8) + 4;
                sheet.put(&icon, at(index % 9), at(index / 9));
            }
            let name = format!("tray-logos-{size}-{light}");
            let back = Color32::from_gray(if light { 238 } else { 28 });
            keep(&name, &sheet, back);
        }
    }
}

#[test]
fn an_added_item_shows_what_is_left_and_every_device() {
    for style in [Style::Percent, Style::LiveRate] {
        let [added, preset] = [Item::added(style), Item::new(style)];
        assert_eq!(added.rows[0].value, Value::Remaining);
        assert!(added.rows[0].rate_all_devices);
        // A ready display follows the choice for all limits.
        assert_eq!(preset.rows[0].value, Value::Follow);
        assert!(!preset.rows[0].rate_all_devices);
    }
}
