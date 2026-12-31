use super::appearance::Palette;
use super::{
    BenchmarkEvent, Page, Period, PluginPageAction, TrayApp, UsageView,
    collection_settings::Change, emit_benchmark, frame_window, limits_view, tool_details,
};
use crate::desktop_locale::phrase;
use crate::desktop_locale::{self, Text};
use crate::desktop_look::rows::{self, card, fold_card};
use crate::desktop_look::{Look, bold, bold_font, icons, marks, scaled};
use crate::desktop_plugins;
use crate::usage::{ModelReport, Snapshot, Tool, snapshot_totals};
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

impl Section {
    fn icon(self) -> icons::Icon {
        match self {
            Self::General => icons::GENERAL,
            Self::Main => icons::MAIN,
            Self::Window => icons::WINDOW,
            Self::Appearance => icons::APPEARANCE,
            Self::Collection => icons::COLLECTION,
            Self::Limits => icons::LIMITS,
            Self::Plugins => icons::PLUGINS,
            Self::Subscriptions => icons::SUBSCRIPTIONS,
            Self::Sync => icons::SYNC,
            Self::Import => icons::IMPORT,
        }
    }
}

impl WindowSection {
    /// Each tab with its accessible name and the short name it shows.
    const TABS: [(Self, Text, Text); 4] = [
        (Self::Main, Text::MainWindow, Text::MainWindowShort),
        (Self::EdgeDock, Text::EdgeDock, Text::EdgeShort),
        (Self::Bubble, Text::FloatingBubble, Text::BubbleShort),
        (Self::Tray, Text::Tray, Text::TrayShort),
    ];
}

pub(super) struct Navigation {
    pub(super) return_to: Page,
    section: Option<Section>,
    scroll_to: Option<Section>,
    window: WindowSection,
}

impl Default for Navigation {
    fn default() -> Self {
        Self {
            return_to: Page::Usage,
            section: None,
            scroll_to: None,
            window: WindowSection::default(),
        }
    }
}

impl Navigation {
    pub(super) fn is_plugins(&self) -> bool {
        self.section == Some(Section::Plugins)
    }

    pub(super) fn is_main(&self) -> bool {
        self.section == Some(Section::Main)
    }

    pub(super) fn shows_tray(&self) -> bool {
        self.section == Some(Section::Window) && self.window == WindowSection::Tray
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
}

fn has_usage<'a>(
    snapshot: Option<&Snapshot>,
    lifetime: Option<&'a ModelReport>,
) -> impl Fn(Tool) -> bool + use<'a> {
    let totals = snapshot.map(snapshot_totals);
    move |tool| {
        totals.is_some_and(|totals| totals[tool.index()] > 0)
            || lifetime.is_some_and(|report| report.tools.contains_key(&tool))
    }
}

