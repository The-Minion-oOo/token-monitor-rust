//! Signs in to Claude with the installed Claude Code, which opens the browser and keeps the
//! sign-in for itself. Nothing of it is read here.

use super::command::Command;
use crate::platform::in_background;
use crate::windows::codex_limits::{Limits, Source, login};
use crate::windows::limit_readings::Status;
use crate::{desktop_locale::phrase, desktop_look::rows};
use eframe::egui::{self, Context, Ui};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

const FAILED: &str = "Claude Code didn’t finish the sign-in.";

pub(in crate::windows::codex_limits) struct SignIn {
    ended: Receiver<Result<(), &'static str>>,
    cancelled: Arc<AtomicBool>,
}

impl SignIn {
    fn start(command: Command, home: PathBuf, limit: Duration, ctx: &Context) -> Option<Self> {
        let (send, ended) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let ctx = ctx.clone();
        let run = move || {
            let _ = send.send(run(&command, &home, limit, &stop));
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        };
        let worker = thread::Builder::new()
            .name("claude-login".into())
            .spawn(run);
        worker.ok().map(|_| Self { ended, cancelled })
    }
}

impl Drop for SignIn {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

fn run(
    command: &Command,
    home: &std::path::Path,
    limit: Duration,
    cancelled: &AtomicBool,
) -> Result<(), &'static str> {
    let mut command = command.process(home).map_err(|_| FAILED)?;
    command
        .args(["auth", "login"])
        // It can also wait for a code there. An end of the input could end it.
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = in_background(&mut command).spawn().map_err(|_| FAILED)?;
    let ended = login::wait(&mut child, limit, cancelled);
    ended.map_err(|message| {
        if message == login::FAILED {
            FAILED
        } else {
            message
        }
    })
}

impl Limits {
    /// Takes the end of a sign-in. After a success the limits are read again.
    pub(in crate::windows::codex_limits) fn poll_sign_in(&mut self) {
        let Some(sign_in) = &self.sign_in else {
            return;
        };
        let ended = match sign_in.ended.try_recv() {
            Ok(ended) => ended,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(FAILED),
        };
        self.sign_in = None;
        self.sign_in_message = ended.err();
        if ended.is_ok() {
            self.check_again();
        }
    }

    /// The way to sign in, while Claude Code has no sign-in that works.
    pub(in crate::windows) fn sign_in_ui(&mut self, ui: &mut Ui) {
        self.poll_sign_in();
        if self.sign_in.is_some() {
            rows::note(ui, "Finish the sign-in in the browser.");
            if ui.button(phrase(ui, "Cancel")).clicked() {
                self.sign_in = None;
            }
            return;
        }
        let signed_out = matches!(self.status(), Status::SignedOut | Status::Rejected);
        let Some(command) = self.command.as_ref().filter(|_| signed_out) else {
            return;
        };
        debug_assert!(self.source == Source::Claude);
        if ui.button(phrase(ui, "Sign in with Claude Code")).clicked() {
            let home = self.home.clone();
            self.sign_in = SignIn::start(command.clone(), home, login::TIME_LIMIT, ui.ctx());
            self.sign_in_message = self.sign_in.is_none().then_some(FAILED);
        }
        rows::note(
            ui,
            "Opens your browser. Claude Code keeps the sign-in, and this app never sees it.",
        );
        if let Some(message) = self.sign_in_message {
            rows::note(ui, message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::testing::stand_in;
    use std::time::Instant;

    #[test]
    fn a_sign_in_ends_with_the_command_and_can_be_cancelled() {
        let root = tempfile::tempdir().unwrap();
        let exe = root.path().join("claude.cmd");
        let command = Command::stand_in(root.path().join("probe"), exe.clone());
        let go = |[batch, shell]: [&str; 2], limit: Duration, cancel: bool| {
            stand_in(&exe, batch, shell);
            run(&command, root.path(), limit, &AtomicBool::new(cancel))
        };
        let long = Duration::from_secs(20);
        let asked = [
            r#"if "%1 %2"=="auth login" (exit /b 0) else (exit /b 1)"#,
            r#"[ "$1 $2" = "auth login" ]"#,
        ];
        assert_eq!(go(asked, long, false), Ok(()));
        assert_eq!(go(["exit /b 1", "exit 1"], long, false), Err(FAILED));
        let waits = ["ping -n 30 127.0.0.1 >nul", "sleep 30"];
        let begun = Instant::now();
        assert_eq!(go(waits, long, true), Err("The sign-in was cancelled."));
        let short = Duration::from_millis(100);
        assert!(go(waits, short, false).is_err_and(|message| message != FAILED));
        assert!(begun.elapsed() < Duration::from_secs(10));
    }
}
