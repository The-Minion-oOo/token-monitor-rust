//! The title bar, total and cost that every view shares.

use super::billing_widget::Scope;
use super::currency;
use super::date_control::DateControl;
use super::display_options::{Numbers, Options};
use super::number_roll::{self, Reading};
use super::*;
use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::display;

const SAVE_ERROR: &str = "Could not remember the date range.";

/// The number and price above a view, for the same usage as the view itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Headline {
    pub(super) tokens: Option<u128>,
    /// An estimate in USD with the tokens it leaves out, or why there is none.
    pub(super) cost: Result<(f64, u128), &'static str>,
    pub(super) devices: Devices,
}

/// Sessions, Projects and the Dashboard list the work of this computer.
fn lists_own_work(view: Page) -> bool {
    matches!(view, Page::Sessions | Page::Projects | Page::Dashboard)
}

/// Whose usage a total is, where more than one device could be meant.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Devices {
    #[default]
    Unnamed,
    This,
    All {
        count: usize,
        /// A device didn't report this range.
        partial: bool,
    },
}

impl Headline {
    pub(super) fn new(usage: &RangeUsage<'_>, no_cost: &'static str) -> Self {
        Self {
            tokens: usage.tokens(),
            cost: usage
                .pricing
                .map(ModelReport::pricing_totals)
                .ok_or(no_cost),
            devices: (usage.shared).map_or(Devices::Unnamed, |shared| Devices::All {
                count: shared.devices,
                partial: shared.missing > 0,
            }),
        }
    }

    /// Whether there is usage and not a single price for it.
    fn lacks_prices(self) -> bool {
        self.cost
            .is_ok_and(|(usd, unpriced)| usd == 0.0 && unpriced > 0)
    }

    pub(super) fn cost_text(
        self,
        currency: currency::Display,
        language: Language,
    ) -> Option<String> {
        let (usd, unpriced) = self.cost.ok()?;
        Some(currency.localized_cost(language, usd, self.tokens?, unpriced))
    }

    /// `compact` is the short form beside the number. `actions` are the view's own
    /// buttons, from the right edge of the price.
    pub(super) fn show<R>(
        self,
        ui: &mut Ui,
        period: Period,
        compact: Option<&str>,
        currency: currency::Display,
        actions: impl FnOnce(&mut Ui) -> R,
    ) -> R {
        let look = Look::of(ui);
        let language = desktop_locale::language(ui);
        let frame = egui::Frame::new().inner_margin(egui::Margin::symmetric(2, 0));
        frame
            .show(ui, |ui| {
                // Pulling at the total moves the window.
                ui.style_mut().interaction.selectable_labels = false;
                let spacing = std::mem::take(&mut ui.spacing_mut().item_spacing.y);
                let mut title = language.text(Text::TotalTokens).to_owned();
                let whose = match self.devices {
                    Devices::Unnamed => None,
                    Devices::This => Some(phrase(ui, "This device").to_owned()),
                    Devices::All { count, .. } => {
                        Some(fill(ui, "{count} devices", &[("count", &count)]))
                    }
                };
                if let Some(whose) = whose {
                    title = format!("{title} · {}", whose.to_uppercase());
                }
                ui.add(egui::Label::new(RichText::new(title).color(look.muted)).truncate());
                ui.add_space(6.5);
                self.number(ui, period, compact, language);
                ui.add_space(4.5);
                // Buttons are taller than the price, and reach over the space around it.
                let line = ui.available_rect_before_wrap();
                let line = line.with_max_y(line.top() + cost_size(ui).max(14.0));
                let area = egui::UiBuilder::new()
                    .scope_id(egui::Id::unique("headline-actions"))
                    .max_rect(
                        line.expand2(egui::vec2(0.0, 7.0))
                            .translate(egui::vec2(0.0, 3.0)),
                    )
                    .layout(egui::Layout::right_to_left(egui::Align::Center));
                let mut area = ui.new_child(area);
                area.spacing_mut().item_spacing.x = 0.0;
                let result = actions(&mut area);
                let used = area.min_rect().width();
                let room = line.width() - if used > 0.0 { used + 8.0 } else { 0.0 };
                ui.scope(|ui| {
                    ui.set_max_width(room);
                    ui.spacing_mut().item_spacing.y = spacing;
                    self.price(ui, currency, language);
                });
                ui.add_space(12.0);
                result
            })
            .inner
    }

