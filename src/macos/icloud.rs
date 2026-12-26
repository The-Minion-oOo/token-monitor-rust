mod store;

use crate::desktop_locale::Language;
use crate::desktop_ui::format_tokens;
use crate::desktop_usage::Reports;
use crate::icloud_subscriptions::{Choice, Subscriptions, Summary as Shared};
use crate::profile_json;
use chrono::Utc;
use eframe::egui::{Context, Ui};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
use objc2_foundation::ns_string;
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
                runtime.block_on(run(state, inbox, output, ctx));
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
        ui.heading("iCloud Drive");
        if ui.button("Choose Folder…").clicked()
            && let Some(path) = select_in_finder()
        {
            self.choose_folder(&path);
        }
        if let Some(folder) = &self.config.folder {
            ui.label(folder.name().unwrap_or("Selected folder"));
            let mut enabled = self.config.enabled;
            if ui
                .checkbox(&mut enabled, "Sync usage between Macs")
                .changed()
            {
                self.set_enabled(enabled, reports);
            }
        } else {
            ui.label("Choose a folder in iCloud Drive to share usage totals with your Macs.");
        }
        if self.config.enabled {
            ui.label(self.status());
            if ui.button("Check for Updates").clicked() {
                self.refresh();
            }
            ui.label("Turning off sync leaves what was last shared in the folder.");
            ui.separator();
            let mut subscriptions = self.config.subscriptions;
            if ui
                .checkbox(&mut subscriptions, "Sync subscriptions between Macs")
                .changed()
            {
                self.share_subscriptions(subscriptions, reports);
            }
            ui.label("Every Mac with this folder can then read and change the list: plans, prices, dates, notes and account names.");
            if self.config.subscriptions {
                self.subscriptions(ui);
            }
        }
        if let Some(notice) = self.notice {
            ui.label(notice);
        }
    }

    fn subscriptions(&mut self, ui: &mut Ui) {
        let shared = &self.current.subscriptions;
        if *shared == Shared::default() {
            return;
        }
        ui.label("Shared subscriptions");
        for name in &shared.names {
            ui.label(name);
        }
        let mut choice = None;
        if shared.aside > 0 {
            ui.label(format!(
                "{} record(s) on this Mac are missing from the shared list or differ from it. Adding the same plan on two Macs would count it twice, so this is yours to decide.",
                shared.aside
            ));
            let ready = self.current.answered == self.choices;
            ui.add_enabled_ui(ready, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Add them to the shared list").clicked() {
                        choice = Some(Choice::Add);
                    } else if ui.button("Discard").clicked() {
                        choice = Some(Choice::Discard);
                    }
                });
            });
        }
        if let Some(notice) = shared.notice {
            ui.label(notice);
        }
        if let Some(choice) = choice {
            self.choices += 1;
            let choice = (self.choices, choice);
            self.update(|request| request.choice = Some(choice));
        }
    }

    fn status(&self) -> &'static str {
        if !self.config.enabled {
            "Off"
        } else if self.current.waiting {
            "Waiting for the selected folder"
        } else if self.current.ready {
            if self.current.summary.ahead > 0 {
                "The newest totals of another Mac don't count because a clock is wrong. Check the date and time on both Macs."
            } else if self.current.summary.delayed {
                "Showing the last received totals"
            } else {
                "In sync with the selected folder"
            }
        } else {
            "Checking the selected folder"
        }
    }

    pub(super) fn show(&self, ui: &mut Ui, period: usize) {
        if !self.config.enabled || self.current.summary.devices == 0 {
            return;
        }
        let summary = &self.current.summary;
        let total = &summary.periods[period];
        ui.separator();
        ui.label(format!(
            "All Macs · {} {}",
            summary.devices,
            if summary.devices == 1 { "Mac" } else { "Macs" }
        ));
        let cost =
            if !total.cost.is_finite() || (total.tokens > 0 && total.unpriced == total.tokens) {
                "—".to_owned()
            } else {
                let partial = if total.unpriced > 0 { "+" } else { "" };
                format!("${}{partial}", Language::English.money(total.cost, 2))
            };
        ui.label(format!("{} tokens · {cost}", format_tokens(total.tokens)));
        if self.current.waiting || summary.delayed {
            ui.label("Showing the last received totals");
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

fn select_in_finder() -> Option<PathBuf> {
    let panel = NSOpenPanel::openPanel(MainThreadMarker::new()?);
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setAllowsMultipleSelection(false);
    panel.setMessage(Some(ns_string!(
        "Choose a folder in iCloud Drive for Token Monitor Rust."
    )));
    panel.setPrompt(Some(ns_string!("Choose")));
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    Some(PathBuf::from(panel.URL()?.path()?.to_string()))
}
