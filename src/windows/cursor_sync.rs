//! Asks Cursor for the usage of the accounts whose sign-in is saved for the limits. The
//! scanner does the asking, in a home of its own that lasts for one account of one sync.

use super::child_job::ChildJob;
use super::limit_credentials::{Credentials, Record};
use super::private_folder::{self, PrivateFolder};
use super::profile_json::{self, Stored};
use super::proxy;
use crate::desktop_locale;
use crate::desktop_look::rows::{button_row, note};
use chrono::{DateTime, TimeDelta, Utc};
use eframe::egui::Ui;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::env;
use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

#[cfg(test)]
mod tests;

/// Only the sign-in in the private home, never the one of Cursor's own programs.
const ARGUMENTS: [&str; 6] = [
    "cursor",
    "sync",
    "--json",
    "--stored-only",
    "--billing-since",
    "2026-10-01",
];
/// The start of the name of each private home.
const HOME: &str = "cursor-sync-home-";
/// Where the scanner keeps Cursor's sign-in and usage in a home.
const SCANNER_FOLDER: &str = ".config/tokscale";
/// Between two syncs, whatever they brought.
const HOUR: Duration = Duration::from_secs(60 * 60);
const LONGEST_PAUSE: u32 = 24;
/// The scanner gives up by itself after 30 minutes.
const TIME_LIMIT: Duration = Duration::from_secs(1830);
const OUTPUT_LIMIT: u64 = 256 * 1024;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Complete,
    /// Some usage came, and Cursor still owes the rest.
    Partial,
    /// Cursor refused the sign-in, so it isn't sent again.
    Refused,
    /// The scanner can't tell whose sign-in it is.
    Nameless,
    #[default]
    Failed,
}

/// The last sync of one saved sign-in.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct Asked {
    at: DateTime<Utc>,
    /// In a row.
    failures: u32,
    #[serde(default, deserialize_with = "profile_json::read_known")]
    outcome: Outcome,
    /// Of the sign-in that was used. Another one ends a pause.
    mark: String,
    /// When usage came last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    synced: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct Saved {
    accounts: BTreeMap<u64, Asked>,
}

impl Saved {
    /// A time that is still to come was saved before the clock was set back. Counting from
    /// now on keeps the pause at least as long as it was.
    fn settle(&mut self, now: DateTime<Utc>) {
        for asked in self.accounts.values_mut() {
            asked.at = now.min(asked.at);
        }
    }

    /// How long the account still waits. A new sign-in doesn't, and `now` is all a refresh
    /// waits for. Once Cursor refused a sign-in, it isn't asked with it again.
    fn wait(&self, account: &Account, now: DateTime<Utc>, refresh: bool) -> Option<TimeDelta> {
        let asked = self.accounts.get(&account.record.id);
        let Some(asked) = asked.filter(|asked| asked.mark == account.mark) else {
            return Some(TimeDelta::zero());
        };
        match asked.outcome {
            Outcome::Refused | Outcome::Nameless => None,
            _ if refresh => Some(TimeDelta::zero()),
            _ => Some(asked.at + pause(asked.failures) - now),
        }
    }
}

/// One hour after a success, then two, four, eight and so on up to a day.
fn pause(failures: u32) -> TimeDelta {
    let hours = 1_u32.checked_shl(failures.min(31)).unwrap_or(u32::MAX);
    TimeDelta::hours(hours.min(LONGEST_PAUSE).into())
}

#[derive(Clone)]
struct Account {
    record: Record,
    mark: String,
    name: Option<String>,
}

struct Running {
    /// The accounts of this sync without an answer so far, and how each was saved before.
    waiting: BTreeMap<u64, (String, Option<Asked>)>,
    cancel: Arc<AtomicBool>,
    answers: Receiver<(u64, Outcome)>,
    /// Returns whether a private home stayed.
    worker: JoinHandle<bool>,
}

pub(super) struct Sync {
    scanner: PathBuf,
    state_root: PathBuf,
    saved: Stored<Saved>,
    accounts: Vec<Account>,
    running: Option<Running>,
    /// When each sign-in was last used. The clock can be set forward. This one can't.
    started: BTreeMap<u64, (String, Instant)>,
    /// Someone asked for new usage.
    refresh: bool,
    left_behind: bool,
    confirming: bool,
}

fn load(path: &Path) -> io::Result<Saved> {
    profile_json::read(path)
}

