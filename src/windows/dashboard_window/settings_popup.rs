use super::{
    Action, Background, BenchmarkEvent, Palette, Provider, Text, WindowContent, dashboard_dates,
    dashboard_display_mode, dashboard_flow, dashboard_ribbon, desktop_locale, emit_benchmark,
};
use eframe::egui::{self, Align, ComboBox, Layout, Popup, Response, ScrollArea, Sense, Ui};
use serde::Serialize;

const OUTER_WIDTH: f32 = 320.0;
const INSET: i8 = 14;
const FRAME_WIDTH: f32 = 2.0 * (INSET as f32 + 1.0);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::windows) enum Page {
    #[default]
    Main,
    ProviderOrder,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Focus {
    FollowMain,
    OrderLink,
    Back,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct View {
    open: bool,
    page: Page,
    focus: Option<Focus>,
    reported_layout: Option<LayoutEvidence>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(in crate::windows) struct LayoutEvidence {
    page: Page,
    viewport: [f32; 2],
    pixels_per_point: f32,
    anchor: [f32; 4],
    popup: [f32; 4],
}

impl View {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn new(page: Page) -> Self {
        Self {
            open: true,
            page,
            focus: Some(match page {
                Page::Main => Focus::FollowMain,
                Page::ProviderOrder => Focus::Back,
            }),
            ..Self::default()
        }
    }
}

impl WindowContent {
    pub(super) fn draw_settings(
        &mut self,
        ui: &mut Ui,
        send: impl Fn(Action),
        benchmark: bool,
    ) -> egui::Rect {
        let language = desktop_locale::language(ui);
        let name = language.text(Text::DashboardSettingsTitle);
        let trigger = settings_trigger(ui, name);
        if trigger.clicked() {
            if self.settings_popup.open {
                self.close_settings(ui, &trigger);
                return trigger.rect;
            }
            self.settings_popup = View::new(Page::Main);
        }
        if !self.settings_popup.open {
            return trigger.rect;
        }
        // ComboBox keeps its own popup in egui memory. The outer dialog stays open
        // while a dropdown receives the pointer or Escape.
        let nested_open = Popup::is_any_open(ui.ctx());
        let escape = ui.input(|input| input.key_pressed(egui::Key::Escape));
        if escape && !nested_open {
            self.close_settings(ui, &trigger);
            return trigger.rect;
        }
        let viewport = ui.ctx().viewport_rect();
        let width = OUTER_WIDTH.min(viewport.width() - 16.0).max(FRAME_WIDTH);
        let height_limit = (viewport.height() - 60.0 - FRAME_WIDTH).max(1.0);
        let palette = Palette::workspace(ui);
        let frame = egui::Frame::new()
            .fill(palette.card)
            .stroke(egui::Stroke::new(
                1.0,
                palette.secondary.gamma_multiply(0.30),
            ))
            .corner_radius(10)
            .inner_margin(INSET);
        let was_just_opened = trigger.clicked();
        let current_page = self.settings_popup.page;
        let shown = Popup::from_response(&trigger)
            .open(true)
            .align(egui::RectAlign::BOTTOM_END)
            .gap(8.0)
            .width(width)
            .frame(frame)
            .accessible_name(name)
            .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
            .show(|ui| {
                ui.set_width(width - FRAME_WIDTH);
                ui.set_max_height(height_limit);
                let mut scroll = ScrollArea::vertical()
                    .id_salt(("dashboard-settings", self.settings_popup.page as u8))
                    .max_height(height_limit)
                    .auto_shrink([false, true]);
                if self.settings_popup.focus.is_some() {
                    scroll = scroll.vertical_scroll_offset(0.0);
                }
                scroll
                    .show(ui, |ui| match self.settings_popup.page {
                        Page::Main => self.settings_home(ui, &send),
                        Page::ProviderOrder => {
                            self.settings_order(ui, &send);
                            false
                        }
                    })
                    .inner
            });
        if benchmark && let Some(popup) = &shown {
            let bounds = |rect: egui::Rect| [rect.left(), rect.top(), rect.width(), rect.height()];
            let layout = LayoutEvidence {
                page: current_page,
                viewport: [viewport.width(), viewport.height()],
                pixels_per_point: ui.ctx().pixels_per_point(),
                anchor: bounds(trigger.rect),
                popup: bounds(popup.response.rect),
            };
            if self.settings_popup.reported_layout != Some(layout) {
                self.settings_popup.reported_layout = Some(layout);
                emit_benchmark(BenchmarkEvent::DashboardSettingsLayout { layout });
            }
        }
        if shown.is_some_and(|popup| {
            popup.inner
                || (!nested_open
                    && !was_just_opened
                    && !Popup::is_any_open(ui.ctx())
                    && popup.response.clicked_elsewhere())
        }) {
            self.close_settings(ui, &trigger);
        }
        trigger.rect
    }

    fn close_settings(&mut self, ui: &Ui, trigger: &Response) {
        self.settings_popup = View::default();
        Popup::close_all(ui.ctx());
        trigger.request_focus();
    }

    fn settings_home(&mut self, ui: &mut Ui, send: &impl Fn(Action)) -> bool {
        let language = desktop_locale::language(ui);
        ui.label(
            egui::RichText::new(language.text(Text::DashboardSettingsTitle))
                .strong()
                .size(14.0),
        );
        ui.add_space(6.0);
        group_heading(ui, Text::DashboardRangeButtons);
        let dates = self.preferences.date_buttons;
        let mut follow = dates.follow_main;
        let follow_button = checkbox_row(ui, Text::DashboardFollowMain, &mut follow);
        if follow_button.changed() {
            send(Action::DashboardFollowMain(follow));
        }
        let focus = self.settings_popup.focus.take();
        if focus == Some(Focus::FollowMain) {
            follow_button.request_focus();
            follow_button.scroll_to_me(None);
        }
        ui.horizontal_wrapped(|ui| {
            for (index, &range) in dashboard_dates::ORDER.iter().enumerate() {
                if ui
                    .add_enabled(
                        dates.can_toggle(index),
                        egui::Button::selectable(
                            self.range_buttons.contains(&range),
                            dashboard_dates::label(range, language),
                        ),
                    )
                    .clicked()
                {
                    send(Action::DashboardToggleRange(range));
                }
            }
        });
        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);
        group_heading(ui, Text::Overview);
        let mut velocity = self.preferences.show_velocity;
        if checkbox_row(ui, Text::DashboardLiveVelocity, &mut velocity).changed() {
            send(Action::DashboardVelocity(velocity));
        }
        let mut limits = self.preferences.show_limits;
        if checkbox_row(ui, Text::Limits, &mut limits).changed() {
            send(Action::DashboardLimitsVisible(limits));
        }
        let mut highlight = self.preferences.highlight_low_limits;
        if checkbox_row(ui, Text::DashboardLimitsHighlight, &mut highlight).changed() {
            send(Action::DashboardLimitsHighlight(highlight));
        }
        let label = language.text(Text::DashboardLimitProviderOrder);
        let order = ui
            .add_sized(
                [ui.available_width(), 28.0],
                egui::Button::new(format!("{label}  ›")),
            )
            .accessible_name(label);
        if focus == Some(Focus::OrderLink) {
            order.request_focus();
            order.scroll_to_me(None);
        }
        if order.clicked() {
            self.settings_popup.page = Page::ProviderOrder;
            self.settings_popup.focus = Some(Focus::Back);
            ui.ctx().request_repaint();
        }
        let mut grouping = self.preferences.ribbon_grouping;
        select_row(
            ui,
            Text::RibbonGrouping,
            &mut grouping,
            [
                dashboard_ribbon::RibbonGrouping::Tools,
                dashboard_ribbon::RibbonGrouping::Tokens,
            ],
            dashboard_ribbon::RibbonGrouping::label,
        );
        if grouping != self.preferences.ribbon_grouping {
            send(Action::DashboardRibbon(grouping));
        }
        let mut animation = self.preferences.flow.animation;
        select_row(
            ui,
            Text::DashboardFlowAnimation,
            &mut animation,
            [
                dashboard_flow::Animation::Sync,
                dashboard_flow::Animation::Stagger,
            ],
            dashboard_flow::Animation::label,
        );
        if animation != self.preferences.flow.animation {
            send(Action::DashboardFlowAnimation(animation));
        }
        let mut details = self.preferences.flow.hover_details;
        if checkbox_row(ui, Text::DashboardFlowHoverDetails, &mut details).changed() {
            send(Action::DashboardFlowHover(details));
        }
        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);
        group_heading(ui, Text::Appearance);
        let mut mode = self.preferences.display_mode;
        select_row(
            ui,
            Text::DashboardDisplayMode,
            &mut mode,
            dashboard_display_mode::Mode::ALL,
            dashboard_display_mode::Mode::label,
        );
        if mode != self.preferences.display_mode {
            send(Action::DashboardDisplayMode(mode));
        }
        let backdrop_available = self
            .background
            .is_some_and(|current| current.system_backdrop_available);
        let mut background = self.preferences.background;
        select_row(
            ui,
            Text::DashboardBackground,
            &mut background,
            Background::ALL
                .into_iter()
                .filter(|choice| backdrop_available || !choice.needs_system_backdrop()),
            |choice| {
                if !backdrop_available && choice.needs_system_backdrop() {
                    Background::Acrylic.label()
                } else {
                    choice.label()
                }
            },
        );
        if background != self.preferences.background {
            send(Action::DashboardBackground(background));
        }
        ui.add_space(6.0);
        let open = ui.button(language.text(Text::OpenAppSettings)).clicked();
        if open {
            send(Action::Settings);
        }
        open
    }

    fn settings_order(&mut self, ui: &mut Ui, send: &impl Fn(Action)) {
        let language = desktop_locale::language(ui);
        let title = language.text(Text::DashboardSettingsTitle);
        let back = ui
            .add(egui::Button::new(format!("‹  {title}")).min_size(egui::vec2(0.0, 28.0)))
            .accessible_name(title);
        if self.settings_popup.focus.take() == Some(Focus::Back) {
            back.request_focus();
            back.scroll_to_me(None);
        }
        if back.clicked() {
            self.settings_popup.page = Page::Main;
            self.settings_popup.focus = Some(Focus::OrderLink);
            ui.ctx().request_repaint();
        }
        ui.label(
            egui::RichText::new(language.text(Text::DashboardLimitProviderOrder))
                .strong()
                .size(14.0),
        );
        let preferred = self.preferences.preferred_limit_provider;
        ui.horizontal(|ui| {
            ui.add_sized(
                [(ui.available_width() - 30.0).max(0.0), 24.0],
                egui::Label::new(language.text(Text::DashboardProviderOrderHint)).wrap(),
            );
            if ui
                .add_enabled(preferred.is_some(), egui::Button::new("↺"))
                .accessible_name(language.text(Text::DashboardLimitAutomaticOrder))
                .on_hover_text(language.text(Text::DashboardLimitAutomaticOrder))
                .clicked()
            {
                send(Action::DashboardLimitsOrder(None));
            }
        });
        let values = Provider::order(preferred);
        let mut drag = None;
        let mut rows = [egui::Rect::NOTHING; 2];
        for (index, provider) in values.into_iter().enumerate() {
            let row_id = ui.make_persistent_id(("dashboard-provider", provider));
            rows[index] = ui
                .scope_builder(egui::UiBuilder::new().scope_id(row_id), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(provider.label());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let description = language
                                .text(Text::DashboardProviderOrderMove)
                                .replace("{name}", provider.label());
                            let handle = provider_grip(ui, &description);
                            if handle.has_focus() {
                                ui.memory_mut(|memory| {
                                    memory.set_focus_lock_filter(
                                        handle.id,
                                        egui::EventFilter {
                                            vertical_arrows: true,
                                            ..Default::default()
                                        },
                                    )
                                });
                            }
                            let direction = if index == 0 {
                                egui::Key::ArrowDown
                            } else {
                                egui::Key::ArrowUp
                            };
                            let edge = if index == 0 {
                                egui::Key::End
                            } else {
                                egui::Key::Home
                            };
                            if handle.clicked()
                                || (handle.has_focus()
                                    && ui.input(|input| {
                                        input.key_pressed(direction) || input.key_pressed(edge)
                                    }))
                            {
                                send(Action::DashboardLimitsOrder(Some(values[1])));
                            }
                            if handle.drag_stopped() {
                                drag = ui
                                    .input(|input| input.pointer.latest_pos())
                                    .map(|point| (index, point.y));
                            }
                        });
                    })
                    .response
                    .rect
                })
                .inner;
            if index == 0 {
                ui.separator();
            }
        }
        if let Some((index, y)) = drag
            && drop_changes_order(index, y, rows)
        {
            send(Action::DashboardLimitsOrder(Some(values[1])));
        }
    }
}

