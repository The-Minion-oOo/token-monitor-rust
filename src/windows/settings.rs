use super::appearance::Palette;
use super::dashboard_backdrop::Background;
use super::settings_rows::card;
use super::{
    BenchmarkEvent, Page, TrayApp, UsageView, collection_settings::Change, emit_benchmark,
    model_settings,
};
use crate::desktop_locale::{self, Text};
use chrono::Local;
use eframe::egui::{self, RichText, Ui};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Section {
    General,
    Main,
    Window,
    Appearance,
    Collection,
    Limits,
    Status,
    Plugins,
    Subscriptions,
    Sync,
    Import,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub(super) enum WindowSection {
    #[default]
    Main,
    EdgeDock,
    Bubble,
    Tray,
}

impl WindowSection {
    const TABS: [(Self, Text); 4] = [
        (Self::Main, Text::MainWindow),
        (Self::EdgeDock, Text::EdgeDock),
        (Self::Bubble, Text::FloatingBubble),
        (Self::Tray, Text::Tray),
    ];
}

pub(super) struct Navigation {
    pub(super) return_to: Page,
    section: Option<Section>,
    scroll_to: Option<Section>,
    window: WindowSection,
    models: bool,
}

impl Default for Navigation {
    fn default() -> Self {
        Self {
            return_to: Page::Usage,
            section: None,
            scroll_to: None,
            window: WindowSection::default(),
            models: false,
        }
    }
}

impl Navigation {
    pub(super) fn is_plugins(&self) -> bool {
        self.section == Some(Section::Plugins)
    }

    pub(super) fn open_general(&mut self) {
        self.section = Some(Section::General);
        self.scroll_to = self.section;
    }

    pub(super) fn open(&mut self, section: Section) {
        self.section = Some(section);
        self.scroll_to = self.section;
    }

    pub(super) fn open_window(&mut self, window: WindowSection) {
        self.window = window;
        self.section = Some(Section::Window);
        self.scroll_to = self.section;
    }

    /// An open subscription form stays while its section does, even when the window is hidden.
    pub(super) fn keeps_subscription_form(&self, from: Page, to: Page) -> bool {
        from == Page::Settings
            && to == Page::Settings
            && self.section == Some(Section::Subscriptions)
    }

    fn shows_shortcut(&self) -> bool {
        self.section == Some(Section::Window) && self.window == WindowSection::Main
    }

    pub(super) fn open_plugins(&mut self) {
        self.section = Some(Section::Plugins);
        self.scroll_to = self.section;
    }
}

impl TrayApp {
    pub(super) fn settings_ui(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let return_to = self.workspace_views.return_view(self.settings.return_to);
        self.workspace_navigation(ui, return_to);
        if self.page != Page::Settings {
            return;
        }
        egui::Panel::bottom("settings-usage")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 8)))
            .show(ui, |ui| self.workspace_total(ui));
        let language = desktop_locale::language(ui);
        let palette = Palette::workspace(ui);
        let translucent = self.chrome.window_background() != Background::Solid;
        let previous = self.settings.section;
        let scroll_to = self.settings.scroll_to.take();
        let count = format!("{} views shown", self.workspace_views.visible().count());
        let theme = self.appearance.summary(language);
        let limits = self.limit_settings.summary();
        let billing = self
            .billing
            .lock()
            .expect("Billing")
            .settings_summary(self.currency.billing_rates());
        let sections = [
            (
                Section::General,
                language.text(Text::General),
                concat!("v", env!("CARGO_PKG_VERSION")),
            ),
            (Section::Main, language.text(Text::Main), count.as_str()),
            (
                Section::Window,
                language.text(Text::Window),
                language.text(self.chrome.window_mode().label()),
            ),
            (
                Section::Appearance,
                language.text(Text::Appearance),
                theme.as_str(),
            ),
            (
                Section::Collection,
                language.text(Text::Collection),
                "Sources, models and export",
            ),
            (Section::Limits, "AI Tool Limits", limits.as_str()),
            (
                Section::Subscriptions,
                language.text(Text::Subscriptions),
                billing.as_str(),
            ),
            (
                Section::Sync,
                language.text(Text::Sync),
                self.hub_receiver.summary(self.hub.is_some()),
            ),
            (
                Section::Plugins,
                language.text(Text::Plugins),
                if self.plugins.installed() {
                    "Quota alerts"
                } else {
                    "Local packages"
                },
            ),
            (
                Section::Status,
                language.text(Text::Status),
                "Providers and refresh",
            ),
            (
                Section::Import,
                "Import",
                "Token Monitor settings and usage",
            ),
        ];
        egui::ScrollArea::vertical()
            .id_salt("settings-sections")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let line = egui::Stroke::new(1.0, palette.secondary.gamma_multiply(0.28));
                egui::Frame::new()
                    .corner_radius(9)
                    .stroke(line)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let last = sections.len() - 1;
                        for (index, (section, title, summary)) in sections.into_iter().enumerate() {
                            if index != 0 {
                                ui.separator();
                            }
                            let expanded = self.settings.section == Some(section);
                            let background =
                                translucent.then(|| ui.painter().add(egui::Shape::Noop));
                            let header = section_header(
                                ui,
                                section,
                                title,
                                summary,
                                expanded,
                                palette,
                                translucent,
                            );
                            if scroll_to == Some(section) {
                                header.scroll_to_me(None);
                            }
                            if header.clicked() {
                                self.settings.section = (!expanded).then_some(section);
                                self.settings.scroll_to = self.settings.section;
                                self.sync_settings_navigation();
                                if self.settings.section != Some(Section::Sync)
                                    && let Some(settings) = &mut self.android_sync
                                {
                                    settings.conceal();
                                }
                            }
                            let expanded = self.settings.section == Some(section);
                            let mut bounds = header.rect;
                            if expanded {
                                let body = egui::Frame::new().inner_margin(12);
                                let body = if translucent {
                                    body
                                } else {
                                    body.fill(palette.card)
                                };
                                let body = body.show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 6.0;
                                    ui.set_min_width(ui.available_width());
                                    self.settings_content(ui, frame, section);
                                });
                                bounds = bounds.union(body.response.rect);
                            }
                            if let Some(background) = background {
                                let top = if index == 0 { 9 } else { 0 };
                                let bottom = if index == last { 9 } else { 0 };
                                ui.painter().set(
                                    background,
                                    egui::Shape::rect_filled(
                                        bounds,
                                        egui::CornerRadius {
                                            nw: top,
                                            ne: top,
                                            sw: bottom,
                                            se: bottom,
                                        },
                                        palette.surface_fill(if expanded { 140 } else { 89 }),
                                    ),
                                );
                            }
                        }
                    });
            });
        if self.settings.section != previous {
            if previous == Some(Section::Plugins) {
                self.plugins.leave_settings();
            }
            if previous == Some(Section::Subscriptions) {
                self.billing
                    .lock()
                    .expect("Billing")
                    .close_dialogs(ui.ctx(), egui::ViewportId::ROOT);
            }
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn sync_settings_navigation(&mut self) {
        if self.page == Page::Settings && self.settings.section == Some(Section::General) {
            self.startup.refresh();
        }
        if self.page != Page::Settings || !self.settings.shows_shortcut() {
            self.shortcuts.stop_recording();
        }
    }

    fn settings_content(&mut self, ui: &mut Ui, frame: &eframe::Frame, section: Section) {
        match section {
            Section::Import => self.import.ui(ui, |profile| {
                crate::desktop_import::launch(profile, None, self.import_scanner.as_deref())
            }),
            Section::Status => self.provider_status.settings(ui),
            Section::Plugins => self.plugins.settings(ui),
            Section::General => {
                if self.language.ui(ui)
                    && let Some(status) = self.language.evidence()
                {
                    emit_benchmark(BenchmarkEvent::DesktopLanguage {
                        status: status.clone(),
                    });
                }
                ui.separator();
                self.startup.ui(ui);
                ui.separator();
                let language = desktop_locale::language(ui);
                ui.heading(language.text(Text::Integrations));
                ui.strong("Discord Rich Presence");
                let today = self.discord_today();
                self.discord.settings(ui, today);
                ui.separator();
                let proxy_saved = self
                    .advanced_settings
                    .ui(ui, |ui| self.codex_limits.proxy_ui(ui));
                if proxy_saved {
                    self.hub_receiver.reconnect(ui.ctx());
                }
                ui.separator();
                ui.heading(language.text(Text::About));
                ui.label(concat!("Token Monitor Rust v", env!("CARGO_PKG_VERSION")));
                self.release_check.ui(ui);
                ui.horizontal_wrapped(|ui| {
                    ui.hyperlink_to(
                        "GitHub",
                        "https://github.com/The-Minion-oOo/token-monitor-rust",
                    );
                    ui.hyperlink_to(
                        language.text(Text::ReportIssue),
                        "https://github.com/The-Minion-oOo/token-monitor-rust/issues/new/choose",
                    );
                    self.support_report.toggle(ui);
                });
                self.support_report
                    .ui(ui, || self.collection_settings.config());
            }
            Section::Main => {
                self.workspace_views.ui(ui, &mut self.model_settings);
                ui.separator();
                let had_limits = self.home_settings.show_limits();
                if let Some(range) = self.home_settings.ui(ui) {
                    self.period = self.home_settings.visible_range(range);
                }
                ui.separator();
                self.home_settings.date_tab_settings(ui, &mut self.period);
                ui.separator();
                self.currency.ui(ui);
                if had_limits != self.home_settings.show_limits() {
                    self.sync_quota_sources();
                }
                self.sync_detail_visibility(ui.ctx());
            }
            Section::Window => {
                let surfaces = [
                    None,
                    Some(self.edge_dock.enabled()),
                    Some(self.bubble.enabled()),
                    Some(self.tray.presence().show_icon),
                ];
                let next = window_tabs(ui, self.settings.window, surfaces);
                if next != self.settings.window {
                    self.settings.window = next;
                    self.sync_settings_navigation();
                    ui.ctx().request_repaint();
                }
                let update_quota = match self.settings.window {
                    WindowSection::Main => {
                        let title = desktop_locale::text(ui, Text::MainWindow);
                        card(ui, title, |ui| {
                            self.chrome.window_settings(ui);
                            self.shortcuts.ui(ui);
                        });
                        false
                    }
                    WindowSection::Tray => {
                        let presence = self.tray.presence();
                        let update_quota = self.tray.settings_ui(ui, &mut self.chrome);
                        self.sync_tray_presence(ui.ctx(), presence);
                        update_quota
                    }
                    WindowSection::EdgeDock => {
                        let update_quota = self.edge_dock.ui(ui, self.quota);
                        self.tray.sync_dock(&self.edge_dock);
                        update_quota
                    }
                    WindowSection::Bubble => {
                        self.bubble.ui(ui);
                        false
                    }
                };
                if update_quota {
                    self.sync_quota_sources();
                }
            }
            Section::Appearance => {
                self.appearance
                    .ui(ui, super::frame_window(frame).unwrap_or_default());
            }
            Section::Collection => {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.settings.models, false, "Sources and export");
                    ui.selectable_value(&mut self.settings.models, true, "Models");
                });
                ui.separator();
                if self.settings.models {
                    let reports = self
                        .lifetime
                        .iter()
                        .chain(self.recent_models.iter().map(|r| &r.today));
                    match self.model_settings.ui(ui, reports) {
                        model_settings::Change::None => {}
                        model_settings::Change::Alias => self.session_view.filtered_day = None,
                        model_settings::Change::Price => self.refresh_model_costs(),
                    }
                } else {
                    self.collection_ui(ui, frame);
                }
            }
            Section::Limits => {
                if self.limit_settings.ui(ui) {
                    self.sync_limit_settings(ui.ctx());
                }
                ui.separator();
                let saved = self.limit_settings.saved();
                if ui
                    .add_enabled(saved.codex, egui::Button::new("Open Codex limits"))
                    .clicked()
                {
                    self.set_page(Page::CodexLimits, ui.ctx());
                }
                if ui
                    .add_enabled(saved.claude, egui::Button::new("Open Claude Code limits"))
                    .clicked()
                {
                    self.set_page(Page::ClaudeLimits, ui.ctx());
                }
            }
            Section::Sync => {
                if let Some(settings) = &mut self.android_sync {
                    if settings.ui(ui, &mut self.hub) {
                        self.hub_receiver.reset_hosted_removal();
                        self.publish_hub();
                    }
                } else if let Some(hub) = &self.hub {
                    ui.heading("Android Sync");
                    ui.label("This Hub was started from the command line.");
                    ui.monospace(format!("http://{}", hub.address));
                }
                if let Some(hub) = &self.hub {
                    ui.push_id("hosted-hub", |ui| self.hub_receiver.hosted_devices(ui, hub));
                } else {
                    self.hub_receiver.reset_hosted_removal();
                }
                ui.separator();
                match ui
                    .push_id("connected-hub", |ui| {
                        self.hub_receiver.ui(ui, &mut self.model_settings)
                    })
                    .inner
                {
                    model_settings::Change::None => {}
                    model_settings::Change::Alias => self.session_view.filtered_day = None,
                    model_settings::Change::Price => self.refresh_model_costs(),
                }
            }
            Section::Subscriptions => {
                let rates = self.currency.billing_rates();
                let open_top_ups = self.billing.lock().expect("Billing").settings_ui(ui, rates);
                if open_top_ups {
                    self.set_page(Page::TopUps, ui.ctx());
                }
                ui.separator();
                if ui.button("Open subscriptions").clicked() {
                    self.set_page(Page::Subscriptions, ui.ctx());
                }
                if ui.button("Open top-ups and balances").clicked() {
                    self.set_page(Page::TopUps, ui.ctx());
                }
            }
        }
    }

    fn collection_ui(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let change = self.collection_settings.ui(ui);
        self.change_collection(change, ui.ctx());
        ui.separator();
        self.export.ui(
            ui,
            super::frame_window(frame).unwrap_or_default(),
            self.period,
            UsageView::current(
                Local::now().date_naive(),
                self.snapshot.as_ref(),
                self.history.as_ref(),
                self.recent_models.as_ref(),
                self.lifetime.as_ref(),
            ),
        );
    }

    pub(super) fn change_collection(&mut self, change: Change, ctx: &egui::Context) {
        match change {
            Change::None => {}
            Change::Restart => self.restart_collection(ctx, false),
            Change::FullScan => self.collector.full_scan(),
            Change::ClearArchive => self.restart_collection(ctx, true),
        }
    }

    pub(super) fn restart_collection(&mut self, ctx: &egui::Context, clear_archive: bool) {
        let wake = ctx.clone();
        self.refreshing_prices = false;
        self.price_message = None;
        self.reset_collection();
        self.collection_settings.restarted(clear_archive);
        self.collector.restart(
            self.collection_settings.config(),
            self.live_rate_enabled,
            clear_archive,
            move || wake.request_repaint_of(egui::ViewportId::ROOT),
        );
        self.dashboard_window
            .restart_detail(&self.collector, self.detail_view);
        self.quota = None;
        self.quota_enabled = false;
        self.sync_quota_sources();
    }
}

