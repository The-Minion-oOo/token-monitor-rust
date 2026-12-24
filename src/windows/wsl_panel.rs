//! The WSL detection rows in Collection settings.

use crate::desktop_locale::phrase;
use crate::desktop_look::{Look, rows::tag};
use crate::usage::wsl::detection::{self, Detection, State};
use crate::usage::{Config, Tool};
use eframe::egui::{Align, Color32, Label, Layout, RichText, TextStyle, Ui, vec2};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// How long a result stays before an open section looks again.
const AGE: Duration = Duration::from_secs(60);
/// The same while the collector is still reading WSL.
const RETRY: Duration = Duration::from_secs(5);

type Found = Result<Detection, &'static str>;

#[derive(Default)]
pub(super) struct Panel {
    /// The collector's own settings, which hold its WSL copies.
    config: Option<Config>,
    found: Option<Found>,
    check: Option<Check>,
    next: Option<Instant>,
}

/// A check on its own thread. Dropping it stops the scan.
struct Check {
    stop: Arc<AtomicBool>,
    found: mpsc::Receiver<Found>,
}

impl Drop for Check {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Check {
    fn start(ui: &Ui, config: Config) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (send, found) = mpsc::channel();
        let (stopped, ctx) = (stop.clone(), ui.ctx().clone());
        thread::Builder::new()
            .name("wsl-detection".into())
            .spawn(move || {
                let found = detection::detect(&config, &|| stopped.load(Ordering::Relaxed));
                if send.send(found).is_ok() {
                    ctx.request_repaint();
                }
            })
            .ok()?;
        Some(Self { stop, found })
    }
}

impl Panel {
    /// Starts over with the settings of a new collector.
    pub(super) fn follow(&mut self, config: Config) {
        *self = Self {
            config: Some(config),
            ..Self::default()
        };
    }

    /// The tools that the last check found inside WSL.
    pub(super) fn tools(&self) -> impl Iterator<Item = Tool> + '_ {
        let found = self.found.as_ref().and_then(|found| found.as_ref().ok());
        found
            .into_iter()
            .flat_map(|found| &found.tools)
            .map(|found| found.tool)
    }

    pub(super) fn ui(&mut self, ui: &mut Ui) {
        self.update(ui);
        let disabled = self.config.as_ref().is_none_or(|config| !config.scan_wsl);
        let state = match &self.found {
            _ if disabled => State::Disabled.label(),
            Some(Ok(found)) => found.state.label(),
            None | Some(Err(detection::NOT_READ)) => "Scanning…",
            Some(Err(_)) => "Status check failed",
        };
        let found = self.found.as_ref().and_then(|found| found.as_ref().ok());
        let found = found.filter(|_| !disabled);
        let active = found.is_some_and(|found| found.state == State::Active);
        ui.add_space(6.0);
        ui.spacing_mut().item_spacing.y = 4.0;
        let muted = Look::of(ui).muted;
        line(ui, 0.0, phrase(ui, "WSL detection"), muted, state, active);
        let Some(found) = found else {
            return;
        };
        let text = Look::of(ui).text;
        // With every distribution stopped, the first line already says so.
        if found.state != State::NotRunning {
            for distribution in found.distributions.iter().filter(|found| !found.running) {
                let state = State::NotRunning.label();
                line(ui, 10.0, &distribution.name, text, state, false);
            }
        }
        for found in &found.tools {
            let state = if found.has_data {
                "has data"
            } else {
                "no data"
            };
            line(ui, 10.0, found.tool.name(), text, state, found.has_data);
        }
    }

    fn update(&mut self, ui: &Ui) {
        let Some(config) = self.config.as_ref().filter(|config| config.scan_wsl) else {
            return;
        };
        if let Some(check) = &self.check {
            match check.found.try_recv() {
                Ok(found) => {
                    let unread = found == Err(detection::NOT_READ);
                    self.next = Some(Instant::now() + if unread { RETRY } else { AGE });
                    // The collector reads WSL again now and then, and the last list stays.
                    if !(unread && matches!(self.found, Some(Ok(_)))) {
                        self.found = Some(found);
                    }
                    self.check = None;
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => self.check = None,
            }
        }
        let wait = self.next.map_or(Duration::ZERO, |next| {
            next.saturating_duration_since(Instant::now())
        });
        if wait.is_zero() {
            self.next = Some(Instant::now() + AGE);
            self.check = Check::start(ui, config.clone());
        } else {
            ui.ctx().request_repaint_after(wait);
        }
    }
}

