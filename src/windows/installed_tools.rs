//! Where the usage of each tool is on this device, for the tool list in Collection settings.

use crate::usage::{Config, Tool, ToolSource, tool_sources};
use eframe::egui::Ui;
use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

type Sources = BTreeMap<Tool, Vec<ToolSource>>;

/// Looks when the list opens and after a scan, on its own thread. It has no timer.
#[derive(Default)]
pub(super) struct Finder {
    found: Option<Sources>,
    check: Option<Receiver<Sources>>,
    /// The frame that showed the list last.
    frame: Option<u64>,
    /// Whether the last check is too old, because the list opened or a scan ended.
    stale: bool,
}

impl Finder {
    pub(super) fn scanned(&mut self) {
        self.stale = true;
    }

    /// What the last check found, or `None` before the first one ends.
    pub(super) fn found(&self) -> Option<&Sources> {
        self.found.as_ref()
    }

    /// Takes a finished check, and returns whether it's time for another.
    pub(super) fn is_due(&mut self, ui: &Ui) -> bool {
        match self.check.as_ref().map(Receiver::try_recv) {
            Some(Ok(found)) => {
                self.found = Some(found);
                self.check = None;
            }
            Some(Err(TryRecvError::Disconnected)) => self.check = None,
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        let frame = ui.ctx().cumulative_frame_nr();
        self.stale |= self.frame.is_none_or(|last| frame > last + 1);
        self.frame = Some(frame);
        self.stale && self.check.is_none()
    }

    pub(super) fn start(&mut self, ui: &Ui, config: Config) {
        self.stale = false;
        let (send, check) = mpsc::channel();
        let ctx = ui.ctx().clone();
        let started = thread::Builder::new()
            .name("installed-tools".into())
            .spawn(move || {
                if send.send(tool_sources(&config)).is_ok() {
                    ctx.request_repaint();
                }
            });
        self.check = started.is_ok().then_some(check);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, RawInput};
    use std::time::{Duration, Instant};

    #[test]
    fn a_check_runs_when_the_list_opens_or_a_scan_ends() {
        let folder = tempfile::tempdir().unwrap();
        let config = Config::fixture(folder.path());
        let grok = config.scanner_home.join(".grok/sessions");
        let ctx = Context::default();
        let mut finder = Finder::default();
        let mut shown = |finder: &mut Finder, list: bool| {
            let mut found = None;
            let mut output = ctx.run_ui(RawInput::default(), |ui| {
                if list {
                    if finder.is_due(ui) {
                        finder.start(ui, config.clone());
                    }
                    found = finder.found().cloned();
                }
            });
            output.textures_delta.clear();
            found
                .is_some_and(|found: Sources| found[&Tool::Grok].iter().any(|source| source.exists))
        };
        let settle = |finder: &mut Finder, shown: &mut dyn FnMut(&mut Finder, bool) -> bool| {
            let end = Instant::now() + Duration::from_secs(20);
            let mut found = shown(finder, true);
            while finder.check.is_some() {
                assert!(Instant::now() < end);
                thread::sleep(Duration::from_millis(5));
                found = shown(finder, true);
            }
            found
        };
        assert!(!settle(&mut finder, &mut shown));
        std::fs::create_dir_all(&grok).unwrap();
        assert!(!settle(&mut finder, &mut shown));
        finder.scanned();
        assert!(settle(&mut finder, &mut shown));
        std::fs::remove_dir(&grok).unwrap();
        assert!(settle(&mut finder, &mut shown));
        for _ in 0..3 {
            shown(&mut finder, false);
        }
        shown(&mut finder, true);
        assert!(!settle(&mut finder, &mut shown));
    }
}