/// `surfaces` marks the optional surfaces and whether each one is on.
fn window_tabs(ui: &mut Ui, selected: WindowSection, surfaces: [Option<bool>; 4]) -> WindowSection {
    use egui::{Align, EventFilter, FocusDirection, Key, Layout, Modifiers, Role, UiBuilder};

    const TAB_HEIGHT: f32 = 52.0;
    let language = desktop_locale::language(ui);
    let tabs = WindowSection::TABS;
    let font = egui::TextStyle::Button.resolve(ui.style());
    let spacing = ui.spacing().item_spacing.x;
    let available = ui.available_width();
    let label_width = ui
        .fonts_mut(|fonts| {
            tabs.map(|(_, key)| {
                fonts
                    .layout_no_wrap(
                        language.text(key).into(),
                        font.clone(),
                        egui::Color32::WHITE,
                    )
                    .size()
                    .x
            })
        })
        .into_iter()
        .fold(0.0_f32, f32::max);
    let minimum = (label_width + 18.0).max(82.0);
    let columns = [4.0, 2.0, 1.0]
        .into_iter()
        .find(|count| available >= count * minimum + (count - 1.0) * spacing)
        .unwrap_or(1.0);
    let width = ((available - (columns - 1.0) * spacing) / columns)
        .floor()
        .max(1.0);
    let base = ui.make_persistent_id("window-surface");
    let tab_id = |section| base.with(section);
    let mut focus = None;
    let bounds = egui::Rect::from_min_size(
        ui.available_rect_before_wrap().min,
        egui::vec2(available, TAB_HEIGHT),
    );
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(bounds)
            .layout(Layout::left_to_right(Align::Center).with_main_wrap(true))
            .accessibility_role(Role::TabList),
        |ui| {
            for (index, (section, key)) in tabs.into_iter().enumerate() {
                let label = language.text(key);
                let id = tab_id(section);
                let active = selected == section;
                let (_, rect) = ui.allocate_space(egui::vec2(width, TAB_HEIGHT));
                let sense = if active {
                    egui::Sense::click()
                } else {
                    egui::Sense::CLICK
                };
                let response = ui.interact(rect, id, sense);
                response
                    .widget_info(|| egui::WidgetInfo::labeled(Role::Tab, ui.is_enabled(), label));
                ui.ctx()
                    .accesskit_node_builder(id, |node| node.set_selected(active));
                if response.has_focus() {
                    ui.memory_mut(|memory| {
                        memory.set_focus_lock_filter(
                            id,
                            EventFilter {
                                horizontal_arrows: true,
                                ..Default::default()
                            },
                        );
                    });
                    let last = tabs.len() - 1;
                    if let Some(next) = ui.input_mut(|input| {
                        [
                            (Key::ArrowLeft, (index + last) % tabs.len()),
                            (Key::ArrowRight, (index + 1) % tabs.len()),
                            (Key::Home, 0),
                            (Key::End, last),
                        ]
                        .into_iter()
                        .find_map(|(key, index)| {
                            input
                                .consume_key(Modifiers::NONE, key)
                                .then_some(tabs[index].0)
                        })
                    }) {
                        focus = Some(next);
                    }
                }
                if response.clicked() {
                    focus = Some(section);
                }
                paint_window_tab(ui, section, label, &response, active, &font);
                if let Some(on) = surfaces[index] {
                    let palette = Palette::workspace(ui);
                    let color = if on {
                        palette.accent
                    } else {
                        palette.secondary.gamma_multiply(0.4)
                    };
                    let center = rect.right_top() + egui::vec2(-7.0, 7.0);
                    ui.painter().circle_filled(center, 2.5, color);
                }
            }
        },
    );
    if let Some(section) = focus {
        ui.memory_mut(|memory| {
            memory.move_focus(FocusDirection::None);
            memory.request_focus(tab_id(section));
        });
    }
    focus.unwrap_or(selected)
}

