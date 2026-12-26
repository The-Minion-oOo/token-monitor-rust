use super::list::{List, Parts};
use super::*;
use crate::windows::hub_receiver::{AccountProvider, Receiver};
use crate::windows::limit_credentials::Credentials;
use crate::windows::limit_providers::CATALOG;
use crate::windows::tool_limits::{self, Reports};
use egui::accesskit::{Action, ActionRequest, Node, Role, TreeId};

const SECRET: &str = "sk-fixture-value";

/// One window that keeps its state between frames.
struct Screen {
    ctx: egui::Context,
    size: egui::Vec2,
    nodes: Vec<(egui::accesskit::NodeId, Node)>,
    text: String,
    repaint: Duration,
}

impl Screen {
    fn new(width: f32) -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        Self {
            ctx,
            size: vec2(width, 2400.0),
            nodes: Vec::new(),
            text: String::new(),
            repaint: Duration::MAX,
        }
    }

    fn frame(&mut self, events: Vec<egui::Event>, mut add: impl FnMut(&mut Ui)) {
        let input = egui::RawInput {
            events,
            focused: true,
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| add(ui));
        output.textures_delta.clear();
        self.nodes = output.platform_output.accesskit_update.unwrap().nodes;
        // They come in no fixed order, and the first of a name is the upper one.
        let top = |node: &Node| node.bounds().map_or(0.0, |bounds| bounds.y0);
        self.nodes.sort_by(|a, b| top(&a.1).total_cmp(&top(&b.1)));
        self.repaint = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        self.text.clear();
        for shape in &output.shapes {
            if let egui::Shape::Text(text) = &shape.shape {
                self.text.push_str(text.galley.text());
                self.text.push('\n');
            }
        }
        let tree = format!("{:?}{:?}", self.nodes, output.platform_output.commands);
        assert!(!tree.contains(SECRET) && !self.text.contains(SECRET));
    }

    fn find(&self, name: &str) -> Option<&(egui::accesskit::NodeId, Node)> {
        let label = |id: &egui::accesskit::NodeId| {
            let label = self.nodes.iter().find(|(node, _)| node == id)?;
            label.1.label().or(label.1.value())
        };
        let named = self.nodes.iter().filter(|(_, node)| {
            let own = node.label().or(node.labelled_by().first().and_then(label));
            own == Some(name) && node.role() != Role::Label && !node.is_disabled()
        });
        // The nodes have no order. The first one is the topmost.
        let top = |node: &Node| node.bounds().map_or(0.0, |rect| rect.y0);
        named.min_by(|(_, a), (_, b)| top(a).total_cmp(&top(b)))
    }

    fn click(&mut self, name: &str, mut add: impl FnMut(&mut Ui)) {
        let target = self.find(name).unwrap_or_else(|| panic!("no {name}")).0;
        let click = ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: target,
            data: None,
        };
        self.frame(vec![egui::Event::AccessKitActionRequest(click)], &mut add);
        // What opened is drawn, and a menu that closed is gone.
        for _ in 0..2 {
            self.frame(Vec::new(), &mut add);
        }
    }

    fn type_in(&mut self, name: &str, text: &str, mut add: impl FnMut(&mut Ui)) {
        let target = self.find(name).unwrap_or_else(|| panic!("no {name}")).0;
        let focus = ActionRequest {
            action: Action::Focus,
            target_tree: TreeId::ROOT,
            target_node: target,
            data: None,
        };
        self.frame(vec![egui::Event::AccessKitActionRequest(focus)], &mut add);
        self.frame(vec![egui::Event::Text(text.into())], &mut add);
        self.frame(Vec::new(), &mut add);
    }
}

/// The settings of a generated profile.
struct Profile {
    root: tempfile::TempDir,
    list: List,
    providers: Providers,
    credentials: Credentials,
    reports: Reports,
    hub: Receiver,
    history_closed: bool,
    changes: usize,
}

impl Profile {
    fn new(enabled: &[&str]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let found = Some(enabled.to_vec());
        Self {
            list: List::default(),
            providers: Providers::start(root.path(), Default::default(), None, found),
            credentials: Credentials::open(root.path()),
            reports: Reports::default(),
            hub: Receiver::open(root.path(), &Default::default()),
            history_closed: false,
            changes: 0,
            root,
        }
    }

    fn ui(&mut self, ui: &mut Ui, accounts: &[Account]) {
        let mut parts = Parts {
            providers: &mut self.providers,
            credentials: &mut self.credentials,
            reports: &mut self.reports,
            hub: &mut self.hub,
            accounts,
            history_closed: self.history_closed,
        };
        self.changes += usize::from(self.list.ui(ui, &mut parts, |_, _| ()));
    }
}