fn settings_trigger(ui: &mut Ui, name: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), Sense::click());
    let visual = ui.style().interact(&response);
    let painter = ui.painter();
    if response.hovered() || response.has_focus() {
        painter.rect(
            rect,
            5,
            visual.bg_fill,
            visual.bg_stroke,
            egui::StrokeKind::Inside,
        );
    }
    let center = rect.center();
    let stroke = egui::Stroke::new(1.0, visual.fg_stroke.color);
    painter.circle_stroke(center, 4.6, stroke);
    painter.circle_stroke(center, 1.9, stroke);
    for step in 0..8 {
        let radius = egui::Vec2::angled(step as f32 * std::f32::consts::FRAC_PI_4);
        painter.line_segment([center + radius * 4.55, center + radius * 6.5], stroke);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
    response.on_hover_text(name)
}

fn drop_changes_order(index: usize, y: f32, [first, last]: [egui::Rect; 2]) -> bool {
    let boundary = (first.bottom() + last.top()) * 0.5;
    if index == 0 {
        y > boundary
    } else {
        y < boundary
    }
}

fn provider_grip(ui: &mut Ui, description: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(22.0, 28.0), Sense::click_and_drag());
    let visual = ui.style().interact(&response);
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect, 5, visual.fg_stroke, egui::StrokeKind::Inside);
    }
    for x in [-2.0, 2.0] {
        for y in [-4.0, 0.0, 4.0] {
            ui.painter().circle_filled(
                rect.center() + egui::vec2(x, y),
                1.0,
                visual.fg_stroke.color,
            );
        }
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), description)
    });
    response.on_hover_cursor(egui::CursorIcon::Grab)
}

