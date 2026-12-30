use super::*;
use crate::desktop_locale;
use crate::usage::Config;
use crate::windows::Options;
use crate::windows::appearance::{Settings as Appearance, TextSize};
use eframe::egui::{Event as Input, Key, Modifiers, Pos2, RawInput, Rect, Shape};
use std::sync::mpsc;

/// Two materials that the setup offers here.
const MATERIALS: [Background; 2] = if cfg!(windows) {
    [Background::Accent, Background::Mica]
} else {
    [Background::Transparent, Background::Solid]
};

const CHOICES: Choices = Choices {
    language: Language::English,
    currency: "USD",
    presence: Presence {
        main: true,
        dock: false,
        tray: true,
    },
    material: Some(MATERIALS[0]),
    theme: Choice::System,
    accent: Some(0),
    cadence: Cadence::Live,
    login: Some(false),
    updates: false,
};

fn quota(service: Service, accounts: usize, left: &[Option<f64>]) -> Reading {
    Reading {
        service,
        accounts,
        left: left.to_vec(),
    }
}

fn totals(used: &[(Tool, u128)]) -> Option<ByTool<u128>> {
    let mut totals = crate::usage::empty_tool_counts();
    for &(tool, tokens) in used {
        totals[tool.index()] = tokens;
    }
    Some(totals)
}

fn key(key: Key) -> Input {
    Input::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

/// Draws one frame and returns what happened with every text and whether it was cut.
fn draw(
    ctx: &Context,
    view: &mut View,
    time: f64,
    events: Vec<Input>,
) -> (Option<Event>, Vec<(String, Rect, bool)>, bool) {
    install_sans(ctx);
    let mut event = None;
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, view::SIZE)),
        time: Some(time),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| event = event.or(view.window(ui)));
    output.textures_delta.clear();
    let again = output
        .viewport_output
        .values()
        .any(|output| output.repaint_delay.is_zero());
    let texts = output.shapes.iter().filter_map(|shape| match &shape.shape {
        Shape::Text(text) => {
            let place = shape.shape.visual_bounding_rect();
            Some((text.galley.job.text.clone(), place, text.galley.elided))
        }
        _ => None,
    });
    (event, texts.collect(), again)
}

