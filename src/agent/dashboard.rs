//! Runs the dashboard: what happens becomes its state, and the state becomes lines.

use super::agent_view::{self, AgentState};
use super::draw::{DANGER, Event, Look, MINT, WARNING, on_light};
use super::hub_view::{self, HubState, Shown};
use super::limits::Limits;
use super::scan::Overview;
use super::screen::{Colors, Line, Screen};
use super::summary::{Change, Fleet, News, Usage};
use super::term::{self, Input, Key, Raw};
use super::words::Word;
use super::{Note, Report};
use crate::hub::{Published, Watch};
use crate::language::{Language, preferred_languages};
use crate::source_stamp::{LONGEST_SKIP, Sources, Stamp};
use chrono::{Local, Utc};
use std::cell::{Cell, RefCell};
use std::io;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tokio::sync::{Notify, mpsc};

/// How often the folders of Codex and Claude are checked for changes.
const CHECK: Duration = Duration::from_secs(15);

pub(super) struct Dashboard {
    board: RefCell<Board>,
    changed: Notify,
    sources: Sources,
    /// The state of the logs before the last scan, and how long that scan took.
    scanned: RefCell<Option<Stamp>>,
    took: Cell<Duration>,
    /// Whether the user wants news on the Hub at least every five minutes.
    prompt: bool,
}

/// Only characters that every font has, for terminals that say nothing about themselves.
fn simple(get: impl Fn(&str) -> Option<String>) -> bool {
    let known = ["WT_SESSION", "TERM_PROGRAM", "ConEmuANSI", "TERM"];
    let known = known.iter().any(|name| get(name).is_some());
    cfg!(windows) && !known || get("TERM").as_deref() == Some("linux")
}

/// Some terminals say which of the 16 colors is behind the text, as in `0;15`.
fn light(get: impl Fn(&str) -> Option<String>) -> Option<bool> {
    let colors = get("COLORFGBG")?;
    let back: u8 = colors.rsplit(';').next()?.parse().ok()?;
    Some(matches!(back, 7 | 9..=15))
}

impl Dashboard {
    /// `agent` names this computer and the Hub that gets its usage.
    pub(super) fn new(
        language: Language,
        agent: Option<(String, String)>,
        hub: Option<(String, Option<String>)>,
        prompt: bool,
    ) -> Self {
        let get = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        let language = if language == Language::System {
            Language::from_preferences(preferred_languages())
        } else {
            language
        };
        let look = Look {
            colors: Colors::of(get),
            simple: simple(get),
            framed: true,
            outline: false,
            light: light(get).unwrap_or_else(term::console_is_light),
            language,
        };
        Self {
            board: RefCell::new(Board::new(look, agent, hub)),
            changed: Notify::new(),
            sources: Sources::from_env(|key| std::env::var_os(key)),
            scanned: RefCell::new(None),
            took: Cell::new(Duration::ZERO),
            prompt,
        }
    }

    pub(super) fn language(&self) -> Language {
        self.board.borrow().look.language
    }

    /// Runs until the user leaves. The terminal is as before when this returns or is dropped.
    pub(super) async fn run(&self, raw: Raw, mut hub: Option<Watch>) -> io::Result<()> {
        let writer = Writer::start()?;
        // Dropped before the terminal is restored.
        let (writer, _raw) = (writer, raw);
        let look = self.board.borrow().look;
        // A Linux console would show the question instead.
        let asks = look.colors != Colors::None
            && std::env::var_os("TERM").is_none_or(|term| term != "linux");
        let (send, mut keys) = mpsc::channel(64);
        thread::Builder::new()
            .name("terminal keys".into())
            .spawn(move || term::read(asks, |input| send.blocking_send(input).is_ok()))?;
        if asks {
            term::ask_background()?;
        }
        let mut minute = tokio::time::interval(Duration::from_secs(60));
        let mut resized = Resized::new()?;
        let mut passed = false;
        loop {
            if let Some(hub) = &mut hub
                && let Some(published) = hub.latest()
            {
                self.board.borrow_mut().follow(published, passed);
            }
            passed = false;
            if !term::open() {
                // A background task crashed and its message is on the screen. Ctrl+C still ends
                // the program.
                return std::future::pending().await;
            }
            if !writer.show(self.picture(term::size())) {
                return Ok(());
            }
            tokio::select! {
                input = keys.recv() => match input {
                    Some(Input::Key(key)) if !self.board.borrow_mut().press(key) => return Ok(()),
                    Some(Input::Background(light)) => self.board.borrow_mut().look.light = light,
                    // Nobody can ask to leave any more.
                    None => return Ok(()),
                    Some(_) => (),
                },
                () = self.changed.notified() => (),
                () = resized.wait() => (),
                () = changed(&mut hub) => (),
                // The time since an upload is part of what is shown.
                _ = minute.tick() => passed = true,
            }
        }
    }