#[test]
fn details_follow_the_language_and_other_texts_stay() {
    let shown = |language: Language, text| language.refill(&DETAILS, text);
    for (text, spanish) in [
        (
            "12 of 40 credits used · 28 remaining",
            "12 de 40 créditos usados · 28 restantes",
        ),
        (
            "$5.00 used of $20.00 purchased",
            "$5.00 usados de $20.00 comprados",
        ),
        ("$5.00 used of $20.00", "$5.00 usados de $20.00"),
        ("$1.50 remaining of $2.00", "$1.50 restantes de $2.00"),
        ("0.5 of 3 EUR used", "0.5 de 3 EUR usados"),
        (
            "140% used · 7 of 5 requests used",
            "140% usados · 7 de 5 solicitudes usadas",
        ),
        (
            "12.5% of $20 · $17.50 remaining",
            "12.5% de $20 · $17.50 restantes",
        ),
        (
            "¥3.00 spent this month · ¥9.00 spent in total",
            "¥3.00 gastados este mes · ¥9.00 gastados en total",
        ),
        ("Monthly tool allowance", "Cuota mensual de herramientas"),
        ("Kimi 12% · Code 3%", "Kimi 12% · Code 3%"),
        // Another computer or a service can send any text.
        ("Paid by the team used", "Paid by the team used"),
        ("", ""),
    ] {
        assert_eq!(shown(Language::Spanish, text), spanish);
        assert_eq!(shown(Language::English, text), text);
    }
    for template in DETAILS {
        assert_ne!(Language::Japanese.phrase(template), template);
    }
}

#[test]
fn the_settings_say_that_the_history_is_not_saved_now() {
    let mut profile = Profile::new(&["kimi"]);
    let mut screen = Screen::new(420.0);
    for closed in [false, true] {
        profile.history_closed = closed;
        screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
        assert_eq!(screen.text.contains(list::HISTORY_CLOSED), closed);
    }
}

fn state(id: &str, status: Status, windows: Vec<Window>) -> State {
    let provider = Provider::find(id).unwrap();
    let quota = Quota::read(provider, Utc::now(), TimeDelta::minutes(5), windows);
    State {
        provider,
        status,
        quota: (!quota.windows.is_empty()).then_some(quota),
        account: None,
        signed_in: id == "codex",
    }
}

/// Two accounts, a provider with one, one that waits and one that isn't set up.
fn sample() -> Vec<Account> {
    let now = Utc::now();
    let timed = |minutes, used| {
        let reset = now + TimeDelta::minutes(i64::from(minutes) / 2) + TimeDelta::seconds(20);
        Window::timed(minutes, used, Some(reset))
    };
    let mut codex = state(
        "codex",
        Status::Ready,
        vec![
            timed(300, 64.0),
            timed(10080, 12.0),
            timed(300, 5.0).pool(Some("Spark")),
        ],
    );
    let quota = codex.quota.as_mut().unwrap();
    quota.accounts.push(limit_readings::Account {
        plan: Some("Plus".into()),
        credits: Some("12.50".into()),
        reset_credits: Some(2),
        ..Default::default()
    });
    let kimi = |slot, used| State {
        account: Some(slot),
        ..state("kimi", Status::Ready, vec![timed(10080, used)])
    };
    let states = vec![
        codex,
        kimi(3, 95.0),
        kimi(4, 20.0),
        state("deepseek", Status::Pending, Vec::new()),
        state("zai", Status::NotSetUp, Vec::new()),
    ];
    let name = |slot: Option<u64>| (slot == Some(4)).then(|| "work@example.com".to_owned());
    accounts(states, |slot, _| (None, name(slot)))
}

#[test]
fn the_page_names_each_account_and_says_which_way_a_percentage_counts() {
    let mut screen = Screen::new(420.0);
    let accounts = sample();
    let mut asked = Vec::new();
    for _ in 0..4 {
        screen.frame(Vec::new(), |ui| asked.extend(page(ui, &accounts)));
    }
    for text in [
        "Codex",
        "Plus",
        "Session",
        "36% left",
        "Weekly",
        "88% left",
        "Spark Session",
        "95% left",
        "Credits",
        "12.50",
        "2 resets",
        "Reset 2h 30m",
        "2 accounts",
        "Account 1",
        "work@example.com",
        "Not signed in",
        "Updated just now",
    ] {
        assert!(screen.text.lines().any(|line| line == text), "{text}");
    }
    let rows: Vec<_> = accounts.iter().map(|own| own.rows(&screen.ctx)).collect();
    // A benchmark reads what the page draws.
    for row in rows.iter().flatten() {
        assert!(screen.text.lines().any(|line| line == row), "{row}");
    }
    let spark = ["Spark Session", "95% left", "Reset 2h 30m"];
    assert_eq!(rows[0][6..9], spark);
    assert_eq!(rows[0][9..], ["Credits", "12.50", "2 resets"]);
    assert!(asked.is_empty());
    // The countdowns are drawn again within a minute and nothing sooner.
    assert!(
        screen.repaint >= Duration::from_secs(30),
        "{:?}",
        screen.repaint
    );
    limit_settings::tests::mask(&screen.ctx);
    screen.click("Refresh Kimi", |ui| asked.extend(page(ui, &accounts)));
    assert_eq!(asked, ["kimi"]);
    assert!(screen.text.contains("w***k@example.com") && !screen.text.contains("work@"));
}

