//! What a tool in Collection settings shows when it is open: where its usage is read from, how,
//! and what was counted.

use super::display_options;
use crate::desktop_locale::{self, Text, fill, phrase};
use crate::desktop_look::{Look, icons, rows, scaled};
use crate::usage::ToolSource;
use chrono::NaiveDate;
use eframe::egui::{
    self, Align, Button, Color32, FontId, Frame, Label, Layout, Margin, RichText, Stroke, Ui, vec2,
};
use std::path::{Path, PathBuf};

const LABEL: f32 = 58.0;
/// The scanner's report had rows that were left out.
pub(super) const UNREAD: &str = "Some records could not be read and are not counted.";

/// The counted usage of a tool on this device.
#[derive(Default)]
pub(super) struct Usage {
    /// Tokens and price for today, this month and all time, as far as they are known.
    pub(super) periods: [Option<(String, Option<String>)>; 3],
    pub(super) last_day: Option<NaiveDate>,
}

pub(super) struct Details<'a> {
    pub(super) sources: &'a [ToolSource],
    pub(super) home: &'a Path,
    /// The folders that were added by hand.
    pub(super) added: &'a [PathBuf],
    pub(super) in_wsl: bool,
    pub(super) tracked: bool,
    /// Whether some of its records could not be read.
    pub(super) unread: bool,
    pub(super) collection: &'static str,
    /// How the last fetch went, for a tool whose usage the app fetches.
    pub(super) synced: Vec<String>,
    pub(super) usage: Usage,
    pub(super) today: NaiveDate,
    pub(super) scanning: bool,
    pub(super) scan_note: Option<&'static str>,
    pub(super) minimax_wsl: bool,
    /// For Qoder, whether its two versions have their own rows in the Tools list.
    pub(super) separate: Option<bool>,
}

pub(super) enum Press {
    Scan,
    Reveal(PathBuf),
    Remove(PathBuf),
    Separate(bool),
}