/// A name with its state in a small box at the right.
fn line(ui: &mut Ui, indent: f32, name: &str, color: Color32, state: &str, good: bool) {
    let look = Look::of(ui);
    let state = phrase(ui, state);
    let size = vec2(ui.available_width(), ui.text_style_height(&TextStyle::Body));
    let layout = Layout::right_to_left(Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        let (edge, color_of_state) = if good {
            (look.tint(look.success, 0.28), look.success)
        } else {
            (look.line(0.2), look.muted)
        };
        tag(ui, state, 5, Color32::TRANSPARENT, edge, color_of_state);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add_space(indent);
            ui.add(Label::new(RichText::new(name).color(color)).truncate());
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::wsl::detection::{DetectedTool, Distribution};
    use eframe::egui::{Context, RawInput, Rect, pos2};

    fn labels(panel: &mut Panel, width: f32) -> Vec<String> {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 300.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            panel.ui(ui);
            assert!(ui.min_rect().width() <= width);
        });
        output.textures_delta.clear();
        let nodes = output.platform_output.accesskit_update.unwrap().nodes;
        nodes
            .iter()
            .filter_map(|(_, node)| node.label().or(node.value()).map(str::to_owned))
            .filter(|text| !text.is_empty())
            .collect()
    }

    #[test]
    fn the_panel_lists_tools_and_stopped_distributions_only_while_wsl_is_scanned() {
        let folder = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(folder.path());
        let mut panel = Panel::default();
        panel.follow(config.clone());
        for text in ["WSL detection", "Disabled"] {
            assert!(labels(&mut panel, 320.0).iter().any(|label| label == text));
        }
        assert!(panel.check.is_none());

        config.scan_wsl = true;
        panel.follow(config);
        assert!(
            labels(&mut panel, 320.0)
                .iter()
                .any(|label| label == "Scanning…")
        );
        assert!(panel.check.is_some());

        let distribution = |name: &str, running| Distribution {
            name: name.into(),
            running,
        };
        let tool = |tool, has_data| DetectedTool { tool, has_data };
        panel.check = None;
        panel.next = Some(Instant::now() + AGE);
        panel.found = Some(Ok(Detection {
            state: State::Active,
            distributions: vec![distribution("Sample", true), distribution("Old", false)],
            tools: vec![tool(Tool::Codex, true), tool(Tool::Hermes, false)],
        }));
        let shown = labels(&mut panel, 292.0);
        for text in [
            "Detecting",
            "Old",
            "WSL not running",
            Tool::Codex.name(),
            "has data",
            Tool::Hermes.name(),
            "no data",
        ] {
            assert!(shown.iter().any(|label| label == text), "{text}: {shown:?}");
        }
        assert!(!shown.iter().any(|label| label == "Sample"));

        let answer = |panel: &mut Panel, found| {
            let (send, check) = mpsc::channel();
            send.send(found).unwrap();
            let stop = Arc::default();
            panel.check = Some(Check { stop, found: check });
            labels(panel, 292.0)
        };
        let kept = answer(&mut panel, Err(detection::NOT_READ));
        assert_eq!(kept, shown);
        let wait = panel.next.unwrap() - Instant::now();
        assert!(panel.check.is_none() && !wait.is_zero() && wait <= RETRY);

        let failed = answer(&mut panel, Err("WSL didn't answer."));
        assert!(failed.iter().any(|label| label == "Status check failed"));
    }
}