#[test]
fn a_mark_shows_which_codex_account_is_signed_in_here() {
    let here = state("codex", Status::Ready, vec![Window::timed(300, 1.0, None)]);
    let other = State {
        signed_in: false,
        ..here.clone()
    };
    let mut screen = Screen::new(420.0);
    let mut marks = |states: Vec<State>| {
        let accounts = accounts(states, |_, _| (None, None));
        screen.frame(vec![], |ui| _ = page(ui, &accounts));
        let names = screen.nodes.iter().filter_map(|(_, node)| node.value());
        let marks = names.filter(|name| name.ends_with(" · Local"));
        marks.map(ToOwned::to_owned).collect::<Vec<_>>()
    };
    assert_eq!(
        marks(vec![other.clone(), here.clone()]),
        ["Account 2 · Local"]
    );
    // The only account needs no mark.
    assert!(marks(vec![here]).is_empty());
    assert!(marks(vec![other.clone(), other]).is_empty());
}

#[test]
fn the_only_third_party_account_goes_by_its_own_name() {
    let mut screen = Screen::new(420.0);
    let mut seen = |ids: &[&str], name: Option<&str>| {
        let states = ids.iter().map(|id| state(id, Status::Ready, Vec::new()));
        let accounts = accounts(states.collect(), |_, _| (None, name.map(Into::into)));
        let mut headings = Vec::new();
        screen.frame(Vec::new(), |ui| {
            headings = [false, true]
                .map(|names| accounts[0].heading(ui, names))
                .into();
            provider(ui, &accounts);
        });
        headings.push(screen.text.lines().next().unwrap_or_default().to_owned());
        headings
    };
    let general = "Third-party APIs";
    assert_eq!(
        seen(&["custom-balance"], Some("Relay")),
        ["Relay", "Third-party APIs · Relay", "Relay"]
    );
    assert_eq!(seen(&["custom-balance"], None), [general; 3]);
    assert_eq!(seen(&["kimi"], Some("Relay")), ["Kimi"; 3]);
    let both = seen(&["newapi-key", "sub2api"], Some("Relay"));
    assert_eq!(both[2], general);
}

#[test]
fn accounts_show_the_logo_of_the_service_behind_them() {
    let logos = |ids: &[&str], home: bool| {
        let window = Window::timed(300, 40.0, Some(Utc::now() + TimeDelta::hours(2)));
        let states = ids
            .iter()
            .map(|id| state(id, Status::Ready, vec![window.clone()]));
        let accounts = accounts(states.collect(), |_, _| (None, None));
        let mut screen = Screen::new(420.0);
        screen.frame(Vec::new(), |ui| {
            if home {
                let options = compact::Options {
                    display: Default::default(),
                    highlight: false,
                    most: 5,
                    names: false,
                    ordered: false,
                    dashboard: false,
                };
                compact::dashboard(ui, &accounts, options, 0.0);
            } else {
                provider(ui, &accounts);
            }
        });
        let textures = screen.ctx.tex_manager();
        let mut names: Vec<_> = textures
            .read()
            .allocated()
            .map(|(_, texture)| texture.name.clone())
            .filter(|name| !name.contains("font"))
            .collect();
        names.sort();
        names
    };
    assert_eq!(logos(&["kimi"], false), ["kimi"]);
    // The heading has the logo that all the accounts share, or the general one.
    assert_eq!(logos(&["newapi-account", "newapi-key"], false), ["newapi"]);
    let mixed = ["newapi-key", "sub2api", "custom-balance"];
    let each = ["newapi", "sub2api", "thirdparty"];
    assert_eq!(logos(&mixed, false), each);
    assert_eq!(logos(&mixed, true), each);
    // Grok Build has its own logo here, and xAI's in the rows of Home and the Dashboard.
    assert_eq!(logos(&["grok"], false), ["grok"]);
    assert_eq!(logos(&["grok"], true), ["xai"]);
    // These are the limits of the Gemini app, not of Gemini CLI.
    assert_eq!(logos(&["gemini"], false), ["gemini"]);
    assert_eq!(logos(&["zed"], false), ["zed"]);
}

