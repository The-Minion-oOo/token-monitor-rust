use super::*;
use crate::desktop_look::rows::drawn;
use crate::live_rate::Reading;
use crate::windows::{
    appearance::Palette,
    limit_readings::tests::quota,
    surface::tests::{handles, picture as canvas},
    surface_facts::tests::with_facts,
};
use egui::Color32;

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
        (Style::LiveRate, "42.4 tok/s"),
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
    assert_eq!(with(Style::Cost, &all_time), "$12.3");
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
    assert_eq!(texts(&read(Drawn::LiveRate, false, true)), ["42.4 tok/s"]);
    assert_eq!(texts(&read(Drawn::LiveRate, false, false)), ["42.4/tok/s"]);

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
        [codex, "Claude Code · 5h 78% left · 7d 57% left"]
    );
    assert_eq!(rows(Drawn::WeeklyBars, false), [codex]);
    assert_eq!(
        rows(Drawn::SessionBars, true),
        ["Codex · 5h 36% used · 7d 91% used"]
    );
    assert_eq!(rows(Drawn::LiveRate, false), ["Live rate · 42.4 tok/s"]);
    assert!(rows(Drawn::Custom, false).is_empty());
    let empty = resolved(Drawn::Limits, &[], false, false, Some(&[]));
    assert_eq!(empty.rows, ["No recent limit reading"]);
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
                canvas(&name, (size, size), |dc| {
                    icon.paint(dc, 0, 0, Color32::from_gray(28));
                });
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
    assert_eq!(items[0].rows[0].decimals, Some(2));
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
        assert_eq!(shows("Second row"), double, "{:?}", item.style);
        assert_eq!(shows("Font"), item.style.is_text());
        assert_eq!(
            shows("AI tool"),
            item.shown_rows()[..]
                .iter()
                .any(|row| row.metric.is_limit())
        );
        assert_eq!(shows("Decimals"), item.style == Style::Cost);
    }
    let full = vec![Item::new(Style::Dot); MAX_ITEMS];
    let labels = drawn(|ui| assert_eq!(editor(ui, "test", &full, &[]), None));
    assert!(!labels["Add display item"]);
}

#[test]
fn typed_text_is_saved_once_when_the_field_loses_the_focus() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut items = vec![Item::new(Style::CustomText)];
    let mut saves = 0;
    let mut frame = |events| {
        let input = egui::RawInput {
            events,
            focused: true,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            if let Some(edited) = editor(ui, "typed", &items, &[]) {
                items = edited;
                saves += 1;
            }
        });
        output.textures_delta.clear();
        let tree = output.platform_output.accesskit_update.unwrap();
        (tree, items[0].rows[0].text.clone(), saves)
    };
    let act = |tree: &egui::accesskit::TreeUpdate, action, role, label: Option<&str>| {
        let matches = |node: &egui::accesskit::Node| {
            node.role() == role && label.is_none_or(|label| node.label() == Some(label))
        };
        let node = tree.nodes.iter().find(|(_, node)| matches(node)).unwrap();
        let request = egui::accesskit::ActionRequest {
            action,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: node.0,
            data: None,
        };
        vec![egui::Event::AccessKitActionRequest(request)]
    };
    use egui::accesskit::{Action, Role};
    let (tree, ..) = frame(vec![]);
    frame(act(&tree, Action::Click, Role::Button, Some("Custom text")));
    let (tree, ..) = frame(vec![]);
    frame(act(&tree, Action::Focus, Role::TextInput, None));
    for letter in ["a", "b", "c"] {
        let (_, text, saves) = frame(vec![egui::Event::Text(letter.into())]);
        assert_eq!((&*text, saves), ("Text", 0));
    }
    ctx.memory_mut(|memory| memory.stop_text_input());
    let (_, text, saves) = frame(vec![]);
    assert_eq!(saves, 1);
    assert!(text.contains("abc"), "{text}");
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
        canvas(&name, (drawn.width, height), |dc| {
            drawn.paint(dc, 0, 0, look.palette.card);
        });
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

    let before = handles();
    for _ in 0..40 {
        picture(&parts, 24, look(true)).unwrap();
    }
    let after = handles();
    // Each picture uses dozens of objects. Other tests hold a few of their own.
    assert!(after[0] < before[0] + 100, "{before:?} to {after:?}");
}