impl Sync {
    /// Also removes the private homes that an earlier start couldn't. The lock of the profile
    /// keeps a second app out, so none is in use.
    pub(super) fn open(scanner: PathBuf, state_root: PathBuf) -> Self {
        private_folder::clean_up(&state_root, HOME);
        Self {
            saved: Stored::open(state_root.join("cursor-sync.json"), load),
            // Each sync starts it from another folder.
            scanner: std::path::absolute(&scanner).unwrap_or(scanner),
            state_root,
            accounts: Vec::new(),
            running: None,
            started: BTreeMap::new(),
            refresh: false,
            left_behind: false,
            confirming: false,
        }
    }

    /// Asks at the next look, without the pause between two syncs.
    pub(super) fn refresh(&mut self) {
        self.refresh = true;
    }

    fn wait(
        &self,
        next: &Saved,
        account: &Account,
        now: DateTime<Utc>,
        refresh: bool,
    ) -> Option<Duration> {
        let wait = next
            .wait(account, now, refresh)?
            .to_std()
            .unwrap_or_default();
        let started = self.started.get(&account.record.id);
        let started = started.filter(|(mark, _)| !refresh && *mark == account.mark);
        let left = started.map(|(_, at)| HOUR.saturating_sub(at.elapsed()));
        Some(wait.max(left.unwrap_or_default()))
    }

    /// Takes the answers of a sync, ends one that isn't wanted any more and, while `on`,
    /// starts one that is due. Returns when to look again.
    pub(super) fn poll(
        &mut self,
        on: bool,
        folder: &Path,
        credentials: &Credentials,
        now: DateTime<Utc>,
        wake: impl Fn() + Send + 'static,
    ) -> Option<Duration> {
        let known = self.accounts.iter().map(|account| &account.record);
        if !known.eq(credentials.accounts("cursor")) {
            let accounts = credentials.accounts("cursor");
            self.accounts = accounts
                .map(|record| Account {
                    record: record.clone(),
                    mark: record.mark(),
                    name: credentials.name(record.id).map(str::to_owned),
                })
                .collect();
        }
        if let Some(running) = &self.running {
            let saved = |(id, (mark, _)): (&u64, &(String, _))| {
                let mut accounts = self.accounts.iter();
                accounts.any(|account| account.record.id == *id && account.mark == *mark)
            };
            if !on || !running.waiting.iter().all(saved) {
                running.cancel.store(true, Ordering::Relaxed);
            }
            self.take_answers();
        }
        let refresh = std::mem::take(&mut self.refresh);
        if !on || self.running.is_some() {
            return None;
        }
        let mut next = self.saved.value.clone();
        next.settle(now);
        let wait = |account: &Account| self.wait(&next, account, now, refresh);
        let due = |account: &&Account| wait(account).is_some_and(|wait| wait.is_zero());
        let due: Vec<_> = self.accounts.iter().filter(due).cloned().collect();
        if due.is_empty() {
            let wait = self.accounts.iter().filter_map(wait).min()?;
            // Saved, or the next look would begin the pause again.
            if next != self.saved.value {
                self.saved.save(next, load);
            }
            return Some(wait);
        }
        self.start(next, due, folder, now, wake);
        // When it couldn't start, it waits like after a sync.
        self.running.is_none().then_some(HOUR)
    }

    fn start(
        &mut self,
        mut next: Saved,
        due: Vec<Account>,
        folder: &Path,
        now: DateTime<Utc>,
        wake: impl Fn() + Send + 'static,
    ) {
        let mut waiting = BTreeMap::new();
        let mut records = Vec::new();
        for account in due {
            let id = account.record.id;
            let started = (account.mark.clone(), Instant::now());
            self.started.insert(id, started);
            let before = next.accounts.get(&id).cloned();
            let same = before.as_ref().filter(|asked| asked.mark == account.mark);
            // It counts as failed until the answer, so a crash can't make syncs more frequent.
            let asked = Asked {
                at: now,
                failures: same.map_or(0, |asked| asked.failures).saturating_add(1),
                outcome: Outcome::Failed,
                mark: account.mark.clone(),
                synced: before.as_ref().and_then(|asked| asked.synced),
            };
            next.accounts.insert(id, asked);
            waiting.insert(id, (account.mark, before));
            records.push(account.record);
        }
        next.accounts
            .retain(|id, _| self.accounts.iter().any(|account| account.record.id == *id));
        // Nothing is asked that isn't on disk first. A file that opens again replaces `next`.
        if !self.saved.save(next.clone(), load) || self.saved.value != next {
            return;
        }
        let job = Job {
            scanner: self.scanner.clone(),
            state_root: self.state_root.clone(),
            folder: folder.to_owned(),
            records,
            time_limit: TIME_LIMIT,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancel);
        let (answer, answers) = mpsc::channel();
        let worker = thread::Builder::new().name("cursor-sync".into());
        let worker = worker.spawn(move || {
            let left_behind = job.run(&stop, |id, outcome| {
                let _ = answer.send((id, outcome));
            });
            // The channel closes first, so whoever wakes sees the end.
            drop(answer);
            wake();
            left_behind
        });
        if let Ok(worker) = worker {
            self.running = Some(Running {
                waiting,
                cancel,
                answers,
                worker,
            });
        }
    }

