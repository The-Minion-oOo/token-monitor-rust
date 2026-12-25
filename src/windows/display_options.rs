//! What moves and what the main window shows, as chosen in Appearance.

use super::{Page, Period, appearance, billing_services, surface};
use crate::desktop_locale::{self, Text, phrase};
use crate::desktop_look::Look;
use crate::desktop_look::marks::{self, Mark};
use crate::desktop_look::rows::{self, card, note};
use crate::profile_json::{self, Stored};
use eframe::egui::{Color32, Context, Id, Pos2, Ui};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum ReduceMotion {
    #[default]
    System,
    On,
    Off,
}

/// How a new total appears.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Numbers {
    #[default]
    Roll,
    Count,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Options {
    reduce_motion: ReduceMotion,
    pub(super) numbers: Numbers,
    pub(super) live_dot: bool,
    pub(super) tool_icons: bool,
    pub(super) title_icon_only: bool,
    /// Refresh stays in the corner, and Settings appears beside it.
    pub(super) swap_buttons: bool,
    pub(super) home_vendor_colors: bool,
    /// Whether the app opens with the page and the date range it closed with.
    pub(super) reopen_last: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            reduce_motion: ReduceMotion::System,
            numbers: Numbers::Roll,
            live_dot: true,
            tool_icons: true,
            title_icon_only: true,
            swap_buttons: false,
            home_vendor_colors: false,
            reopen_last: true,
        }
    }
}

impl Options {
    /// A profile from before there was a choice keeps counting and opens as before.
    fn earlier() -> Self {
        Self {
            numbers: Numbers::Count,
            reopen_last: false,
            ..Self::default()
        }
    }

    pub(super) fn of(ctx: &Context) -> Self {
        ctx.data(|data| data.get_temp(id())).unwrap_or_default()
    }

    fn apply(self, ctx: &Context) {
        ctx.data_mut(|data| data.insert_temp(id(), self));
        surface::set_animations(match self.reduce_motion {
            ReduceMotion::System => None,
            ReduceMotion::On => Some(false),
            ReduceMotion::Off => Some(true),
        });
        ctx.request_repaint();
        ctx.request_repaint_of(super::dashboard_window::id());
    }
}

/// A tool's color on Home, where a nearly black one would look like a gap.
pub(super) fn vendor_ink(ui: &Ui, color: Color32) -> Color32 {
    billing_services::ink_or(ui, color, 0.55)
}

/// The logo in front of a row, or a dot in the row's `color` when the logos are off.
pub(super) fn list_mark(
    ui: &Ui,
    mark: Mark<'_>,
    center: Pos2,
    size: f32,
    [ink, color]: [Color32; 2],
) {
    mark_or_dot(ui, mark, center, [size, 4.0], [ink, color]);
}

fn mark_or_dot(
    ui: &Ui,
    mark: Mark<'_>,
    center: Pos2,
    [size, dot]: [f32; 2],
    [ink, color]: [Color32; 2],
) {
    if Options::of(ui.ctx()).tool_icons {
        marks::paint(ui, mark, center, size, ink);
    } else {
        ui.painter().circle_filled(center, dot, color);
    }
}

/// A [`list_mark`] on Home, which shows colors only when they are turned on.
pub(super) fn home_mark(ui: &Ui, mark: Mark<'_>, center: Pos2, ink: Color32, color: Color32) {
    let dot = if Options::of(ui.ctx()).home_vendor_colors {
        vendor_ink(ui, color)
    } else {
        Look::of(ui).overlay(0.5)
    };
    mark_or_dot(ui, mark, center, [10.0, 3.0], [ink, dot]);
}

fn id() -> Id {
    Id::unique("display-options")
}

pub(super) struct Settings(Stored<Options>);

fn load(path: &Path) -> io::Result<Options> {
    match profile_json::read_limited(path, 4096) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Options::earlier()),
        result => result,
    }
}

impl Settings {
    /// `new_profile` says that no version has used the profile yet.
    pub(super) fn open(root: &Path, ctx: &Context, new_profile: bool) -> Self {
        let path = root.join("display.json");
        // The next start finds a used profile, so it needs the file.
        if new_profile && !path.exists() {
            let _ = profile_json::write(&path, &Options::default());
        }
        let stored = Stored::open(path, load);
        stored.value.apply(ctx);
        Self(stored)
    }

    fn change(&mut self, ctx: &Context, options: Options) {
        if self.0.save(options, load) {
            self.0.value.apply(ctx);
        }
    }

    pub(super) fn motion_ui(&mut self, ui: &mut Ui) {
        let mut options = self.0.value;
        let initial = Options::default();
        card(ui, "Motion", |ui| {
            let title = "Reduce Motion";
            let undo = undo(ui, title, options.reduce_motion != initial.reduce_motion);
            let choices = [
                (ReduceMotion::System, "System"),
                (ReduceMotion::On, "On"),
                (ReduceMotion::Off, desktop_locale::text(ui, Text::MotionOff)),
            ];
            let value = &mut options.reduce_motion;
            if rows::choices_with_reset(ui, title, undo.as_deref(), value, &choices).1 {
                options.reduce_motion = initial.reduce_motion;
            }
            note(ui, "Reduce animations, or follow the system setting.");
            let title = "Token number animation";
            let choices = [(Numbers::Roll, "Digit roll"), (Numbers::Count, "Count up")]
                .map(|(value, name)| (value, phrase(ui, name)));
            appearance::choice(ui, phrase(ui, title), &mut options.numbers, choices);
        });
        self.change(ui.ctx(), options);
    }

