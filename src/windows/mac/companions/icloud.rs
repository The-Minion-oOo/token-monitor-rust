mod store;

use super::Reports;
use crate::desktop_locale::{fill, language, phrase};
use crate::desktop_look::rows::{button_row, note, switch_row};
use crate::desktop_ui::format_tokens;
use crate::icloud_subscriptions::{Choice, Subscriptions, Summary as Shared};
use crate::profile_json;
use crate::windows::file_picker;
use chrono::Utc;
use eframe::egui::{Align, Context, Layout, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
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
    /// An answer about subscriptions that were set aside, with its number.
    choice: Option<(u64, Choice)>,
    /// The answers that belong to an earlier folder and no longer count.
    past: u64,
}

#[derive(Clone, Default, PartialEq)]
struct View {
    generation: u64,
    ready: bool,
    waiting: bool,
    summary: Summary,
    subscriptions: Shared,
    /// The last answer that was carried out.
    answered: u64,
}

pub(super) struct Sync {
    config: Consent,
    config_path: PathBuf,
    fixture_folder: Option<PathBuf>,
    generation: u64,
    choices: u64,
    notice: Option<&'static str>,
    request: Option<watch::Sender<Request>>,
    result: Arc<Mutex<View>>,
    current: View,
    worker: Option<JoinHandle<()>>,
}

impl Sync {
    pub(super) fn open(
        profile: &Path,
        settings: &Path,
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
        // The list of the app itself, which a check with generated data has too.
        let billing = settings.to_owned();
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
                runtime.block_on(run(state, billing, inbox, output, ctx));
            })
            .ok()?;
        Some(Self {
            config,
            config_path,
            fixture_folder,
            generation: 0,
            choices: 0,
            notice,
            request: Some(request),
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
            answered: self.choices,
            ..View::default()
        };
        let usage = reports.map(Usage::from);
        self.update(|request| {
            *request = Request {
                generation: self.generation,
                folder: self.config.folder.clone().filter(|_| self.config.enabled),
                usage,
                subscriptions: self.config.subscriptions,
                choice: None,
                past: self.choices,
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
            if self.config.subscriptions {
                self.subscriptions(ui);
            }
        }
        if let Some(notice) = self.notice {
            note(ui, notice);
        }
    }

    fn subscriptions(&mut self, ui: &mut Ui) {
        let shared = &self.current.subscriptions;
        let mut choice = None;
        if shared.aside > 0 {
            let text = "{count} records on this Mac are missing from the shared list or differ from it. Adding the same plan on two Macs would count it twice, so this is yours to decide.";
            let text = fill(ui, text, &[("count", &shared.aside)]);
            ui.label(text);
            let ready = self.current.answered == self.choices;
            ui.add_enabled_ui(ready, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button(phrase(ui, "Add them to the shared list"))
                        .clicked()
                    {
                        choice = Some(Choice::Add);
                    } else if ui.button(phrase(ui, "Discard")).clicked() {
                        choice = Some(Choice::Discard);
                    }
                });
            });
        }
        if let Some(notice) = shared.notice {
            note(ui, notice);
        }
        if let Some(choice) = choice {
            self.choices += 1;
            let choice = (self.choices, choice);
            self.update(|request| request.choice = Some(choice));
        }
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
    billing: PathBuf,
    mut input: watch::Receiver<Request>,
    output: Arc<Mutex<View>>,
    ctx: Context,
) {
    let mut store: Option<(Store, String, Subscriptions)> = None;
    let mut view = View::default();
    loop {
        let current = input.borrow_and_update().clone();
        if current.generation != view.generation {
            store = None;
            view = View {
                generation: current.generation,
                answered: current.past,
                ..View::default()
            };
        }
        if let Some(folder) = current.folder {
            if store.is_none() {
                store = Store::open(&state, folder, machine()).ok().map(|store| {
                    let writer = store.writer();
                    let subscriptions = Subscriptions::new(&billing, &writer);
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
                    *subscriptions = Subscriptions::new(&billing, writer);
                }
                if current.subscriptions
                    && let Ok(shelf) = store.shelf(active)
                {
                    let choice = current.choice.filter(|(number, _)| *number > view.answered);
                    view.subscriptions =
                        subscriptions.sync(&shelf, choice.map(|(_, choice)| choice));
                    if let Some((number, _)) = choice {
                        view.answered = number;
                    }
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
        tokio::select! {
            biased;
            change = input.changed() => if change.is_err() { break; },
            _ = tokio::time::sleep(POLL), if store.is_some() || view.waiting => {},
        }
    }
}
