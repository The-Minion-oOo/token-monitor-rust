//! Amp keeps threads in its account and not on this computer. The scanner gets them through
//! Amp's own program, which has the sign-in, and keeps a copy that it then counts.

use super::child_job::ChildJob;
use super::proxy;
use crate::desktop_look::rows::note;
use crate::usage::Config;
use eframe::egui::Ui;
use serde::Deserialize;
use std::cell::Cell;
use std::env;
use std::io::Read;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const HOUR: Duration = Duration::from_secs(60 * 60);
const LOOK_AGAIN: Duration = Duration::from_secs(10);
/// The scanner ends by itself after this many seconds.
const TIME_LIMIT: &str = "300";
const OUTPUT_LIMIT: u64 = 64 * 1024;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Answer {
    complete: bool,
    exported: u64,
    error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Outcome {
    Synced,
    /// Amp's program isn't signed in.
    SignedOut,
    Failed,
}

impl Answer {
    fn outcome(&self) -> Outcome {
        let error = self.error.as_deref().unwrap_or_default().to_lowercase();
        let signed_out = ["run `amp login`", "not logged in", "please log in"];
        match self.complete {
            true => Outcome::Synced,
            _ if signed_out.iter().any(|text| error.contains(text)) => Outcome::SignedOut,
            _ => Outcome::Failed,
        }
    }
}

/// Where Amp's program is. Without it nothing is started.
fn installed() -> bool {
    let home = env::home_dir().unwrap_or_default();
    let own = [".amp/bin", ".local/share/amp/bin"].map(|folder| home.join(folder));
    let path = env::var_os("PATH").unwrap_or_default();
    let mut folders = env::split_paths(&path).chain(own);
    folders.any(|folder| {
        let names = ["amp.exe", "amp.cmd"];
        names.iter().any(|name| folder.join(name).is_file())
    })
}

struct Running {
    /// Ends the scanner and Amp's program with it.
    _job: ChildJob,
    answer: Receiver<Answer>,
}

#[derive(Default)]
pub(super) struct Sync {
    running: Option<Running>,
    next: Option<Instant>,
    last: Option<Outcome>,
    /// Whether Amp's program was there at the last look, for the page.
    found: Cell<Option<(Instant, bool)>>,
}

impl Sync {
    /// Starts a sync that is due and takes its answer. The first part is when to look again,
    /// and the second whether new threads came.
    pub(super) fn poll(
        &mut self,
        on: bool,
        config: &Config,
        wake: impl Fn() + Send + 'static,
    ) -> (Option<Duration>, bool) {
        if !on {
            *self = Self {
                found: self.found.take().into(),
                ..Self::default()
            };
            return (None, false);
        }
        let mut came = false;
        if let Some(running) = &self.running {
            let answer = match running.answer.try_recv() {
                Err(TryRecvError::Empty) => return (None, false),
                answer => answer.unwrap_or_default(),
            };
            came = answer.exported > 0;
            self.last = Some(answer.outcome());
            self.running = None;
        }
        let now = Instant::now();
        if let Some(wait) = self.next.and_then(|next| next.checked_duration_since(now)) {
            return (Some(wait), came);
        }
        self.next = Some(now + HOUR);
        if installed() {
            self.running = start(config, wake);
            if self.running.is_none() {
                self.last = Some(Outcome::Failed);
            }
        } else {
            self.last = None;
        }
        (Some(HOUR), came)
    }

    /// Asks at the next look.
    pub(super) fn refresh(&mut self) {
        self.next = None;
    }

    /// Looks through every folder of the PATH, so not in each frame.
    fn found(&self) -> bool {
        let last = self.found.get();
        let last = last.filter(|(at, _)| at.elapsed() < LOOK_AGAIN);
        let look = last.unwrap_or_else(|| (Instant::now(), installed()));
        self.found.set(Some(look));
        look.1
    }

    pub(super) fn ui(&self, ui: &mut Ui) {
        let text = match self.last {
            _ if self.running.is_some() => "Asking Amp for threads…",
            Some(Outcome::Synced) => "The threads of the account are here.",
            Some(Outcome::SignedOut) => "Amp isn’t signed in. Run amp login.",
            Some(Outcome::Failed) => "Amp didn’t answer. The app tries again within an hour.",
            None if self.found() => return,
            None => "Amp’s program isn’t on this computer.",
        };
        note(ui, text);
    }
}

fn command(config: &Config) -> Option<Command> {
    let mut command = Command::new(&config.scanner);
    command
        .args([
            "amp",
            "sync",
            "--json",
            "--no-spinner",
            "--timeout",
            TIME_LIMIT,
        ])
        .env("TOKSCALE_CONFIG_DIR", &config.cache)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    proxy::apply(&mut command).ok()?;
    Some(command)
}

fn start(config: &Config, wake: impl Fn() + Send + 'static) -> Option<Running> {
    let mut child = command(config)?.spawn().ok()?;
    let Some(job) = ChildJob::attach(child.as_raw_handle()) else {
        let _ = child.kill();
        return None;
    };
    let (send, answer) = mpsc::channel();
    let output = child.stdout.take()?;
    let worker = thread::Builder::new().name("amp-sync".into());
    let worker = worker.spawn(move || {
        let mut text = Vec::new();
        let _ = output.take(OUTPUT_LIMIT).read_to_end(&mut text);
        let _ = child.wait();
        let _ = send.send(serde_json::from_slice(&text).unwrap_or_default());
        wake();
    });
    worker.ok()?;
    Some(Running { _job: job, answer })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_of_the_scanner_says_how_the_sync_ended() {
        let read = |text: &str| serde_json::from_str::<Answer>(text).unwrap();
        let done = read(r#"{"synced":true,"exported":3,"complete":true,"error":null}"#);
        assert_eq!((done.outcome(), done.exported), (Outcome::Synced, 3));
        let error = "Amp CLI reported an error. Please log in with `amp login`.";
        let out = read(&format!(r#"{{"complete":false,"error":"{error}"}}"#));
        assert_eq!(out.outcome(), Outcome::SignedOut);
        assert_eq!(Answer::default().outcome(), Outcome::Failed);
    }

    #[test]
    fn nothing_is_started_while_it_is_off() {
        let mut sync = Sync {
            last: Some(Outcome::Synced),
            ..Sync::default()
        };
        let config = Config::fixture(std::path::Path::new("nowhere"));
        assert_eq!(sync.poll(false, &config, || ()), (None, false));
        assert!(sync.last.is_none() && sync.next.is_none());
    }
}
