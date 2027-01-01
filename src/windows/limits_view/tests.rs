use super::list::{List, Parts};
use super::*;
use crate::desktop_look::rows::{self, clicked};
use crate::hub::limits::SharedLimits;
use crate::windows::hub_receiver::{AccountProvider, Receiver};
use crate::windows::limit_credentials::Credentials;
use crate::windows::limit_providers::CATALOG;
use crate::windows::shared_limits::Shared;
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

#[test]
fn the_limits_meter_draws_only_the_funds_that_remain() {
    let measure = |amount: &str, ended: bool| {
        let reset = ended.then(|| Utc::now() - TimeDelta::seconds(10));
        let mut balance = Window::named("Balance".into(), None, None, None, reset);
        balance.money = Some(("USD".into(), amount.into()));
        balance.spend = Some(limit_readings::Spend {
            currency: "USD".into(),
            month: Some(6.0),
            ..Default::default()
        });
        let mut output = egui::Context::default().run_ui(Default::default(), |ui| {
            let rect = Rect::from_min_size(egui::pos2(8.0, 8.0), vec2(200.0, 25.0));
            meter(ui, rect, &balance, [Color32::GREEN, Color32::WHITE], None);
        });
        output.textures_delta.clear();
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.rect.height() == 6.0 => Some(rect.rect.width()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(measure("4", false), [200.0, 80.0]);
    assert_eq!(measure("0", false), [200.0]);
    assert_eq!(measure("4", true), [200.0]);
}

/// The settings of a generated profile.
struct Profile {
    root: tempfile::TempDir,
    list: List,
    providers: Providers,
    credentials: Credentials,
    reports: Reports,
    agy: crate::windows::agy_accounts::Accounts,
    hub: Receiver,
    shared: Shared,
    history_closed: bool,
    try_out: super::list::TryOut,
    changes: usize,
}

/// The key says how the provider answers.
fn answer(
    check: &str,
    credential: tool_limits::Credential,
    _: &std::sync::atomic::AtomicBool,
) -> (tool_limits::Credential, Result<(), Status>) {
    assert_eq!(check, "deepseek");
    let is = |key: &str| credential == tool_limits::Credential::new(key.into(), String::new());
    let result = if is("refused") {
        Err(Status::Rejected)
    } else if is("offline") {
        Err(Status::Unavailable)
    } else {
        Ok(())
    };
    (credential, result)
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
            agy: crate::windows::agy_accounts::Accounts::open(root.path()),
            hub: Receiver::open(root.path(), &Default::default()),
            shared: Shared::default(),
            history_closed: false,
            try_out: answer,
            changes: 0,
            root,
        }
    }

    /// Waits for the provider's answer to the credential that is saved.
    fn saved(&mut self, screen: &mut Screen) {
        while self.list.testing() {
            std::thread::yield_now();
            screen.frame(Vec::new(), |ui| self.ui(ui, &[]));
        }
        screen.frame(Vec::new(), |ui| self.ui(ui, &[]));
    }

    fn ui(&mut self, ui: &mut Ui, accounts: &[Account]) {
        let mut parts = Parts {
            providers: &mut self.providers,
            credentials: &mut self.credentials,
            reports: &mut self.reports,
            agy: &mut self.agy,
            hub: &mut self.hub,
            accounts,
            shared: &self.shared,
            history_closed: self.history_closed,
            try_out: self.try_out,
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
        reset_ends: [-1, 3, 12]
            .map(|days| Utc::now() + TimeDelta::days(days))
            .into(),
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
fn limits_show_recovery_guidance_beside_a_paired_devices_notice() {
    let mut screen = Screen::new(480.0);
    let known = accounts(
        vec![
            state("grok-cli", Status::NotSetUp, vec![]),
            state("kiro-cli", Status::SignedOut, vec![]),
            state("cline", Status::ClineSignedOut, vec![]),
            state(
                "antigravity",
                Status::Ready,
                vec![Window::named(
                    "Gemini 5-hour".into(),
                    Some(300.0),
                    Some(24.0),
                    None,
                    None,
                )],
            ),
        ],
        |_, _| (None, None),
    );
    let verify = Notice {
        provider: "antigravity",
        text: "Open Antigravity to verify",
        device: Some("Fixture laptop".into()),
    };
    let aside = Beside {
        notices: &[&verify],
        ..Beside::default()
    };
    screen.frame(Vec::new(), |ui| _ = page(ui, &known, aside));
    for text in [
        "Run grok login",
        "Run kiro-cli login",
        "Open Cline",
        "76% left",
        "Fixture laptop · Open Antigravity to verify",
    ] {
        assert!(screen.text.lines().any(|line| line == text), "{text}");
    }
    screen.frame(Vec::new(), |ui| _ = page(ui, &known, Beside::default()));
    assert!(!screen.text.contains("Open Antigravity to verify"));
}

#[test]
fn the_page_names_each_account_and_says_which_way_a_percentage_counts() {
    let mut screen = Screen::new(420.0);
    let accounts = sample();
    let mut asked = Vec::new();
    for _ in 0..4 {
        screen.frame(Vec::new(), |ui| {
            asked.extend(page(ui, &accounts, Beside::default()))
        });
    }
    for text in [
        "Codex",
        "Plus",
        "Session",
        "36% left",
        "Weekly",
        "88% left",
        "Spark",
        "95% left",
        "Credits",
        "12.50",
        "2 resets",
        "Reset 2h 30m",
        "2 accounts",
        "Account 1",
        "work@example.com",
        "Add API key",
        "Updated just now",
    ] {
        assert!(screen.text.lines().any(|line| line == text), "{text}");
    }
    let rows: Vec<_> = accounts.iter().map(|own| own.rows(&screen.ctx)).collect();
    // A benchmark reads what the page draws.
    for row in rows.iter().flatten() {
        assert!(screen.text.lines().any(|line| line == row), "{row}");
    }
    let spark = ["Spark", "95% left", "Reset 2h 30m"];
    assert_eq!(rows[0][6..9], spark);
    assert_eq!(rows[0][9..], ["Credits", "12.50", "2 resets"]);
    let ends = [End::Reset, End::Expiry, End::Mixed].map(|end| {
        let now = Utc::now();
        let text = |left| reset_text(Language::English, end, now + left, now);
        (text(TimeDelta::days(3)), text(TimeDelta::zero()))
    });
    let words = ["Reset", "Expires", "Changes"].map(|word| {
        let to = if word == "Changes" { " in" } else { "" };
        (format!("{word}{to} 3d 0h"), format!("{word} now"))
    });
    assert_eq!(ends, words);
    // Each of the resets to come has its date.
    let dates = reset_dates(Language::English, accounts[0].details(), Utc::now());
    let days: Vec<_> = dates.lines().collect();
    assert!(days.len() == 2 && days[0].ends_with(" · Expires 3d 0h"));
    assert!(days[1].ends_with(" · Expires 12d 0h"), "{days:?}");
    let shown = resets(Language::English, accounts[0].details(), Utc::now()).unwrap();
    assert_eq!(shown.1, "3d 0h · 12d 0h");
    assert!(asked.is_empty());
    // The countdowns are drawn again within a minute and nothing sooner.
    assert!(
        screen.repaint >= Duration::from_secs(30),
        "{:?}",
        screen.repaint
    );
    limit_settings::tests::mask(&screen.ctx);
    let name = "Refresh Kimi · Account 1";
    screen.click(name, |ui| {
        asked.extend(page(ui, &accounts, Beside::default()))
    });
    assert_eq!(
        asked
            .iter()
            .map(|&own| accounts[own].slot)
            .collect::<Vec<_>>(),
        [Some(3)]
    );
    let mut refreshed = |status| {
        let refreshes = &[Refresh::of(&accounts[1], status)];
        let beside = Beside {
            plans: None,
            refreshes,
            ..Beside::default()
        };
        let mut again = Vec::new();
        screen.frame(Vec::new(), |ui| again.extend(page(ui, &accounts, beside)));
        let button = screen.nodes.iter().filter_map(|(_, node)| node.label());
        let button = button
            .filter(|label| label.starts_with(name))
            .collect::<Vec<_>>();
        let button = button[0].strip_prefix(name).unwrap().trim().to_owned();
        let click = button.clone();
        screen.click(format!("{name} {click}").trim(), |ui| {
            again.extend(page(ui, &accounts, beside));
        });
        assert!(click.is_empty() || screen.text.lines().any(|line| line == click));
        (button, again.len())
    };
    assert_eq!(refreshed(None), (String::new(), 0), "one at a time");
    assert_eq!(
        refreshed(Some(Status::Unavailable)),
        ("Refresh failed".into(), 1)
    );
    let cooling = "Cooling down, try later".to_owned();
    assert_eq!(refreshed(Some(Status::RateLimited)), (cooling, 1));
    assert!(screen.text.contains("w***k@example.com") && !screen.text.contains("work@"));
}

#[test]
fn review_a_codex_page_alerts_ignore_an_extra_pool() {
    let now = Utc::now();
    let reset = now + TimeDelta::minutes(90);
    let main = Window::timed(300, 96.0, Some(reset));
    let extra = Window::timed(300, 97.0, Some(reset)).pool(Some("Example pool"));
    let mut ready = state("codex", Status::Ready, vec![main, extra]);
    ready.account = Some(3);
    ready
        .quota
        .as_mut()
        .unwrap()
        .accounts
        .push(limit_readings::Account {
            key: Some(
                super::super::hub_receiver::AccountIdentity::from_verified_parts(
                    AccountProvider::Codex,
                    &["generated"],
                ),
            ),
            ..Default::default()
        });
    let accounts = accounts(vec![ready], |_, _| (None, None));
    let ctx = egui::Context::default();
    let readings = accounts[0].sessions(&ctx, Some(3), now);
    assert_eq!(
        readings
            .iter()
            .map(|reading| reading.codex)
            .collect::<Vec<_>>(),
        [true, false]
    );
}

#[test]
fn the_alerts_get_every_session_window_and_no_other() {
    let now = Utc::now();
    let timed = |minutes| {
        let reset = now + TimeDelta::minutes(90) + TimeDelta::seconds(20);
        Window::timed(minutes, 92.0, Some(reset))
    };
    let kimi = |slot| State {
        account: Some(slot),
        ..state(
            "kimi",
            Status::Ready,
            vec![timed(300).pool(Some("private pool")), timed(10080)],
        )
    };
    let mut stale = state("codex", Status::Ready, vec![timed(300)]);
    stale.quota.as_mut().unwrap().stale = true;
    let states = vec![
        kimi(3),
        kimi(4),
        state("grok", Status::Ready, vec![timed(300)]),
        stale,
    ];
    let name = |slot| match slot {
        Some(3) => Some("private account".to_owned()),
        Some(4) => Some("work@example.com".to_owned()),
        _ => None,
    };
    let accounts = accounts(states, |slot, _| (None, name(slot)));
    let ctx = egui::Context::default();
    let sessions = accounts
        .iter()
        .flat_map(|own| own.sessions(&ctx, None, now));
    let sessions: Vec<_> = sessions.collect();
    let names: Vec<_> = sessions.iter().map(|own| own.name.as_str()).collect();
    assert_eq!(names, ["Kimi · Account 1", "Kimi · Account 2", "Grok"]);
    let first = &sessions[0];
    assert_eq!(first.text, "Session: 8% left · Reset 1h 30m");
    assert_eq!(first.remaining, 8.0);
    assert_eq!(first.window, sessions[1].window);
    assert!(first.account != sessions[1].account && sessions[2].account.is_none());
}

#[test]
fn addresses_that_look_the_same_get_a_mark() {
    let states = [9 << 60, 7 << 60].map(|slot| State {
        account: Some(slot),
        ..state("kimi", Status::Ready, vec![Window::timed(300, 1.0, None)])
    });
    let titles = |names: [&str; 2], masked: bool| {
        let named = |slot| names[usize::from(slot == Some(7 << 60))].to_owned();
        let accounts = accounts(states.to_vec(), |slot, _| (None, Some(named(slot))));
        // The surfaces outside the window say the same.
        let owners: Vec<_> = owned(&accounts).map(|quota| quota.owner).collect();
        let labels = owners.iter().enumerate();
        let labels = labels.map(|(index, own)| own.label(Language::English, index, masked));
        let labels: Vec<_> = labels.collect();
        clicked(None, |ui| {
            if masked {
                limit_settings::tests::mask(ui.ctx());
            }
            let titles: Vec<_> = accounts.iter().map(|own| own.title(ui)).collect();
            assert_eq!(titles, labels);
        });
        labels
    };
    let (javis, jonas) = ("javis@example.com", "Jonas@example.com");
    assert_eq!(titles([javis, jonas], false), [javis, jonas]);
    let marked = ["j***s@example.com · #900000", "J***s@example.com · #700000"];
    assert_eq!(titles([javis, jonas], true), marked);
    // One address with two workspaces looks the same without a mask too.
    let twice = ["javis@example.com · #900000", "javis@example.com · #700000"];
    assert_eq!(titles([javis, javis], false), twice);
    let masked = ["j***s@example.com · #900000", "j***s@example.com · #700000"];
    assert_eq!(titles([javis, javis], true), masked);
    // Other names stay as they are.
    let apart = ["j***s@example.com", "k***m@example.com"];
    assert_eq!(titles([javis, "kim@example.com"], true), apart);
    assert_eq!(titles(["Work", "Work"], true), ["Work", "Work"]);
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
        screen.frame(vec![], |ui| _ = page(ui, &accounts, Beside::default()));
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
            provider(ui, &accounts, Beside::default());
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
                provider(ui, &accounts, Beside::default());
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
fn the_second_providers_detail_button_opens_its_local_values_by_keyboard() {
    use limit_readings::LocalDetail;
    let account = |slot, amount: &str| {
        let mut window = Window::named(
            "Account balance".into(),
            None,
            None,
            Some("$4.00".into()),
            None,
        );
        window.local_details = Some(
            [
                LocalDetail::Count("Month requests", 1234),
                LocalDetail::Text("Standard cost", amount.into()),
            ]
            .as_slice()
            .into(),
        );
        State {
            account: Some(slot),
            ..state("sub2api", Status::Ready, vec![window])
        }
    };
    let own = accounts(vec![account(1, "$1.25"), account(2, "$2.50")], |_, _| {
        (None, None)
    });
    let mut screen = Screen::new(420.0);
    let draw = |ui: &mut Ui| _ = page(ui, &own, Beside::default());
    screen.frame(vec![], draw);
    assert!(screen.text.contains("Sub2API · Account"));
    assert!(!screen.text.contains("Standard cost"));
    let buttons: Vec<_> = screen
        .nodes
        .iter()
        .filter(|(_, node)| node.label() == Some("Provider details"))
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(buttons.len(), 2);
    assert_ne!(buttons[0], buttons[1]);
    let focus = ActionRequest {
        action: Action::Focus,
        target_tree: TreeId::ROOT,
        target_node: buttons[1],
        data: None,
    };
    screen.frame(vec![egui::Event::AccessKitActionRequest(focus)], draw);
    screen.frame(
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        draw,
    );
    screen.frame(vec![], draw);
    assert!(
        screen.text.contains("Standard cost · $2.50"),
        "{}",
        screen.text
    );
    assert!(!screen.text.contains("Standard cost · $1.25"));
    assert!(
        screen.text.contains("Month requests · 1,234"),
        "{}",
        screen.text
    );
}

#[test]
fn the_wallet_details_receive_pointer_clicks_with_quota_history_on_click() {
    let plan = Window::timed(300, 25.0, None);
    let mut wallet = Window::named("Balance".into(), None, None, Some("¥5.00".into()), None);
    wallet.local_details = Some(
        [limit_readings::LocalDetail::Text("Gift", "¥0.00".into())]
            .as_slice()
            .into(),
    );
    let own = accounts(
        vec![state("mimo-console", Status::Ready, vec![plan, wallet])],
        |_, _| (None, None),
    );
    let mut screen = Screen::new(420.0);
    limit_settings::tests::open_history(&screen.ctx, QuotaHistory::Click);
    let draw = |ui: &mut Ui| _ = page(ui, &own, Beside::default());
    screen.frame(vec![], draw);
    let bounds = screen.find("Provider details").unwrap().1.bounds().unwrap();
    let at = egui::pos2(
        ((bounds.x0 + bounds.x1) / 2.0) as f32,
        ((bounds.y0 + bounds.y1) / 2.0) as f32,
    );
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    screen.frame(vec![egui::Event::PointerMoved(at)], draw);
    screen.frame(vec![button(true)], draw);
    screen.frame(vec![button(false)], draw);
    screen.frame(
        vec![egui::Event::PointerMoved(egui::pos2(12.0, 400.0))],
        draw,
    );
    assert!(screen.text.contains("Gift · ¥0.00"), "{}", screen.text);
    assert!(!screen.text.contains("Daily quota usage"));
}

#[test]
fn cline_shows_month_spend_beside_the_credit_balance_without_a_meter() {
    let mut spend = Window::named(
        "Usage credits".into(),
        None,
        None,
        Some("$1.25".into()),
        None,
    );
    spend.money = Some(("USD".into(), "1.25".into()));
    spend.note_only = true;
    spend.spent = true;
    let own = accounts(
        vec![state(
            "cline",
            Status::Ready,
            vec![Window::balance_in_credits(0.5), spend.clone()],
        )],
        |_, _| (None, None),
    );
    let draw = |ui: &mut Ui| _ = page(ui, &own, Beside::default());
    let mut screen = Screen::new(420.0);
    screen.frame(vec![], draw);
    assert!(screen.text.contains("0.5000"));
    assert!(!screen.text.contains("Usage credits"));
    assert!(!own[0].windows()[0].shows_meter());
    screen.click("Provider details", draw);
    assert!(screen.text.contains("Month spent · $1.25"));

    let mut fallback = vec![spend];
    cline_month_detail(&mut fallback);
    assert_eq!(fallback[0].label, "Month spent");
    assert!(!fallback[0].shows_meter());
}

#[test]
fn typesafe_shows_compact_tokens_with_exact_imported_details_and_a_local_estimate() {
    let usage = std::sync::Arc::new(limit_readings::TypeSafeUsage {
        today: Some(0),
        week: Some(2137),
        month: 3147,
        input: Some(2888),
        output: Some(259),
        requests: Some(8),
        estimate: Some(0.000121296),
    });
    let mut balance = Window::named(
        "Credit balance".into(),
        None,
        None,
        Some("$4.98".into()),
        None,
    );
    balance.money = Some(("USD".into(), "4.98".into()));
    let own = accounts(
        vec![state(
            "typesafe",
            Status::Ready,
            vec![balance, Window::typesafe_tokens(usage)],
        )],
        |_, _| (None, None),
    );
    let draw = |ui: &mut Ui| _ = page(ui, &own, Beside::default());
    let mut screen = Screen::new(420.0);
    screen.frame(vec![], draw);
    assert!(
        screen.text.contains("Today 0 · Month 3.1K"),
        "{}",
        screen.text
    );
    assert!(!own[0].windows()[1].shows_meter());
    assert!((0.99..1.0).contains(&own[0].windows()[0].meter_share(false)));
    screen.click("Provider details", draw);
    for value in [
        "Last 7 days · 2,137",
        "Input tokens · 2,888",
        "Output tokens · 259",
        "Estimated spend · $0.0001",
    ] {
        assert!(screen.text.contains(value), "{value}: {}", screen.text);
    }
    screen.frame(vec![], |ui| {
        compact::dashboard(ui, &own, compact::Options::DASHBOARD, 0.0);
    });
    assert!(!screen.text.contains("Tokens --"));
    assert!(!screen.text.contains("Month 3.1K"));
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
        page(ui, &accounts, Beside::default());
    });
    assert_eq!(accounts[0].rows(&screen.ctx)[1..], ["—", "Reset now"]);
    for text in ["Stale · 8m ago", "—", "Reset now"] {
        assert!(screen.text.lines().any(|line| line == text), "{text}");
    }
    let quota = accounts[0].quota.as_mut().unwrap();
    quota.checked = Utc::now() - TimeDelta::minutes(100);
    screen.frame(Vec::new(), |ui| {
        page(ui, &accounts, Beside::default());
    });
    assert!(screen.text.contains("Stale · 2h ago"), "{}", screen.text);
    assert!(!screen.text.contains('%'));

    // Home and the Dashboard keep the windows that still run, and say how old they are.
    let quota = accounts[0].quota.as_mut().unwrap();
    let reset = Some(Utc::now() + TimeDelta::days(3));
    quota.windows.push(Window::timed(10_080, 40.0, reset));
    screen.frame(Vec::new(), |ui| {
        compact::dashboard(ui, &accounts, compact::Options::DASHBOARD, 0.0);
    });
    let lines: Vec<_> = screen.text.lines().collect();
    assert!(
        lines.contains(&"Stale · 2h ago") && lines.contains(&"60%"),
        "{lines:?}"
    );
    assert_eq!(lines.iter().filter(|line| line.contains('%')).count(), 1);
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
    profile.saved(&mut screen);
    let mut settings = |ui: &mut Ui| profile.ui(ui, &[]);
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
fn managed_accounts_are_spaced_in_windows_settings() {
    let mut screen = Screen::new(540.0);
    let mut profile = Profile::new(&[]);
    for name in ["One", "Two"] {
        let key = tool_limits::Credential::new(format!("fixture-{name}"), String::new());
        let slot = profile.credentials.save(None, "deepseek", &key).unwrap();
        profile.credentials.rename(slot, name).unwrap();
        profile.providers.set_paused(slot, true).unwrap();
    }
    let mut draw = |ui: &mut Ui| {
        rows::style(ui);
        profile.ui(ui, &[]);
    };
    screen.frame(Vec::new(), &mut draw);
    screen.type_in("Search providers", "DeepSeek", &mut draw);
    screen.click("DeepSeek", &mut draw);
    assert_eq!(screen.text.matches("Account paused").count(), 2);
    let tops =
        ["Move One", "Move Two"].map(|name| screen.find(name).unwrap().1.bounds().unwrap().y0);
    assert_eq!(tops[1] - tops[0], 44.0);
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
fn a_key_and_a_console_session_of_opencode_show_as_one_account_once_joined() {
    let mut screen = Screen::new(420.0);
    let mut profile = Profile::new(&["opencode"]);
    let [go, console] =
        [("opencode", "Key"), ("opencode-console", "Console")].map(|(check, name)| {
            let key = tool_limits::Credential::new(format!("fixture-{name}"), String::new());
            let slot = profile.credentials.save(None, check, &key).unwrap();
            profile.credentials.rename(slot, name).unwrap();
            slot
        });
    let window = |used| Window::timed(300, used, None);
    let balance = || {
        let mut balance = Window::timed(0, 0.0, None);
        balance.money = Some(("USD".into(), "12.5".into()));
        balance
    };
    let own = |id, slot, status, windows| State {
        account: Some(slot),
        ..state(id, status, windows)
    };
    let states = |key: Status, session: Status| {
        let read = |status, windows| {
            if status == Status::Ready {
                windows
            } else {
                Vec::new()
            }
        };
        vec![
            own("opencode", go, key, read(key, vec![window(20.0)])),
            own(
                "opencode-console",
                console,
                session,
                read(session, vec![window(30.0), balance()]),
            ),
        ]
    };
    let shown = |profile: &mut Profile, key, session| {
        let mut states = states(key, session);
        profile.providers.join(&mut states, Utc::now());
        let shown = states.into_iter().map(|own| {
            let windows = own.quota.map(|quota| quota.windows).unwrap_or_default();
            let windows = windows.iter().map(|own| (own.used, own.money.is_some()));
            (
                own.account,
                own.provider.id(),
                own.status,
                windows.collect::<Vec<_>>(),
            )
        });
        shown.collect::<Vec<_>>()
    };
    // Saved accounts stay apart until the user joins them.
    let ready = Status::Ready;
    assert_eq!(shown(&mut profile, ready, ready).len(), 2);
    assert_eq!(profile.providers.joined_with(go), None);

    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    screen.click("OpenCode", |ui| profile.ui(ui, &[]));
    screen.click("Account actions", |ui| profile.ui(ui, &[]));
    screen.click("Same account as Console", |ui| profile.ui(ui, &[]));
    assert_eq!(profile.changes, 1);
    let pair = [go, console].map(|slot| profile.providers.joined_with(slot));
    assert_eq!(pair, [Some(console), Some(go)]);

    let (used, money) = ((Some(20.0), false), (Some(0.0), true));
    let one = |status, windows| vec![(Some(go), "opencode", status, windows)];
    // The key says the windows and the session the balance.
    assert_eq!(
        shown(&mut profile, ready, ready),
        one(ready, vec![used, money])
    );
    // Without the one the other still counts, and the settings say what is wrong with it.
    let refused = Status::Rejected;
    assert_eq!(shown(&mut profile, ready, refused), one(ready, vec![used]));
    assert_eq!(profile.providers.joined_status(console), Some(refused));
    let session = vec![(Some(30.0), false), money];
    assert_eq!(shown(&mut profile, refused, ready), one(ready, session));
    assert_eq!(shown(&mut profile, refused, refused), one(refused, vec![]));

    // A paused half leaves the other alone.
    let mut alone = states(ready, ready);
    alone.remove(0);
    profile.providers.join(&mut alone, Utc::now());
    assert_eq!(alone[0].account, Some(console));

    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    assert!(screen.text.contains("Same account as Key"));
    screen.click("Account actions", |ui| profile.ui(ui, &[]));
    screen.click("Separate the accounts", |ui| profile.ui(ui, &[]));
    assert_eq!(profile.providers.joined_with(go), None);
    assert_eq!(shown(&mut profile, ready, ready).len(), 2);
    assert!(
        [go, console]
            .iter()
            .all(|slot| profile.credentials.name(*slot).is_some())
    );
}

#[test]
fn a_credential_is_tried_out_before_it_is_saved() {
    let mut screen = Screen::new(420.0);
    let mut profile = Profile::new(&["deepseek"]);
    let count = |profile: &Profile| profile.credentials.accounts("deepseek").count();
    let try_out = |screen: &mut Screen, profile: &mut Profile, key: &str| {
        screen.click("+ Add DeepSeek account", |ui| profile.ui(ui, &[]));
        screen.type_in("DeepSeek API key", key, |ui| profile.ui(ui, &[]));
        screen.click("Save", |ui| profile.ui(ui, &[]));
        profile.saved(screen);
    };
    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    screen.click("DeepSeek", |ui| profile.ui(ui, &[]));
    try_out(&mut screen, &mut profile, "refused");
    assert_eq!(count(&profile), 0);
    assert!(screen.text.contains("rejected the credential"));
    assert!(screen.find("Save").is_some() && screen.find("Save anyway").is_none());
    // Another text isn't refused yet.
    screen.type_in("DeepSeek API key", "x", |ui| profile.ui(ui, &[]));
    assert!(!screen.text.contains("rejected the credential"));
    screen.click("Cancel", |ui| profile.ui(ui, &[]));

    try_out(&mut screen, &mut profile, "offline");
    assert_eq!(count(&profile), 0);
    screen.click("Save anyway", |ui| profile.ui(ui, &[]));
    assert_eq!(count(&profile), 1);
    try_out(&mut screen, &mut profile, "good");
    assert_eq!(count(&profile), 2);
    assert!(screen.find("Cancel").is_none());

    screen.click("+ Add DeepSeek account", |ui| profile.ui(ui, &[]));
    screen.type_in("DeepSeek API key", "good", |ui| profile.ui(ui, &[]));
    screen.click("Save", |ui| profile.ui(ui, &[]));
    assert!(screen.text.contains("This credential is already saved."));
    assert!(!screen.text.contains("Checking…"));

    // Closing the settings forgets the credential and stops the check.
    profile.try_out = |_, credential, cancelled| {
        while !cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            std::thread::yield_now();
        }
        (credential, Ok(()))
    };
    screen.click("+ Add DeepSeek account", |ui| profile.ui(ui, &[]));
    screen.type_in("DeepSeek API key", "otherfixture", |ui| profile.ui(ui, &[]));
    screen.click("Save", |ui| profile.ui(ui, &[]));
    assert!(screen.text.contains("Checking…"));
    profile.list.close();
    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    assert_eq!(count(&profile), 2);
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
    profile.saved(&mut screen);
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
fn the_settings_say_what_other_devices_read_and_which_items_are_hidden() {
    let timed = |minutes| Window::timed(minutes, 10.0, None);
    let mut screen = Screen::new(420.0);
    let mut profile = Profile::new(&["codex"]);
    let mut shared = Shared::default();
    let own = [state("kimi", Status::Ready, vec![timed(300)])];
    shared.update(&own, "laptop", Duration::from_secs(300));
    let mut limits = shared.upload(false).unwrap();
    limits["providers"][0]["sourceDeviceId"] = "laptop".into();
    let devices = serde_json::json!([{"deviceId": "laptop", "hostname": "Laptop"}]);
    let limits = SharedLimits::read(&limits, &devices);
    profile
        .shared
        .add_others(Vec::new(), None, Some(&limits), "desk");

    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    screen.type_in("Search providers", "nothing", |ui| profile.ui(ui, &[]));
    assert!(screen.text.contains("No matching entries"));
    let mut screen = Screen::new(420.0);
    profile.list = List::default();
    screen.frame(Vec::new(), |ui| profile.ui(ui, &[]));
    screen.type_in("Search providers", "kimi", |ui| profile.ui(ui, &[]));
    assert!(!screen.text.contains("No matching entries"));
    assert!(screen.find("Kimi · Readings available · Laptop").is_some());

    profile.list = List::default();
    profile.list.open = Some("codex");
    for item in ["Weekly", "Gone"] {
        profile.providers.show_item("codex", item, false).unwrap();
    }
    let windows = vec![timed(300), timed(10080)];
    let mut read = vec![state("codex", Status::Ready, windows)];
    profile.providers.trim(&mut read);
    let accounts = accounts(read, |_, _| (None, None));
    screen.frame(Vec::new(), |ui| profile.ui(ui, &accounts));
    // The account that Codex itself is signed in to.
    assert!(screen.text.contains("Connected"), "{}", screen.text);
    for name in ["Session", "Weekly", "Gone (not reported now)"] {
        assert!(screen.find(name).is_some(), "{name}");
    }
    let changes = profile.changes;
    screen.click("Show all again", |ui| profile.ui(ui, &accounts));
    assert_eq!(profile.changes, changes + 1);
    assert!(screen.find("Gone (not reported now)").is_none());
    assert!(screen.find("Show all again").is_none());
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
        let accounts = sample();
        let mut widest = 0.0_f32;
        for open in ["deepseek", "codex", "codex"] {
            profile.list.open = Some(open);
            screen.frame(Vec::new(), |ui| {
                profile.ui(ui, &accounts);
                compact::home(ui, &accounts, compact::Options::DASHBOARD);
                widest = widest.max(ui.min_rect().right());
                page(ui, &accounts, Beside::default());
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
    screen.frame(vec![], |ui| _ = page(ui, &accounts, Beside::default()));
    assert!(
        screen.text.contains("person@example.com"),
        "{}",
        screen.text
    );
    assert!(!screen.text.contains("Laptop"), "{}", screen.text);
    limit_settings::tests::mask(&screen.ctx);
    screen.frame(vec![], |ui| _ = page(ui, &accounts, Beside::default()));
    assert!(!screen.text.contains("person@"), "{}", screen.text);
    limit_settings::tests::name_sources(&screen.ctx);
    screen.frame(vec![], |ui| _ = page(ui, &accounts, Beside::default()));
    assert!(screen.text.contains(" · Web\n"), "{}", screen.text);
    assert!(screen.text.contains(" · OAuth · Laptop"), "{}", screen.text);
    // An old reading only names the computer.
    accounts[1].status = Status::Unavailable;
    screen.frame(vec![], |ui| _ = page(ui, &accounts, Beside::default()));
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
    let mut quota = crate::windows::limit_history::tests::weekly(Utc::now());
    quota.accounts = vec![limit_readings::Account {
        plan: Some("Plus".into()),
        name: Some("person@example.invalid".into()),
        ..Default::default()
    }];
    let past = State {
        provider: quota.provider,
        status: Status::Ready,
        quota: Some(quota),
        account: None,
        signed_in: false,
    };
    let mut fresh = past.clone();
    fresh.quota.as_mut().unwrap().history = Default::default();
    for state in [past, fresh] {
        let text = "Daily quota usage";
        let accounts = accounts(vec![state], |_, _| (None, None));
        let mut screen = Screen::new(400.0);
        let draw = |ui: &mut Ui| assert!(page(ui, &accounts, Beside::default()).is_none());
        screen.frame(Vec::new(), draw);
        assert!(!screen.text.contains(text));
        let at = egui::pos2(60.0, 58.0);
        screen.frame(vec![egui::Event::PointerMoved(at)], draw);
        for _ in 0..60 {
            screen.frame(Vec::new(), draw);
        }
        assert!(screen.text.contains(text), "{}", screen.text);
        // Above it is whose quota it is, and its times are those of the language.
        assert!(screen.text.contains("person@example.invalid"));
        assert!(screen.text.contains("AM") || screen.text.contains("PM"));
        // The reading of now is the first one.
        assert!(!screen.text.contains("History starts"));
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
    let draw = |ui: &mut Ui| assert!(page(ui, &accounts, Beside::default()).is_none());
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
    // It doesn't come back by itself with the page.
    screen.frame(Vec::new(), |_| ());
    for _ in 0..60 {
        screen.frame(Vec::new(), draw);
    }
    assert!(!screen.text.contains("Last 14 days"));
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
    screen.frame(vec![], |ui| _ = page(ui, &both, Beside::default()));
    assert!(!screen.text.contains("Total credits"));
    assert_eq!(with_workbuddy_total(&screen.ctx, both.clone()), both);
    limit_settings::tests::total_workbuddy(&screen.ctx);
    screen.frame(vec![], |ui| _ = page(ui, &both, Beside::default()));
    for text in ["Total credits", "240.00", "90.00", "150.00"] {
        assert!(screen.text.lines().any(|line| line == text), "{text}");
    }
    assert_eq!(with_workbuddy_total(&screen.ctx, both), [total]);
}

#[test]
fn workbuddy_totals_match_periods_when_account_windows_arrive_in_a_different_order() {
    let fixture = |key, daily, monthly, reverse| {
        let mut account = workbuddy("workbuddy", Some(key), daily);
        let mut month = workbuddy("workbuddy", Some(key), monthly);
        let windows = &mut account.quota.as_mut().unwrap().windows;
        windows[0].label = "Daily credits".into();
        let mut monthly = month.quota.as_mut().unwrap().windows.remove(0);
        monthly.label = "Monthly credits".into();
        windows.push(monthly);
        if reverse {
            windows.reverse();
        }
        account
    };
    let first = fixture("first", [3.0, 10.0], [14.0, 30.0], false);
    let second = fixture("second", [4.0, 20.0], [13.0, 20.0], true);
    let total = |other| workbuddy_total(&accounts(vec![first.clone(), other], |_, _| (None, None)));
    let reading = total(second.clone()).unwrap();
    let amounts: Vec<_> = reading
        .windows()
        .iter()
        .map(|window| {
            let credits = window.credits.unwrap();
            (credits.used, credits.limit, credits.left)
        })
        .collect();
    assert_eq!(amounts, [(7.0, 30.0, 23.0), (27.0, 50.0, 23.0)]);
    let mut short = second;
    short.quota.as_mut().unwrap().windows.pop();
    assert!(total(short).is_none());

    let large = accounts(
        vec![
            workbuddy("workbuddy", Some("one"), [1.0, 1e306]),
            workbuddy("workbuddy", Some("two"), [1.0, 1e306]),
        ],
        |_, _| (None, None),
    );
    let report = workbuddy_total(&large).unwrap();
    assert!(
        report.windows()[0]
            .detail
            .as_ref()
            .unwrap()
            .contains("2e306 credits")
    );
}

#[test]
fn a_subscription_is_offered_every_account_but_no_name() {
    let money = |amount: &str| {
        let shown = Some(format!("${amount}"));
        let mut window = Window::named("Credits".into(), None, None, shown, None);
        window.money = Some(("USD".into(), amount.into()));
        window
    };
    let (mut spent, mut plan, left) = (money("9"), money("7.5"), money("12.5"));
    spent.spent = true;
    plan.reset = Some(Utc::now());
    let kimi = |slot| State {
        account: Some(slot),
        ..state("kimi", Status::Ready, vec![Window::timed(300, 1.0, None)])
    };
    let states = vec![
        workbuddy("workbuddy", Some("a"), [1.0, 2.0]),
        kimi(1),
        kimi(2),
        kimi(3),
        state("deepseek", Status::Ready, vec![spent, plan, left]),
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
    // What was bought comes before the part that starts again, and nothing else counts.
    assert_eq!(offered[4].balance, Some(("USD".into(), 12.5)));
    assert!(offered[4].only_money && !offered[1].only_money);
    assert_eq!(offered[1].balance, None);
    assert_eq!(offered[0].shown.as_deref(), Some("you@example.com"));
    assert_eq!(offered[1].shown.as_deref(), Some("Work"));
    assert_ne!(offered[1].binding, offered[2].binding);
    // It stays the same when this computer gets another name.
    assert_eq!(billing_accounts(&known, "laptop"), offered);
}

#[test]
fn the_card_over_a_name_shows_the_saved_plan_and_what_the_usage_was_worth() {
    use crate::windows::billing_summary::{Cost, Data, Frame, Key, Overview};
    use crate::windows::subscriptions::tests::{day, period, record, shared, top_ups};
    use serde_json::json;

    let known = sample();
    let mut offered = billing_accounts(&known, "desk");
    let kimi = offered.iter_mut().filter(|own| own.service == "kimi");
    kimi.for_each(|own| own.balance = Some(("USD".into(), 5.0)));
    let kimi: Vec<_> = offered.iter().filter(|own| own.service == "kimi").collect();
    let bound = |mut value: serde_json::Value, key: &str| {
        value["bindingMode"] = json!("account");
        value["binding"]["accountKey"] = json!(key);
        record(value)
    };
    let plan = |id: &str, provider: &str, name: &str, amount| {
        let mut period = period("per_1", "2026-01-10", amount);
        period["planName"] = json!(name);
        let mut value = shared(id, provider, json!([period]));
        value["note"] = json!("me@example.com pays");
        value
    };
    let stopped = |mut value: serde_json::Value| {
        value["periods"][0]["autoRenew"] = json!(false);
        value["periods"][0]["endDate"] = json!("2026-04-10");
        value["autoRenew"] = json!(false);
        value["endDate"] = json!("2026-04-10");
        value
    };
    let paid = json!([
        {"id": "top_1", "date": "2026-01-01", "amountMinor": 1000},
        {"id": "top_2", "date": "2026-03-02", "amountMinor": 1500}
    ]);
    let records = [
        bound(plan("a", "codex", "Plus", 2000), ""),
        bound(
            stopped(plan("b", "kimi", "Moderato", 1900)),
            &kimi[0].binding.account_key,
        ),
        bound(top_ups("c", "kimi", paid), &kimi[0].binding.account_key),
    ];
    let mut month = [Cost::default(); billing_services::SERVICES.len()];
    for (service, usd) in [("codex", 90.0), ("kimi", 17.0)] {
        let partial = service == "kimi";
        month[billing_services::index(service).unwrap()] = Cost { usd, partial };
    }
    let today = day("2026-03-20");
    let frame = Frame {
        day: today,
        rates: crate::windows::currency::Settings::open(std::path::Path::new("none"))
            .billing_rates(),
        month: Some(month),
        year: None,
    };
    let key = Key {
        revision: 0,
        today,
        frame,
    };
    let overview = Overview::new(&records, &key);
    let data = Data {
        records: &records,
        accounts: &offered,
        overview: &overview,
        key: &key,
    };
    let computer = "desk";
    let beside = Beside {
        plans: Some(Plans { data, computer }),
        ..Beside::default()
    };
    let mut screen = Screen::new(420.0);
    limit_settings::tests::mask(&screen.ctx);
    screen.frame(Vec::new(), |ui| _ = page(ui, &known, Beside::default()));
    let cards = |screen: &Screen| {
        let labels = screen.nodes.iter().filter_map(|(_, node)| node.value());
        let cards = labels.filter(|label| label.contains("Price") || label.contains("/ mo"));
        cards.map(str::to_owned).collect::<Vec<_>>()
    };
    assert!(cards(&screen).is_empty());
    screen.frame(Vec::new(), |ui| _ = page(ui, &known, beside));
    let codex = "Price $20 / mo, Next charge Apr 10 · 21d left, Subscribed 2 mo · $60 to date, \
        ***@example.com pays, This month at API prices ≈ $90, Value 4.5×, \
        Equivalent API pricing for this month's tokens, not an amount you owe.";
    let kimi = "Total 2 · $34 / mo, This month at API prices ≈ $17 (partial) · all accounts, \
        Value ≥0.5×, Equivalent API pricing for this month's tokens, not an amount you owe.";
    let account = "Moderato, Price $19 / mo, Valid until Apr 10 · 21d left, Auto-renew Off, \
        Subscribed 2 mo · $57 to date, ***@example.com pays, \
        Top-ups, Last top-up Mar 2 · $15, Added this month $15, Total $25 · 2 top-ups, \
        Balance $5, Burn rate $0.26/day, Runs out Apr 8 · 19d left";
    // The other account of Kimi has no record.
    assert_eq!(cards(&screen), [codex, kimi, account]);
    assert!(!screen.text.contains("Next charge"));
    let over = egui::Event::PointerMoved(egui::pos2(300.0, 8.0));
    screen.frame(vec![over], |ui| _ = page(ui, &known, beside));
    for _ in 0..60 {
        screen.frame(Vec::new(), |ui| _ = page(ui, &known, beside));
    }
    for text in ["Next charge", "Apr 10 · 21d left", "4.5×"] {
        assert!(screen.text.lines().any(|line| line == text), "{text}");
    }
}

#[test]
fn an_added_codex_account_has_the_button_that_codex_gets_it_with() {
    use crate::windows::codex_limits::account_switch::{Button, Cli};

    let window = Window::timed(300, 40.0, Some(Utc::now() + TimeDelta::hours(2)));
    let own = |slot, signed_in| limit_readings::State {
        account: Some(slot),
        signed_in,
        ..state("codex", Status::Ready, vec![window.clone()])
    };
    let names = |slot: Option<u64>, _: Option<&AccountIdentity>| {
        let name = |slot: u64| ["Home", "Work", "Study"][slot as usize - 1];
        (None, slot.map(|slot| name(slot).into()))
    };
    let accounts = accounts(vec![own(1, true), own(2, false), own(3, false)], names);
    let mut screen = Screen::new(420.0);
    let mut shown = |buttons: Vec<(u64, Button)>, name: &str| {
        let buttons = buttons.into_iter();
        let buttons = buttons
            .map(|(slot, button)| (Cli::Codex, slot, button))
            .collect();
        let switches = switch::Switches::new(buttons);
        let beside = Beside {
            switches: Some(&switches),
            ..Beside::default()
        };
        let mut draw = |ui: &mut Ui| _ = page(ui, &accounts, beside);
        screen.frame(Vec::new(), &mut draw);
        let text = screen.text.clone();
        screen.click(name, &mut draw);
        (text, switches.clicked.take().map(|(_, slot)| slot))
    };
    let work = "Use Work as this device’s Codex account";
    let both = |state| vec![(2, state), (3, Button::Switch)];
    // It waits for the pointer, and a click names the account.
    let (text, clicked) = shown(both(Button::Switch), work);
    assert!(!text.contains("Switch") && !text.contains("Use Home"));
    assert_eq!(clicked, Some(2));
    // One at a time.
    let (text, _) = shown(both(Button::Switching), "Refresh Codex · Home");
    assert!(text.contains("Switching…"));
    let why = "Codex uses an API key on this computer, so its sign-in stays as it is.";
    let (text, clicked) = shown(both(Button::Failed(why)), &format!("{work} · {why}"));
    assert!(text.lines().any(|line| line == "Failed"));
    assert_eq!(clicked, Some(2));
}