    /// The exact total, as large as the window allows.
    fn number(self, ui: &mut Ui, period: Period, compact: Option<&str>, language: Language) {
        let look = Look::of(ui);
        let body = egui::TextStyle::Body.resolve(ui.style()).size;
        let room = ui.available_width();
        // It keeps its size when the other texts grow.
        let size = 11.0 * ((room + 28.0) / 100.0).clamp(30.0 / 11.0, 46.0 / 11.0);
        let id = egui::Id::unique("headline-number");
        let [text, shown] = self.tokens.map_or(["—".into(), "—".into()], |tokens| {
            let counts = Options::of(ui.ctx()).numbers == Numbers::Count;
            let animated = counts && motion::watched(ui);
            let shown = motion::count(ui, id, tokens, period, animated);
            [tokens, shown].map(|tokens| language.count(tokens))
        });
        let layout = |ui: &Ui, text: &str, size: f32| {
            let text = display(ui, text).size(size).line_height(Some(size * 1.05));
            egui::WidgetText::from(text.color(look.text)).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            )
        };
        let mut size = size;
        // The size stays the same while the number counts.
        let longest = if shown.len() > text.len() {
            &shown
        } else {
            &text
        };
        let width = layout(ui, longest, size).size().x;
        if width > room {
            size = (size * room / width).floor();
        }
        let whole = layout(ui, &shown, size);
        let rolls = self.tokens.map(|value| {
            let place = ui.next_widget_position();
            let reading = Reading {
                id: id.with("roll"),
                value,
                text: &text,
            };
            let layout = |text: &str| layout(ui, text, size);
            let rolls = number_roll::rolls(ui);
            number_roll::show(ui, &reading, period, look.text, rolls, layout, |_| place)
        });
        let number = if rolls == Some(true) {
            ui.allocate_exact_size(whole.size(), egui::Sense::hover()).1
        } else {
            ui.label(whole)
        };
        number.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &text));
        let row = number.rect;
        let Some(compact) = compact else { return };
        // Beside the number, on its baseline, or below it when there is no room.
        let text = RichText::new(format!("≈ {compact}")).size(body * 13.0 / 11.0);
        let text = egui::WidgetText::from(text.color(look.muted)).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
        if row.width() + 8.0 + text.size().x > room {
            ui.add_space(2.0);
            ui.label(text);
            return;
        }
        // The room under the letters of the number, less that of the smaller ones.
        let drop = size * 0.2 - body * 0.2 - 4.0;
        let corner = row.right_bottom() + egui::vec2(8.0, -drop - text.size().y);
        // The line below keeps its distance to the number.
        let mut beside = ui.new_child(
            egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(corner, text.size())),
        );
        beside.label(text);
    }

    fn price(self, ui: &mut Ui, currency: currency::Display, language: Language) {
        match (self.cost, self.cost_text(currency, language)) {
            (Ok((usd, unpriced)), Some(text)) => {
                show_cost_metric(ui, (&text, usd, unpriced, currency))
            }
            (Err(reason), _) if self.tokens.is_some() => {
                let reason = RichText::new(phrase(ui, reason)).size(cost_size(ui));
                ui.label(reason.color(Look::of(ui).readable()));
            }
            _ => {
                ui.label(RichText::new("—").size(cost_size(ui)));
            }
        }
    }
}

/// A view with its own report uses that report's total once it's there.
fn headline(
    view: Page,
    today: NaiveDate,
    sessions: &SessionView,
    projects: &ProjectView,
    usage: impl FnOnce() -> Headline,
) -> Headline {
    match view {
        Page::Sessions => sessions.headline(today),
        Page::Projects => projects.headline(today),
        _ => None,
    }
    .unwrap_or_else(usage)
}

impl TrayApp {
    /// The view on screen, or the one behind Settings.
    pub(super) fn shown_view(&self) -> Page {
        if self.page == Page::Settings {
            self.workspace_views.return_view(self.settings.return_to)
        } else {
            self.page
        }
    }

    /// Whether the shared total describes this view. Plugins have their own pages, and
    /// sessions read from a Hub have their own range.
    fn has_headline(&self, view: Page) -> bool {
        view != Page::Plugins && !(view == Page::Sessions && self.hub_receiver.remote_sessions())
    }

    /// The date range that a view shows.
    pub(super) fn view_period(&self, view: Page) -> Period {
        if view == Page::Sessions {
            self.session_view.selected_period()
        } else {
            self.period
        }
    }