impl Details<'_> {
    pub(super) fn ui(&self, ui: &mut Ui) -> Option<Press> {
        let look = Look::of(ui);
        let mut press = None;
        let margin = Margin {
            left: 8,
            right: 8,
            top: 7,
            bottom: 6,
        };
        Frame::new()
            .fill(look.line(0.05))
            .corner_radius(6)
            .inner_margin(margin)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = vec2(8.0, 3.0);
                ui.spacing_mut().interact_size.y = 0.0;
                group(ui, phrase(ui, "Source"), |ui| {
                    if let Some(path) = self.sources_ui(ui, look) {
                        press = Some(Press::Remove(path));
                    }
                });
                line(ui, look);
                group(
                    ui,
                    desktop_locale::language(ui).text(Text::Collection),
                    |ui| {
                        text(ui, phrase(ui, self.collection), look.text, 10.0);
                        for line in &self.synced {
                            text(ui, line, look.muted, 9.0);
                        }
                        if self.minimax_wsl {
                            text(
                                ui,
                                phrase(ui, "MiniMax logs larger than 16 MiB in WSL are skipped."),
                                look.muted,
                                9.0,
                            );
                        }
                    },
                );
                line(ui, look);
                group(ui, phrase(ui, "Usage"), |ui| self.usage_ui(ui, look));
                ui.add_space(3.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if self.tracked && action(ui, look, "Re-scan this tool", !self.scanning) {
                        press = Some(Press::Scan);
                    }
                    let first = self.sources.iter().find(|source| source.exists);
                    if let Some(source) = first
                        && action(ui, look, "Show in file manager", true)
                    {
                        press = Some(Press::Reveal(source.path.clone()));
                    }
                });
                if let Some(note) = self.scan_note {
                    text(ui, phrase(ui, note), look.muted, 9.0);
                }
                if let Some(mut separate) = self.separate {
                    let first = display_options::Options::default().separate_qoder;
                    let before = separate;
                    rows::undo_switch(ui, "Show versions separately", &mut separate, first);
                    let note =
                        "When enabled, international and CN usage appear as two separate rows.";
                    text(ui, phrase(ui, note), look.muted, 10.0);
                    if separate != before {
                        press = Some(Press::Separate(separate));
                    }
                }
            });
        ui.add_space(4.0);
        press
    }

    /// Returns a folder to remove.
    fn sources_ui(&self, ui: &mut Ui, look: Look) -> Option<PathBuf> {
        // A place where nothing was ever kept says little, unless it is the only one.
        let shown = |source: &&ToolSource| source.exists || self.added.contains(&source.path);
        let mut sources: Vec<_> = self.sources.iter().filter(shown).collect();
        if sources.is_empty() && !self.in_wsl {
            sources.extend(self.sources.first());
        }
        let found = sources.iter().filter(|source| source.exists).count();
        let checked = sources.len() + usize::from(self.in_wsl);
        let found = found + usize::from(self.in_wsl);
        let summary = match (found, checked) {
            (0, 0) => phrase(ui, "Unknown").to_owned(),
            (0, _) => phrase(ui, "Not detected").to_owned(),
            _ => fill(
                ui,
                "Detected {detected} of {checked}",
                &[("detected", &found), ("checked", &checked)],
            ),
        };
        text(ui, &summary, look.text, 10.0);
        let mut removed = None;
        for source in sources {
            let shown = friendly(&source.path, self.home);
            if !self.added.contains(&source.path) {
                chip(ui, look, &shown, source.exists);
                continue;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let name = format!("{}: {shown}", phrase(ui, "Remove custom source"));
                if rows::named_icon_button(ui, icons::CLOSE, &name).clicked() {
                    removed = Some(source.path.clone());
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    chip(ui, look, &shown, source.exists);
                });
            });
        }
        if self.in_wsl {
            chip(ui, look, "wsl-home", true);
        }
        removed
    }

    fn usage_ui(&self, ui: &mut Ui, look: Look) {
        let language = desktop_locale::language(ui);
        if self.tracked && self.unread {
            text(ui, phrase(ui, UNREAD), ui.visuals().warn_fg_color, 10.0);
        }
        let titles = [Text::Today, Text::ThisMonth, Text::AllTime];
        ui.columns_const(|cells: &mut [Ui; 3]| {
            for (index, ui) in cells.iter_mut().enumerate() {
                let align = if index == 0 { Align::Min } else { Align::Max };
                ui.with_layout(Layout::top_down(align), |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    text(ui, language.text(titles[index]), look.muted, 9.0);
                    let usage = self.usage.periods[index].as_ref();
                    let tokens = usage.map_or("—", |(tokens, _)| tokens);
                    text(ui, tokens, look.text, 12.0);
                    if let Some(cost) = usage.and_then(|(_, cost)| cost.as_ref()) {
                        text(ui, cost, look.muted, 9.0);
                    }
                });
            }
        });
        if let Some(day) = self.usage.last_day {
            let relative = match (self.today - day).num_days() {
                0 => language.text(Text::Today).to_owned(),
                1 => language.text(Text::Yesterday).to_owned(),
                days if days > 1 => language.fill("{n} days ago", &[("n", &days)]),
                _ => language.full_date(day),
            };
            let last = fill(
                ui,
                "Last output {relative} · {day}",
                &[("relative", &relative), ("day", &language.full_date(day))],
            );
            text(ui, &last, look.muted, 9.0);
            return;
        }
        let nothing = self.usage.periods.iter().flatten().count() > 0;
        if self.tracked && nothing {
            if self.in_wsl {
                let note = "Found in WSL, but the scan returned no usage.";
                text(ui, phrase(ui, note), look.text, 10.0);
            } else if self.sources.iter().any(|source| source.exists) {
                let note = "Its data directory is there, but nothing has been counted yet.";
                text(ui, phrase(ui, note), look.muted, 10.0);
            }
        }
    }
}

fn text(ui: &mut Ui, text: &str, color: Color32, size: f32) {
    ui.add(Label::new(RichText::new(text).size(scaled(ui, size)).color(color)).wrap());
}

fn group(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui)) {
    ui.add_space(5.0);
    ui.horizontal_top(|ui| {
        let left = ui.cursor().left();
        text(ui, name, Look::of(ui).muted, 10.0);
        let used = ui.min_rect().right() - left;
        ui.add_space((LABEL - used).max(0.0));
        ui.vertical(add);
    });
    ui.add_space(2.0);
}

