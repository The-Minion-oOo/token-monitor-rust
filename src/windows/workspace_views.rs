use super::{Page, model_settings};
use crate::desktop_locale::{self, Language, Text, fill, phrase};
use crate::desktop_look::{Look, bold, icons, paint, rows, scaled};
use crate::profile_json;
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use std::fmt::Display;
use std::io;
use std::path::{Path, PathBuf};

/// The views in the order a new profile shows them. A new view needs one line here.
#[rustfmt::skip]
const VIEWS: [View; 14] = [
    View::shown(Page::Usage, Text::Home, icons::HOME),
    View::shown(Page::Limits, Text::Limits, icons::LIMITS),
    View::shown(Page::Tools, Text::Tools, icons::TOOLS),
    View::shown(Page::Models, Text::Models, icons::MODELS),
    View::shown(Page::Projects, Text::Projects, icons::PROJECTS),
    View::shown(Page::Sessions, Text::Sessions, icons::SESSIONS),
    View::shown(Page::Devices, Text::DashboardDevices, icons::DEVICES),
    View::shown(Page::Trends, Text::Trends, icons::TRENDS),
    View::shown(Page::Dashboard, Text::Overview, icons::OVERVIEW),
    View::shown(Page::Subscriptions, Text::Subscriptions, icons::SUBSCRIPTIONS),
    View::hidden(Page::Leaderboard, Text::Leaderboard, icons::LEADERBOARD),
    View::hidden(Page::ProviderStatus, Text::Status, icons::STATUS),
    View::shown(Page::Plugins, Text::Plugins, icons::PLUGINS),
    View::shown(Page::TopUps, Text::TopUps, icons::SUBSCRIPTIONS),
];

#[derive(Clone, Copy)]
struct View {
    page: Page,
    label: Text,
    icon: icons::Icon,
    /// Whether a new profile leaves it out of the switcher.
    hidden: bool,
}

impl View {
    const fn shown(page: Page, label: Text, icon: icons::Icon) -> Self {
        Self {
            page,
            label,
            icon,
            hidden: false,
        }
    }

    const fn hidden(page: Page, label: Text, icon: icons::Icon) -> Self {
        Self {
            hidden: true,
            ..Self::shown(page, label, icon)
        }
    }
}

fn view(page: Page) -> Option<&'static View> {
    VIEWS.iter().find(|view| view.page == page)
}

#[cfg(test)]
pub(super) fn pages() -> impl Iterator<Item = Page> {
    default_order()
}

pub(super) fn label(page: Page) -> Text {
    view(page).map_or(Text::Settings, |view| view.label)
}

pub(super) fn icon(page: Page) -> icons::Icon {
    view(page).map_or(icons::HOME, |view| view.icon)
}

fn default_order() -> impl Iterator<Item = Page> {
    VIEWS.iter().map(|view| view.page)
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct Layout {
    order: Vec<Page>,
    hidden: Vec<Page>,
}

impl Layout {
    /// What versions before the default views showed: every view, in this order. They saved
    /// it only after a change, so a profile from one of them can lack the file.
    fn earlier() -> Self {
        Self {
            order: vec![
                Page::Usage,
                Page::Tools,
                Page::Models,
                Page::Dashboard,
                Page::Projects,
                Page::Sessions,
            ],
            hidden: Vec::new(),
        }
    }

    fn new_profile() -> Self {
        Self {
            order: default_order().collect(),
            hidden: VIEWS
                .iter()
                .filter(|view| view.hidden)
                .map(|view| view.page)
                .collect(),
        }
    }

    fn normalize(mut self) -> Self {
        let mut order = Vec::with_capacity(VIEWS.len());
        let saved = self.order;
        let listed = |view| saved.iter().filter(|&&page| page == view).count();
        for view in saved.iter().copied().chain(default_order()) {
            if view != Page::Settings && !order.contains(&view) {
                order.push(view);
            }
        }
        let mut hidden = Vec::new();
        for (index, &view) in self.hidden.iter().enumerate() {
            // An older file has three limits views. They hide together only when all were off.
            let earlier = &self.hidden[..=index];
            let count = earlier.iter().filter(|&&page| page == view).count();
            if order.contains(&view) && count == listed(view).max(1) {
                hidden.push(view);
            }
        }
        if order.len() == hidden.len() {
            hidden.clear();
        }
        // This one asks a public service, so it waits for somebody to turn it on.
        let asks = Page::Leaderboard;
        if !saved.contains(&asks) && !hidden.contains(&asks) {
            hidden.push(asks);
        }
        self.hidden = hidden;
        self.order = order;
        self
    }

    fn shown(&self) -> impl Iterator<Item = Page> + '_ {
        self.order
            .iter()
            .copied()
            .filter(|view| !self.hidden.contains(view))
    }

    fn apply(&mut self, edit: Edit) {
        match edit {
            Edit::Show(view, true) => self.hidden.retain(|&page| page != view),
            Edit::Show(view, false) => {
                if !self.hidden.contains(&view) && self.shown().count() > 1 {
                    self.hidden.push(view);
                }
            }
            Edit::Move(view, target) => {
                let mut shown: Vec<_> = self.shown().collect();
                let Some(from) = shown.iter().position(|&page| page == view) else {
                    return;
                };
                if target < shown.len() && from != target {
                    shown.remove(from);
                    shown.insert(target, view);
                    // Keep hidden views in their slots when the shown views move.
                    let mut shown = shown.into_iter();
                    for page in &mut self.order {
                        if !self.hidden.contains(page) {
                            *page = shown.next().expect("one entry per shown view");
                        }
                    }
                }
            }
            Edit::Reset => self.order = default_order().collect(),
        }
    }
}