#[test]
fn a_failure_keeps_the_last_reading_and_a_passed_reset_shows_no_percentage() {
    let mut screen = Screen::new(420.0);
    let mut old = state(
        "claude",
        Status::Unavailable,
        vec![Window::timed(
            300,
            40.0,
            Some(Utc::now() - TimeDelta::seconds(5)),
        )],
    );
    let quota = old.quota.as_mut().unwrap();
    quota.checked = Utc::now() - TimeDelta::seconds(7 * 60 + 40);
    let mut accounts = accounts(vec![old], |_, _| (None, None));
    screen.frame(Vec::new(), |ui| {
        page(ui, &accounts);
    });
    assert_eq!(accounts[0].rows(&screen.ctx)[1..], ["—", "Reset now"]);
    for text in ["Stale · 8m ago", "—", "Reset now"] {
        assert!(screen.text.lines().any(|line| line == text), "{text}");
    }
    let quota = accounts[0].quota.as_mut().unwrap();
    quota.checked = Utc::now() - TimeDelta::minutes(100);
    screen.frame(Vec::new(), |ui| {
        page(ui, &accounts);
    });
    assert!(screen.text.contains("Stale · 2h ago"), "{}", screen.text);
    assert!(!screen.text.contains('%'));
}

#[test]
fn home_and_the_dashboard_put_the_lowest_first_until_there_is_an_order() {
    let accounts = sample();
    let names = |options| {
        let mut screen = Screen::new(420.0);
        screen.frame(Vec::new(), |ui| {
            compact::dashboard(ui, &accounts, options, 0.0);
        });
        let known = |line: &&str| line.starts_with("Codex") || line.starts_with("Kimi");
        let names: Vec<_> = screen
            .text
            .lines()
            .filter(known)
            .map(String::from)
            .collect();
        (names, screen.text)
    };
    let options = compact::Options::DASHBOARD;
    let (lowest, text) = names(options);
    let kimi = ["Kimi · Account 1", "Kimi · work@example.com"];
    assert_eq!(lowest, [kimi[0], "Codex", kimi[1]]);
    assert!(text.contains("Remaining") && text.contains("36%"));
    let ordered = compact::Options {
        ordered: true,
        most: 2,
        ..options
    };
    assert_eq!(names(ordered).0, ["Codex", kimi[0]]);

    let reset = Some(Utc::now() + TimeDelta::minutes(120));
    let whole = state(
        "codex",
        Status::Ready,
        vec![Window::timed(300, 64.0, reset)],
    );
    let whole = super::accounts(vec![whole], |_, _| (None, None));
    for (dashboard, shown) in [(true, "2h"), (false, "2h 0m")] {
        let mut screen = Screen::new(420.0);
        let options = compact::Options {
            dashboard,
            ..options
        };
        screen.frame(Vec::new(), |ui| {
            compact::dashboard(ui, &whole, options, 0.0)
        });
        assert!(
            screen.text.lines().any(|line| line == shown),
            "{}",
            screen.text
        );
    }
    let mut screen = Screen::new(420.0);
    for _ in 0..4 {
        screen.frame(Vec::new(), |ui| {
            compact::dashboard(ui, &[], options, 0.0);
        });
    }
    assert_eq!(screen.text, "Limits\nNo configured quota monitors\n");
    assert_eq!(screen.repaint, Duration::MAX);
}

#[test]
fn a_typed_key_is_never_shown_and_removing_an_account_asks_first() {
    let mut screen = Screen::new(420.0);
    let mut profile = Profile::new(&["deepseek"]);
    let mut settings = |ui: &mut Ui| profile.ui(ui, &[]);
    screen.frame(Vec::new(), &mut settings);
    screen.click("DeepSeek", &mut settings);
    screen.click("+ Add DeepSeek account", &mut settings);
    screen.type_in("Name (optional)", "Work", &mut settings);
    screen.type_in("DeepSeek API key", SECRET, &mut settings);
    let other = "For another person's key, add an account instead.";
    assert!(!screen.text.contains(other));
    screen.click("Save", &mut settings);
    assert!(screen.find("Save").is_none());
    assert!(screen.text.lines().any(|line| line == "Work"));

    screen.click("Account actions", &mut settings);
    screen.click("Replace API key", &mut settings);
    assert!(screen.text.contains(other));
    // The field starts empty, so there is nothing to save yet.
    let field = screen.find("DeepSeek API key").unwrap();
    assert!(field.1.value().is_none_or(str::is_empty));
    assert!(screen.find("Save").is_none());
    screen.click("Cancel", &mut settings);

    screen.click("Account actions", &mut settings);
    screen.click("Remove account", &mut settings);
    screen.click("Cancel", &mut settings);
    assert!(screen.text.lines().any(|line| line == "Work"));
    screen.click("Account actions", &mut settings);
    screen.click("Remove account", &mut settings);
    assert!(screen.text.lines().any(|line| line == "Work"));
    screen.click("Confirm remove", &mut settings);
    assert!(!screen.text.lines().any(|line| line == "Work"));
    assert_eq!(screen.repaint, Duration::MAX);
    // One change for the new account and one for its removal.
    assert_eq!(profile.changes, 2);
    assert_eq!(profile.credentials.accounts("deepseek").count(), 0);
    for file in std::fs::read_dir(profile.root.path()).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            let text = std::fs::read(path).unwrap();
            let secret = SECRET.as_bytes();
            assert!(!text.windows(secret.len()).any(|part| part == secret));
        }
    }
}