fn paint_window_tab(
    ui: &Ui,
    section: WindowSection,
    label: &str,
    response: &egui::Response,
    selected: bool,
    font: &egui::FontId,
) {
    let visuals = ui.style().interact_selectable(response, selected);
    let border = if response.has_focus() {
        egui::Stroke::new(1.5, Palette::workspace(ui).accent)
    } else {
        visuals.bg_stroke
    };
    let rect = response.rect;
    let painter = ui.painter_at(rect);
    painter.rect(
        rect,
        8,
        visuals.weak_bg_fill,
        border,
        egui::StrokeKind::Inside,
    );
    let color = visuals.text_color();
    let center = egui::pos2(rect.center().x, rect.top() + 16.0);
    let display = egui::Rect::from_center_size(center, egui::vec2(24.0, 16.0));
    painter.rect_stroke(
        display,
        3,
        egui::Stroke::new(1.0, color),
        egui::StrokeKind::Inside,
    );
    let (offset, size) = match section {
        WindowSection::Main => ((0.0, 0.0), (12.0, 8.0)),
        WindowSection::EdgeDock => ((9.0, 0.0), (2.5, 10.0)),
        WindowSection::Bubble => ((6.0, 1.0), (5.0, 5.0)),
        WindowSection::Tray => ((6.0, 5.0), (6.0, 2.5)),
    };
    let mark = egui::Rect::from_center_size(
        center + egui::vec2(offset.0, offset.1),
        egui::vec2(size.0, size.1),
    );
    painter.rect_filled(mark, 2, color);
    painter.text(
        egui::pos2(rect.center().x, rect.top() + 37.0),
        egui::Align2::CENTER_CENTER,
        label,
        font.clone(),
        color,
    );
}