    /// Changes the date range everywhere.
    pub(super) fn set_period(&mut self, period: Period) {
        self.period = period;
        self.project_view.range = period.into();
        self.session_view.set_range(period.session_range());
    }

    pub(super) fn title_bar(&mut self, ui: &mut Ui) {
        // The speed of this computer has no place above other people.
        let own = self.page != Page::Leaderboard;
        self.chrome.rate = own.then(|| self.average_rate()).flatten();
        self.chrome.move_handle(ui);
        self.title_and_dates(ui);
        chrome::Chrome::end_handle(ui);
        if self.chrome.rate_clicked {
            self.home_settings.switch_rate_unit();
            ui.ctx().request_repaint();
        }
    }

    fn title_and_dates(&mut self, ui: &mut Ui) {
        let person = self.shows_person();
        if self.page == Page::Settings || person || !self.has_headline(self.page) {
            self.chrome.header(ui);
            ui.add_space(5.0);
            return;
        }
        if self.page == Page::Leaderboard {
            let tabs = leaderboard::Leaderboard::tabs(desktop_locale::language(ui));
            let width = tabs.width(ui);
            self.chrome.home_header(ui, width, |ui| {
                let mut page = self.leaderboard.lock().expect("Leaderboard");
                page.choose_span(ui, &tabs);
            });
            ui.add_space(15.0);
            return;
        }
        if self.page == Page::Subscriptions {
            let tabs = Scope::tabs(desktop_locale::language(ui));
            let width = tabs.width(ui);
            let mut billing = self.billing.lock().expect("Billing");
            self.chrome.home_header(ui, width, |ui| {
                tabs.show(ui, billing.scope(), |_, _| ());
            });
            ui.add_space(15.0);
            return;
        }
        let mut period = self.view_period(self.page);
        if self.page != Page::Sessions {
            period = self.home_settings.visible_range(period);
        }
        let mut chosen = period;
        let dates = DateControl::new(
            self.home_settings.date_tabs(),
            period,
            self.home_settings.middle_range(),
        );
        let width = dates.width(ui);
        let mut remembered = None;
        self.chrome.home_header(ui, width, |ui| {
            remembered = dates.show(ui, &mut chosen);
        });
        if chosen != period || self.page != Page::Sessions {
            self.set_period(chosen);
        }
        if let Some(period) = remembered {
            if self.home_settings.remember_middle_range(period).is_err() {
                self.message = Some(SAVE_ERROR);
            } else if self.message == Some(SAVE_ERROR) {
                self.message = None;
            }
        }
        ui.add_space(15.0);
    }

    fn period_headline(&self, usage: UsageView<'_>, period: Period) -> Headline {
        let usage =
            usage.detail_for_period(period, self.usage_freshness(), &self.retained_history_days);
        let reading = self.recent_models.is_none() && period != Period::AllTime;
        let no_cost = if let Some(error) = self.recent_models_error {
            error
        } else if reading {
            "Reading model usage…"
        } else {
            Language::English.text(Text::CostUnavailable)
        };
        Headline::new(&usage, no_cost)
    }

    fn headline(&self, view: Page) -> Headline {
        let own = self.lists_own_work(view);
        let usage = || self.period_headline(self.usage_for_headline(view), self.view_period(view));
        if !own && lists_own_work(view) {
            // The list has every device, like the total of the other views.
            return usage();
        }
        let mut headline = headline(
            view,
            Local::now().date_naive(),
            &self.session_view,
            &self.project_view,
            usage,
        );
        if own && self.all_devices.any() {
            headline.devices = Devices::This;
        }
        headline
    }

    /// Whether the list of a view leaves out the other devices.
    fn lists_own_work(&self, view: Page) -> bool {
        let joined = match view {
            Page::Sessions => self.session_view.joined.is_some(),
            Page::Projects => self.project_view.joined.is_some(),
            _ => false,
        };
        lists_own_work(view) && !joined
    }

