mod rpc;

use super::appearance::muted;
use super::{BenchmarkEvent, emit_benchmark, page_header};
use chrono::{DateTime, Local, TimeDelta, Utc};
use eframe::egui::{self, Context, RichText, Ui};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;

const MAX_AGE: TimeDelta = TimeDelta::minutes(5);

struct Request {
    result: Receiver<Result<rpc::Snapshot, rpc::Error>>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Reading(Request),
    Loaded(rpc::Snapshot),
    Failed(rpc::Error),
}

pub(super) struct Limits {
    home: PathBuf,
    state: State,
    workers: Vec<thread::JoinHandle<()>>,
    reported: Option<(String, Vec<String>)>,
}

impl Limits {
    pub fn new(home: PathBuf) -> Self {
        Self {
            home,
            state: State::Idle,
            workers: Vec::new(),
            reported: None,
        }
    }

    pub fn close(&mut self) {
        self.state = State::Idle;
        self.reported = None;
    }

    pub fn refresh(&mut self, ctx: &Context) {
        if matches!(self.state, State::Reading(_)) {
            return;
        }
        self.workers.retain(|worker| !worker.is_finished());
        let (send, result) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let ctx = ctx.clone();
        let home = self.home.clone();
        let worker = thread::Builder::new()
            .name("codex-limits".into())
            .spawn(move || {
                let reading = rpc::read(&home, &worker_cancelled);
                if send.send(reading).is_ok() {
                    ctx.request_repaint();
                }
            });
        match worker {
            Ok(worker) => {
                self.workers.push(worker);
                self.state = State::Reading(Request { result, cancelled });
            }
            Err(_) => self.state = State::Failed(rpc::Error::Start),
        }
    }

    fn receive(&mut self) {
        let State::Reading(request) = &self.state else {
            return;
        };
        match request.result.try_recv() {
            Ok(Ok(reading)) => self.state = State::Loaded(reading),
            Ok(Err(error)) => self.state = State::Failed(error),
            Err(mpsc::TryRecvError::Disconnected) => {
                self.state = State::Failed(rpc::Error::Unavailable)
            }
            Err(mpsc::TryRecvError::Empty) => (),
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, benchmark: bool) -> bool {
        self.receive();
        let [refresh, back] = page_header(ui, "Codex limits", ["Refresh", "Back to Home"]);
        if refresh {
            self.refresh(ui.ctx());
        }
        ui.label(RichText::new("Current account in Codex").color(muted(ui)));
        ui.add_space(8.0);

        let now = Utc::now();
        let (status, rows) = match &self.state {
            State::Idle | State::Reading(_) => ("reading", Vec::new()),
            State::Failed(error) => {
                let message = match error {
                    rpc::Error::Missing => {
                        "Codex was not found. Install Codex CLI or add codex.exe to PATH, then refresh."
                    }
                    rpc::Error::Start => {
                        "Could not start Codex. Check the installation, then refresh."
                    }
                    rpc::Error::Unavailable => {
                        "Codex limits are unavailable. Check that Codex is signed in, then refresh."
                    }
                    rpc::Error::TimedOut => "Codex did not respond in time. Try refreshing again.",
                };
                ui.label(message);
                ("unavailable", Vec::new())
            }
            State::Loaded(rpc::Snapshot { checked, windows }) => {
                ui.label(
                    RichText::new(format!("Checked {}", local_time(*checked))).color(muted(ui)),
                );
                if !fresh(*checked, now) {
                    ("stale", Vec::new())
                } else {
                    let expiry = windows
                        .iter()
                        .filter_map(|window| window.reset)
                        .filter(|&reset| reset > now)
                        .min()
                        .map_or(*checked + MAX_AGE, |reset| reset.min(*checked + MAX_AGE));
                    if let Ok(wait) = (expiry - now).to_std() {
                        ui.ctx().request_repaint_after(wait);
                    }
                    if windows.is_empty() {
                        ui.label("Codex reported no quota windows for this account.");
                    }
                    let rows: Vec<_> = windows
                        .iter()
                        .map(|window| window_text(window, now))
                        .collect();
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for row in &rows {
                                ui.separator();
                                ui.label(RichText::new(&row[0]).strong());
                                ui.label(&row[1]);
                                ui.label(RichText::new(&row[2]).color(muted(ui)));
                            }
                        });
                    (
                        if rows.is_empty() { "empty" } else { "current" },
                        rows.into_iter().flatten().collect(),
                    )
                }
            }
        };
        match status {
            "reading" => {
                ui.label("Reading Codex limits…");
            }
            "stale" => {
                ui.label("This reading is out of date. Refresh to check the current limits.");
            }
            _ => (),
        }
        if benchmark {
            let report = (status.to_owned(), rows);
            if self.reported.as_ref() != Some(&report) {
                emit_benchmark(BenchmarkEvent::CodexLimits {
                    status,
                    rows: report.1.clone(),
                });
                self.reported = Some(report);
            }
        }
        back
    }
}

impl Drop for Limits {
    fn drop(&mut self) {
        self.close();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn fresh(checked: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    checked <= now && now < checked + MAX_AGE
}

fn local_time(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local)
        .format("%b %-d, %-I:%M %p (%:z)")
        .to_string()
}

fn window_text(window: &rpc::Window, now: DateTime<Utc>) -> [String; 3] {
    let duration = crate::tray_quota::duration_label(window.minutes);
    let label = match &window.bucket {
        Some(name) => format!("{name} · {duration} window"),
        None => format!("{duration} window"),
    };
    let (remaining, reset) = if window.reset.is_some_and(|reset| reset <= now) {
        (
            "Awaiting a new reading".to_string(),
            "Reset time passed · Refresh to check again".to_string(),
        )
    } else {
        (
            format!("{:.1}% left", 100.0 - window.used).replace(".0%", "%"),
            window.reset.map_or_else(
                || "Reset time unavailable".into(),
                |reset| format!("Resets {}", local_time(reset)),
            ),
        )
    };
    [label, remaining, reset]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_remaining_at_reset_and_expires_reading_at_five_minutes() {
        let now = DateTime::from_timestamp(1800000000, 0).unwrap();
        let reset = now + TimeDelta::seconds(9);
        let mut window = rpc::Window {
            bucket: None,
            minutes: 300,
            used: 0.0,
            reset: Some(reset),
        };
        assert_eq!(window_text(&window, now)[1], "100% left");
        assert_eq!(window_text(&window, reset)[1], "Awaiting a new reading");
        window.reset = None;
        window.used = 100.0;
        assert_eq!(
            window_text(&window, now)[1..],
            ["0% left", "Reset time unavailable"]
        );
        assert!(fresh(now, now + MAX_AGE - TimeDelta::seconds(1)));
        assert!(!fresh(now, now + MAX_AGE));
        assert!(!fresh(now, now - TimeDelta::seconds(1)));
    }
}