fn section_header(
    ui: &mut Ui,
    section: Section,
    title: &str,
    summary: &str,
    expanded: bool,
    palette: Palette,
    translucent: bool,
) -> egui::Response {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let height = (font.size + 22.0).max(40.0);
    let id = ui.make_persistent_id(("settings-section", section));
    let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), height));
    let mut response = ui.interact(rect, id, egui::Sense::click());
    let clicked = response.clicked();
    let expanded = expanded ^ clicked;
    if clicked {
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::DisclosureTriangle,
            ui.is_enabled(),
            format!("{title} · {summary}"),
        )
    });
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_expanded(expanded);
    });
    let highlighted = response.has_focus() || response.hovered();
    if highlighted || (expanded && !translucent) {
        let fill = if translucent {
            ui.visuals().widgets.inactive.weak_bg_fill
        } else {
            palette.card
        };
        ui.painter().rect_filled(rect.shrink(1.0), 4, fill);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.shrink(1.0),
            4,
            egui::Stroke::new(1.0, palette.accent),
            egui::StrokeKind::Inside,
        );
    }
    let painter = ui.painter();
    let label = egui::WidgetText::from(RichText::new(title).strong().monospace());
    let detail_width = ((rect.width() - 56.0) * 0.43).clamp(0.0, 150.0);
    let title = label.into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        (rect.width() - 50.0 - detail_width).max(0.0),
        egui::TextStyle::Monospace,
    );
    let center = rect.center().y;
    let title_size = title.size();
    painter.galley(
        egui::pos2(rect.left() + 12.0, center - title_size.y / 2.0),
        title,
        palette.text,
    );
    let detail = egui::WidgetText::from(RichText::new(summary).small().color(palette.secondary))
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            detail_width,
            egui::TextStyle::Small,
        );
    painter.galley(
        egui::pos2(
            rect.right() - detail.size().x - 28.0,
            center - detail.size().y / 2.0,
        ),
        detail,
        palette.secondary,
    );
    let midpoint = egui::pos2(rect.right() - 14.0, center);
    let direction = if expanded { -1.0 } else { 1.0 };
    let edges = [
        midpoint + egui::vec2(-3.5, -2.0 * direction),
        midpoint + egui::vec2(0.0, 2.0 * direction),
        midpoint + egui::vec2(3.5, -2.0 * direction),
    ];
    let stroke = egui::Stroke::new(1.2, palette.secondary);
    painter.line_segment([edges[0], edges[1]], stroke);
    painter.line_segment([edges[1], edges[2]], stroke);
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::{Action, ActionRequest, TreeId};

    #[test]
    fn a_subscription_form_stays_until_its_section_closes() {
        let mut navigation = Navigation::default();
        assert!(!navigation.keeps_subscription_form(Page::Settings, Page::Settings));
        navigation.open(Section::Subscriptions);
        assert!(navigation.keeps_subscription_form(Page::Settings, Page::Settings));
        assert!(!navigation.keeps_subscription_form(Page::Settings, Page::Usage));
        assert!(!navigation.keeps_subscription_form(Page::Subscriptions, Page::Settings));
        navigation.open_general();
        assert!(!navigation.keeps_subscription_form(Page::Settings, Page::Settings));
    }

    #[test]
    fn window_routes_only_show_the_shortcut_on_main() {
        let mut navigation = Navigation {
            section: Some(Section::Window),
            ..Default::default()
        };
        assert!(navigation.shows_shortcut());
        navigation.open_window(WindowSection::Tray);
        assert_eq!(navigation.window, WindowSection::Tray);
        assert!(!navigation.shows_shortcut());
        navigation.open_window(WindowSection::EdgeDock);
        assert_eq!(navigation.window, WindowSection::EdgeDock);
        assert!(!navigation.shows_shortcut());
        navigation.open_window(WindowSection::Main);
        assert!(navigation.shows_shortcut());
    }

    #[test]
    fn window_tabs_support_consecutive_arrows_and_clicks_from_another_tab() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let frame = |selected: &mut WindowSection, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 640.0),
                    )),
                    ..Default::default()
                },
                |ui| *selected = window_tabs(ui, *selected, [None; 4]),
            );
            output.textures_delta.clear();
            output
        };
        let mut selected = WindowSection::Main;
        let tree = frame(&mut selected, Vec::new())
            .platform_output
            .accesskit_update
            .unwrap();
        let node = |name| {
            tree.nodes
                .iter()
                .find(|(_, node)| node.role() == egui::Role::Tab && node.label() == Some(name))
                .unwrap()
                .0
        };
        let click = |target| {
            egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: target,
                data: None,
            })
        };
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = frame(&mut selected, vec![click(node("Main Window"))]);
        let _ = frame(&mut selected, vec![key(egui::Key::ArrowRight)]);
        assert_eq!(selected, WindowSection::EdgeDock);
        let _ = frame(&mut selected, vec![key(egui::Key::ArrowRight)]);
        assert_eq!(selected, WindowSection::Bubble);
        let _ = frame(&mut selected, vec![key(egui::Key::End)]);
        assert_eq!(selected, WindowSection::Tray);
        let _ = frame(&mut selected, vec![click(node("Main Window"))]);
        assert_eq!(selected, WindowSection::Main);
    }

    #[test]
    fn window_tabs_use_the_top_row_and_wrap_at_compact_width() {
        for width in [760.0, 340.0] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 640.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    window_tabs(ui, WindowSection::Main, [None; 4]);
                },
            );
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update.unwrap();
            let top = |label| {
                tree.nodes
                    .iter()
                    .find(|(_, node)| node.role() == egui::Role::Tab && node.label() == Some(label))
                    .unwrap()
                    .1
                    .bounds()
                    .unwrap()
                    .y0
            };
            let main = top("Main Window");
            assert!(main < 24.0, "Main tab at {main} for width {width}");
            assert_eq!(top("Edge Dock"), main);
            let tray = top("Tray");
            if width == 760.0 {
                assert_eq!(tray, main);
            } else {
                assert!((52.0..64.0).contains(&(tray - main)));
            }
        }
    }
}