    pub(super) fn usage_for_headline(&self, view: Page) -> UsageView<'_> {
        if self.lists_own_work(view) {
            self.current_usage()
        } else {
            self.all_usage()
        }
    }

    pub(super) fn headline_ui(&mut self, ui: &mut Ui, view: Page) {
        if !self.has_headline(view) {
            return;
        }
        if view == Page::Subscriptions {
            let frame = self.billing_frame();
            self.billing.lock().expect("Billing").hero(ui, frame);
            return;
        }
        if view == Page::Leaderboard {
            let mut page = self.leaderboard.lock().expect("Leaderboard");
            page.headline(ui, self.currency.display());
            return;
        }
        let headline = self.headline(view);
        let language = desktop_locale::language(ui);
        let compact = headline
            .tokens
            .and_then(|tokens| self.appearance.compact_token_total(tokens, language));
        let currency = self.currency.display();
        let on_screen = self.page == view;
        let period = self.view_period(view);
        let actions = on_screen && !self.offers_way_back();
        headline.show(ui, period, compact.as_deref(), currency, |ui| {
            if actions {
                self.list_actions(ui, headline);
            }
        });
        if on_screen {
            self.offer_prices(ui, headline);
            self.usage_notes(ui, view, headline);
            self.report_headline(ui, view, headline);
        }
    }

    /// The order and the search of a list. They share a line with the way back while that is
    /// there, and stand beside the price otherwise.
    fn list_actions(&mut self, ui: &mut Ui, headline: Headline) {
        match self.page {
            Page::Sessions => self.session_view.actions(ui),
            Page::Projects => self.project_view.actions(ui),
            Page::Models if headline.cost.is_ok() => self.models_view.actions(ui),
            _ => {}
        }
    }

    /// Whether the leaderboard shows one person instead of the ranking.
    fn shows_person(&self) -> bool {
        self.page == Page::Leaderboard
            && self.leaderboard.lock().expect("Leaderboard").shows_person()
    }

    fn offers_way_back(&self) -> bool {
        let person = self.shows_person();
        self.opened_from_home && !person && self.page != Page::Usage
    }

    /// A new installation gets the price lists after its setup. An earlier one, or one that
    /// turned them off, only when asked to.
    fn offer_prices(&mut self, ui: &mut Ui, headline: Headline) {
        if !headline.lacks_prices() || self.collection_settings.auto_prices() {
            return;
        }
        ui.add_space(-6.0);
        let get = ui.small_button(phrase(ui, "Get prices")).on_hover_text(phrase(
            ui,
            "Downloads public price lists and refreshes them every hour. Nothing about your usage is sent.",
        ));
        ui.add_space(8.0);
        if get.clicked() {
            self.start_prices();
        }
    }

    /// Gets the price lists now, and again whenever they are an hour old.
    pub(super) fn start_prices(&mut self) {
        self.collection_settings.set_auto_prices(true);
        self.collector
            .schedule_prices(self.collection_settings.auto_prices());
        self.refreshing_prices = true;
        self.price_message = Some("Downloading pricing catalogs…");
        self.collector.refresh_prices();
    }

    /// The way back after opening a view from Home. Returns true once Home is on screen.
    pub(super) fn back_row(&mut self, ui: &mut Ui) -> bool {
        if !self.offers_way_back() {
            return false;
        }
        let headline = self.headline(self.page);
        ui.add_space(-6.0);
        let back = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let back = back_button(ui);
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| self.list_actions(ui, headline));
            back
        });
        let back = back.inner;
        ui.add_space(4.0);
        if !back.clicked() {
            return false;
        }
        self.set_page(Page::Usage, ui.ctx());
        true
    }

    /// What is missing from the total, or still on its way.
    fn usage_notes(&self, ui: &mut Ui, view: Page, headline: Headline) {
        if matches!(view, Page::Sessions | Page::Projects) {
            return;
        }
        let saved = self.snapshot_saved && self.snapshot.is_some();
        let range_error = match self.period {
            Period::Today => None,
            Period::AllTime => self.lifetime_error,
            _ => self.history_error,
        };
        let mut notes: Vec<_> = [self.message, range_error]
            .into_iter()
            .flatten()
            .map(|note| phrase(ui, note).to_owned())
            .collect();
        if saved && self.period != Period::Yesterday {
            notes.insert(0, phrase(ui, "Showing saved usage for today.").to_owned());
        }
        notes.extend(self.collection_notice.clone());
        notes.extend(self.archive_notice.map(|note| phrase(ui, note).to_owned()));
        if headline.tokens.is_none() && range_error.is_none() {
            let usage = self.current_usage();
            let missing = usage.history.map(|_| {
                let days = usage.days(self.period);
                days.iter().filter(|day| day.tokens.is_none()).count()
            });
            notes.push(match (self.period, missing) {
                (Period::Today, _) => phrase(ui, "Reading local usage…").to_owned(),
                (Period::AllTime, _) => phrase(ui, "Reading All Time usage…").to_owned(),
                (_, None) => phrase(ui, "Reading daily history…").to_owned(),
                (_, Some(count)) => fill(
                    ui,
                    "Range total unavailable. Missing daily totals: {count}.",
                    &[("count", &count)],
                ),
            });
        }
        if matches!(headline.devices, Devices::All { partial: true, .. }) {
            let note = Text::DashboardPartialDevices;
            notes.push(desktop_locale::text(ui, note).to_owned());
        }
        if !lists_own_work(view) {
            notes.extend(all_devices::note(
                &self.all_devices,
                &self.hub_receiver,
                self.hub.is_some(),
                desktop_locale::language(ui),
                ui.ctx(),
            ));
        }
        if notes.is_empty() {
            return;
        }
        let color = Look::of(ui).muted;
        for note in notes {
            ui.label(RichText::new(note).color(color));
        }
        ui.add_space(6.0);
    }

    fn report_headline(&mut self, ui: &Ui, view: Page, headline: Headline) {
        if !self.benchmark || view != Page::Usage {
            return;
        }
        if self.period == Period::Today
            && let Some(total) = headline.tokens
        {
            let dark = ui.visuals().dark_mode;
            let text_size = self.appearance.text_size();
            let zoom = (ui.ctx().zoom_factor() * 100.0).round() as u8;
            let tools = self.tool_list.first_two();
            let state = Some((dark, text_size, zoom, tools.clone(), total));
            if self.reported_appearance != state {
                self.reported_appearance = state;
                emit_benchmark(BenchmarkEvent::Appearance {
                    dark,
                    text_size,
                    zoom,
                    tools,
                    total,
                });
            }
        }
        let currency = self.currency.display();
        if currency.is_converted()
            && let Some(amount) = headline.cost_text(currency, desktop_locale::language(ui))
            && self.reported_currency.as_ref() != Some(&amount)
        {
            self.reported_currency = Some(amount.clone());
            emit_benchmark(BenchmarkEvent::Currency { amount });
        }
    }
}