    fn picture(&self, size: (usize, usize)) -> Picture {
        let board = self.board.borrow();
        Picture {
            lines: board.draw(size),
            size,
            colors: board.look.colors,
        }
    }

    fn update(&self, change: impl FnOnce(&mut Board)) {
        change(&mut self.board.borrow_mut());
        self.changed.notify_one();
    }
}

async fn changed(hub: &mut Option<Watch>) {
    match hub {
        Some(hub) => hub.changed().await,
        None => std::future::pending().await,
    }
}

impl Report for Dashboard {
    async fn scan(&self) {
        let sources = self.sources.clone();
        let stamp = tokio::task::spawn_blocking(move || sources.stamp()).await;
        *self.scanned.borrow_mut() = stamp.ok();
    }

    fn scanned(&self, overview: Overview, took: Duration) {
        self.took.set(took);
        let language = self.language();
        self.update(|board| board.scanned(Usage::new(overview, language)));
    }

    fn wants_sessions(&self) -> bool {
        true
    }

    fn limits(&self, limits: &Limits) {
        let rows = limits.rows(self.language());
        let same = |agent: &AgentState| agent.limits == rows;
        if !self.board.borrow().agent.as_ref().is_none_or(same) {
            self.update(|board| {
                if let Some(agent) = &mut board.agent {
                    agent.limits = rows;
                }
            });
        }
    }

    fn note(&self, note: Note) -> io::Result<()> {
        self.update(|board| board.note(note));
        Ok(())
    }

    /// New usage does not wait for the whole interval, unless a longer one was chosen.
    async fn wait(&self, delay: Duration, sent: bool) {
        let news = async {
            if !self.prompt || !sent {
                return std::future::pending().await;
            }
            // Reading the logs again takes a tenth of the time at most.
            let pause = CHECK.max(self.took.get() * 10);
            loop {
                tokio::time::sleep(pause).await;
                let sources = self.sources.clone();
                let Ok(now) = tokio::task::spawn_blocking(move || sources.stamp()).await else {
                    return std::future::pending().await;
                };
                let known = self.scanned.borrow();
                if known
                    .as_ref()
                    .is_some_and(|known| !known.covers(&now, LONGEST_SKIP))
                {
                    return;
                }
            }
        };
        tokio::select! {
            () = tokio::time::sleep(delay) => (),
            () = news => (),
        }
    }
}

#[cfg(unix)]
struct Resized(tokio::signal::unix::Signal);

#[cfg(unix)]
impl Resized {
    fn new() -> io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        signal(SignalKind::window_change()).map(Self)
    }

    async fn wait(&mut self) {
        if self.0.recv().await.is_none() {
            std::future::pending().await
        }
    }
}

/// A Windows console reports its size between the keys.
#[cfg(windows)]
struct Resized;

#[cfg(windows)]
impl Resized {
    fn new() -> io::Result<Self> {
        Ok(Self)
    }

    async fn wait(&mut self) {
        std::future::pending().await
    }
}

struct Picture {
    lines: Vec<Line>,
    size: (usize, usize),
    colors: Colors,
}

#[derive(Default)]
struct Next {
    picture: Option<Picture>,
    closed: bool,
}