fn group_heading(ui: &mut Ui, text: Text) {
    let palette = Palette::workspace(ui);
    ui.label(
        egui::RichText::new(desktop_locale::text(ui, text).to_uppercase())
            .size(9.0)
            .color(palette.secondary),
    );
}

fn checkbox_row(ui: &mut Ui, text: Text, value: &mut bool) -> Response {
    let label = desktop_locale::text(ui, text);
    let palette = Palette::workspace(ui);
    ui.horizontal(|ui| {
        let caption_width = (ui.available_width() - 34.0 - ui.spacing().item_spacing.x).max(0.0);
        let caption = ui.add_sized(
            [caption_width, 32.0],
            egui::Label::new(label).wrap().sense(Sense::CLICK),
        );
        let (track, mut switch) = ui.allocate_exact_size(egui::vec2(34.0, 20.0), Sense::click());
        if caption.clicked() || switch.clicked() {
            *value = !*value;
            switch.mark_changed();
            switch.request_focus();
        }
        switch.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *value, label)
        });
        let border = if switch.has_focus() {
            palette.accent
        } else {
            palette.secondary.gamma_multiply(0.32)
        };
        let background = if *value {
            palette.accent.gamma_multiply(0.88)
        } else {
            palette.secondary.gamma_multiply(0.16)
        };
        ui.painter().rect(
            track,
            10,
            background,
            egui::Stroke::new(1.0, border),
            egui::StrokeKind::Inside,
        );
        let x = if *value {
            track.right() - 10.0
        } else {
            track.left() + 10.0
        };
        let knob = if *value {
            palette.panel
        } else {
            palette.secondary
        };
        ui.painter()
            .circle_filled(egui::pos2(x, track.center().y), 7.0, knob);
        switch
    })
    .inner
}

