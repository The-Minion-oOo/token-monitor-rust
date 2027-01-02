//! Antigravity's editor keeps some of its sessions in files only it can read. The scanner asks
//! the running editor for them on this computer and keeps a copy that it then counts.

use crate::desktop_look::rows::note;
use crate::platform::in_background;
#[cfg(not(target_os = "linux"))]
use crate::platform::process_start as process_started_ms;
#[cfg(target_os = "linux")]
use crate::platform::process_started_ms;
use crate::usage::Config;
use chrono::{DateTime, Utc};
use eframe::egui::Ui;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

const LOOK: Duration = Duration::from_secs(5 * 60);
/// The longest wait for an editor that isn't open.
const HOUR: Duration = Duration::from_secs(60 * 60);
/// The scanner starts nothing new after this many milliseconds and goes on the next time.
const BUDGET: &str = "25000";
const OUTPUT_LIMIT: u64 = 64 * 1024;
/// The folders of the editor in `.gemini`.
const EDITORS: [&str; 3] = ["antigravity", "antigravity-ide", "antigravity-backup"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Outcome {
    Synced,
    /// No editor is open.
    Closed,
    Failed,
}

/// What a folder holds: the number of entries, their size and the newest change.
type Stamp = (usize, u64, Option<SystemTime>);

fn stamp(folders: impl IntoIterator<Item = PathBuf>) -> Stamp {
    let entries = folders
        .into_iter()
        .filter_map(|path| fs::read_dir(path).ok());
    let entries = entries.flatten().flatten();
    let files = entries.filter_map(|entry| entry.metadata().ok());
    files.fold((0, 0, None), |(count, size, newest), file| {
        (
            count + 1,
            size + file.len(),
            newest.max(file.modified().ok()),
        )
    })
}

/// The sessions of the editor. `None` when it was never used.
fn sessions(home: &Path) -> Option<Stamp> {
    let editors = EDITORS.map(|name| home.join(".gemini").join(name));
    let used = editors.iter().any(|folder| folder.is_dir());
    used.then(|| {
        let own = editors.iter();
        stamp(own.flat_map(|own| ["conversations", "brain"].map(|name| own.join(name))))
    })
}

struct Answer {
    outcome: Outcome,
    came: bool,
}

#[derive(Default)]
pub(super) struct Sync {
    running: Option<Receiver<Answer>>,
    next: Option<Instant>,
    /// How long to wait for an editor that isn't open.
    wait: Duration,
    last: Option<Outcome>,
    /// The sessions that the last sync began with, and those of the one that runs.
    synced: Option<Stamp>,
    asked: Option<Stamp>,
}

impl Sync {
    /// Starts a sync when the editor has something new, and takes its answer. The first part is
    /// when to look again, and the second whether usage came.
    pub(super) fn poll(
        &mut self,
        on: bool,
        config: &Config,
        wake: impl Fn() + Send + 'static,
    ) -> (Option<Duration>, bool) {
        let mut came = false;
        if let Some(running) = &self.running {
            let answer = match running.try_recv() {
                // It is left to finish even when it was turned off. Stopping it would leave
                // its lock behind, which keeps every later one from starting.
                Err(TryRecvError::Empty) => return (None, false),
                answer => answer.unwrap_or(Answer {
                    outcome: Outcome::Failed,
                    came: false,
                }),
            };
            self.running = None;
            came = answer.came && on;
            self.last = Some(answer.outcome);
            let asked = self.asked.take();
            if answer.outcome == Outcome::Synced {
                self.synced = asked;
                self.wait = LOOK;
            } else {
                self.wait = (self.wait * 2).clamp(LOOK, HOUR);
            }
            self.next = Some(Instant::now() + self.wait);
        }
        if !on {
            *self = Self::default();
            return (None, false);
        }
        let now = Instant::now();
        if let Some(wait) = self.next.and_then(|next| next.checked_duration_since(now)) {
            return (Some(wait), came);
        }
        self.next = Some(now + LOOK);
        let sessions = sessions(&config.scanner_home);
        if sessions.is_none() {
            self.last = None;
        } else if sessions != self.synced {
            self.asked = sessions;
            self.running = start(config, wake);
            if self.running.is_none() {
                self.last = Some(Outcome::Failed);
            }
        }
        (Some(LOOK), came)
    }

    /// Asks at the next look, also without a change.
    pub(super) fn refresh(&mut self) {
        self.next = None;
        self.synced = None;
        self.wait = LOOK;
    }

    pub(super) fn ui(&self, ui: &mut Ui, config: &Config) {
        let text = match self.last {
            _ if self.running.is_some() => "Asking the Antigravity editor for its sessions…",
            Some(Outcome::Synced) => "The sessions of the editor are here.",
            Some(Outcome::Closed) => "The editor isn’t open. The app asks again later.",
            Some(Outcome::Failed) => {
                "The editor’s sessions could not be read. The app tries again within an hour."
            }
            None if sessions(&config.scanner_home).is_some() => return,
            None => "The Antigravity editor isn’t on this computer.",
        };
        note(ui, text);
    }
}

fn outcome(success: bool, output: &str) -> Outcome {
    match success {
        false => Outcome::Failed,
        _ if output.contains("No Antigravity language-server connections") => Outcome::Closed,
        true => Outcome::Synced,
    }
}

fn start(config: &Config, wake: impl Fn() + Send + 'static) -> Option<Receiver<Answer>> {
    let kept = config.antigravity_cache.clone();
    let cache = kept.parent()?.to_owned();
    let mut command = Command::new(&config.scanner);
    command
        .args(["antigravity", "sync", "--budget-ms", BUDGET])
        .env("TOKSCALE_CONFIG_DIR", cache.parent()?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let before = stamp([kept.clone()]);
    remove_left_lock(&cache.join("sync.lock"));
    let mut child = in_background(&mut command).spawn().ok()?;
    let (send, answer) = mpsc::channel();
    let worker = thread::Builder::new().name("antigravity-sync".into());
    let worker = worker.spawn(move || {
        let mut text = Vec::new();
        if let Some(output) = child.stdout.take() {
            let _ = output.take(OUTPUT_LIMIT).read_to_end(&mut text);
        }
        let success = child.wait().is_ok_and(|status| status.success());
        if !success {
            remove_own_lock(&cache.join("sync.lock"), child.id());
        }
        let _ = send.send(Answer {
            outcome: outcome(success, &String::from_utf8_lossy(&text)),
            came: stamp([kept]) != before,
        });
        wake();
    });
    worker.ok()?;
    Some(answer)
}

/// A scanner that crashed leaves its lock behind. It is removed only when it names the one that
/// was started here and has ended.
fn remove_own_lock(lock: &Path, ended: u32) {
    if lock_owner(lock) == Some(ended) {
        let _ = fs::remove_file(lock);
    }
}

/// The computer or the app may have stopped during an earlier question, which leaves a lock that
/// nobody else removes. Its number can belong to a younger program by now.
fn remove_left_lock(lock: &Path) {
    let Some(owner) = lock_owner(lock) else {
        return;
    };
    let locked = fs::metadata(lock).and_then(|file| file.modified());
    let locked = locked.map_or(i64::MAX, |at| DateTime::<Utc>::from(at).timestamp_millis());
    // Linux knows when the computer started to the second only.
    if process_started_ms(owner).is_none_or(|started| started - 2_000 > locked) {
        let _ = fs::remove_file(lock);
    }
}

fn lock_owner(lock: &Path) -> Option<u32> {
    let regular = fs::symlink_metadata(lock).is_ok_and(|file| file.is_file() && file.len() < 128);
    let owner = fs::read_to_string(lock).ok().filter(|_| regular)?;
    owner.split(' ').next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::testing::stand_in;

    fn wait(sync: &mut Sync, config: &Config) -> bool {
        let started = Instant::now();
        loop {
            let (_, came) = sync.poll(true, config, || ());
            if sync.running.is_none() {
                return came;
            }
            assert!(started.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_lock_goes_once_its_program_ended() {
        let root = tempfile::tempdir().unwrap();
        let lock = root.path().join("sync.lock");
        remove_left_lock(&lock);
        fs::write(&lock, format!("{} 1", std::process::id())).unwrap();
        remove_left_lock(&lock);
        assert!(lock.exists());
        // The number belongs to a program that started after the lock.
        let file = fs::File::options().write(true).open(&lock).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + HOUR).unwrap();
        drop(file);
        remove_left_lock(&lock);
        assert!(!lock.exists());
        fs::write(&lock, "text").unwrap();
        remove_left_lock(&lock);
        assert!(lock.exists());
    }

    #[test]
    fn the_editor_is_asked_only_when_on_and_after_a_change() {
        let root = tempfile::tempdir().unwrap();
        let ran = root.path().join("ran.txt");
        let runs = || fs::read_to_string(&ran).map_or(0, |text| text.lines().count());
        let exe = root.path().join("scanner.cmd");
        // It writes a session the first time and says how it was started.
        let batch = "echo %*>>\"%~dp0ran.txt\"\r\necho x>\"%TOKSCALE_CONFIG_DIR%\\antigravity-cache\\sessions\\a.jsonl\"";
        let shell = "echo \"$*\" >> \"$here/ran.txt\"\necho x > \"$TOKSCALE_CONFIG_DIR/antigravity-cache/sessions/a.jsonl\"";
        stand_in(&exe, batch, shell);
        let kept = root.path().join("tokscale/antigravity-cache/sessions");
        fs::create_dir_all(&kept).unwrap();
        let config = Config {
            scanner: exe,
            scanner_home: root.path().into(),
            antigravity_cache: kept,
            ..Config::fixture(root.path())
        };
        let mut sync = Sync::default();
        assert_eq!(sync.poll(false, &config, || ()), (None, false));
        // Without the editor nothing starts.
        assert_eq!(sync.poll(true, &config, || ()), (Some(LOOK), false));
        assert_eq!((runs(), sync.last), (0, None));

        let sessions = root.path().join(".gemini/antigravity/conversations");
        fs::create_dir_all(&sessions).unwrap();
        fs::write(sessions.join("one.pb"), "1").unwrap();
        sync.next = None;
        assert!(wait(&mut sync, &config));
        assert_eq!((runs(), sync.last), (1, Some(Outcome::Synced)));
        let args = fs::read_to_string(&ran).unwrap();
        assert_eq!(args.trim(), "antigravity sync --budget-ms 25000");
        // It is only asked again once something changed, or after a click.
        sync.next = None;
        assert!(!wait(&mut sync, &config));
        assert_eq!(runs(), 1);
        fs::write(sessions.join("one.pb"), "12").unwrap();
        sync.next = None;
        wait(&mut sync, &config);
        assert_eq!(runs(), 2);
        sync.refresh();
        wait(&mut sync, &config);
        assert_eq!(runs(), 3);
    }

    #[test]
    fn a_closed_editor_is_asked_less_and_less_often() {
        let closed =
            "No Antigravity language-server connections detected. Desktop usage was not synced.";
        assert_eq!(outcome(true, closed), Outcome::Closed);
        assert_eq!(outcome(true, "Antigravity sync"), Outcome::Synced);
        assert_eq!(outcome(false, closed), Outcome::Failed);
        let mut sync = Sync::default();
        let config = Config::fixture(Path::new("nowhere"));
        let mut waits = Vec::new();
        for _ in 0..6 {
            let (send, answer) = mpsc::channel();
            let outcome = Outcome::Closed;
            send.send(Answer {
                outcome,
                came: false,
            })
            .unwrap();
            sync.running = Some(answer);
            sync.poll(true, &config, || ());
            waits.push(sync.wait.as_secs() / 60);
        }
        assert_eq!(waits, [5, 10, 20, 40, 60, 60]);
    }

    #[test]
    fn only_the_lock_of_the_own_scanner_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let lock = root.path().join("sync.lock");
        for (text, stays) in [("41 1782883200\n", true), ("42 1782883200\n", false)] {
            fs::write(&lock, text).unwrap();
            remove_own_lock(&lock, 42);
            assert_eq!(lock.exists(), stays);
        }
    }
}