    pub(super) fn reopen_ui(&mut self, ui: &mut Ui) {
        let mut options = self.0.value;
        let label = "Open with the last page and date range";
        let undo = undo(ui, label, !options.reopen_last);
        if rows::switch_row_with_reset(ui, label, undo.as_deref(), &mut options.reopen_last) {
            options.reopen_last = true;
        }
        note(
            ui,
            "Otherwise the app opens with the first view and the default usage range.",
        );
        self.change(ui.ctx(), options);
    }

    /// The switch that Main > Home shows below its layout.
    pub(super) fn home_ui(&mut self, ui: &mut Ui) {
        let mut options = self.0.value;
        let label = "Vendor colours on Home";
        let undo = undo(ui, label, options.home_vendor_colors);
        let on = &mut options.home_vendor_colors;
        if rows::switch_row_with_reset(ui, label, undo.as_deref(), on) {
            *on = false;
        }
        self.change(ui.ctx(), options);
    }

    pub(super) fn advanced_ui(&mut self, ui: &mut Ui) {
        let mut options = self.0.value;
        let initial = Options::default();
        rows::fold_card(ui, "Advanced", "", None, |ui| {
            for (label, value, initial) in [
                (
                    "Swap Settings and Refresh buttons",
                    &mut options.swap_buttons,
                    initial.swap_buttons,
                ),
                ("Live Indicator", &mut options.live_dot, initial.live_dot),
                ("Tool Icons", &mut options.tool_icons, initial.tool_icons),
                (
                    "Use Title Icon",
                    &mut options.title_icon_only,
                    initial.title_icon_only,
                ),
            ] {
                let undo = undo(ui, label, *value != initial);
                if rows::switch_row_with_reset(ui, label, undo.as_deref(), value) {
                    *value = initial;
                }
            }
        });
        if let Some(message) = self.0.message {
            note(ui, message);
        }
        self.change(ui.ctx(), options);
    }
}

/// What the button says that takes a changed setting back to its first value.
pub(super) fn undo(ui: &Ui, setting: &str, changed: bool) -> Option<String> {
    changed.then(|| {
        let text = desktop_locale::text(ui, Text::ResetSetting);
        text.replace("{setting}", phrase(ui, setting))
    })
}

/// The page and the date range that the main window showed last.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct LastView {
    #[serde(default, deserialize_with = "profile_json::read_known")]
    page: Option<Page>,
    #[serde(default, deserialize_with = "profile_json::read_known")]
    period: Period,
}

pub(super) struct Last {
    path: PathBuf,
    saved: LastView,
}

impl Last {
    pub(super) fn open(root: &Path) -> Self {
        let path = root.join("last-view.json");
        let saved = profile_json::read(&path).unwrap_or_default();
        Self { path, saved }
    }

    /// What to open with. `None` when there was nothing yet or it isn't wanted.
    pub(super) fn view(&self, ctx: &Context) -> Option<(Page, Period)> {
        let page = self.saved.page.filter(|page| *page != Page::Settings)?;
        let wanted = Options::of(ctx).reopen_last;
        wanted.then_some((page, self.saved.period))
    }

    pub(super) fn follow(&mut self, ctx: &Context, page: Page, period: Period) {
        let page = if page == Page::Settings {
            self.saved.page
        } else {
            Some(page)
        };
        let view = LastView { page, period };
        if view != self.saved && Options::of(ctx).reopen_last {
            self.saved = view;
            // It is written again with the next change.
            let _ = profile_json::write(&self.path, &view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_profile_rolls_its_digits_and_an_earlier_one_keeps_counting() {
        let ctx = Context::default();
        let root = tempfile::tempdir().unwrap();
        let earlier = Settings::open(root.path(), &ctx, false);
        assert_eq!(earlier.0.value, Options::earlier());
        assert_eq!(Options::of(&ctx).numbers, Numbers::Count);
        assert!(!earlier.0.path.exists());

        let new = Settings::open(root.path(), &ctx, true);
        assert_eq!(new.0.value, Options::default());
        // From the second start on the profile isn't new anymore.
        let mut next = Settings::open(root.path(), &ctx, false);
        assert_eq!(next.0.value, Options::default());

        // Only the new profile opens where it was closed.
        let mut last = Last::open(root.path());
        assert_eq!(last.view(&ctx), None);
        last.follow(&ctx, Page::Models, Period::Week);
        last.follow(&ctx, Page::Settings, Period::Week);
        let last = Last::open(root.path());
        assert_eq!(last.view(&ctx), Some((Page::Models, Period::Week)));
        Options::earlier().apply(&ctx);
        assert_eq!(last.view(&ctx), None);

        let changed = Options {
            tool_icons: false,
            ..Options::default()
        };
        next.change(&ctx, changed);
        assert!(!Options::of(&ctx).tool_icons);
        assert_eq!(Settings::open(root.path(), &ctx, false).0.value, changed);
    }
}