/// Writes on a thread of its own. A terminal stops taking text while someone selects some in it,
/// and the Hub has to go on.
struct Writer {
    next: Arc<(Mutex<Next>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    fn start() -> io::Result<Self> {
        let next = Arc::new((Mutex::new(Next::default()), Condvar::new()));
        let shared = next.clone();
        let thread = thread::Builder::new()
            .name("terminal".into())
            .spawn(move || {
                let mut screen = Screen::default();
                let (next, ready) = &*shared;
                loop {
                    let picture = {
                        let next = next.lock().unwrap_or_else(|poison| poison.into_inner());
                        let mut next = ready
                            .wait_while(next, |next| next.picture.is_none() && !next.closed)
                            .unwrap_or_else(|poison| poison.into_inner());
                        if next.closed {
                            return;
                        }
                        next.picture.take()
                    };
                    let drawn = picture
                        .filter(|_| term::open())
                        .map(|new: Picture| screen.draw(&new.lines, new.size, new.colors));
                    if let Some(Err(_)) = drawn {
                        next.lock()
                            .unwrap_or_else(|poison| poison.into_inner())
                            .closed = true;
                        return;
                    }
                }
            })?;
        Ok(Self {
            next,
            thread: Some(thread),
        })
    }

    /// Only the newest picture counts. Returns false when the terminal is gone.
    fn show(&self, picture: Picture) -> bool {
        let mut next = self
            .next
            .0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        next.picture = Some(picture);
        self.next.1.notify_one();
        !next.closed
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.next
            .0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .closed = true;
        self.next.1.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Everything the dashboard shows.
struct Board {
    look: Look,
    tab: usize,
    hub_first: bool,
    /// Whether the Hub was seen. What it has at the start is not news.
    seen: bool,
    /// What the Hub served when it was read last.
    published: Option<Arc<Published>>,
    selection: Option<String>,
    agent: Option<AgentState>,
    hub: Option<HubState>,
}

impl Board {
    fn new(
        look: Look,
        agent: Option<(String, String)>,
        hub: Option<(String, Option<String>)>,
    ) -> Self {
        let started = event("✓", Some(MINT), look.say(Word::HubStarted));
        Self {
            look,
            tab: 0,
            hub_first: hub.is_some(),
            seen: false,
            published: None,
            selection: None,
            agent: agent.map(|(device, host)| AgentState {
                device,
                host,
                events: vec![event("·", None, look.say(Word::StartingScan))],
                ..AgentState::default()
            }),
            hub: hub.map(|(address, local)| HubState {
                fleet: Fleet::default(),
                events: vec![started],
                address,
                local,
            }),
        }
    }

    fn draw(&self, size: (usize, usize)) -> Vec<Line> {
        let lines = self.view(size);
        if self.look.light {
            return lines.into_iter().map(on_light).collect();
        }
        lines
    }

    fn view(&self, size: (usize, usize)) -> Vec<Line> {
        let shown = Shown {
            tab: self.tab,
            selection: self.selection.as_deref(),
            now: Utc::now(),
        };
        match (&self.hub, &self.agent) {
            (Some(hub), agent) if self.hub_first || agent.is_none() => {
                hub_view::draw(&self.look, hub, agent.as_ref(), &shown, size)
            }
            (hub, Some(agent)) => {
                agent_view::draw(&self.look, agent, self.tab, hub.is_some(), size)
            }
            _ => Vec::new(),
        }
    }

    /// Returns false for the keys that leave.
    fn press(&mut self, key: Key) -> bool {
        match key {
            Key::Char('q') | Key::Interrupt => return false,
            Key::Char('b') => self.look.framed = !self.look.framed,
            Key::Char('c') => self.look.outline = !self.look.outline,
            Key::Char(digit @ '1'..='3') => self.tab = digit as usize - '1' as usize,
            Key::Left => self.tab = (self.tab + 2) % 3,
            Key::Right => self.tab = (self.tab + 1) % 3,
            Key::Tab if self.agent.is_some() => self.hub_first = !self.hub_first,
            Key::Up | Key::Down if self.hub_first => {
                if let Some(hub) = &self.hub {
                    let selection = self.selection.as_deref();
                    let (devices, index) = hub_view::selected(&hub.fleet, self.tab, selection);
                    let next = if key == Key::Up {
                        index.saturating_sub(1)
                    } else {
                        index + 1
                    };
                    if let Some(device) = devices.get(next) {
                        self.selection = Some(device.id.clone());
                    }
                }
            }
            _ => (),
        }
        true
    }

    fn scanned(&mut self, usage: Option<Usage>) {
        let look = self.look;
        let Some(agent) = &mut self.agent else {
            return;
        };
        let Some(usage) = usage else {
            return;
        };
        let news = usage.news(agent.usage.as_ref());
        agent.scan_failed = false;
        agent.usage = Some(usage);
        let news = match news {
            None => return,
            Some(News::Read) => event("·", None, look.say(Word::UsageUpdated)),
            Some(News::Revised) => event("·", None, look.say(Word::TotalsRevised)),
            Some(News::Added { tokens, tool }) => {
                let (name, color) =
                    tool.unwrap_or_else(|| (look.say(Word::Today).to_owned(), Some(MINT)));
                added(&look, &name, color, tokens)
            }
        };
        remember(&mut agent.events, news);
    }

    fn note(&mut self, note: Note) {
        let look = self.look;
        let Some(agent) = &mut self.agent else {
            return;
        };
        agent.uploading = matches!(note, Note::Sending);
        agent.waiting = matches!(note, Note::Waiting);
        let news = match note {
            Note::Sending | Note::Turn => return,
            Note::LeftOut(tools) => {
                let text = Word::RecordsLeftOut.with(look.language, tools);
                event("!", Some(WARNING), &text)
            }
            Note::Waiting => event("·", None, look.say(Word::SentElsewhere)),
            Note::Shared(_) => {
                let news = event("✓", Some(MINT), look.say(Word::SyncedToHub));
                agent.sync_failed = false;
                agent.synced = Some(news.time.clone());
                news
            }
            Note::Failed { scanned, .. } => {
                let (word, color) = if scanned {
                    agent.sync_failed = true;
                    (Word::SyncFailed, WARNING)
                } else {
                    agent.scan_failed = true;
                    (Word::ScanFailed, DANGER)
                };
                let (what, how) = (look.say(word), look.say(Word::RunForDetails));
                event("!", Some(color), &format!("{what} · {how}"))
            }
        };
        remember(&mut agent.events, news);
    }

    /// Every key brings this here too, so only something new is read, or the same after a
    /// minute, when a device can have become quiet.
    fn follow(&mut self, published: Arc<Published>, minute: bool) {
        let same = |last: &Arc<Published>| Arc::ptr_eq(last, &published);
        if minute || !self.published.as_ref().is_some_and(same) {
            self.served(&published.stats);
            self.published = Some(published);
        }
    }

    /// What the Hub of this computer serves now.
    fn served(&mut self, stats: &serde_json::Value) {
        let look = self.look;
        let Some(hub) = &mut self.hub else {
            return;
        };
        let fleet = Fleet::read(stats, Utc::now(), look.language);
        if std::mem::replace(&mut self.seen, true) {
            for (name, change) in fleet.news(&hub.fleet) {
                let say = |word: Word| word.with(look.language, &name);
                remember(
                    &mut hub.events,
                    match change {
                        Change::Joined => event("+", Some(MINT), &say(Word::Joined)),
                        Change::Back => event("●", Some(MINT), &say(Word::Back)),
                        Change::Quiet => event("○", None, &say(Word::Quiet)),
                        Change::Added(tokens) => added(&look, &name, Some(MINT), tokens),
                    },
                );
            }
        }
        hub.fleet = fleet;
    }
}

fn event(mark: &'static str, color: Option<u32>, text: &str) -> Event {
    Event {
        time: Local::now().format("%H:%M:%S").to_string(),
        mark,
        color,
        text: text.to_owned(),
    }
}

fn added(look: &Look, name: &str, color: Option<u32>, tokens: u64) -> Event {
    let tokens = Word::CountTokens.with(look.language, &look.number(tokens));
    event("↑", color, &format!("{name}  +{tokens}"))
}

/// Keeps the last three. A success that repeats replaces the one before, so it pushes no news out.
fn remember(events: &mut Vec<Event>, news: Event) {
    let repeats = |at: usize, last: &Event| at == 0 || news.mark == "✓" && last.mark == "✓";
    let same = events
        .iter()
        .enumerate()
        .position(|(at, last)| last.text == news.text && repeats(at, last))
        .filter(|_| news.mark != "↑");
    if let Some(same) = same {
        events.remove(same);
    }
    events.insert(0, news);
    events.truncate(3);
}

#[cfg(test)]
mod tests {
    use super::super::agent_view::tests::{state, text};
    use super::super::draw::LOOK;
    use super::*;
    use serde_json::json;

    fn device(id: &str, tokens: u64) -> serde_json::Value {
        let period = json!({"totalTokens": tokens, "clients": {"codex": tokens}});
        json!({
            "deviceId": id, "hostname": id, "stale": false, "receivedAt": Utc::now(),
            "periodWindows": {"today": {"key": "2026-12-24"}},
            "periods": {"today": period, "month": period, "allTime": period},
        })
    }

    fn stats(devices: &[serde_json::Value]) -> serde_json::Value {
        json!({"devices": devices, "periods": {}})
    }

    fn both() -> Board {
        let agent = ("generated".to_owned(), "127.0.0.1:17324".to_owned());
        let hub = ("127.0.0.1:17324".to_owned(), Some("a".to_owned()));
        Board::new(LOOK, Some(agent), Some(hub))
    }

    #[test]
    fn keys_switch_views_periods_and_devices() {
        let mut board = both();
        board.served(&stats(&[device("a", 30), device("b", 20), device("c", 10)]));
        let page = |board: &Board| text(&board.draw((104, 40)));
        assert!(page(&board).contains("Listening on 127.0.0.1:17324"));
        for (key, device) in [
            (Key::Down, "b"),
            (Key::Down, "c"),
            (Key::Down, "c"),
            (Key::Up, "b"),
        ] {
            assert!(board.press(key));
            assert_eq!(board.selection.as_deref(), Some(device));
        }
        // The selection stays with the device when another one passes it.
        board.served(&stats(&[device("a", 30), device("b", 20), device("c", 90)]));
        assert!(page(&board).contains("❯ ● b"));

        assert!(board.press(Key::Tab));
        assert!(page(&board).contains("Reading local usage…"));
        assert!(board.press(Key::Down));
        assert_eq!(board.selection.as_deref(), Some("b"));
        for (key, tab) in [
            (Key::Left, 2),
            (Key::Right, 0),
            (Key::Right, 1),
            (Key::Char('3'), 2),
            (Key::Char('1'), 0),
            (Key::Char('4'), 0),
            (Key::Enter, 0),
        ] {
            assert!(board.press(key));
            assert_eq!(board.tab, tab);
        }
        assert!(board.press(Key::Char('b')) && !board.look.framed);
        assert!(board.press(Key::Char('c')) && board.look.outline);
        assert!(!board.press(Key::Char('q')) && !board.press(Key::Interrupt));
        // Alone, neither role has a second view.
        let hub = ("127.0.0.1:1".to_owned(), None);
        let mut hub = Board::new(LOOK, None, Some(hub));
        assert!(hub.press(Key::Tab));
        assert!(page(&hub).contains("Listening on"));
    }

    #[test]
    fn what_a_hub_serves_is_read_once_and_after_each_minute() {
        let published = |tokens| {
            Arc::new(Published {
                stats: stats(&[device("a", tokens)]),
                devices: json!([]),
                history: json!({}),
            })
        };
        let mut board = both();
        // Forgets what was read, so that it shows whether it is read again.
        let mut reads = |published: &Arc<Published>, minute| {
            board.hub.as_mut().unwrap().fleet = Fleet::default();
            board.follow(published.clone(), minute);
            !board.hub.as_ref().unwrap().fleet.devices.is_empty()
        };
        let first = published(30);
        assert!(reads(&first, false));
        assert!(!reads(&first, false), "a key was pressed");
        assert!(reads(&first, true));
        assert!(!reads(&first, false));
        // An equal one that was served later is a new one.
        assert!(reads(&published(30), false));
    }

    #[test]
    fn an_agent_that_waits_for_its_turn_says_so() {
        let mut board = both();
        board.note(Note::Waiting);
        let page = |board: &Board| text(&board.draw((104, 40)));
        assert!(page(&board).contains("● Waiting"), "{}", page(&board));
        board.press(Key::Tab);
        assert!(page(&board).contains("Another program sends this usage"));
        board.note(Note::Turn);
        assert!(page(&board).contains("Reading local usage…"));
        assert!(!page(&board).contains("Waiting"));
    }

    #[test]
    fn what_happens_is_told_once_and_newest_first() {
        let mut board = both();
        let usage = state().usage.unwrap();
        board.scanned(Some(usage.clone()));
        board.note(Note::Sending);
        assert!(board.agent.as_ref().unwrap().uploading);
        board.note(Note::Shared(&json!({})));
        board.scanned(Some(usage.clone()));
        board.note(Note::Shared(&json!({})));
        let told = |board: &Board| {
            let events = board.agent.as_ref().unwrap().events.iter();
            events.map(|event| event.text.clone()).collect::<Vec<_>>()
        };
        assert_eq!(
            told(&board),
            [
                "Sent to the Hub",
                "Local usage updated",
                "Starting local scan"
            ]
        );
        let mut more = usage.clone();
        more.periods[0].total += 1_500;
        more.periods[0].tools[0].tokens += 1_500;
        board.scanned(Some(more));
        assert_eq!(told(&board)[0], "Codex  +1,500 tokens");
        board.note(Note::Shared(&json!({})));
        let expected = [
            "Sent to the Hub",
            "Codex  +1,500 tokens",
            "Local usage updated",
        ];
        assert_eq!(told(&board), expected);
        let error = io::Error::other("generated");
        board.note(Note::Failed {
            error: &error,
            scanned: true,
        });
        let agent = board.agent.as_ref().unwrap();
        assert!(agent.sync_failed && !agent.scan_failed && !agent.uploading);
        assert_eq!(told(&board).len(), 3);
        board.note(Note::Shared(&json!({})));
        assert!(!board.agent.as_ref().unwrap().sync_failed);

        board.served(&stats(&[device("a", 30)]));
        board.served(&stats(&[device("a", 30)]));
        board.served(&stats(&[device("a", 45), device("b", 1)]));
        let events = &board.hub.as_ref().unwrap().events;
        let told: Vec<_> = events.iter().map(|event| event.text.as_str()).collect();
        assert_eq!(told, ["b joined", "a  +15 tokens", "Hub started"]);
    }

    #[test]
    fn a_light_background_changes_only_the_colors() {
        let mut board = both();
        let dark = board.draw((104, 40));
        board.look.light = true;
        let light = board.draw((104, 40));
        assert_eq!(text(&dark), text(&light));
        assert_ne!(dark, light);
        let says = |value: &'static str| {
            super::light(move |key| (key == "COLORFGBG").then(|| value.to_owned()))
        };
        assert_eq!([says("0;15"), says("0;default;7")], [Some(true); 2]);
        assert_eq!([says("15;0"), says("7;8")], [Some(false); 2]);
        assert_eq!([says("0;default"), super::light(|_| None)], [None; 2]);
    }

    #[test]
    fn unknown_consoles_get_characters_that_every_font_has() {
        let get = |name: &'static str, value: &'static str| {
            simple(move |key| (key == name).then(|| value.to_owned()))
        };
        assert_eq!(simple(|_| None), cfg!(windows));
        assert!(!get("WT_SESSION", "generated"));
        assert!(!get("TERM", "xterm-256color"));
        assert!(get("TERM", "linux"));
    }
}