impl TrayApp {
    pub(super) fn settings_ui(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let language = desktop_locale::language(ui);
        let palette = Palette::workspace(ui);
        let previous = self.settings.section;
        let scroll_to = self.settings.scroll_to.take();
        let count = self.workspace_views.summary(language);
        let theme = self.appearance.summary(language);
        let limits = self.limit_providers.shown().len();
        let limits = self.limit_settings.summary(language, limits);
        let billing = self
            .billing
            .lock()
            .expect("Billing")
            .settings_summary(self.currency.billing_rates(), language);
        let sync = self.sync_summary(language);
        let plugins = self.plugins.summary(language);
        self.collection_settings.look(ui);
        let collection = self.collection_settings.summary(
            language,
            &self.tool_list,
            has_usage(self.snapshot.as_ref(), self.lifetime.as_ref()),
        );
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
                collection.as_str(),
            ),
            (
                Section::Limits,
                language.phrase("AI Tool Limits"),
                limits.as_str(),
            ),
            (
                Section::Subscriptions,
                language.text(Text::Subscriptions),
                billing.as_str(),
            ),
            (Section::Sync, language.text(Text::Sync), sync.as_str()),
            (
                Section::Plugins,
                language.text(Text::Plugins),
                plugins.as_str(),
            ),
            (
                Section::Import,
                language.phrase("Import"),
                "Token Monitor settings and usage",
            ),
        ];
        ui.add_space(3.0);
        let room = ui.available_height();
        let height = if self.shown_view() == Page::Usage && room >= 440.0 {
            // Keep the Home total in view below the open settings sections.
            room - 124.0
        } else {
            room
        };
        super::page_scroll()
            .id_salt("settings-sections")
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let last = sections.len() - 1;
                for (index, (section, title, summary)) in sections.into_iter().enumerate() {
                    let expanded = self.settings.section == Some(section);
                    let background = ui.painter().add(egui::Shape::Noop);
                    let id = ui.make_persistent_id(("settings-section", section));
                    let title = bold(ui, title);
                    let height = (egui::TextStyle::Body.resolve(ui.style()).size + 32.0).max(43.0);
                    // The line below an open header takes the place of its lower edge.
                    let height = height - 2.0 * f32::from(u8::from(expanded));
                    let badge = if section == Section::Plugins {
                        "Experimental"
                    } else {
                        ""
                    };
                    let icon = Some(section.icon());
                    let header =
                        rows::disclosure(ui, id, icon, title, badge, summary, expanded, height);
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
                        // A list starts closer to the header than a card.
                        let margin = egui::Margin {
                            left: 11,
                            right: 11,
                            top: match section {
                                Section::Main | Section::Collection => 10,
                                Section::Limits => 11,
                                _ => 15,
                            },
                            bottom: if section == Section::Window { 9 } else { 0 },
                        };
                        let body = egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                            rows::style(ui);
                            ui.set_min_width(ui.available_width());
                            self.settings_content(ui, frame, section);
                        });
                        bounds = bounds.union(body.response.rect);
                    }
                    let [top, bottom] = [index == 0, index == last].map(|end| 12 * u8::from(end));
                    let corners = egui::CornerRadius {
                        nw: top,
                        ne: top,
                        sw: bottom,
                        se: bottom,
                    };
                    let line = egui::Stroke::new(1.0, Look::of(ui).line(0.14));
                    let fill = palette.surface_fill(if expanded { 140 } else { 89 });
                    let painter = ui.painter();
                    painter.set(
                        background,
                        egui::epaint::RectShape::new(
                            bounds,
                            corners,
                            fill,
                            line,
                            egui::StrokeKind::Inside,
                        ),
                    );
                    if expanded {
                        painter.hline(bounds.x_range(), header.rect.bottom(), line);
                    }
                }
            });
        if ui.available_height() > 90.0 {
            ui.add_space(8.0);
            let view = self.shown_view();
            self.headline_ui(ui, view);
            // The page stays in sight below the sections, as far as there is room.
            if ui.available_height() > 60.0 {
                self.page_ui(ui, frame, view);
            }
        }
        if self.settings.section != previous {
            if previous == Some(Section::Plugins) {
                self.plugins.leave_settings();
            }
            if previous == Some(Section::Limits) {
                self.leave_limits();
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
            Section::Plugins => {
                if let Some(PluginPageAction::Choose) = self.plugins.windows_settings(ui)
                    && let Some(path) =
                        desktop_plugins::choose_windows(frame_window(frame).unwrap_or_default())
                {
                    self.plugins.review(path, ui.ctx());
                }
            }
            Section::General => {
                card(ui, "Preferences", |ui| {
                    if self.language.ui(ui)
                        && let Some(status) = self.language.evidence()
                    {
                        emit_benchmark(BenchmarkEvent::DesktopLanguage {
                            status: status.clone(),
                        });
                    }
                    self.startup.ui(ui);
                });
                self.release_check.ui(ui);
                let language = desktop_locale::language(ui);
                card(ui, language.text(Text::Integrations), |ui| {
                    let today = self.discord_today(ui.ctx());
                    self.discord.settings(ui, today, self.all_devices.hub());
                });
                self.monitor_settings.general_ui(ui);
                let (proxy_saved, replay) = self
                    .advanced_settings
                    .ui(ui, |ui| self.codex_limits.proxy_ui(ui));
                if proxy_saved {
                    self.hub_receiver.reconnect(ui.ctx());
                    self.refresh_limits();
                }
                if replay {
                    self.open_setup(ui.ctx());
                }
                rows::text_frame(ui, |ui| self.about_ui(ui, language));
            }
            Section::Main => {
                let had_limits = self.home_settings.show_limits();
                let models = &mut self.model_settings;
                let mut titles_changed = false;
                self.workspace_views.ui(ui, models, |ui, view| {
                    if view == Page::ProviderStatus {
                        self.provider_status.settings(ui);
                    } else if view == Page::Leaderboard {
                        rows::note(ui, super::leaderboard::NOTE);
                    } else if view == Page::Sessions {
                        titles_changed = self.session_settings.ui(ui);
                    } else {
                        self.home_settings.ui(ui, &mut self.limit_providers);
                        self.display.home_ui(ui);
                    }
                });
                if titles_changed {
                    self.session_titles_changed();
                }
                rows::frame(ui, |ui| {
                    rows::note(ui, "Stats & currency");
                    self.home_settings.date_tab_settings(ui, &mut self.period);
                    if !self.display.reopen_ui(ui)
                        && let Some(range) = self.home_settings.start_range_ui(ui)
                    {
                        self.period = range;
                    }
                    self.currency.ui(ui);
                });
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
                            self.chrome.window_settings(ui, self.bubble.enabled());
                            self.shortcuts.ui(ui);
                        });
                        false
                    }
                    WindowSection::Tray => {
                        let presence = self.tray.presence();
                        let quotas = &self.surface_readings.0;
                        let update_quota = self.tray.settings_ui(ui, &mut self.chrome, quotas);
                        self.sync_tray_presence(ui.ctx(), presence);
                        update_quota
                    }
                    WindowSection::EdgeDock => {
                        let update_quota = self.edge_dock.ui(ui, &self.surface_readings.0);
                        self.tray.sync_dock(&self.edge_dock);
                        update_quota
                    }
                    WindowSection::Bubble => self.bubble.ui(ui, &self.surface_readings.0),
                };
                #[cfg(target_os = "macos")]
                if self.settings.window == WindowSection::Main {
                    self.companions.display_ui(ui);
                }
                if update_quota {
                    self.sync_quota_sources();
                }
            }
            Section::Appearance => {
                let owner = super::frame_window(frame).unwrap_or_default();
                self.appearance.accent_missing = self.chrome.accent_missing();
                self.appearance.ui(ui, owner, &mut self.display, |ui| {
                    self.home_settings.live_rate_setting(ui);
                });
            }
            Section::Collection => {
                self.collection_ui(ui, frame);
                fold_card(ui, "Models and pricing", "", None, |ui| {
                    let mut automatic = self.collection_settings.auto_prices();
                    if rows::switch(ui, "Refresh prices automatically", &mut automatic) {
                        self.collection_settings.set_auto_prices(automatic);
                        self.collector
                            .schedule_prices(self.collection_settings.auto_prices());
                    }
                    let idle = !self.refreshing_prices;
                    if rows::button_row(ui, "Pricing catalogs", "Refresh prices", idle).clicked() {
                        self.refreshing_prices = true;
                        self.price_message = Some("Downloading pricing catalogs…");
                        self.collector.refresh_prices();
                    }
                    if let Some(message) = self.price_message {
                        rows::note(ui, message);
                    }
                    let reports = self
                        .lifetime
                        .iter()
                        .chain(self.recent_models.iter().map(|r| &r.today));
                    let change = self.model_settings.ui(ui, reports);
                    self.apply_model_settings_change(change);
                });
            }
            Section::Limits => {
                let codex = &mut self.codex_limits;
                let claude = &mut self.claude_limits;
                let settings = &mut self.limit_settings;
                let mut changed = false;
                let mut parts = limits_view::list::Parts {
                    providers: &mut self.limit_providers,
                    credentials: &mut self.limit_credentials,
                    reports: &mut self.limit_reports,
                    agy: &mut self.agy_accounts,
                    hub: &mut self.hub_receiver,
                    accounts: &self.limit_accounts,
                    shared: &self.shared_limits,
                    try_out: super::tool_limits::try_out,
                    history_closed: self.limit_history.closed(),
                };
                let listed = self.limit_list.ui(ui, &mut parts, |ui, provider| {
                    if provider == "codex" {
                        changed |= codex.accounts_ui(ui);
                    } else if provider == "claude" {
                        claude.sign_in_ui(ui);
                    }
                    changed |= settings.provider_ui(ui, provider);
                });
                ui.add_space(16.0);
                if self.limit_settings.ui(ui) || listed || changed {
                    self.sync_limit_settings(ui.ctx());
                }
            }
            Section::Sync => self.sync_ui(ui),
            Section::Subscriptions => {
                let rates = self.currency.billing_rates();
                let mut billing = self.billing.lock().expect("Billing");
                billing.settings_ui(ui, rates);
                ui.add_space(8.0);
            }
        }
    }

    fn about_ui(&mut self, ui: &mut Ui, language: desktop_locale::Language) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::hover());
            marks::paint_app(ui, rect.shrink(2.0));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(4.0);
                ui.label(bold(ui, "Token Monitor Rust").size(scaled(ui, 12.0)));
                let about = concat!(
                    "v",
                    env!("CARGO_PKG_VERSION"),
                    " · ",
                    env!("CARGO_PKG_LICENSE")
                );
                rows::note(ui, about);
            });
        });
        let about = "One live dashboard for every AI coding tool, synced across every machine.";
        rows::note(ui, phrase(ui, about));
        ui.add_space(2.0);
        if star_button(ui).clicked() {
            let url = egui::OpenUrl::new_tab(env!("CARGO_PKG_REPOSITORY"));
            ui.ctx().open_url(url);
        }
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.spacing_mut().interact_size.y = 16.0;
            let report = rows::link(icons::BUG, language.text(Text::ReportIssue));
            if ui.add(report).clicked() {
                let url = concat!(env!("CARGO_PKG_REPOSITORY"), "/issues/new/choose");
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
            self.support_report.toggle(ui);
        });
        self.support_report
            .ui(ui, || self.collection_settings.config());
    }

    fn collection_ui(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let language = desktop_locale::language(ui);
        let display = self.currency.display();
        let compact = super::detail_tokens::compact(ui.ctx());
        let view = UsageView::current(
            Local::now().date_naive(),
            self.snapshot.as_ref(),
            self.history.as_ref(),
            self.recent_models.as_ref(),
            self.lifetime.as_ref(),
        );
        let usage = |tool: Tool| {
            let period = |period| {
                let range = view.for_period(period);
                let tokens = range.totals?[tool.index()];
                let price = range.pricing.and_then(|report| report.tools.get(&tool));
                let cost = price.filter(|_| tokens > 0).map(|price| {
                    let unpriced = price.unpriced_tokens.into();
                    display.reported_cost(language, price.cost_usd, tokens, unpriced)
                });
                Some((compact.count(tokens), cost))
            };
            let index = tool.index();
            let today = view.snapshot.map(snapshot_totals);
            let last_day = match today {
                Some(tokens) if tokens[index] > 0 => Some(view.today),
                _ => view.history.and_then(|history| {
                    let mut days = history.days.iter().rev();
                    days.find(|day| day.tokens[index] > 0).map(|day| day.day)
                }),
            };
            tool_details::Usage {
                periods: [Period::Today, Period::Month, Period::AllTime].map(period),
                last_day,
            }
        };
        let used = has_usage(self.snapshot.as_ref(), self.lifetime.as_ref());
        let change = self
            .collection_settings
            .ui(ui, &mut self.tool_list, used, usage);
        self.export.ui(
            ui,
            super::frame_window(frame).unwrap_or_default(),
            view,
            &self.all_devices,
            (self.lifetime_overview.as_ref()).and_then(|all| all.days.as_ref()),
        );
        self.change_collection(change, ui.ctx());
    }

    pub(super) fn change_collection(&mut self, change: Change, ctx: &egui::Context) {
        match change {
            Change::None => {}
            Change::Restart => self.restart_collection(ctx, false),
            Change::FullScan => self.collector.full_scan(),
            Change::ToolScan(tool) => {
                self.collection_settings.tool_scan_started(tool);
                let sent = self
                    .snapshot_sequence
                    .zip(self.snapshot.as_ref())
                    .is_some_and(|(sequence, snapshot)| {
                        self.collector.scan_tool(crate::usage::ToolScan {
                            tool,
                            sequence,
                            prices: self.collector.price_revision(),
                            snapshot: snapshot.clone(),
                            models: self.live_models.clone(),
                        })
                    });
                if !sent {
                    self.collection_settings.tool_scan_finished(
                        tool,
                        Err("Refresh today's usage before scanning one tool."),
                    );
                }
            }
            Change::ClearArchive => self.restart_collection(ctx, true),
            Change::SeparateQoder(separate) => self.display.separate_qoder(ctx, separate),
        }
    }

    pub(super) fn restart_collection(&mut self, ctx: &egui::Context, clear_archive: bool) {
        let wake = ctx.clone();
        self.refreshing_prices = false;
        self.price_message = None;
        self.reset_collection();
        self.collection_settings.restarted(clear_archive);
        // The new settings choose the folders for the scanner, so no scan of the old ones may
        // still begin.
        self.collector.stop();
        self.collector.restart(
            self.collection_settings.collector_config(),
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

/// Opens the project's page. It doesn't show how many stars there are, which only GitHub knows.
fn star_button(ui: &mut Ui) -> egui::Response {
    let look = Look::of(ui);
    let name = phrase(ui, "Star on GitHub");
    let size = egui::vec2(ui.available_width(), scaled(ui, 32.0));
    let (rect, button) = ui.allocate_exact_size(size, egui::Sense::click());
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, name));
    let lit = if button.hovered() || button.has_focus() {
        1.5
    } else {
        1.0
    };
    let tint = |strength: f32| look.accent.gamma_multiply(strength * lit);
    const RADIUS: f32 = 9.0;
    let middle = egui::vec2(0.5, 0.5);
    // The fill gets weaker toward the bottom.
    super::setup::fill(ui.painter(), rect, [RADIUS; 2], middle, |at| {
        tint(egui::lerp(0.14..=0.04, at.y))
    });
    let inside = egui::StrokeKind::Inside;
    ui.painter()
        .rect_stroke(rect, RADIUS, (1.0, tint(0.5)), inside);
    let font = bold_font(ui, 11.0);
    let text = ui
        .painter()
        .layout_no_wrap(name.to_owned(), font, look.accent);
    let start = rect.center().x - (text.size().x + 20.0) / 2.0;
    let mark = egui::pos2(start + 6.5, rect.center().y);
    marks::paint_named(ui, "github", mark, 13.0, look.accent);
    let at = egui::pos2(start + 20.0, rect.center().y - text.size().y / 2.0);
    ui.painter().galley(at, text, look.accent);
    button.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn window_tabs(ui: &mut Ui, selected: WindowSection, surfaces: [Option<bool>; 4]) -> WindowSection {
    use egui::{Align, EventFilter, FocusDirection, Key, Layout, Modifiers, Role, UiBuilder};

    const TAB_HEIGHT: f32 = 54.0;
    let language = desktop_locale::language(ui);
    let small = super::system::has_small_windows();
    let shown =
        |section| small || !matches!(section, WindowSection::EdgeDock | WindowSection::Bubble);
    // Each tab with the dot that says whether it is on.
    let tabs: Vec<_> = (WindowSection::TABS.into_iter().zip(surfaces))
        .filter(|((section, ..), _)| shown(*section))
        .collect();
    let spacing = 5.0;
    ui.spacing_mut().item_spacing.x = spacing;
    let available = ui.available_width();
    let width = ((available + spacing) / tabs.len() as f32 - spacing).max(1.0);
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
            .layout(Layout::left_to_right(Align::Center))
            .accessibility_role(Role::TabList),
        |ui| {
            for (index, &((section, key, short), on)) in tabs.iter().enumerate() {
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
                                .then_some(tabs[index].0.0)
                        })
                    }) {
                        focus = Some(next);
                    }
                }
                if response.clicked() {
                    focus = Some(section);
                }
                paint_window_tab(ui, section, language.text(short), &response, active);
                if let Some(on) = on {
                    let color = if on {
                        Palette::workspace(ui).success()
                    } else {
                        Look::of(ui).line(0.32)
                    };
                    let center = rect.right_top() + egui::vec2(-7.0, 7.0);
                    ui.painter().circle_filled(center, 2.5, color);
                }
            }
        },
    );
    ui.add_space(5.0);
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
) {
    use egui::{Align2, Rect, Stroke, StrokeKind, pos2, vec2};

    let look = Look::of(ui);
    let rect = response.rect;
    let painter = ui.painter_at(rect.expand(1.0));
    let (fill, border, color, mark, screen) = if selected {
        let border = look.tint(look.accent, 0.55);
        let fill = look.tint(look.accent, 0.12);
        (fill, border, look.text, look.accent, border)
    } else {
        let fill = if response.hovered() {
            look.overlay(0.06)
        } else {
            look.surface(0.2)
        };
        let mark = look.tint(look.text, 0.68);
        (fill, look.line(0.18), look.muted, mark, look.line(0.34))
    };
    let border = if response.has_focus() {
        Stroke::new(2.0, look.accent)
    } else {
        Stroke::new(1.0, border)
    };
    crate::desktop_look::bordered(&painter, rect, 10, fill, border);
    let display = Rect::from_min_size(rect.center_top() + vec2(-17.0, 8.0), vec2(34.0, 22.0));
    let taskbar = Rect::from_min_max(pos2(display.left(), display.bottom() - 4.0), display.max);
    painter.rect_filled(display, 4, look.line(0.06));
    painter.rect_filled(taskbar, 2, look.line(0.16));
    painter.rect_stroke(display, 4, Stroke::new(1.0, screen), StrokeKind::Inside);
    let (center, size) = match section {
        WindowSection::Main => ((17.0, 12.0), (18.0, 10.0)),
        WindowSection::EdgeDock => ((31.0, 13.0), (4.0, 14.0)),
        WindowSection::Bubble => ((17.0, 11.0), (13.0, 5.0)),
        WindowSection::Tray => ((25.0, 19.5), (11.0, 2.0)),
    };
    let mark_rect = Rect::from_center_size(display.min + center.into(), size.into());
    painter.rect_filled(mark_rect, 2, mark);
    let size = egui::TextStyle::Small.resolve(ui.style()).size + 0.25;
    let text = egui::WidgetText::from(RichText::new(label).size(size).color(color));
    let text = text.into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        rect.width() - 6.0,
        egui::TextStyle::Small,
    );
    let text_rect =
        Align2::CENTER_CENTER.anchor_size(pos2(rect.center().x, rect.bottom() - 12.5), text.size());
    painter.galley(text_rect.min, text, color);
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
    fn window_tabs_share_one_row_at_compact_width() {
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
            assert_eq!(top("Tray"), main);
        }
    }
}