fn click(at: Pos2) -> [Vec<Input>; 2] {
    [true, false].map(|pressed| {
        vec![
            Input::PointerMoved(at),
            Input::PointerButton {
                pos: at,
                button: eframe::egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]
    })
}

#[test]
fn only_a_new_installation_opens_the_setup_until_it_is_finished() {
    let root = tempfile::tempdir().unwrap();
    let open = |new| {
        let (sender, _) = mpsc::channel();
        Setup::open(root.path(), sender, new)
    };
    // An earlier version left other files here, but none for the setup.
    assert!(!open(false).is_due());
    assert!(!root.path().join("setup.json").exists());

    assert!(open(true).is_due());
    // The app was closed before the last step.
    let mut again = open(false);
    assert!(again.is_due());
    again.save(true).unwrap();
    assert!(!again.is_due() && !open(false).is_due());

    std::fs::write(root.path().join("setup.json"), "{").unwrap();
    assert!(!open(false).is_due());
}

#[test]
fn hiding_the_main_window_keeps_the_tray_icon_and_the_other_way_round() {
    let both = CHOICES.presence;
    let tray_only = Presence {
        main: false,
        ..both
    };
    assert_eq!(both.toggled(Surface::Main), tray_only);
    let window_only = Presence {
        tray: false,
        ..both
    };
    assert_eq!(both.toggled(Surface::Tray), window_only);
    assert_eq!(window_only.toggled(Surface::Main), tray_only);
    assert_eq!(tray_only.toggled(Surface::Tray), window_only);
    assert!(tray_only.toggled(Surface::Dock).dock);
}

#[test]
fn a_replay_only_changes_the_look_that_was_chosen() {
    let restyle = CHOICES.restyle(&CHOICES, true);
    assert_eq!(restyle.material, Some(MATERIALS[0]));
    assert_eq!(restyle.theme, Some(Choice::System));
    assert_eq!(restyle.accent, Some(ACCENTS[0].1));
    assert_eq!(CHOICES.restyle(&CHOICES, false), Restyle::default());
    let other = Choices {
        material: Some(MATERIALS[1]),
        ..CHOICES
    };
    let only = Restyle {
        material: Some(MATERIALS[1]),
        ..Restyle::default()
    };
    assert_eq!(other.restyle(&CHOICES, false), only);
}

#[test]
fn a_tried_look_is_saved_only_when_it_is_kept() {
    let root = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let mut appearance = Appearance::open(root.path(), &ctx);
    let before = appearance.look();
    let rose = Restyle {
        material: Some(MATERIALS[1]),
        theme: Some(Choice::Dark),
        accent: Some(ACCENTS[5].1),
    };
    appearance.try_look(&ctx, Some(rose));
    let tried = (Some(MATERIALS[1]), Choice::Dark, ACCENTS[5].1[0]);
    assert_eq!(appearance.look(), tried);
    appearance.poll(&ctx);
    assert!(!root.path().join("appearance.json").exists());
    appearance.try_look(&ctx, None);
    assert_eq!(appearance.look(), before);

    assert!(appearance.keep_look(&ctx, rose));
    assert_eq!(Appearance::open(root.path(), &ctx).look(), tried);
    // The light accent belongs to the light theme.
    let light = Restyle {
        theme: Some(Choice::Light),
        ..rose
    };
    assert!(appearance.keep_look(&ctx, light));
    assert_eq!(appearance.look().2, ACCENTS[5].1[1]);
}

#[test]
fn tools_are_found_by_usage_and_limits() {
    let month = totals(&[(Tool::Codex, 900), (Tool::Claude, 100)]);
    let earlier = totals(&[(Tool::Codex, 5000), (Tool::Gemini, 40)]);
    let other = Service::Provider("openrouter", "OpenRouter");
    let found = Discovery::new(
        Scan::Partial,
        month,
        earlier,
        [
            quota(
                Service::Tool(Tool::Claude),
                2,
                &[Some(80.0), None, Some(35.0)],
            ),
            quota(other, 0, &[None]),
        ],
    );
    let services: Vec<_> = found.tools.iter().map(|found| found.service).collect();
    let [codex, claude, gemini] = [Tool::Codex, Tool::Claude, Tool::Gemini].map(Service::Tool);
    assert_eq!(services, [codex, claude, other, gemini]);
    assert_eq!(found.tokens, 1000);
    let claude = found.tools[1];
    assert_eq!((claude.accounts, claude.left), (2, Some(35.0)));
    // Older usage alone is no limit.
    assert!(!found.tools[3].limits && found.tools[3].tokens == 0);
}

#[test]
fn every_step_fits_the_window_in_every_language() {
    let root = tempfile::tempdir().unwrap();
    let area = Rect::from_min_size(Pos2::ZERO, view::SIZE);
    let many: Vec<_> = Tool::ALL.into_iter().take(15).collect();
    let used: Vec<_> = many.iter().map(|&tool| (tool, 1_234_567_u128)).collect();
    let limited = || {
        [
            quota(Service::Tool(Tool::Claude), 3, &[Some(35.0)]),
            quota(Service::Provider("openrouter", "OpenRouter"), 1, &[None]),
        ]
    };
    let found = [
        Discovery::default(),
        Discovery::new(Scan::Done, None, None, []),
        Discovery::new(Scan::Partial, totals(&used[..3]), None, limited()),
        Discovery::new(Scan::Done, totals(&used), None, limited()),
    ];
    let mut wrong = std::collections::BTreeSet::new();
    for language in Language::CHOICES {
        for dark in [false, true] {
            let ctx = Context::default();
            let mut locale = desktop_locale::Settings::open(root.path(), &ctx, true);
            locale.preview(language, &ctx);
            let mut appearance = Appearance::open(root.path(), &ctx);
            let theme = if dark { Choice::Dark } else { Choice::Light };
            let look = Restyle {
                theme: Some(theme),
                ..Restyle::default()
            };
            appearance.try_look(&ctx, Some(look));
            TextSize::default().apply(&ctx);
            let mut time = 0.0;
            for found in &found {
                for wsl in [Some(false), Some(true)] {
                    let mut view = View::new(false, CHOICES, wsl);
                    view.found = found.clone();
                    view.failed = true;
                    for step in 0..4 {
                        for _ in 0..3 {
                            time += 1.0;
                            let (_, texts, _) = draw(&ctx, &mut view, time, Vec::new());
                            assert!(!texts.is_empty());
                            for (text, place, cut) in texts {
                                let fits = area.contains_rect(place) || !place.is_finite();
                                // The menu cuts off a long name of a currency.
                                if (cut && !text.starts_with("USD - ")) || !fits {
                                    wrong.insert(format!("{language:?} {step} {text:?} {place:?}"));
                                }
                            }
                        }
                        draw(&ctx, &mut view, time, vec![key(Key::ArrowRight)]);
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn the_steps_follow_the_buttons_and_the_keyboard_and_end_still() {
    let root = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let _locale = desktop_locale::Settings::open(root.path(), &ctx, true);
    let _appearance = Appearance::open(root.path(), &ctx);
    let mut view = View::new(true, CHOICES, None);
    view.found = Discovery::new(Scan::Done, totals(&[(Tool::Codex, 900)]), None, []);
    let mut time = 0.0;
    // A slower press is no click.
    let mut frame = |view: &mut View, events| {
        time += 0.3;
        draw(&ctx, view, time, events)
    };
    let has = |texts: &[(String, Rect, bool)], text: &str| texts.iter().any(|t| t.0 == text);
    let place = |texts: &[(String, Rect, bool)], text: &str| {
        let found = texts.iter().find(|t| t.0 == text);
        found
            .unwrap_or_else(|| panic!("{text} {texts:?}"))
            .1
            .center()
    };
    let (_, texts, _) = frame(&mut view, Vec::new());
    assert!(has(&texts, "Skip") && !has(&texts, "Back"));
    for events in click(place(&texts, "Get Started")) {
        frame(&mut view, events);
    }
    frame(&mut view, vec![key(Key::Enter)]);
    let mut texts = Vec::new();
    for _ in 0..3 {
        texts = frame(&mut view, Vec::new()).1;
    }
    for events in click(place(&texts, "Edge Dock")) {
        frame(&mut view, events);
    }
    assert!(view.now.presence.dock);
    for events in click(place(&texts, "Continue")) {
        frame(&mut view, events);
    }
    let mut again = true;
    for _ in 0..4 {
        (_, texts, again) = frame(&mut view, Vec::new());
    }
    assert!(!again, "the last step keeps drawing");
    // A first setup ends here, a replay can still be left.
    assert!(has(&texts, "Back") && !has(&texts, "Skip"));
    let looks = click(place(&texts, Language::English.text(MATERIALS[1].label())))
        .map(|events| frame(&mut view, events).0);
    assert_eq!(looks, [None, Some(Event::Try)]);
    assert_eq!(view.now.material, Some(MATERIALS[1]));
    let done = click(place(&texts, "Enter Token Monitor")).map(|events| frame(&mut view, events).0);
    assert_eq!(done, [None, Some(Event::Finish)]);

    let mut view = View::new(false, CHOICES, None);
    assert_eq!(
        frame(&mut view, vec![key(Key::Escape)]).0,
        Some(Event::Skip)
    );
}

#[test]
fn tab_goes_through_the_choices_of_a_step_before_its_buttons() {
    let root = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    ctx.enable_accesskit();
    let _locale = desktop_locale::Settings::open(root.path(), &ctx, true);
    let _appearance = Appearance::open(root.path(), &ctx);
    let mut view = View::new(false, CHOICES, None);
    let mut time = 0.0;
    let mut focused = |events| {
        time += 0.3;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, view::SIZE)),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            view.window(ui);
        });
        output.textures_delta.clear();
        let tree = output.platform_output.accesskit_update.unwrap();
        let mut nodes = tree.nodes.iter();
        let node = nodes.find(|(id, _)| *id == tree.focus);
        node.and_then(|(_, node)| node.label().map(str::to_owned))
    };
    for _ in 0..2 {
        focused(vec![key(Key::ArrowRight)]);
    }
    let mut order = Vec::new();
    for _ in 0..7 {
        focused(vec![key(Key::Tab)]);
        order.extend(focused(Vec::new()));
    }
    let choices = [
        "Interface language",
        "Main Window",
        "Edge Dock",
        "System Tray",
    ];
    assert_eq!(order[..4], choices, "{order:?}");
    assert_eq!(order[4..], ["Continue", "Skip", "Back"]);
}

fn options(root: &Path) -> Options {
    Options {
        config: Config::fixture(root),
        benchmark: true,
        plugins_safe_mode: false,
        claude_statusline: false,
        claude_history_profile: None,
        tray_start: false,
        hub: None,
        isolated_profile: true,
        new_profile: false,
        scanner_override: None,
    }
}

#[test]
fn a_new_installation_waits_for_the_setup_and_a_replay_takes_back_what_was_tried() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("usage");
    std::fs::create_dir(&state).unwrap();
    std::fs::write(state.join("setup.json"), r#"{"completed":false}"#).unwrap();
    let ctx = Context::default();
    let mut app = TrayApp::new(ctx.clone(), options(root.path()), None).unwrap();
    assert!(app.setup.holds_main() && !app.visible);
    app.set_visible(&ctx, true);
    assert!(!app.visible, "the setup comes first");
    app.setup.edit(&ctx, |view| {
        view.now = Choices {
            language: Language::Spanish,
            currency: "EUR",
            theme: Choice::Dark,
            accent: Some(1),
            cadence: Cadence::Every15Minutes,
            presence: Presence {
                main: true,
                dock: true,
                tray: false,
            },
            ..view.now
        };
        true
    });
    assert!(!app.collection_settings.auto_prices());
    app.handle_setup(Event::Finish, &ctx);
    assert!(!app.setup.shown() && !app.setup.is_due() && app.visible);
    assert!(app.collection_settings.auto_prices());
    let chosen = app.setup_choices(None);
    assert_eq!(
        (chosen.language, chosen.currency),
        (Language::Spanish, "EUR")
    );
    assert_eq!((chosen.theme, chosen.accent), (Choice::Dark, Some(1)));
    assert_eq!(chosen.material, Some(MATERIALS[0]));
    assert!(chosen.cadence == Cadence::Every15Minutes);
    assert!(chosen.presence.main && chosen.presence.dock && !chosen.presence.tray);
    drop(app);

    // The next start finds it finished, with every choice saved.
    let ctx = Context::default();
    let mut app = TrayApp::new(ctx.clone(), options(root.path()), None).unwrap();
    assert!(!app.setup.shown() && app.visible);
    assert_eq!(app.setup_choices(None), chosen);
    // A replay leaves the choice made since then alone.
    app.collection_settings.set_auto_prices(false);
    app.handle_setup(Event::Replay, &ctx);
    assert!(app.setup.shown() && !app.setup.holds_main());
    app.setup.edit(&ctx, |view| {
        view.now.language = Language::Korean;
        view.now.theme = Choice::Light;
        true
    });
    app.handle_setup(Event::Try, &ctx);
    assert_eq!(app.setup_choices(None).language, Language::Korean);
    app.handle_setup(Event::Skip, &ctx);
    assert_eq!(app.setup_choices(None), chosen);
    assert!(app.visible && !app.setup.shown());
    assert!(!app.collection_settings.auto_prices());
}

#[test]
fn a_choice_that_cannot_be_saved_keeps_the_setup_open() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("usage");
    std::fs::create_dir(&state).unwrap();
    std::fs::write(state.join("setup.json"), r#"{"completed":false}"#).unwrap();
    // A folder in its place makes the file unwritable.
    std::fs::create_dir(state.join("display-currency.json")).unwrap();
    let ctx = Context::default();
    let mut app = TrayApp::new(ctx.clone(), options(root.path()), None).unwrap();
    app.setup.edit(&ctx, |view| {
        view.now.currency = "EUR";
        view.now.theme = Choice::Dark;
        true
    });
    app.handle_setup(Event::Finish, &ctx);
    assert!(app.setup.shown() && app.setup.open.as_ref().unwrap().lock().unwrap().failed);
    assert_eq!(app.setup_choices(None).theme, Choice::Dark);
    // The next start would open it again.
    assert!(app.setup.is_due());
    let saved = std::fs::read_to_string(state.join("setup.json")).unwrap();
    assert_eq!(saved, r#"{"completed":false}"#);
    app.handle_setup(Event::Skip, &ctx);
    assert!(!app.setup.shown() && app.visible);
    // The look had been saved.
    assert_eq!(app.setup_choices(None).theme, Choice::Dark);
}