enum Edit {
    Show(Page, bool),
    Move(Page, usize),
    Reset,
}

pub(super) struct Settings {
    path: PathBuf,
    saved: Layout,
    selected: Page,
    error: Option<&'static str>,
    unreadable: bool,
    /// Whether a provider of the Limits page is on.
    limits: bool,
}

/// The file for these views of Token Monitor's Electron app, and how many it shows. The views
/// that only this app has follow.
pub(super) fn imported(order: Vec<Page>, hidden: Vec<Page>) -> (serde_json::Value, usize) {
    let layout = Layout { order, hidden }.normalize();
    (serde_json::json!(layout), layout.shown().count())
}

fn load(path: &Path) -> io::Result<Layout> {
    profile_json::read_limited(path, 4096).map(Layout::normalize)
}

impl Settings {
    /// `new_profile` says that no version has used the profile yet.
    pub(super) fn open(root: &Path, new_profile: bool) -> Self {
        let path = root.join("workspace-views.json");
        let mut unreadable = false;
        let (saved, error) = match load(&path) {
            Ok(layout) => (layout, None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if new_profile {
                    let layout = Layout::new_profile();
                    // The next start finds a used profile, so it needs the file.
                    let saved = profile_json::write(&path, &layout);
                    let failed = saved.err().map(|_| "Could not save the view preferences.");
                    (layout, failed)
                } else {
                    (Layout::earlier(), None)
                }
            }
            Err(_) => {
                unreadable = true;
                let error = Some("Could not read the saved view preferences.");
                (Layout::earlier(), error)
            }
        };
        let saved = saved.normalize();
        let selected = saved.shown().next().unwrap_or(Page::Usage);
        Self {
            path,
            saved,
            selected,
            error,
            unreadable,
            limits: true,
        }
    }

    /// Without a provider the Limits page leaves the menu. Its place there is kept.
    pub(super) fn offer_limits(&mut self, offered: bool) {
        self.limits = offered;
    }