fn select_row<T: Copy + PartialEq>(
    ui: &mut Ui,
    text: Text,
    selected: &mut T,
    options: impl IntoIterator<Item = T>,
    label: impl Fn(T) -> Text,
) {
    let language = desktop_locale::language(ui);
    ui.horizontal(|ui| {
        let width = ui.available_width();
        let control_width = (width * 0.58).min(142.0);
        let caption_width = (width - control_width - ui.spacing().item_spacing.x).max(0.0);
        let name = ui.add_sized(
            [caption_width, 32.0],
            egui::Label::new(language.text(text)).wrap(),
        );
        ui.allocate_ui_with_layout(
            egui::vec2(control_width, 32.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                ComboBox::from_id_salt(text as u32)
                    .selected_text(language.text(label(*selected)))
                    .width(control_width)
                    .truncate()
                    .show_ui(ui, |ui| {
                        for choice in options {
                            ui.selectable_value(selected, choice, language.text(label(choice)));
                        }
                    })
                    .response
                    .labelled_by(name.id)
            },
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::Period;
    use egui::accesskit::{Action as AccessibilityAction, ActionRequest, TreeId};
    use std::cell::RefCell;

    fn render_settings(
        ctx: &egui::Context,
        content: &mut WindowContent,
        size: egui::Vec2,
        events: Vec<egui::Event>,
        send: impl Fn(Action),
    ) -> egui::FullOutput {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        content.draw_settings(ui, &send, true);
                    });
                });
            },
        );
        output.textures_delta.clear();
        output
    }

    fn press(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn text_center(output: &egui::FullOutput, text: &str) -> egui::Pos2 {
        output
            .shapes
            .iter()
            .rev()
            .find_map(|shape| {
                let egui::Shape::Text(paint) = &shape.shape else {
                    return None;
                };
                let center = paint.pos + paint.galley.size() * 0.5;
                (paint.galley.text() == text && shape.clip_rect.contains(center)).then_some(center)
            })
            .unwrap_or_else(|| {
                let labels: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| {
                        if let egui::Shape::Text(paint) = &shape.shape {
                            Some((paint.galley.text(), paint.pos, shape.clip_rect))
                        } else {
                            None
                        }
                    })
                    .collect();
                panic!("{text} was not drawn in the Settings popup: {labels:?}");
            })
    }

    #[test]
    fn nested_choices_and_provider_page_keep_the_settings_popup_open() {
        let ctx = egui::Context::default();
        let mut content =
            WindowContent::new(Default::default(), Period::Today, Period::HOME.to_vec());
        content.settings_popup = View::new(Page::Main);
        let actions = RefCell::new(Vec::new());
        let render = |content: &mut WindowContent, events| {
            render_settings(&ctx, content, egui::vec2(1120.0, 900.0), events, |action| {
                actions.borrow_mut().push(action)
            })
        };
        let click = |content: &mut WindowContent, pos| {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            render(content, vec![egui::Event::PointerMoved(pos), button(true)]);
            render(content, vec![button(false)]);
            render(content, Vec::new())
        };
        render(&mut content, Vec::new());
        let mut frame = render(&mut content, Vec::new());
        assert!(
            text_center(&frame, "USAGE RANGE BUTTONS").y < text_center(&frame, "OVERVIEW").y
                && text_center(&frame, "OVERVIEW").y < text_center(&frame, "APPEARANCE").y
        );
        frame = click(&mut content, text_center(&frame, "Follow main app"));
        assert!(
            actions
                .borrow()
                .iter()
                .any(|action| matches!(action, Action::DashboardFollowMain(true)))
        );
        for (selected, choice) in [
            ("AI tools", "Token types"),
            ("Synchronized", "Staggered"),
            ("Normal window", "Floating above apps"),
            ("Inherit from app", "Acrylic"),
        ] {
            frame = click(&mut content, text_center(&frame, selected));
            assert!(content.settings_popup.open && Popup::is_any_open(&ctx));
            frame = click(&mut content, text_center(&frame, choice));
            assert!(content.settings_popup.open && !Popup::is_any_open(&ctx));
        }
        assert!(actions.borrow().iter().any(|action| matches!(
            action,
            Action::DashboardRibbon(dashboard_ribbon::RibbonGrouping::Tokens)
        )));
        assert!(actions.borrow().iter().any(|action| matches!(
            action,
            Action::DashboardFlowAnimation(dashboard_flow::Animation::Stagger)
        )));
        assert!(actions.borrow().iter().any(|action| matches!(
            action,
            Action::DashboardDisplayMode(dashboard_display_mode::Mode::Floating)
        )));
        assert!(
            actions
                .borrow()
                .iter()
                .any(|action| matches!(action, Action::DashboardBackground(Background::Acrylic)))
        );

        let order = text_center(&frame, "Limit provider order  ›");
        frame = click(&mut content, order);
        assert_eq!(content.settings_popup.page, Page::ProviderOrder);
        click(&mut content, text_center(&frame, "‹  Dashboard settings"));
        assert_eq!(content.settings_popup.page, Page::Main);
        render(&mut content, vec![press(egui::Key::Escape)]);
        assert!(!content.settings_popup.open);
    }

    #[test]
    fn keyboard_reorder_keeps_focus_on_the_same_provider() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut content =
            WindowContent::new(Default::default(), Period::Today, Period::HOME.to_vec());
        content.settings_popup = View::new(Page::ProviderOrder);
        let preferred = std::cell::Cell::new(None);
        let render = |content: &mut WindowContent, events| {
            let output =
                render_settings(&ctx, content, egui::vec2(760.0, 640.0), events, |action| {
                    if let Action::DashboardLimitsOrder(order) = action {
                        preferred.set(Some(order));
                    }
                });
            if let Some(order) = preferred.take() {
                content.preferences.preferred_limit_provider = order;
            }
            output
        };
        render(&mut content, Vec::new());
        let output = render(&mut content, Vec::new());
        let tree = output.platform_output.accesskit_update.unwrap();
        let provider = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Move Claude Code"))
            .unwrap()
            .0;
        render(
            &mut content,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: AccessibilityAction::Focus,
                target_tree: TreeId::ROOT,
                target_node: provider,
                data: None,
            })],
        );
        render(&mut content, Vec::new());
        let before = ctx.memory(|memory| memory.focused()).unwrap();
        render(&mut content, vec![press(egui::Key::ArrowDown)]);
        render(&mut content, Vec::new());
        assert_eq!(
            content.preferences.preferred_limit_provider,
            Some(Provider::Codex)
        );
        assert_eq!(ctx.memory(|memory| memory.focused()), Some(before));
        render(&mut content, vec![press(egui::Key::ArrowUp)]);
        render(&mut content, Vec::new());
        assert_eq!(
            content.preferences.preferred_limit_provider,
            Some(Provider::Claude)
        );
        assert_eq!(ctx.memory(|memory| memory.focused()), Some(before));
    }

    #[test]
    fn largest_portuguese_text_stays_in_the_compact_dialog() {
        let profile = tempfile::tempdir().unwrap();
        std::fs::write(
            profile.path().join("desktop-language.json"),
            r#"{"language":"pt-BR"}"#,
        )
        .unwrap();
        let ctx = egui::Context::default();
        desktop_locale::Settings::open(profile.path(), &ctx, false);
        let mut content =
            WindowContent::new(Default::default(), Period::Today, Period::HOME.to_vec());
        for (appearance, expected) in [
            (r#"{}"#, crate::windows::appearance::TextSize::Standard),
            (
                r#"{"textSize":"largest"}"#,
                crate::windows::appearance::TextSize::Largest,
            ),
        ] {
            std::fs::write(profile.path().join("appearance.json"), appearance).unwrap();
            let settings = crate::windows::appearance::Settings::open(profile.path(), &ctx);
            assert_eq!(settings.text_size(), expected);
            content.settings_popup = View::new(Page::Main);
            for _ in 0..2 {
                render_settings(
                    &ctx,
                    &mut content,
                    egui::vec2(760.0, 640.0),
                    Vec::new(),
                    |_| {},
                );
            }
            let layout = content.settings_popup.reported_layout.unwrap();
            assert!((layout.popup[2] - OUTER_WIDTH).abs() <= 1.0, "{layout:?}");
        }
    }

    #[test]
    fn provider_drop_must_cross_the_row_boundary() {
        let rows = [
            egui::Rect::from_min_max(egui::pos2(0.0, 10.0), egui::pos2(250.0, 35.0)),
            egui::Rect::from_min_max(egui::pos2(0.0, 45.0), egui::pos2(250.0, 70.0)),
        ];
        assert!(!drop_changes_order(0, 35.0, rows));
        assert!(drop_changes_order(0, 50.0, rows));
        assert!(!drop_changes_order(1, 45.0, rows));
        assert!(drop_changes_order(1, 30.0, rows));
    }
}
