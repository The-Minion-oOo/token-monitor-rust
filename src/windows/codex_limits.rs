pub(super) mod claude;
pub(super) mod history;
mod rpc;

use super::appearance::Palette;
use super::{BenchmarkEvent, emit_benchmark};
use chrono::{DateTime, Local, TimeDelta, Utc};
use eframe::egui::{self, Context, RichText, Ui};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;

const MAX_AGE: TimeDelta = TimeDelta::minutes(5);

struct Request {
    result: Receiver<Result<Reading, rpc::Error>>,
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
    Loaded(Reading),
    Failed(rpc::Error),
}

pub(super) struct Limits {
    source: Source,
    home: PathBuf,
    history: Arc<Mutex<PathBuf>>,
    state: State,
    workers: Vec<thread::JoinHandle<()>>,
    reported: Option<(&'static str, Vec<String>, Option<usize>)>,
}

struct Reading {
    snapshot: rpc::Snapshot,
    history: Option<std::io::Result<Vec<history::Sample>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    Codex,
    Claude,
}

impl Limits {
    pub fn new(source: Source, home: PathBuf, history: PathBuf) -> Self {
        Self {
            source,
            home,
            history: Arc::new(Mutex::new(history)),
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
        let history = Arc::clone(&self.history);
        let source = self.source;
        let worker = thread::Builder::new()
            .name("quota-limits".into())
            .spawn(move || {
                let reading = match source {
                    Source::Codex => rpc::read(&home, &worker_cancelled),
                    Source::Claude => claude::read(&home),
                };
                let reading = reading.map(|snapshot| {
                    let history = snapshot.account.as_ref().and_then(|account| {
                        let path = history.lock().ok()?;
                        (!worker_cancelled.load(Ordering::Relaxed))
                            .then(|| history::record(&path, account, &snapshot, Utc::now()))
                    });
                    Reading { snapshot, history }
                });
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

    pub fn ui(&mut self, ui: &mut Ui, benchmark: bool) {
        self.receive();
        let palette = Palette::workspace(ui);
        let now = Utc::now();
        let mut rows = Vec::new();
        let status = egui::ScrollArea::vertical().id_salt("quota-windows").show(ui, |ui| {
            let status = match &self.state {
                State::Idle | State::Reading(_) => "reading",
                State::Failed(_) => "unavailable",
                State::Loaded(reading) if !fresh(reading.snapshot.checked, now) => "stale",
                State::Loaded(reading) if reading.snapshot.windows.is_empty() => "empty",
                State::Loaded(_) => "current",
            };
            ui.horizontal(|ui| {
                let label = match self.source { Source::Codex => "Codex", Source::Claude => "Claude Code" };
                ui.label(RichText::new(label).strong().monospace());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = match status {
                        "reading" => "Reading…",
                        "unavailable" => "Unavailable",
                        "stale" => "Out of date",
                        "empty" => "No quota windows",
                        _ if self.source == Source::Claude => "Latest status line",
                        _ => "Current account",
                    };
                    ui.small(RichText::new(label).monospace().color(palette.secondary));
                });
            });
            match &self.state {
                State::Idle | State::Reading(_) => {}
                State::Failed(error) => {
                    ui.small(match (self.source, error) {
                        (Source::Claude, rpc::Error::Missing) => "Set up the Claude Code status line, then refresh after a reply.",
                        (Source::Claude, _) => "Could not read the Claude Code status line. Check the setup, then refresh.",
                        (_, rpc::Error::Missing) => "Codex was not found. Install Codex CLI or add codex.exe to PATH, then refresh.",
                        (_, rpc::Error::Start) => "Could not start Codex. Check the installation, then refresh.",
                        (_, rpc::Error::Unavailable) => "Check that Codex is signed in, then refresh.",
                        (_, rpc::Error::TimedOut) => "Codex did not respond in time. Try refreshing again.",
                    });
                }
                State::Loaded(record) => {
                    let reading = &record.snapshot;
                    let time_label = match self.source { Source::Codex => "Checked", Source::Claude => "Captured" };
                    ui.small(RichText::new(format!("{time_label} {}", local_time(reading.checked))).monospace().color(palette.secondary));
                    if status == "stale" {
                        ui.label(match self.source {
                            Source::Codex => "Refresh to check the current limits.",
                            Source::Claude => "Get a new reply in Claude Code, then refresh.",
                        });
                    } else {
                        let expiry = reading.windows.iter()
                            .filter_map(|window| window.reset)
                            .filter(|&reset| reset > now)
                            .fold(reading.checked + MAX_AGE, |end, reset| end.min(reset));
                        let next_update = expiry.min(now + TimeDelta::minutes(1));
                        if let Ok(wait) = (next_update - now).to_std() {
                            ui.ctx().request_repaint_after(wait);
                        }
                        ui.add_space(6.0);
                        show_windows(ui, &reading.windows, now, palette, benchmark.then_some(&mut rows));
                    }
                    show_history(ui, record);
                }
            }
            ui.add_space(6.0);
            ui.separator();
            status
        }).inner;
        if benchmark {
            let history_samples = match &self.state {
                State::Loaded(reading) => reading
                    .history
                    .as_ref()
                    .and_then(|result| result.as_ref().ok())
                    .map(Vec::len),
                _ => None,
            };
            let report = (status, rows, history_samples);
            if self.reported.as_ref() != Some(&report) {
                let rows = report.1.clone();
                emit_benchmark(match self.source {
                    Source::Codex => BenchmarkEvent::CodexLimits {
                        status,
                        rows,
                        history_samples,
                    },
                    Source::Claude => BenchmarkEvent::ClaudeLimits {
                        status,
                        rows,
                        history_samples,
                    },
                });
                self.reported = Some(report);
            }
        }
    }
}

fn show_history(ui: &mut Ui, reading: &Reading) {
    let Some(account) = &reading.snapshot.account else {
        return;
    };
    ui.collapsing(
        format!("Quota history · {}", account.label),
        |ui| match &reading.history {
            Some(Ok(samples)) if !samples.is_empty() => {
                for sample in samples {
                    ui.small(local_time(sample.checked));
                    for window in &sample.windows {
                        let [range, remaining, _] = window_text(window, sample.checked);
                        ui.label(format!("{range} · {remaining}"));
                    }
                    ui.separator();
                }
            }
            Some(Err(_)) => {
                ui.small("Could not read or save the quota history.");
            }
            _ => {
                ui.small("No saved quota readings in the last 14 days.");
            }
        },
    );
}

impl Drop for Limits {
    fn drop(&mut self) {
        self.close();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn show_windows(
    ui: &mut Ui,
    windows: &[rpc::Window],
    now: DateTime<Utc>,
    palette: Palette,
    mut recorded: Option<&mut Vec<String>>,
) {
    let mut show = |ui: &mut Ui, window: &rpc::Window| {
        let [label, amount, reset] = window_text(window, now);
        if let Some(rows) = &mut recorded {
            rows.extend([label.clone(), amount.clone(), reset.clone()]);
        }
        let percent = window
            .reset
            .is_none_or(|reset| reset > now)
            .then_some((100.0 - window.used) as f32 / 100.0);
        ui.horizontal_wrapped(|ui| {
            ui.small(RichText::new(label).monospace().color(palette.secondary));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.small(RichText::new(amount).monospace().strong());
            });
        });
        if let Some(value) = percent {
            meter(ui, value, palette);
        }
        if let Some(date) = window.reset.filter(|&date| date > now) {
            ui.small(
                RichText::new(reset_countdown(date - now))
                    .monospace()
                    .color(palette.secondary),
            )
            .on_hover_text(reset);
        } else {
            ui.small(RichText::new(reset).monospace().color(palette.secondary));
        }
        ui.add_space(7.0);
    };
    let minimum_column_width = ui.text_style_height(&egui::TextStyle::Small) * 13.0;
    let rest = match windows {
        [first, second, rest @ ..]
            if first.bucket.is_none()
                && second.bucket.is_none()
                && ui.available_width() >= 2.0 * minimum_column_width =>
        {
            ui.columns(2, |columns| {
                show(&mut columns[0], first);
                show(&mut columns[1], second);
            });
            rest
        }
        _ => windows,
    };
    for window in rest {
        show(ui, window);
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

pub(super) fn reset_countdown(until: TimeDelta) -> String {
    let minutes = until.num_minutes();
    let hours = minutes / 60;
    if hours >= 24 {
        format!("Reset {}d {}h", hours / 24, hours % 24)
    } else if hours > 0 {
        format!("Reset {hours}h {}m", minutes % 60)
    } else if minutes > 0 {
        format!("Reset {minutes}m")
    } else {
        "Reset in less than 1m".into()
    }
}

pub(super) fn meter(ui: &mut Ui, value: f32, palette: Palette) {
    let (bar, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::hover());
    ui.painter().rect_filled(bar, 3, palette.card);
    if value > 0.0 {
        let fill =
            egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * value, bar.height()));
        ui.painter().rect_filled(fill, 3, palette.accent);
    }
}

fn window_text(window: &rpc::Window, now: DateTime<Utc>) -> [String; 3] {
    let duration = crate::tray_quota::duration_label(window.minutes);
    let label = match &window.bucket {
        Some(name) => format!("{name} · {duration} window"),
        None => match window.minutes {
            300 => "Session".into(),
            10080 => "Weekly".into(),
            43200 => "Monthly".into(),
            _ => format!("{duration} window"),
        },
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