fn line(ui: &Ui, look: Look) {
    let area = ui.max_rect();
    let stroke = Stroke::new(1.0, look.line(0.1));
    ui.painter()
        .hline(area.x_range(), ui.cursor().top() + 1.0, stroke);
}

/// A folder, in green once it is there.
fn chip(ui: &mut Ui, look: Look, name: &str, found: bool) {
    let (color, line) = if found {
        (look.success, look.success.gamma_multiply(0.28))
    } else {
        (look.muted.gamma_multiply(0.72), look.line(0.1))
    };
    let name = RichText::new(name).size(scaled(ui, 9.0)).color(color);
    Frame::new()
        .stroke(Stroke::new(1.0, line))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(4, 1))
        .show(ui, |ui| ui.add(Label::new(name).wrap()));
}

fn action(ui: &mut Ui, look: Look, name: &str, enabled: bool) -> bool {
    let font = FontId::new(scaled(ui, 9.0), egui::FontFamily::Proportional);
    let name = RichText::new(phrase(ui, name)).font(font).color(look.muted);
    ui.spacing_mut().button_padding = vec2(7.0, 2.0);
    let button = Button::new(name)
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::new(1.0, look.line(0.16)))
        .corner_radius(5);
    ui.add_enabled(enabled, button).clicked()
}

/// The path without the name of the person's own folder.
fn friendly(path: &Path, home: &Path) -> String {
    let shown = path.display().to_string();
    let home = home.display().to_string();
    let home = home.trim_end_matches(['\\', '/']);
    let same = |start: &str| start.eq_ignore_ascii_case(home);
    match (shown.get(..home.len()), shown.get(home.len()..)) {
        (Some(start), Some(rest))
            if !home.is_empty()
                && same(start)
                && (rest.is_empty() || rest.starts_with(['\\', '/'])) =>
        {
            format!("~{rest}")
        }
        _ => shown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_look::rows::clicked as frame;

    #[test]
    fn a_path_hides_only_the_own_folder() {
        let home = Path::new(r"C:\Users\Example\");
        for (path, shown) in [
            (r"C:\Users\Example\.codex\sessions", r"~\.codex\sessions"),
            (r"c:\users\example", "~"),
            (r"C:\Users\Example2\.codex", r"C:\Users\Example2\.codex"),
            (r"D:\Logs", r"D:\Logs"),
        ] {
            assert_eq!(friendly(Path::new(path), home), shown);
        }
        assert_eq!(friendly(Path::new(r"D:\é"), Path::new("")), r"D:\é");
    }

    #[test]
    fn an_open_tool_scans_reveals_and_removes() {
        let source = |path: &str, exists| ToolSource {
            path: path.into(),
            exists,
        };
        let sources = [source(r"D:\None", false), source(r"D:\Logs", true)];
        let press = |name: &str, tracked| {
            let mut press = None;
            frame(Some(name), |ui| {
                let details = Details {
                    sources: &sources,
                    home: Path::new(r"C:\Users\Example"),
                    added: &[PathBuf::from(r"D:\Logs")],
                    in_wsl: true,
                    tracked,
                    unread: false,
                    collection: "Read directly from local data",
                    synced: Vec::new(),
                    usage: Usage::default(),
                    today: NaiveDate::from_ymd_opt(2026, 12, 25).unwrap(),
                    scanning: false,
                    scan_note: None,
                    minimax_wsl: false,
                    separate: Some(false),
                };
                press = details.ui(ui).or(press.take());
            });
            press
        };
        assert!(matches!(
            press("Re-scan this tool", true),
            Some(Press::Scan)
        ));
        let logs = Path::new(r"D:\Logs");
        let shown = press("Show in file manager", false);
        assert!(matches!(shown, Some(Press::Reveal(path)) if path == logs));
        let apart = press("Show versions separately", true);
        assert!(matches!(apart, Some(Press::Separate(true))));
        let removed = press(r"Remove custom source: D:\Logs", true);
        assert!(matches!(removed, Some(Press::Remove(path)) if path == logs));
    }
}