fn back_button(ui: &mut Ui) -> egui::Response {
    const HEIGHT: f32 = 26.0;
    let look = Look::of(ui);
    let name = phrase(ui, "Back to Home");
    let text = egui::WidgetText::from(RichText::new(name).color(egui::Color32::PLACEHOLDER));
    let text = text.into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        ui.available_width() - 24.0,
        egui::TextStyle::Body,
    );
    let size = egui::vec2(12.0 + 6.0 + text.size().x + 6.0, HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let lit = response.hovered() || response.has_focus();
    let color = if lit { look.text } else { look.muted };
    let mark = rect.left_center() + egui::vec2(4.0, 0.0);
    let mark = egui::Rect::from_center_size(mark, egui::Vec2::splat(12.0));
    paint(ui.painter(), icons::ARROW_LEFT, mark, color);
    let at = rect.left_center() + egui::vec2(18.0, -text.size().y / 2.0);
    ui.painter()
        .galley_with_override_text_color(at, text, color);
    if response.has_focus() {
        let ring = egui::Stroke::new(1.5, look.accent);
        ui.painter()
            .rect_stroke(rect, 6, ring, egui::StrokeKind::Outside);
    }
    response
}

/// A quiet button beside the total.
pub(super) fn action_button(
    ui: &mut Ui,
    icon: icons::Icon,
    text: Option<&str>,
    name: &str,
    active: bool,
) -> egui::Response {
    const ICON: f32 = 13.0;
    let look = Look::of(ui);
    let text = text.map(|text| {
        egui::WidgetText::from(RichText::new(text).color(egui::Color32::PLACEHOLDER)).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        )
    });
    let width = text
        .as_ref()
        .map_or(28.0, |text| 14.0 + ICON + 4.0 + text.size().x.ceil());
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 28.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let lit = response.hovered() || response.has_focus();
    let color = if active {
        look.accent
    } else if lit {
        look.text
    } else {
        look.muted
    };
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, 7, look.overlay(0.08));
    }
    if response.has_focus() {
        let ring = egui::Stroke::new(1.5, look.accent);
        painter.rect_stroke(rect, 7, ring, egui::StrokeKind::Inside);
    }
    let left = if text.is_some() {
        rect.left() + 7.0 + ICON / 2.0
    } else {
        rect.center().x
    };
    let mark = egui::pos2(left, rect.center().y);
    let mark = egui::Rect::from_center_size(mark, egui::Vec2::splat(ICON));
    paint(painter, icon, mark, color);
    if let Some(text) = text {
        let at = egui::pos2(mark.right() + 4.0, rect.center().y - text.size().y / 2.0);
        painter.galley_with_override_text_color(at, text, color);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::DailyTotal;
    use crate::projects::Project;
    use crate::session_history::SessionIndex;
    use crate::usage::{ModelUsage, OverviewDay, Session, SessionCost, Tokens, core_counts};
    use chrono::{Datelike, TimeZone};

    const DAY: u32 = 13;

    fn date(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2027, 1, day).unwrap()
    }

    /// A different amount for every day, so that no two ranges share a total.
    fn tokens(day: u32) -> u64 {
        1_000 << day
    }

    fn input(input: u64) -> Tokens {
        Tokens {
            input,
            ..Default::default()
        }
    }

    fn range_tokens(range: SessionRange) -> u64 {
        let (from, to) = range.bounds(date(DAY)).unwrap_or((date(1), date(DAY)));
        (1..=DAY)
            .filter(|&day| (from..=to).contains(&date(day)))
            .map(tokens)
            .sum()
    }

    fn report(range: SessionRange) -> ModelReport {
        let total = range_tokens(range);
        let usage = ModelUsage {
            tokens: input(total),
            cost_usd: total as f64 / 1e6,
            unpriced_tokens: 0,
        };
        ModelReport {
            unsorted: Default::default(),
            day: date(DAY),
            tools: [(Tool::Codex, usage)].into(),
            models: [(Tool::Codex, [("model".to_owned(), usage)].into())].into(),
            timing: None,
        }
    }

    #[test]
    fn the_total_above_every_view_is_the_total_of_that_view() {
        const PERIODS: [Period; 7] = [
            Period::Today,
            Period::Yesterday,
            Period::Week,
            Period::Last7,
            Period::Month,
            Period::Last30,
            Period::AllTime,
        ];
        let today = date(DAY);
        let snapshot = Snapshot {
            day: today,
            total: tokens(DAY),
            tools: [(Tool::Codex, input(tokens(DAY)))].into(),
            sessions: Vec::new(),
        };
        let start = today - Days::new(40);
        let history = History {
            untracked: Default::default(),
            through: today,
            days: start
                .iter_days()
                .take_while(|&day| day <= today)
                .map(|day| {
                    let used = day >= date(1);
                    let used = if used { tokens(day.day()) } else { 0 };
                    DailyTotal::new(day, core_counts(used, 0))
                })
                .collect(),
        };
        let recent = RecentModelReports {
            today: report(SessionRange::Today),
            month: report(SessionRange::ThisMonth),
            overview: (1..=DAY)
                .map(|day| {
                    let row = OverviewDay {
                        parts: [0; 4],
                        tokens: core_counts(tokens(day), 0),
                        counts: Default::default(),
                    };
                    (date(day), row)
                })
                .collect(),
            ranges: PERIODS
                .into_iter()
                .filter_map(Period::recent_detail_range)
                .map(|range| (range, report(range)))
                .collect(),
            graph_matched: true,
        };
        let lifetime = report(SessionRange::AllDates);
        let usage = UsageView::current(
            today,
            Some(&snapshot),
            Some(&history),
            Some(&recent),
            Some(&lifetime),
        );
        let fresh = export::Freshness {
            snapshot: true,
            history: true,
            recent: true,
            lifetime: true,
        };
        let session = |day: u32| Session {
            tool: Tool::Codex,
            id: format!("session-{day}"),
            last_active_ms: Some(
                Local
                    .from_local_datetime(&date(day).and_hms_opt(12, 0, 0).unwrap())
                    .single()
                    .unwrap()
                    .timestamp_millis(),
            ),
            tokens: input(tokens(day)),
            models: Default::default(),
            projects: Default::default(),
            local_cost: SessionCost {
                usd: tokens(day) as f64 / 1e6,
                unpriced: 0,
            },
            native_total: None,
            recorded_calls: None,
            metadata: Default::default(),
        };
        let index = SessionIndex::new((1..=DAY).map(session).collect(), Default::default());
        let mut sessions = SessionView {
            index: Some(index),
            ..Default::default()
        };

        for period in PERIODS {
            let range = period.session_range();
            let expected = u128::from(range_tokens(range));
            let shared = usage.detail_for_period(period, fresh, &[]);
            sessions.set_range(range);
            sessions.sync_period(today, 0);
            let mut project = Project::new(None, "Project".into());
            project.tokens = input(range_tokens(range));
            project.cost.usd = expected as f64 / 1e6;
            let projects = ProjectView {
                range: period.into(),
                report: Some(Arc::new(ProjectReport::new(
                    today,
                    period.into(),
                    vec![project],
                    core_counts(range_tokens(range), 0).map(u128::from),
                ))),
                ..Default::default()
            };

            // What each view adds up from its own rows.
            let sum = |totals: Option<ByTool<u128>>| totals.unwrap().into_iter().sum::<u128>();
            let models = shared.pricing.unwrap().models.values();
            let models = models
                .flat_map(|models| models.values())
                .map(|usage| u128::from(usage.tokens.total()))
                .sum();
            let listed = sessions.index.as_ref().unwrap().rows.iter();
            let listed = listed
                .filter_map(|row| row.coverage(range, today))
                .map(|(_, tokens)| u128::from(tokens))
                .sum();
            let listed_projects = projects.report.as_ref().unwrap().rows.iter();
            let listed_projects = listed_projects
                .map(|project| u128::from(project.tokens.total()))
                .sum();
            let views = [
                (Page::Usage, sum(usage.for_period(period).totals)),
                (Page::Tools, sum(shared.totals)),
                (Page::Models, models),
                (Page::Dashboard, sum(usage.selected_range(period).1.totals)),
                (Page::Sessions, listed),
                (Page::Projects, listed_projects),
            ];
            for (page, total) in views {
                let headline = headline(page, today, &sessions, &projects, || {
                    Headline::new(&shared, "Cost unavailable")
                });
                assert_eq!(headline.tokens, Some(total), "{page:?}, {period:?}");
                assert_eq!(total, expected, "{page:?}, {period:?}");
                let (usd, unpriced) = headline.cost.unwrap();
                assert!(
                    (usd - expected as f64 / 1e6).abs() < 1e-6,
                    "{page:?}, {period:?}"
                );
                assert_eq!(unpriced, 0);
            }
        }

        assert!(sessions.headline(today).is_some());
        assert!(sessions.headline(today + Days::new(1)).is_none());
        // A report for another range or day never stands under the selected one.
        let stale = Headline {
            tokens: Some(7),
            cost: Err("Cost unavailable"),
            devices: Devices::Unnamed,
        };
        sessions.range = SessionRange::Today;
        let projects = ProjectView::default();
        for page in [Page::Sessions, Page::Projects] {
            assert_eq!(headline(page, today, &sessions, &projects, || stale), stale);
        }
    }

    #[test]
    fn the_exact_total_and_its_price_fit_every_window() {
        let root = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(root.path()).display();
        let headline = Headline {
            tokens: Some(987_654_321_098),
            cost: Ok((1_234_567.89, 1_234_567)),
            devices: Devices::All {
                count: 12,
                partial: false,
            },
        };
        for language in Language::CHOICES {
            for (width, zoom) in [(212.5, 1.2), (320.0, 1.2), (320.0, 1.0), (900.0, 1.0)] {
                let ctx = egui::Context::default();
                desktop_locale::Settings::open(root.path(), &ctx, true).choose(language, &ctx);
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 400.0),
                    )),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(raw, |ui| {
                    for font in ui.style_mut().text_styles.values_mut() {
                        font.size *= zoom;
                    }
                    headline.show(ui, Period::Today, Some("987.7B"), currency, |ui| {
                        action_button(ui, icons::SEARCH, None, "Search", false);
                    });
                    assert!(ui.min_rect().right() <= width, "{language:?}, {width}");
                });
                output.textures_delta.clear();
                for shape in &output.shapes {
                    if let egui::Shape::Text(text) = &shape.shape {
                        let right = text.galley.rect.translate(text.pos.to_vec2()).right();
                        assert!(
                            right <= width,
                            "{language:?}, {width}: {}",
                            text.galley.text()
                        );
                    }
                }
                let exact = language.count(987_654_321_098_u128);
                assert!(output.shapes.iter().any(|shape| matches!(
                    &shape.shape,
                    egui::Shape::Text(text) if text.galley.text() == exact && !text.galley.elided
                )));
            }
        }
    }
}
