mod store;

use super::Reports;
use crate::desktop_locale::{fill, language, phrase};
use crate::desktop_look::rows::{button_row, note, switch_row};
use crate::desktop_ui::format_tokens;
use crate::hub::subscriptions::Exchange;
use crate::icloud_subscriptions::{ICLOUD, Look, Subscriptions};
use crate::profile_json;
use crate::windows::billing::Link;
use crate::windows::file_picker;
use chrono::Utc;
use eframe::egui::{Align, Context, Layout, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;

use store::{Folder, Store, Summary, Usage, machine};

const POLL: Duration = Duration::from_secs(10);
/// How long the app waits at the end for a write that has started.
const GOODBYE: Duration = Duration::from_secs(2);

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct Consent {
    folder: Option<Folder>,
    enabled: bool,
    /// Asked for on its own, because sync first shared only usage.
    subscriptions: bool,
}

#[derive(Clone, Default)]
struct Request {
    generation: u64,
    folder: Option<Folder>,
    usage: Option<Usage>,
    subscriptions: bool,
}

/// What the app asks about the shared list of subscriptions.
enum Ask {
    Exchange(Exchange),
    /// These records are set aside now.
    Kept(Vec<Value>),
}

#[derive(Clone, Default, PartialEq)]
struct View {
    generation: u64,
    ready: bool,
    waiting: bool,
    summary: Summary,
    subscriptions: Look,
}

pub(super) struct Sync {
    config: Consent,
    config_path: PathBuf,
    fixture_folder: Option<PathBuf>,
    generation: u64,
    notice: Option<&'static str>,
    request: Option<watch::Sender<Request>>,
    asks: UnboundedSender<Ask>,
    /// The records that are set aside already, until the folder no longer names them.
    kept: RefCell<Vec<Value>>,
    result: Arc<Mutex<View>>,
    current: View,
    worker: Option<JoinHandle<()>>,
}

impl Sync {
    pub(super) fn open(
        profile: &Path,
        fixture: bool,
        default_profile: bool,
        ctx: &Context,
    ) -> Option<Self> {
        let (state, fixture_folder) = if fixture {
            (
                profile.join("icloud-fixture-state"),
                Some(profile.join("icloud-fixture")),
            )
        } else if default_profile {
            (profile.to_owned(), None)
        } else {
            return None;
        };
        let lock = profile_json::lock_directory(&state, ".icloud-sync.lock").ok()?;
        let config_path = state.join("icloud-sync.json");
        let (config, notice) = match profile_json::read::<Consent>(&config_path) {
            Ok(config) => (config, None),
            Err(_) => (
                Consent::default(),
                Some("Could not read the saved iCloud settings."),
            ),
        };
        let folder = config.folder.clone().filter(|_| config.enabled);
        let (request, inbox) = watch::channel(Request {
            folder,
            subscriptions: config.subscriptions,
            ..Request::default()
        });
        let (asks, asked) = unbounded_channel();
        let result = Arc::new(Mutex::new(View::default()));
        let output = result.clone();
        let ctx = ctx.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .ok()?;
        let worker = thread::Builder::new()
            .name("iCloud usage".into())
            .spawn(move || {
                // Whatever this thread waits for, no other window writes beside it.
                let _lock: profile_json::DirectoryLock = lock;
                runtime.block_on(run(state, inbox, asked, output, ctx));
            })
            .ok()?;
        Some(Self {
            config,
            config_path,
            fixture_folder,
            generation: 0,
            notice,
            request: Some(request),
            asks,
            kept: RefCell::default(),
            result,
            current: View::default(),
            worker: Some(worker),
        })
    }

    fn update(&self, change: impl FnOnce(&mut Request)) {
        if let Some(request) = &self.request {
            request.send_modify(change);
        }
    }

    fn save(&mut self, config: Consent, reports: Option<&Reports>) {
        if profile_json::write(&self.config_path, &config).is_err() {
            self.notice = Some("Could not save the iCloud settings.");
            return;
        }
        self.config = config;
        self.notice = None;
        self.generation = self.generation.wrapping_add(1);
        self.current = View {
            generation: self.generation,
            ..View::default()
        };
        let usage = reports.map(Usage::from);
        self.update(|request| {
            *request = Request {
                generation: self.generation,
                folder: self.config.folder.clone().filter(|_| self.config.enabled),
                usage,
                subscriptions: self.config.subscriptions,
            };
        });
    }

    fn choose_folder(&mut self, path: &Path) {
        match Folder::select(path) {
            Ok(folder) if self.config.folder.as_ref() == Some(&folder) => self.notice = None,
            Ok(folder) => self.save(
                Consent {
                    folder: Some(folder),
                    ..Consent::default()
                },
                None,
            ),
            Err(_) => self.notice = Some("Could not open the selected folder."),
        }
    }

    pub(super) fn choose_fixture(&mut self) {
        if let Some(path) = self.fixture_folder.clone() {
            self.choose_folder(&path);
        }
    }

    pub(super) fn set_enabled(&mut self, enabled: bool, reports: Option<&Reports>) {
        if self.config.folder.is_some() && self.config.enabled != enabled {
            self.save(
                Consent {
                    enabled,
                    ..self.config.clone()
                },
                reports,
            );
        }
    }

    fn share_subscriptions(&mut self, subscriptions: bool, reports: Option<&Reports>) {
        self.save(
            Consent {
                subscriptions,
                ..self.config.clone()
            },
            reports,
        );
    }

    pub(super) fn record(&self, reports: Option<&Reports>) {
        if self.config.enabled {
            self.update(|request| request.usage = reports.map(Usage::from));
        }
    }

    pub(super) fn refresh(&self) {
        if self.config.enabled {
            self.update(|_| {});
        }
    }

    pub(super) fn poll(&mut self) -> bool {
        let result = self
            .result
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if result.generation == self.generation && *result != self.current {
            self.current = result.clone();
            true
        } else {
            false
        }
    }

    pub(super) fn settings(&mut self, ui: &mut Ui, reports: Option<&Reports>) {
        let name = self.config.folder.as_ref().and_then(Folder::name);
        let name = name.map(str::to_owned);
        let title = name.as_deref().unwrap_or("Folder in iCloud Drive");
        if button_row(ui, title, "Choose Folder…", true).clicked() {
            let message = phrase(ui, "Choose a folder in iCloud Drive");
            if let Ok(Some(path)) = file_picker::folder(0, message) {
                self.choose_folder(&path);
            }
        }
        if self.config.folder.is_none() {
            note(
                ui,
                "Choose a folder in iCloud Drive to share usage totals with your Macs.",
            );
        } else {
            let mut enabled = self.config.enabled;
            if switch_row(ui, "Sync usage between Macs", &mut enabled) {
                self.set_enabled(enabled, reports);
            }
        }
        if self.config.enabled {
            note(ui, self.status());
            self.totals(ui);
            note(
                ui,
                "Turning off sync leaves what was last shared in the folder.",
            );
            let mut subscriptions = self.config.subscriptions;
            if switch_row(ui, "Sync subscriptions between Macs", &mut subscriptions) {
                self.share_subscriptions(subscriptions, reports);
            }
            note(
                ui,
                "Every Mac with this folder can then read and change the list: plans, prices, dates, notes and account names.",
            );
        }
        if let Some(notice) = self.notice {
            note(ui, notice);
        }
    }

    /// The list of subscriptions that the Macs share, while that is on.
    pub(super) fn subscriptions(&self) -> Option<(Link, Vec<Value>)> {
        if !self.config.enabled || !self.config.subscriptions {
            return None;
        }
        let look = &self.current.subscriptions;
        let link = Link {
            hub: ICLOUD.into(),
            version: Some(look.version.as_str().into()),
            online: self.current.ready && !self.current.waiting && look.readable,
            epoch: self.generation,
        };
        let kept = self.kept.borrow();
        let lost = look.lost.iter().filter(|record| !kept.contains(record));
        Some((link, lost.cloned().collect()))
    }

    pub(super) fn exchange(&self, exchange: Exchange) -> bool {
        self.asks.send(Ask::Exchange(exchange)).is_ok()
    }

    pub(super) fn kept(&self, records: Vec<Value>) {
        *self.kept.borrow_mut() = records.clone();
        let _ = self.asks.send(Ask::Kept(records));
    }

    fn status(&self) -> &'static str {
        if self.current.waiting {
            "Waiting for the selected folder"
        } else if !self.current.ready {
            "Checking the selected folder"
        } else if self.current.summary.ahead > 0 {
            "The newest totals of another Mac don't count because a clock is wrong. Check the date and time on both Macs."
        } else if self.current.summary.delayed {
            "Showing the last received totals"
        } else {
            "In sync with the selected folder"
        }
    }

    /// The three totals of all Macs together.
    fn totals(&self, ui: &mut Ui) {
        let summary = &self.current.summary;
        if summary.devices == 0 {
            return;
        }
        let language = language(ui);
        note(
            ui,
            fill(ui, "All Macs: {count}", &[("count", &summary.devices)]),
        );
        let periods = ["Today", "This Month", "All Time"];
        for (period, total) in periods.into_iter().zip(&summary.periods) {
            let unknown = total.tokens > 0 && total.unpriced == total.tokens;
            let cost = if !total.cost.is_finite() || unknown {
                "—".to_owned()
            } else {
                let partial = if total.unpriced > 0 { "+" } else { "" };
                format!("${}{partial}", language.money(total.cost, 2))
            };
            let value = format!("{} · {cost}", format_tokens(total.tokens));
            ui.horizontal(|ui| {
                ui.label(phrase(ui, period));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(value));
            });
        }
    }

    pub(super) fn evidence(&self) -> Value {
        let summary = &self.current.summary;
        json!({"enabled":self.config.enabled,"selected":self.config.folder.is_some(),
            "ready":self.current.ready,"waiting":self.current.waiting,"delayed":summary.delayed,"ahead":summary.ahead,
            "devices":summary.devices,"totals":summary.periods.each_ref().map(|period| period.tokens.to_string())})
    }
}