    pub(super) fn offered(&self) -> impl Iterator<Item = Page> + '_ {
        let shown = self.saved.shown();
        shown.filter(|page| self.limits || *page != Page::Limits)
    }

    /// Whether this view is in the menu.
    pub(super) fn shows(&self, page: Page) -> bool {
        self.offered().any(|shown| shown == page)
    }

    pub(super) fn visible(&self) -> impl Iterator<Item = (Page, Text)> + '_ {
        self.offered().map(|view| (view, label(view)))
    }

    pub(super) fn first(&self) -> Page {
        self.offered().next().unwrap_or(Page::Usage)
    }

    pub(super) fn return_view(&self, view: Page) -> Page {
        self.offered()
            .find(|&page| page == view)
            .unwrap_or_else(|| self.first())
    }

    fn save(&mut self, edit: Edit) {
        let mut layout = self.saved.clone();
        layout.apply(edit);
        if layout != self.saved {
            match profile_json::save(&self.path, &layout, &mut self.unreadable, load) {
                Ok(saved) => {
                    let (loaded, message) = saved.outcome();
                    self.saved = loaded.unwrap_or(layout);
                    self.error = message;
                }
                Err(_) => self.error = Some("Could not save the view preferences."),
            }
        }
    }

    pub(super) fn summary(&self, language: Language) -> String {
        let shown = self.saved.shown().count();
        let gaps: [(&str, &dyn Display); 2] = [("visible", &shown), ("total", &VIEWS.len())];
        language.fill("{visible}/{total} views", &gaps)
    }

    /// Chooses the view whose settings show beside the list.
    pub(super) fn select(&mut self, view: Page) {
        self.selected = view;
    }

    /// The view list with the selected view's settings. `extra` adds the settings that
    /// another part of the app owns.
    pub(super) fn ui(
        &mut self,
        ui: &mut Ui,
        models: &mut model_settings::Settings,
        extra: impl FnOnce(&mut Ui, Page),
    ) {
        let shown: Vec<_> = self.saved.shown().collect();
        let columns = ui.available_width() >= 400.0;
        let layout = if columns {
            egui::Layout::left_to_right(egui::Align::TOP)
        } else {
            egui::Layout::top_down(egui::Align::Min)
        };
        let edit = ui
            .with_layout(layout, |ui| {
                let list = |ui: &mut Ui| {
                    if columns {
                        ui.set_width(112.0);
                    }
                    self.list(ui, &shown)
                };
                let moved = ui.vertical(list).inner;
                let inspector =
                    |ui: &mut Ui| rows::panel(ui, |ui| self.inspector(ui, &shown, models, extra));
                let control = ui.vertical(inspector).inner;
                moved.or(control)
            })
            .inner;
        if let Some(edit) = edit {
            self.save(edit);
            ui.ctx().request_repaint();
        }
        if let Some(error) = self.error {
            rows::note(ui, error);
        }
    }

    fn list(&mut self, ui: &mut Ui, shown: &[Page]) -> Option<Edit> {
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut edit = None;
        for (index, &view) in shown.iter().enumerate() {
            let id = ui.make_persistent_id(("shown-view", view));
            ui.scope_builder(egui::UiBuilder::new().scope_id(id), |ui| {
                let row = self.view_button(ui, view);
                row.dnd_set_drag_payload(view);
                let place = row.rect.with_min_x(row.rect.right() - 22.0);
                let name = desktop_locale::text(ui, label(view));
                let name = fill(ui, "Reorder {name}", &[("name", &name)]);
                let handle = super::ordered_rows::quiet_grip(ui, row.rect, place, &name)
                    .on_hover_text(phrase(ui, "Drag or use the arrow keys to reorder"));
                handle.dnd_set_drag_payload(view);
                if let Some(target) = super::ordered_rows::keys(ui, &handle, index, shown.len() - 1)
                {
                    self.selected = view;
                    edit = Some(Edit::Move(view, target));
                }
                if let Some((dragged, target)) =
                    super::ordered_rows::drop(ui, &row, view, index, shown)
                {
                    edit = Some(Edit::Move(dragged, target));
                }
            });
        }
        if !self.saved.hidden.is_empty() {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_space(2.0);
                rows::note(ui, "Not shown");
                let (_, rest) = ui.allocate_space(egui::vec2(ui.available_width(), 1.0));
                let line = egui::Stroke::new(1.0, Look::of(ui).line(0.14));
                ui.painter().hline(rest.x_range(), rest.center().y, line);
            });
            for view in self.saved.hidden.clone() {
                ui.push_id(view, |ui| {
                    let row = self.view_button(ui, view).rect;
                    let line = egui::Stroke::new(1.0, Look::of(ui).line(0.16));
                    ui.painter()
                        .rect_stroke(row, 7, line, egui::StrokeKind::Inside);
                    let name = desktop_locale::text(ui, label(view));
                    let name = fill(ui, "Show {name}", &[("name", &name)]);
                    let place = row
                        .with_min_x(row.right() - 24.0)
                        .shrink2(egui::vec2(0.0, 3.0));
                    let place = egui::UiBuilder::new().max_rect(place);
                    let add = |ui: &mut Ui| rows::named_icon_button(ui, icons::PLUS, &name);
                    if ui.scope_builder(place, add).inner.clicked() {
                        edit = Some(Edit::Show(view, true));
                    }
                });
            }
        }
        ui.horizontal(|ui| {
            let width = ui.available_width() - 26.0;
            // A long text takes a second line, so that the list keeps its width.
            ui.vertical(|ui| {
                ui.set_max_width(width);
                rows::note(ui, "Drag to reorder");
            });
            let changed = !self.saved.order.iter().copied().eq(default_order());
            let reset = |ui: &mut Ui| rows::icon_button(ui, icons::RESET, "Reset order");
            if ui.add_enabled_ui(changed, reset).inner.clicked() {
                edit = Some(Edit::Reset);
            }
        });
        edit
    }

    fn view_button(&mut self, ui: &mut Ui, view: Page) -> egui::Response {
        let name = desktop_locale::text(ui, label(view));
        let selected = self.selected == view;
        let size = egui::vec2(ui.available_width(), 28.0);
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, name)
        });
        if response.clicked() {
            self.selected = view;
        }
        let look = Look::of(ui);
        let painter = ui.painter();
        if selected || response.hovered() || response.has_focus() {
            let strength = if selected { 0.12 } else { 0.06 };
            painter.rect_filled(rect, 7, look.overlay(strength));
        }
        if response.has_focus() {
            let line = egui::Stroke::new(1.5, look.accent);
            painter.rect_stroke(rect, 7, line, egui::StrokeKind::Inside);
        }
        let color = if selected { look.text } else { look.muted };
        let center = rect.left_center() + egui::vec2(13.0, 0.0);
        let icon_rect = egui::Rect::from_center_size(center, egui::vec2(13.0, 13.0));
        paint(painter, icon(view), icon_rect, color);
        let text = egui::WidgetText::from(name).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            rect.width() - 30.0,
            egui::TextStyle::Body,
        );
        let place = egui::pos2(rect.left() + 26.0, rect.center().y - text.size().y / 2.0);
        ui.painter()
            .galley_with_override_text_color(place, text, color);
        response
    }

    fn inspector(
        &self,
        ui: &mut Ui,
        shown: &[Page],
        models: &mut model_settings::Settings,
        extra: impl FnOnce(&mut Ui, Page),
    ) -> Option<Edit> {
        let view = self.selected;
        let mut visible = shown.contains(&view);
        let title = desktop_locale::text(ui, label(view));
        let changed = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 9.0;
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
                let look = Look::of(ui);
                ui.painter().rect_filled(rect, 8, look.overlay(0.12));
                paint(ui.painter(), icon(view), rect.shrink(6.0), look.text);
                ui.label(bold(ui, title).size(scaled(ui, 12.5)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let enabled = !visible || shown.len() > 1;
                    ui.add_enabled_ui(enabled, |ui| {
                        rows::switch(ui, "Show in switcher", &mut visible)
                    })
                    .inner
                })
                .inner
            })
            .inner;
        if changed {
            return Some(Edit::Show(view, visible));
        }
        if visible && shown.len() == 1 {
            rows::note(ui, "Keep one view in the switcher.");
        }
        if view == Page::Models {
            models.ranking_ui(ui);
        }
        if matches!(
            view,
            Page::Usage | Page::Sessions | Page::Leaderboard | Page::ProviderStatus
        ) {
            extra(ui, view);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_hidden_slots_through_reorder_and_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(dir.path(), true);
        settings.save(Edit::Show(Page::Tools, false));
        settings.save(Edit::Move(Page::Models, 0));
        assert_eq!(settings.saved.order[2], Page::Tools);
        let mut reopened = Settings::open(dir.path(), true);
        assert_eq!(
            reopened.saved.order[..6],
            [
                Page::Models,
                Page::Usage,
                Page::Tools,
                Page::Limits,
                Page::Projects,
                Page::Sessions,
            ]
        );
        assert_eq!(
            reopened.visible().next().map(|(view, _)| view),
            Some(Page::Models)
        );
        assert_eq!(reopened.return_view(Page::Tools), Page::Models);
        reopened.save(Edit::Show(Page::Tools, true));
        assert_eq!(reopened.saved.shown().nth(2), Some(Page::Tools));
    }

    #[test]
    fn a_view_moves_from_anywhere_in_its_row_and_a_press_alone_selects_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(dir.path(), true);
        let row = |index: f32| egui::pos2(40.0, index * 30.0 + 14.0);
        let drag = |settings: &mut Settings, from: f32, to: egui::Pos2| {
            super::super::ordered_rows::dragged(row(from), to, |ui| {
                let shown: Vec<_> = settings.saved.shown().collect();
                if let Some(edit) = settings.list(ui, &shown) {
                    settings.save(edit);
                }
            });
        };
        assert_eq!(
            settings.saved.order[1..4],
            [Page::Limits, Page::Tools, Page::Models]
        );
        drag(&mut settings, 3.0, row(1.0) - egui::vec2(0.0, 8.0));
        assert_eq!(
            settings.saved.order[1..4],
            [Page::Models, Page::Limits, Page::Tools]
        );
        drag(&mut settings, 2.0, row(2.0));
        assert_eq!(
            settings.saved.order[1..4],
            [Page::Models, Page::Limits, Page::Tools]
        );
        assert_eq!(settings.selected, Page::Limits);
    }

    #[test]
    fn only_a_new_profile_starts_with_the_default_views() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::open(dir.path(), true);
        assert!(settings.saved.order.iter().copied().eq(default_order()));
        assert_eq!(
            settings.saved.hidden,
            [Page::Leaderboard, Page::ProviderStatus]
        );
        // The next start keeps them, although the profile is no longer new.
        let reopened = Settings::open(dir.path(), false);
        assert_eq!(reopened.saved, settings.saved);

        // An earlier version left the file out until the views were changed.
        std::fs::remove_file(&settings.path).unwrap();
        let earlier = Settings::open(dir.path(), false);
        assert!(!settings.path.exists());
        // A view that asks a public service waits for somebody to turn it on.
        assert_eq!(earlier.saved.hidden, [Page::Leaderboard]);
        let order = [
            Page::Usage,
            Page::Tools,
            Page::Models,
            Page::Dashboard,
            Page::Projects,
            Page::Sessions,
            Page::Limits,
            Page::Devices,
            Page::Trends,
            Page::Subscriptions,
            Page::Leaderboard,
            Page::ProviderStatus,
            Page::Plugins,
            Page::TopUps,
        ];
        assert_eq!(earlier.saved.order, order);

        // A saved layout keeps its own order, and only its own hidden views stay hidden.
        let saved = r#"{"order":["home","tools","models"],"hidden":["tools"]}"#;
        std::fs::write(&settings.path, saved).unwrap();
        let settings = Settings::open(dir.path(), true);
        assert_eq!(
            settings.saved.order[..3],
            [Page::Usage, Page::Tools, Page::Models]
        );
        assert_eq!(settings.saved.hidden, [Page::Tools, Page::Leaderboard]);
        assert_eq!(settings.saved.order.len(), VIEWS.len());
        // Turned on, it stays on.
        let mut settings = settings;
        settings.save(Edit::Show(Page::Leaderboard, true));
        let settings = Settings::open(dir.path(), false);
        assert_eq!(settings.saved.hidden, [Page::Tools]);
    }

    #[test]
    fn limits_leave_the_menu_while_no_provider_is_on() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("workspace-views.json");
        std::fs::write(&path, r#"{"order":["limits","sessions"]}"#).unwrap();
        let mut settings = Settings::open(folder.path(), false);
        let limits = |settings: &Settings| {
            let mut pages = settings.visible().map(|(page, _)| page);
            pages.any(|page| page == Page::Limits)
        };
        assert!(limits(&settings) && settings.first() == Page::Limits);
        settings.offer_limits(false);
        assert!(!limits(&settings) && settings.first() == Page::Sessions);
        assert_eq!(settings.return_view(Page::Limits), Page::Sessions);
        settings.offer_limits(true);
        assert_eq!(settings.first(), Page::Limits);
    }

    #[test]
    fn normalizes_unknown_pages_and_guards_the_last_visible_view() {
        let mut layout: Layout = serde_json::from_str(
            r#"{"order":["sessions","unknown","sessions"],"hidden":["unknown","projects","projects"]}"#,
        )
        .unwrap();
        layout = layout.normalize();
        assert_eq!(layout.order.len(), VIEWS.len());
        assert_eq!(layout.order[0], Page::Sessions);
        assert_eq!(layout.hidden, [Page::Projects, Page::Leaderboard]);
        for view in default_order().filter(|&view| view != Page::Sessions) {
            layout.apply(Edit::Show(view, false));
        }
        layout.apply(Edit::Show(Page::Sessions, false));
        assert_eq!(layout.shown().collect::<Vec<_>>(), [Page::Sessions]);
        layout.apply(Edit::Reset);
        assert!(layout.order.iter().copied().eq(default_order()));
        assert_eq!(layout.shown().collect::<Vec<_>>(), [Page::Sessions]);
    }

    #[test]
    fn the_three_earlier_limits_views_become_one() {
        let read = |text: &str| serde_json::from_str::<Layout>(text).unwrap().normalize();
        let one = read(r#"{"order":["toolLimits","home","codexLimits"],"hidden":["codexLimits"]}"#);
        assert_eq!(one.order[..2], [Page::Limits, Page::Usage]);
        assert_eq!(one.hidden, [Page::Leaderboard]);
        let all = r#"["codexLimits","claudeLimits","toolLimits"]"#;
        let none = read(&format!(r#"{{"order":{all},"hidden":{all}}}"#));
        assert_eq!(none.hidden, [Page::Limits, Page::Leaderboard]);
        // The new name is saved, and one is enough to hide it.
        let text = serde_json::to_string(&none).unwrap();
        assert!(text.contains(r#""limits""#) && !text.contains("codexLimits"));
        assert_eq!(read(&text).hidden, none.hidden);
    }

    #[test]
    fn a_change_keeps_a_file_that_could_not_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace-views.json");
        std::fs::write(&path, b"{} damaged").unwrap();
        let mut settings = Settings::open(dir.path(), false);
        assert!(settings.error.is_some());
        settings.save(Edit::Show(Page::Tools, false));
        let kept = dir.path().join("workspace-views.unreadable-1.json");
        assert_eq!(std::fs::read(kept).unwrap(), b"{} damaged");
        assert_eq!(load(&path).unwrap(), settings.saved);
        assert!(!settings.saved.shown().any(|view| view == Page::Tools));

        // A file that opens again wins over the change.
        settings.unreadable = true;
        settings.save(Edit::Show(Page::Models, false));
        assert_eq!(load(&path).unwrap(), settings.saved);
        assert!(settings.saved.shown().any(|view| view == Page::Models));
    }

    #[test]
    fn a_failed_write_keeps_the_active_menu() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(dir.path(), false);
        std::fs::create_dir(&settings.path).unwrap();

        settings.save(Edit::Show(Page::Usage, false));

        assert_eq!(settings.first(), Page::Usage);
        assert_eq!(settings.visible().count(), VIEWS.len() - 1);
        assert!(settings.error.is_some());
    }

    #[test]
    fn hidden_models_inspector_updates_the_existing_ranking_preference() {
        use egui::accesskit::{Action, ActionRequest, TreeId};

        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(dir.path(), true);
        settings.selected = Page::Models;
        settings.save(Edit::Show(Page::Models, false));
        let mut models = model_settings::Settings::open(dir.path(), dir.path());

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut frame = |events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 760.0),
                    )),
                    ..Default::default()
                },
                |ui| settings.ui(ui, &mut models, |_, _| {}),
            );
            output.textures_delta.clear();
            output
        };

        let tree = frame(Vec::new()).platform_output.accesskit_update.unwrap();
        let cost = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Cost"))
            .unwrap()
            .0;
        frame(vec![egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: cost,
            data: None,
        })]);
        assert!(models.ranks_by_cost());
        assert!(model_settings::Settings::open(dir.path(), dir.path()).ranks_by_cost());
        models.set_ranking(false);
        assert!(!models.ranks_by_cost());
        assert!(!model_settings::Settings::open(dir.path(), dir.path()).ranks_by_cost());
    }

    #[test]
    fn keyboard_reorder_keeps_focus_across_consecutive_moves() {
        use egui::accesskit::{Action, ActionRequest, TreeId};

        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(dir.path(), true);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut models = model_settings::Settings::open(dir.path(), dir.path());
        let mut frame = |settings: &mut Settings, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 640.0),
                    )),
                    ..Default::default()
                },
                |ui| settings.ui(ui, &mut models, |_, _| {}),
            );
            output.textures_delta.clear();
            output
        };
        let output = frame(&mut settings, Vec::new());
        let tree = output.platform_output.accesskit_update.unwrap();
        let handle = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Reorder Tools"))
            .unwrap()
            .0;
        frame(
            &mut settings,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: handle,
                data: None,
            })],
        );
        frame(&mut settings, Vec::new());
        let original_focus = ctx.memory(|memory| memory.focused()).unwrap();

        for expected in [3, 4] {
            frame(
                &mut settings,
                vec![egui::Event::Key {
                    key: egui::Key::ArrowDown,
                    physical_key: Some(egui::Key::ArrowDown),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            frame(&mut settings, Vec::new());
            assert_eq!(settings.saved.order[expected], Page::Tools);
            assert_eq!(ctx.memory(|memory| memory.focused()), Some(original_focus));
        }
    }
}