fn key(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn accounts_are_paused_and_moved() {
    let mut screen = Screen::new(420.0);
    let mut profile = Profile::new(&["codex", "deepseek"]);
    let slots = ["One", "Two"].map(|name| {
        let key = tool_limits::Credential::new(format!("fixture-{name}"), String::new());
        let slot = profile.credentials.save(None, "deepseek", &key).unwrap();
        profile.credentials.rename(slot, name).unwrap();
        slot
    });
    let paused = |profile: &Profile| slots.map(|slot| profile.providers.is_paused(slot));
    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    screen.click("DeepSeek", |ui| profile.ui(ui, &[]));
    screen.click("Account actions", |ui| profile.ui(ui, &[]));
    screen.click("Pause account", |ui| profile.ui(ui, &[]));
    assert_eq!(paused(&profile), [true, false]);
    assert!(screen.text.contains("Account paused"));
    screen.click("Account actions", |ui| profile.ui(ui, &[]));
    screen.click("Resume account", |ui| profile.ui(ui, &[]));
    assert_eq!(paused(&profile), [false, false]);
    assert_eq!(profile.changes, 2);

    let place = |profile: &Profile, slot| profile.providers.account_place(slot);
    screen.type_in("Move One", "", |ui| profile.ui(ui, &[]));
    screen.frame(vec![key(egui::Key::ArrowDown)], |ui| profile.ui(ui, &[]));
    assert_eq!(slots.map(|slot| place(&profile, slot)), [Some(1), Some(0)]);
    assert_eq!(profile.changes, 3);
    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    let lines: Vec<_> = screen.text.lines().collect();
    let line = |name| lines.iter().position(|line| *line == name).unwrap();
    assert!(line("Two") < line("One"));

    // Codex has a row for each profile that is shown.
    let codex = [1, 3].map(|slot| State {
        account: Some(slot),
        ..state("codex", Status::Ready, vec![Window::timed(300, 10.0, None)])
    });
    let shown = accounts(codex.into(), |slot, _| {
        (None, (slot == Some(3)).then(|| "Work".into()))
    });
    screen.click("Codex", |ui| profile.ui(ui, &shown));
    screen.type_in("Move Work", "", |ui| profile.ui(ui, &shown));
    screen.frame(vec![key(egui::Key::Home)], |ui| profile.ui(ui, &shown));
    assert_eq!([3, 1].map(|slot| place(&profile, slot)), [Some(2), Some(3)]);
}

#[test]
fn a_saved_account_waits_for_the_keyring_and_the_page_does_not() {
    let mut screen = Screen::new(420.0);
    let mut profile = Profile::new(&["deepseek"]);
    let (credentials, answer, answered) = Credentials::open(profile.root.path()).behind_a_prompt();
    profile.credentials = credentials;
    let count = |profile: &Profile| profile.credentials.accounts("deepseek").count();
    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    screen.click("DeepSeek", |ui| profile.ui(ui, &[]));
    screen.click("+ Add DeepSeek account", |ui| profile.ui(ui, &[]));
    screen.type_in("DeepSeek API key", SECRET, |ui| profile.ui(ui, &[]));
    screen.click("Save", |ui| profile.ui(ui, &[]));
    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    assert!(screen.text.contains("Waiting for the keyring"));
    assert_eq!(count(&profile), 0);
    answer.send(true).unwrap();
    answered.recv().unwrap();
    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    assert_eq!(count(&profile), 1);
    assert!(!screen.text.contains("Waiting for the keyring"));

    let (credentials, answer, answered) = Credentials::open(profile.root.path()).behind_a_prompt();
    profile.credentials = credentials;
    screen.click("Account actions", |ui| profile.ui(ui, &[]));
    screen.click("Remove account", |ui| profile.ui(ui, &[]));
    screen.click("Confirm remove", |ui| profile.ui(ui, &[]));
    assert_eq!(count(&profile), 1);
    // Without the key it is removed all the same.
    answer.send(false).unwrap();
    answered.recv().unwrap();
    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    assert_eq!(count(&profile), 0);
}

#[test]
fn a_check_that_sends_every_cookie_says_so() {
    for (id, says) in [
        ("qoder", true),
        ("trae-web", true),
        ("opendesign", true),
        ("gemini", true),
        ("cursor", false),
        ("deepseek", false),
    ] {
        let mut screen = Screen::new(420.0);
        let mut credential = Default::default();
        screen.frame(Vec::new(), |ui| {
            tool_limits::credential_ui(ui, id, &mut credential);
        });
        assert!(!screen.text.is_empty(), "{id}");
        assert_eq!(screen.text.contains("every one you paste"), says, "{id}");
    }
}

#[test]
fn closing_the_settings_forgets_what_was_typed() {
    let mut screen = Screen::new(420.0);
    let mut profile = Profile::new(&["deepseek"]);
    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    screen.click("DeepSeek", |ui| profile.ui(ui, &[]));
    screen.click("+ Add DeepSeek account", |ui| profile.ui(ui, &[]));
    screen.type_in("DeepSeek API key", SECRET, |ui| profile.ui(ui, &[]));
    profile.list.close();
    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    assert!(screen.find("DeepSeek API key").is_none());
    screen.click("+ Add DeepSeek account", |ui| profile.ui(ui, &[]));
    let undo = egui::Event::Key {
        key: egui::Key::Z,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    };
    screen.type_in("DeepSeek API key", "", |ui| profile.ui(ui, &[]));
    screen.frame(vec![undo], |ui| profile.ui(ui, &[]));
    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    // Undo in the new field brings nothing back.
    assert!(screen.find("Save").is_none());
}

#[test]
fn providers_are_found_switched_and_moved() {
    let mut screen = Screen::new(420.0);
    let mut profile = Profile::new(&["codex", "deepseek"]);
    let ids = |profile: &Profile| -> Vec<_> {
        let shown = profile.providers.shown().into_iter();
        shown.map(|entry| entry.id).collect()
    };
    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    screen.type_in("DeepSeek", "", |ui| profile.ui(ui, &[]));
    let before = ids(&profile);
    let row = before.iter().position(|id| *id == "deepseek").unwrap();
    let arrow = [egui::Key::ArrowDown, egui::Key::ArrowUp][row];
    screen.frame(vec![key(arrow)], |ui| profile.ui(ui, &[]));
    assert_eq!(ids(&profile), [before[1], before[0]]);
    let focused = screen.ctx.memory(|memory| memory.focused());
    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    assert_eq!(screen.ctx.memory(|memory| memory.focused()), focused);

    screen.type_in("Search providers", "kimi", |ui| profile.ui(ui, &[]));
    assert!(screen.find("DeepSeek").is_none());
    assert!(!profile.providers.enabled("kimi"));
    let mut toggles = screen.nodes.iter();
    let toggle = toggles.find(|(_, node)| node.toggled().is_some()).unwrap();
    let click = ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: toggle.0,
        data: None,
    };
    let click = egui::Event::AccessKitActionRequest(click);
    screen.frame(vec![click], |ui| profile.ui(ui, &[]));
    assert!(profile.providers.enabled("kimi"));
}