impl Drop for Sync {
    fn drop(&mut self) {
        self.request.take();
        // iCloud Drive can hold up a file for as long as it wants. Quitting doesn't wait for that,
        // and an unfinished write only leaves the earlier file.
        if let Some(worker) = self.worker.take() {
            let end = Instant::now() + GOODBYE;
            while !worker.is_finished() && Instant::now() < end {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

async fn run(
    state: PathBuf,
    mut input: watch::Receiver<Request>,
    mut asked: UnboundedReceiver<Ask>,
    output: Arc<Mutex<View>>,
    ctx: Context,
) {
    let mut store: Option<(Store, String, Subscriptions)> = None;
    let mut view = View::default();
    let mut waiting = None;
    loop {
        let current = input.borrow_and_update().clone();
        if current.generation != view.generation {
            store = None;
            view = View {
                generation: current.generation,
                ..View::default()
            };
        }
        if let Some(folder) = current.folder {
            if store.is_none() {
                store = Store::open(&state, folder, machine()).ok().map(|store| {
                    let writer = store.writer();
                    let subscriptions = Subscriptions::new(&state, &writer);
                    (store, writer, subscriptions)
                });
            }
            if let Some((store, writer, subscriptions)) = &mut store {
                let now = Utc::now();
                let active = || {
                    let live = input.borrow();
                    (live.folder.is_some() && live.generation == current.generation).then_some(live)
                };
                match store.sync(current.usage.as_ref(), now, active) {
                    Ok(summary) => {
                        view.ready = true;
                        view.waiting = false;
                        view.summary = summary;
                    }
                    Err(_) => {
                        view.waiting = true;
                        view.summary = store.summary(current.usage.as_ref(), now, true);
                    }
                }
                if *writer != store.writer() {
                    // Another Mac had the same name, and its documents are not from here.
                    *writer = store.writer();
                    *subscriptions = Subscriptions::new(&state, writer);
                }
                if current.subscriptions
                    && let Ok(shelf) = store.shelf(active)
                {
                    // An exchange that nobody can carry out ends without an answer.
                    while let Some(ask) = waiting.take().or_else(|| asked.try_recv().ok()) {
                        match ask {
                            Ask::Exchange(exchange) => subscriptions.exchange(&shelf, exchange),
                            Ask::Kept(records) => subscriptions.kept(&records),
                        }
                        ctx.request_repaint();
                    }
                    view.subscriptions = subscriptions.look(&shelf);
                }
            } else {
                view.waiting = true;
            }
        }
        {
            let mut output = output.lock().unwrap_or_else(|error| error.into_inner());
            if *output != view {
                *output = view.clone();
                ctx.request_repaint();
            }
        }
        // Whatever is left can't be answered without the folder.
        waiting = None;
        while asked.try_recv().is_ok() {}
        tokio::select! {
            biased;
            change = input.changed() => if change.is_err() { break; },
            ask = asked.recv() => match ask {
                Some(ask) => waiting = Some(ask),
                None => break,
            },
            _ = tokio::time::sleep(POLL), if store.is_some() || view.waiting => {},
        }
    }
}