    /// Saves what came, and ends the sync once its channel is closed.
    fn take_answers(&mut self) {
        let Some(running) = &mut self.running else {
            return;
        };
        let mut next = self.saved.value.clone();
        let ended = loop {
            match running.answers.try_recv() {
                Ok((id, outcome)) => {
                    running.waiting.remove(&id);
                    if let Some(asked) = next.accounts.get_mut(&id) {
                        asked.outcome = outcome;
                        if matches!(outcome, Outcome::Complete | Outcome::Partial) {
                            asked.failures = 0;
                            asked.synced = Some(Utc::now());
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break false,
                Err(mpsc::TryRecvError::Disconnected) => break true,
            }
        };
        if ended && let Some(running) = self.running.take() {
            // The accounts of a sync that was ended early didn't fail, and don't wait for the
            // next one either.
            if running.cancel.load(Ordering::Relaxed) {
                for (id, (_, before)) in running.waiting {
                    self.started.remove(&id);
                    match before {
                        Some(before) => next.accounts.insert(id, before),
                        None => next.accounts.remove(&id),
                    };
                }
            }
            self.left_behind = running.worker.join().unwrap_or(true);
        }
        self.saved.save(next, load);
    }

    /// The answers for the saved sign-ins.
    fn answered(&self) -> impl Iterator<Item = (&Account, &Asked)> {
        self.accounts.iter().filter_map(|account| {
            let asked = self.saved.value.accounts.get(&account.record.id)?;
            (asked.mark == account.mark).then_some((account, asked))
        })
    }

    fn failed(&self) -> Option<(&Account, &Asked)> {
        self.answered()
            .find(|(_, asked)| !matches!(asked.outcome, Outcome::Complete | Outcome::Partial))
    }

    /// Whether the last sync of an account brought nothing.
    pub(super) fn needs_attention(&self) -> bool {
        self.failed().is_some()
    }

    /// What went wrong and when usage was asked for and came last.
    pub(super) fn report(&self, language: desktop_locale::Language) -> Vec<String> {
        let now = Utc::now();
        let time =
            |text, at: DateTime<Utc>| language.fill(text, &[("time", &language.age(at, now))]);
        let failed = self.failed();
        let problem = failed.map(|(account, asked)| self.status(account, Some(asked), language));
        let tried = self.answered().map(|(_, asked)| asked.at).max();
        let synced = self.answered().filter_map(|(_, asked)| asked.synced).max();
        let tried = tried.map(|at| time("Last tried {time}", at));
        let synced = synced.map(|at| time("Last succeeded {time}", at));
        [problem, tried, synced].into_iter().flatten().collect()
    }

    pub(super) fn running(&self) -> bool {
        self.running.is_some()
    }

    /// Ends a sync and waits until its private home is gone.
    pub(super) fn stop(&mut self) {
        while let Some(running) = &self.running {
            running.cancel.store(true, Ordering::Relaxed);
            self.take_answers();
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// The accounts under the switch. Returns true once deleting the usage is confirmed.
    pub(super) fn ui(&mut self, ui: &mut Ui) -> bool {
        if self.accounts.is_empty() {
            note(
                ui,
                "Save a Cursor session token under AI Tool Limits first.",
            );
        }
        let several = self.accounts.len() > 1;
        for account in &self.accounts {
            let asked = self.saved.value.accounts.get(&account.record.id);
            let text = self.status(account, asked, desktop_locale::language(ui));
            let name = account.name.as_deref().unwrap_or("Cursor");
            note(
                ui,
                if several {
                    format!("{name} · {text}")
                } else {
                    text
                },
            );
        }
        if self.left_behind {
            note(
                ui,
                "A temporary folder with the session token could not be deleted. The app tries again at the next sync and the next start.",
            );
        }
        if let Some(message) = self.saved.message {
            note(ui, message);
        }
        if !self.confirming {
            let title = "Synced usage stays after the session token is removed.";
            if button_row(ui, title, "Delete synced usage", true).clicked() {
                self.confirming = true;
            }
            return false;
        }
        ui.label(desktop_locale::phrase(
            ui,
            "Delete the usage synced from Cursor and turn the sync off? Days that were retained stay on this computer, uncounted, until you choose Clear retained data.",
        ));
        ui.horizontal(|ui| {
            let cancel = ui.button(desktop_locale::phrase(ui, "Cancel")).clicked();
            let delete = ui.button(desktop_locale::phrase(ui, "Delete")).clicked();
            self.confirming = !cancel && !delete;
            delete
        })
        .inner
    }

    fn status(
        &self,
        account: &Account,
        asked: Option<&Asked>,
        language: desktop_locale::Language,
    ) -> String {
        let running = self.running.as_ref();
        if running.is_some_and(|running| running.waiting.contains_key(&account.record.id)) {
            return language.phrase("Syncing…").into();
        }
        let Some(asked) = asked.filter(|asked| asked.mark == account.mark) else {
            return language.phrase("Not synced yet.").into();
        };
        let age = |text| {
            let at = asked.synced.unwrap_or(asked.at);
            language.fill(text, &[("age", &language.age(at, Utc::now()))])
        };
        match asked.outcome {
            Outcome::Complete => age("Synced {age}"),
            Outcome::Partial => age("Partly synced {age}. Some usage is still missing."),
            Outcome::Refused => language
                .phrase("Cursor refused the session token. Save a new one under AI Tool Limits.")
                .into(),
            Outcome::Nameless => language
                .phrase("The session token doesn't name its account. Copy the whole cookie again.")
                .into(),
            Outcome::Failed => language
                .phrase("The last sync failed. The pause gets longer after each failure.")
                .into(),
        }
    }
}

impl Drop for Sync {
    fn drop(&mut self) {
        self.stop();
    }
}

/// One sync. It opens the sign-ins itself, so no other thread ever holds one.
struct Job {
    scanner: PathBuf,
    state_root: PathBuf,
    /// Where the usage of all accounts is kept.
    folder: PathBuf,
    records: Vec<Record>,
    time_limit: Duration,
}

/// What the scanner prints. The error can name the account, so it is never shown or kept.
#[derive(Deserialize)]
struct Answer {
    synced: bool,
    #[serde(default)]
    error: Option<String>,
}

/// The part of the scanner's file that says whose usage it is.
#[derive(Deserialize)]
struct Usage {
    #[serde(rename = "_tokscale")]
    owner: Owner,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Owner {
    account_id: String,
}

/// The scanner's file of saved sign-ins.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SignIns<'a> {
    version: u32,
    active_account_id: &'a str,
    accounts: BTreeMap<&'a str, SignIn<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SignIn<'a> {
    session_token: &'a str,
    user_id: &'a str,
    created_at: String,
}

impl Job {
    /// Syncs one account after the other and returns whether a private home stayed.
    fn run(&self, cancel: &AtomicBool, answer: impl Fn(u64, Outcome)) -> bool {
        private_folder::clean_up(&self.state_root, HOME);
        let mut left_behind = false;
        // The same account can be saved twice, and it needs one sync.
        let mut synced = BTreeMap::new();
        for record in &self.records {
            let outcome = match record.open() {
                Err(_) => Outcome::Failed,
                Ok(sign_in) => {
                    let token = sign_in.cursor_token();
                    let token = token.as_deref().map(String::as_str);
                    match token.and_then(|token| Some((account_id(token)?, token))) {
                        None => Outcome::Nameless,
                        Some((id, token)) => match synced.get(id) {
                            Some(outcome) => *outcome,
                            None => {
                                let outcome = self.sync(id, token, cancel, &mut left_behind);
                                if let Outcome::Complete | Outcome::Partial = outcome {
                                    synced.insert(id.to_owned(), outcome);
                                }
                                outcome
                            }
                        },
                    }
                }
            };
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            answer(record.id, outcome);
        }
        left_behind
    }

    fn sync(&self, id: &str, token: &str, cancel: &AtomicBool, left_behind: &mut bool) -> Outcome {
        let Ok(home) = PrivateFolder::create(&self.state_root, HOME) else {
            return Outcome::Failed;
        };
        let outcome = self.ask(home.path(), id, token, cancel);
        *left_behind |= home.remove().is_err();
        outcome.unwrap_or_default()
    }

    fn ask(&self, home: &Path, id: &str, token: &str, cancel: &AtomicBool) -> io::Result<Outcome> {
        let folder = home.join(SCANNER_FOLDER);
        let usage = folder.join("cursor-cache/usage.json");
        let kept = self.folder.join(file_name(id));
        fs::create_dir_all(folder.join("cursor-cache"))?;
        fs::create_dir_all(&self.folder)?;
        // The scanner only asks for what is new since this file.
        match fs::copy(&kept, &usage) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let sign_in = SignIn {
            session_token: token,
            user_id: id,
            created_at: Utc::now().to_rfc3339(),
        };
        // Written straight to the file, so no buffer keeps a copy.
        let file = File::create_new(folder.join("cursor-credentials.json"))?;
        serde_json::to_writer(
            &file,
            &SignIns {
                version: 1,
                active_account_id: id,
                accounts: [(id, sign_in)].into(),
            },
        )?;
        drop(file);
        let output = run(self.command(home)?, self.time_limit, cancel)?;
        // It prints the answer first and still ends with an error unless all of it came.
        let mut answers = serde_json::Deserializer::from_slice(&output).into_iter::<Answer>();
        let answer = answers.next().ok_or(io::ErrorKind::InvalidData)??;
        if answer.synced {
            let new: Usage = serde_json::from_reader(BufReader::new(File::open(&usage)?))?;
            if new.owner.account_id != id {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            fs::rename(&usage, &kept)?;
        }
        Ok(answer.outcome(id))
    }

    /// The scanner without anything of this app or of the user but the way to the network.
    fn command(&self, home: &Path) -> io::Result<Command> {
        let mut command = Command::new(&self.scanner);
        command.args(ARGUMENTS).current_dir(home).env_clear();
        let system = ["SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC"];
        for name in system.into_iter().chain(proxy::VARIABLES) {
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
        proxy::apply(&mut command).map_err(io::Error::other)?;
        for name in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TEMP",
            "TMP",
        ] {
            command.env(name, home);
        }
        command.env("TOKSCALE_CURSOR_SKIP_DESKTOP_IMPORT", "1");
        Ok(command)
    }
}

/// The scanner names the usage of an account like this, so it is found for each of them.
fn file_name(id: &str) -> String {
    format!("usage.account-{:x}.json", Sha256::digest(id))
}

/// The account in front of the token itself, as the scanner reads it.
fn account_id(token: &str) -> Option<&str> {
    let separator = ["%3A%3A", "::"];
    let separator = separator.into_iter().find(|mark| token.contains(mark))?;
    let (id, _) = token.split_once(separator)?;
    let id = id.trim();
    (!id.is_empty()).then_some(id)
}

impl Answer {
    fn outcome(&self, id: &str) -> Outcome {
        let error = self.error.as_deref().unwrap_or_default().trim();
        let known = error.to_ascii_lowercase();
        let refused = ["session expired", "expired or invalid", "not authenticated"];
        // Usage from before can be there although the sign-in has ended.
        if refused.iter().any(|text| known.contains(text)) {
            return Outcome::Refused;
        }
        match (self.synced, error) {
            (false, _) => Outcome::Failed,
            (true, error) if error.is_empty() || only_the_older_list(error, id) => {
                Outcome::Complete
            }
            _ => Outcome::Partial,
        }
    }
}

/// The billing usage is whole. Only the older list next to it couldn't be read again.
fn only_the_older_list(error: &str, id: &str) -> bool {
    let error = error.strip_prefix(id).unwrap_or(error);
    let error = error.strip_prefix(": ").unwrap_or(error);
    error
        .strip_prefix("Cursor legacy usage ")
        .and_then(|error| error.strip_suffix("; kept Billing V2 usage"))
        .is_some_and(|reason| !reason.contains(';'))
}

/// Returns what the command printed, however it ended.
fn run(mut command: Command, limit: Duration, cancel: &AtomicBool) -> io::Result<Vec<u8>> {
    if cancel.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let mut child = command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let Some(job) = ChildJob::attach(child.as_raw_handle()) else {
        // Without the job it could outlive the app and keep the private home open.
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::ErrorKind::Other.into());
    };
    let stdout = child.stdout.take().expect("the output is piped");
    let reader = thread::spawn(move || {
        let mut output = Vec::new();
        let mut stdout = stdout.take(OUTPUT_LIMIT);
        stdout.read_to_end(&mut output).map(|_| output)
    });
    let start = Instant::now();
    let ended = loop {
        if cancel.load(Ordering::Relaxed) {
            break Err(io::ErrorKind::Interrupted.into());
        }
        if start.elapsed() >= limit {
            break Err(io::ErrorKind::TimedOut.into());
        }
        match child.try_wait() {
            Ok(Some(_)) => break Ok(()),
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(error) => break Err(error),
        }
    };
    // This ends whatever still runs, so nothing holds the output or the private home open.
    drop(job);
    let _ = child.wait();
    let output = reader.join().map_err(|_| io::ErrorKind::Other)?;
    ended.and(output)
}