#[test]
fn every_language_fits_a_narrow_window() {
    let profile_root = tempfile::tempdir().unwrap();
    for language in ["en", "zh-TW", "zh-CN", "ko", "ja", "pt-BR", "es"] {
        let file = profile_root.path().join("desktop-language.json");
        std::fs::write(file, format!(r#"{{"language":"{language}"}}"#)).unwrap();
        let mut screen = Screen::new(300.0);
        crate::desktop_locale::Settings::open(profile_root.path(), &screen.ctx, false);
        let all: Vec<_> = CATALOG.iter().map(|entry| entry.id).collect();
        let mut profile = Profile::new(&all);
        profile.list.open = Some("deepseek");
        let accounts = sample();
        let mut widest = 0.0_f32;
        for _ in 0..2 {
            screen.frame(Vec::new(), |ui| {
                profile.ui(ui, &accounts);
                compact::home(ui, &accounts, compact::Options::DASHBOARD);
                widest = ui.min_rect().right();
                page(ui, &accounts);
            });
        }
        assert!(widest <= 300.5, "{language}: {widest}");
    }
}

#[test]
fn a_reading_of_another_computer_says_where_it_comes_from() {
    let mut own = state(
        "cursor",
        Status::Ready,
        vec![Window::timed(300, 40.0, None)],
    );
    own.quota.as_mut().unwrap().accounts = vec![limit_readings::Account {
        origin: Some(limit_readings::Origin {
            key: None,
            name: Some("person@example.com".into()),
            device: Some("Laptop".into()),
            source: Some("OAuth"),
        }),
        ..Default::default()
    }];
    let here = state(
        "cursor",
        Status::Ready,
        vec![Window::timed(300, 10.0, None)],
    );
    let mut accounts = accounts(vec![here, own], |_, _| (None, None));
    let mut screen = Screen::new(420.0);
    screen.frame(vec![], |ui| _ = page(ui, &accounts));
    assert!(
        screen.text.contains("person@example.com"),
        "{}",
        screen.text
    );
    assert!(!screen.text.contains("Laptop"), "{}", screen.text);
    limit_settings::tests::mask(&screen.ctx);
    screen.frame(vec![], |ui| _ = page(ui, &accounts));
    assert!(!screen.text.contains("person@"), "{}", screen.text);
    limit_settings::tests::name_sources(&screen.ctx);
    screen.frame(vec![], |ui| _ = page(ui, &accounts));
    assert!(screen.text.contains(" · Web\n"), "{}", screen.text);
    assert!(screen.text.contains(" · OAuth · Laptop"), "{}", screen.text);
    // An old reading only names the computer.
    accounts[1].status = Status::Unavailable;
    screen.frame(vec![], |ui| _ = page(ui, &accounts));
    assert!(!screen.text.contains("OAuth"), "{}", screen.text);
    assert!(screen.text.contains(" · Laptop"), "{}", screen.text);
}

#[test]
fn accounts_follow_the_hub_and_checks_of_one_provider_have_names() {
    let key = |key: &str| {
        Some(AccountIdentity {
            provider: AccountProvider::Volcengine,
            key: key.into(),
        })
    };
    let mut state = state("volcengine", Status::Ready, Vec::new());
    let mut windows = vec![Window::timed(300, 1.0, None), Window::timed(300, 2.0, None)];
    windows[1].owner = 1;
    let mut quota = Quota::read(state.provider, Utc::now(), TimeDelta::minutes(5), windows);
    quota.accounts = ["one", "two"]
        .map(|name| limit_readings::Account {
            key: key(name),
            ..Default::default()
        })
        .into();
    state.quota = Some(quota);
    let named = accounts(vec![state], |_, key| {
        let second = key.is_some_and(|key| key.key == "two");
        (second.then_some((0, 0)), second.then(|| "Second".into()))
    });
    let used = |account: &Account| account.quota.as_ref().unwrap().windows[0].used;
    assert_eq!(named[0].name.as_deref(), Some("Second"));
    assert_eq!([used(&named[0]), used(&named[1])], [Some(2.0), Some(1.0)]);
    let checks =
        ["openrouter", "openrouter-credits"].map(|id| self::state(id, Status::Pending, Vec::new()));
    let checks = accounts(checks.into(), |_, _| (None, None));
    assert_eq!(
        checks[1].name.as_deref(),
        Some("OpenRouter account credits")
    );
}

#[test]
fn a_meter_shows_its_history_under_the_pointer() {
    let quota = crate::windows::limit_history::tests::weekly(Utc::now());
    let past = State {
        provider: quota.provider,
        status: Status::Ready,
        quota: Some(quota),
        account: None,
        signed_in: false,
    };
    let mut fresh = past.clone();
    fresh.quota.as_mut().unwrap().history = Default::default();
    for (state, text) in [
        (past, "Daily quota usage"),
        (fresh, "History starts with successful readings."),
    ] {
        let accounts = accounts(vec![state], |_, _| (None, None));
        let mut screen = Screen::new(400.0);
        let draw = |ui: &mut Ui| assert!(page(ui, &accounts).is_none());
        screen.frame(Vec::new(), draw);
        assert!(!screen.text.contains(text));
        let at = egui::pos2(60.0, 58.0);
        screen.frame(vec![egui::Event::PointerMoved(at)], draw);
        for _ in 0..60 {
            screen.frame(Vec::new(), draw);
        }
        assert!(screen.text.contains(text), "{}", screen.text);
    }
}

#[test]
fn a_history_opens_on_a_click_and_shows_the_window_chosen_in_it() {
    let mut quota = crate::windows::limit_history::tests::weekly(Utc::now());
    quota.windows.push(Window::timed(300, 7.0, None));
    let state = State {
        provider: quota.provider,
        status: Status::Ready,
        quota: Some(quota),
        account: None,
        signed_in: false,
    };
    let accounts = accounts(vec![state], |_, _| (None, None));
    let mut screen = Screen::new(400.0);
    let draw = |ui: &mut Ui| assert!(page(ui, &accounts).is_none());
    let open = |screen: &mut Screen, history, clicked: bool| {
        limit_settings::tests::open_history(&screen.ctx, history);
        let at = egui::pos2(60.0, 58.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        screen.frame(vec![egui::Event::PointerMoved(at)], draw);
        if clicked {
            screen.frame(vec![button(true)], draw);
            screen.frame(vec![button(false)], draw);
        }
        for _ in 0..60 {
            screen.frame(Vec::new(), draw);
        }
        screen.text.contains("Daily quota usage")
    };
    assert!(!open(&mut screen, QuotaHistory::Off, true));
    assert!(!open(&mut screen, QuotaHistory::Click, false));
    assert!(open(&mut screen, QuotaHistory::Click, true));
    // It starts with the weekly window, whose cycle is known.
    assert!(screen.text.contains("Remaining over time"));
    let short = accounts[0].windows()[1].label.clone();
    limit_settings::set_history_window(&screen.ctx, "codex", &short);
    screen.frame(Vec::new(), draw);
    assert!(screen.text.contains("Last 14 days · remaining"));
}

#[test]
fn a_countdown_waits_until_its_text_changes() {
    for (seconds, longest) in [(5, 61), (4_000, 61), (86_399, 61), (90_000, 3_601)] {
        let left = TimeDelta::seconds(seconds);
        let wait = next_countdown(left);
        assert!(wait <= Duration::from_secs(longest), "{seconds}");
        let wait = TimeDelta::from_std(wait).unwrap();
        let just_before = left - wait + TimeDelta::milliseconds(101);
        assert_eq!(countdown(just_before), countdown(left), "{seconds}");
        if seconds > 60 {
            assert_ne!(countdown(left - wait), countdown(left), "{seconds}");
        }
    }
}

/// A WorkBuddy account that used so many credits of its limit.
fn workbuddy(id: &str, key: Option<&str>, [used, limit]: [f64; 2]) -> State {
    let share = Some(used / limit * 100.0);
    let mut window = Window::named("Personal credits".into(), None, share, None, None);
    window.credits = Some(Credits {
        used,
        limit,
        left: limit - used,
    });
    let mut state = state(id, Status::Ready, vec![window]);
    let key =
        key.map(|key| AccountIdentity::from_verified_parts(AccountProvider::WorkBuddy, &[key]));
    let account = limit_readings::Account {
        key,
        ..Default::default()
    };
    state.quota.as_mut().unwrap().accounts = vec![account];
    state
}

#[test]
fn workbuddy_has_a_total_only_when_every_account_fits() {
    let list = |states: Vec<State>| accounts(states, |_, _| (None, None));
    let first = || workbuddy("workbuddy", Some("a"), [10.0, 100.0]);
    let second = || workbuddy("workbuddy", Some("b"), [150.0, 300.0]);
    let both = list(vec![first(), second()]);
    let total = workbuddy_total(&both).unwrap();
    let [window] = total.windows().try_into().unwrap();
    assert_eq!(window.used, Some(40.0));
    let detail = window.detail.as_deref();
    assert_eq!(detail, Some("160 of 400 credits used · 240 remaining"));

    let mut failed = second();
    failed.status = Status::Unavailable;
    let mut unlimited = second();
    unlimited.quota.as_mut().unwrap().windows[0].credits = None;
    for other in [
        failed,
        unlimited,
        state("workbuddy", Status::NotSetUp, Vec::new()),
        workbuddy("workbuddy-international", Some("b"), [1.0, 2.0]),
        workbuddy("workbuddy", Some("a"), [1.0, 2.0]),
        workbuddy("workbuddy", None, [1.0, 2.0]),
        workbuddy("workbuddy", Some("b"), [3.0, 2.0]),
    ] {
        assert_eq!(workbuddy_total(&list(vec![first(), other])), None);
    }
    assert_eq!(workbuddy_total(&both[..1]), None);

    let mut screen = Screen::new(420.0);
    screen.frame(vec![], |ui| _ = page(ui, &both));
    assert!(!screen.text.contains("Total credits"));
    assert_eq!(with_workbuddy_total(&screen.ctx, both.clone()), both);
    limit_settings::tests::total_workbuddy(&screen.ctx);
    screen.frame(vec![], |ui| _ = page(ui, &both));
    for text in ["Total credits", "60% left", "90% left", "50% left"] {
        assert!(screen.text.lines().any(|line| line == text), "{text}");
    }
    assert_eq!(with_workbuddy_total(&screen.ctx, both), [total]);
}

#[test]
fn a_subscription_is_offered_every_account_but_no_name() {
    let kimi = |slot| State {
        account: Some(slot),
        ..state("kimi", Status::Ready, vec![Window::timed(300, 1.0, None)])
    };
    let states = vec![
        workbuddy("workbuddy", Some("a"), [1.0, 2.0]),
        kimi(1),
        kimi(2),
        kimi(3),
        state(
            "deepseek",
            Status::Ready,
            vec![Window::timed(300, 1.0, None)],
        ),
        state("zai", Status::NotSetUp, Vec::new()),
    ];
    let name = |slot| match slot {
        Some(1) => Some("Work".to_owned()),
        Some(2) => Some("me@example.com".to_owned()),
        _ => None,
    };
    let known = accounts(states, |slot, key| {
        (None, name(slot).or(key.map(|_| "you@example.com".into())))
    });
    let offered = billing_accounts(&known, "desk");
    let found: Vec<_> = offered
        .iter()
        .map(|account| {
            let binding = &account.binding;
            assert!(binding.account_email.is_empty() && binding.profile_name.is_empty());
            (&*account.service, !binding.account_key.is_empty())
        })
        .collect();
    let expected = [
        ("workbuddy", true),
        ("kimi", true),
        ("kimi", true),
        ("kimi", true),
        ("deepseek", false),
    ];
    assert_eq!(found, expected);
    assert_eq!(offered[0].shown.as_deref(), Some("you@example.com"));
    assert_eq!(offered[1].shown.as_deref(), Some("Work"));
    assert_ne!(offered[1].binding, offered[2].binding);
    // It stays the same when this computer gets another name.
    assert_eq!(billing_accounts(&known, "laptop"), offered);
}
