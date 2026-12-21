use super::{Page, model_settings};
use crate::desktop_locale::{self, Text};
use crate::profile_json;
use eframe::egui::{self, Key, Modifiers, Ui};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

const MENU: [(Page, Text); 13] = [
    (Page::Usage, Text::Home),
    (Page::Tools, Text::Tools),
    (Page::Models, Text::Models),
    (Page::Dashboard, Text::Dashboard),
    (Page::Projects, Text::Projects),
    (Page::Sessions, Text::Sessions),
    (Page::CodexLimits, Text::CodexLimits),
    (Page::ClaudeLimits, Text::ClaudeLimits),
    (Page::ToolLimits, Text::ToolQuotas),
    (Page::ProviderStatus, Text::Status),
    (Page::Plugins, Text::Plugins),
    (Page::Subscriptions, Text::Subscriptions),
    (Page::TopUps, Text::TopUps),
];

fn label(page: Page) -> Text {
    MENU.iter()
        .find_map(|&(view, label)| (view == page).then_some(label))
        .unwrap_or(Text::Settings)
}

fn default_order() -> impl Iterator<Item = Page> {
    MENU.into_iter().map(|(view, _)| view)
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct Layout {
    order: Vec<Page>,
    hidden: Vec<Page>,
}

impl Layout {
    fn normalize(mut self) -> Self {
        let mut order = Vec::with_capacity(MENU.len());
        for view in self.order.into_iter().chain(default_order()) {
            if view != Page::Settings && !order.contains(&view) {
                order.push(view);
            }
        }
        let mut hidden = Vec::new();
        for view in self.hidden {
            if order.contains(&view) && !hidden.contains(&view) {
                hidden.push(view);
            }
        }
        if order.len() == hidden.len() {
            hidden.clear();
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
}

impl Settings {
    pub(super) fn open(root: &Path) -> Self {
        let path = root.join("workspace-views.json");
        let (saved, error) = match profile_json::read_limited::<Layout>(&path, 4096) {
            Ok(layout) => (layout, None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Layout::default(), None),
            Err(_) => (
                Layout::default(),
                Some("Could not read the saved view preferences."),
            ),
        };
        let saved = saved.normalize();
        let selected = saved.shown().next().unwrap_or(Page::Usage);
        Self {
            path,
            saved,
            selected,
            error,
        }
    }

    pub(super) fn visible(&self) -> impl Iterator<Item = (Page, Text)> + '_ {
        self.saved.shown().map(|view| (view, label(view)))
    }

    pub(super) fn first(&self) -> Page {
        self.saved.shown().next().unwrap_or(Page::Usage)
    }

    pub(super) fn return_view(&self, view: Page) -> Page {
        self.saved
            .shown()
            .find(|&page| page == view)
            .unwrap_or_else(|| self.first())
    }

    fn save(&mut self, edit: Edit) {
        let mut layout = self.saved.clone();
        layout.apply(edit);
        if layout != self.saved {
            if profile_json::write(&self.path, &layout).is_ok() {
                self.saved = layout;
                self.error = None;
            } else {
                self.error = Some("Could not save the view preferences.");
            }
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, models: &mut model_settings::Settings) {
        ui.heading("View switcher");
        let shown: Vec<_> = self.saved.shown().collect();
        let layout = if ui.available_width() >= 460.0 {
            egui::Layout::left_to_right(egui::Align::TOP)
        } else {
            egui::Layout::top_down(egui::Align::Min)
        };
        let edit = ui
            .with_layout(layout, |ui| {
                let moved = ui.vertical(|ui| self.list(ui, &shown)).inner;
                let control = ui.vertical(|ui| self.inspector(ui, &shown, models)).inner;
                moved.or(control)
            })
            .inner;
        if let Some(edit) = edit {
            self.save(edit);
            ui.ctx().request_repaint();
        }
        if let Some(error) = self.error {
            ui.label(error);
        }
    }

    fn list(&mut self, ui: &mut Ui, shown: &[Page]) -> Option<Edit> {
        ui.set_min_width(180.0);
        ui.label("Shown");
        let mut moved = None;
        for (index, &view) in shown.iter().enumerate() {
            let row_id = ui.make_persistent_id(("shown-view", view));
            let row = ui
                .scope_builder(egui::UiBuilder::new().scope_id(row_id), |ui| {
                    ui.horizontal(|ui| {
                        let name = desktop_locale::text(ui, label(view));
                        let handle = super::ordered_rows::grip(ui, &format!("Reorder {name}"))
                            .on_hover_text("Drag or use the arrow keys to reorder");
                        handle.dnd_set_drag_payload(view);
                        if handle.clicked() {
                            handle.request_focus();
                        }
                        if handle.has_focus() {
                            ui.memory_mut(|memory| {
                                memory.set_focus_lock_filter(
                                    handle.id,
                                    egui::EventFilter {
                                        vertical_arrows: true,
                                        ..Default::default()
                                    },
                                );
                            });
                            let last = shown.len() - 1;
                            let target = ui.input_mut(|input| {
                                [
                                    (Key::ArrowUp, index.saturating_sub(1)),
                                    (Key::ArrowDown, (index + 1).min(last)),
                                    (Key::Home, 0),
                                    (Key::End, last),
                                ]
                                .into_iter()
                                .find_map(|(key, target)| {
                                    input.consume_key(Modifiers::NONE, key).then_some(target)
                                })
                            });
                            if let Some(target) = target {
                                ui.memory_mut(|memory| {
                                    memory.move_focus(egui::FocusDirection::None)
                                });
                                self.selected = view;
                                moved = Some(Edit::Move(view, target));
                            }
                        }
                        ui.selectable_value(&mut self.selected, view, name);
                    })
                })
                .inner
                .response;
            if let Some(dragged) = row.dnd_hover_payload::<Page>()
                && *dragged != view
                && let Some(source) = shown.iter().position(|page| page == dragged.as_ref())
                && let Some(pointer) = ui.input(|input| input.pointer.interact_pos())
            {
                let after = pointer.y >= row.rect.center().y;
                let edge = if after {
                    row.rect.bottom()
                } else {
                    row.rect.top()
                };
                ui.painter()
                    .hline(row.rect.x_range(), edge, ui.visuals().selection.stroke);
                let boundary = index + usize::from(after);
                if row.dnd_release_payload::<Page>().is_some() {
                    moved = Some(Edit::Move(
                        *dragged,
                        boundary - usize::from(source < boundary),
                    ));
                }
            }
        }
        if !self.saved.hidden.is_empty() {
            ui.label("Hidden");
            for &view in &self.saved.order {
                if self.saved.hidden.contains(&view) {
                    let name = desktop_locale::text(ui, label(view));
                    ui.push_id(view, |ui| {
                        ui.selectable_value(&mut self.selected, view, name)
                    });
                }
            }
        }
        moved
    }

    fn inspector(
        &self,
        ui: &mut Ui,
        shown: &[Page],
        models: &mut model_settings::Settings,
    ) -> Option<Edit> {
        let view = self.selected;
        let mut visible = shown.contains(&view);
        ui.label(egui::RichText::new(desktop_locale::text(ui, label(view))).strong());
        if ui
            .add_enabled(
                !visible || shown.len() > 1,
                egui::Checkbox::new(&mut visible, "Show in switcher"),
            )
            .changed()
        {
            return Some(Edit::Show(view, visible));
        }
        if visible && shown.len() == 1 {
            ui.small("Keep one view in the switcher.");
        }
        if view == Page::Models {
            ui.separator();
            models.ranking_ui(ui);
            ui.separator();
        }
        ui.add_enabled(
            !self.saved.order.iter().copied().eq(default_order()),
            egui::Button::new("Reset order"),
        )
        .clicked()
        .then_some(Edit::Reset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_hidden_slots_through_reorder_and_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(dir.path());
        settings.save(Edit::Show(Page::Tools, false));
        settings.save(Edit::Move(Page::Models, 0));
        let mut reopened = Settings::open(dir.path());
        assert_eq!(
            reopened.saved.order[..3],
            [Page::Models, Page::Tools, Page::Usage]
        );
        assert_eq!(
            reopened.visible().next().map(|(view, _)| view),
            Some(Page::Models)
        );
        assert_eq!(reopened.return_view(Page::Tools), Page::Models);
        reopened.save(Edit::Show(Page::Tools, true));
        assert_eq!(
            reopened.saved.shown().take(3).collect::<Vec<_>>(),
            [Page::Models, Page::Tools, Page::Usage]
        );
    }

    #[test]
    fn normalizes_unknown_pages_and_guards_the_last_visible_view() {
        let mut layout: Layout = serde_json::from_str(
            r#"{"order":["sessions","unknown","sessions"],"hidden":["unknown","projects","projects"]}"#,
        )
        .unwrap();
        layout = layout.normalize();
        assert_eq!(layout.order.len(), MENU.len());
        assert_eq!(layout.order[0], Page::Sessions);
        assert_eq!(layout.hidden, [Page::Projects]);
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
    fn a_failed_write_keeps_the_active_menu() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(dir.path());
        std::fs::create_dir(&settings.path).unwrap();

        settings.save(Edit::Show(Page::Usage, false));

        assert_eq!(settings.first(), Page::Usage);
        assert_eq!(settings.visible().count(), MENU.len());
        assert!(settings.error.is_some());
    }

    #[test]
    fn hidden_models_inspector_updates_the_existing_ranking_preference() {
        use egui::accesskit::{Action, ActionRequest, TreeId};

        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(dir.path());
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
                |ui| settings.ui(ui, &mut models),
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
        models.toggle_ranking();
        assert!(!models.ranks_by_cost());
        assert!(!model_settings::Settings::open(dir.path(), dir.path()).ranks_by_cost());
    }

    #[test]
    fn keyboard_reorder_keeps_focus_across_consecutive_moves() {
        use egui::accesskit::{Action, ActionRequest, TreeId};

        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(dir.path());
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
                |ui| settings.ui(ui, &mut models),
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

        for expected in [2, 3] {
            frame(
                &mut settings,
                vec![egui::Event::Key {
                    key: Key::ArrowDown,
                    physical_key: Some(Key::ArrowDown),
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
            );
            frame(&mut settings, Vec::new());
            assert_eq!(settings.saved.order[expected], Page::Tools);
            assert_eq!(ctx.memory(|memory| memory.focused()), Some(original_focus));
        }
    }
}
