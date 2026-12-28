//! The Trends view: usage over time as bars, above four readings for the date range.

use super::activity_home::{CalendarMetric, centered, chart_key_delta, chart_tooltip};
use super::{ChartDay, Period, TrayApp, dashboard, detail_tokens, home, motion, overflow_text};
use crate::desktop_locale::{self, Text, phrase};
use crate::desktop_look::{Look, bold};
use chrono::{Datelike, NaiveDate};
use eframe::egui::{self, Align2, Rect, RichText, Sense, Ui, pos2, vec2};

const GAP: f32 = 10.0;
/// The chart takes the free height, but never less than this.
const PLOT: f32 = 90.0;

struct Trends {
    period: Period,
    bars: Vec<(NaiveDate, u128)>,
    prices: std::collections::BTreeMap<NaiveDate, (f64, u128)>,
    display: super::currency::Display,
    active_days: Option<usize>,
    streak: usize,
    active_ms: Option<u64>,
    peak: Option<u128>,
    /// Why days may be missing.
    warning: Option<&'static str>,
    loading: bool,
}

impl TrayApp {
    pub(super) fn trends_ui(&mut self, ui: &mut Ui) {
        self.sync_detail_visibility(ui.ctx());
        let trends = self.trends();
        let opened = egui::ScrollArea::vertical()
            .id_salt("trends")
            .auto_shrink([false, false])
            .show(ui, |ui| trends.show(ui));
        if opened.inner {
            self.open_dashboard_window(ui.ctx());
        }
    }

    fn trends(&self) -> Trends {
        let period = self.period;
        let usage = self.current_usage();
        let fresh = self.usage_freshness();
        let lifetime = self.lifetime_overview.as_deref();
        let lifetime = dashboard::verified_lifetime_overview(usage, fresh, lifetime)
            .filter(|report| report.dates_complete);
        let dates = lifetime.map(|report| report.active_dates.as_ref());
        let others = Some(&self.all_devices);
        let activity =
            self.activity_view
                .home(usage.today, usage.history, usage.snapshot, dates, others);
        let days = usage.days(period);
        let priced = usage.detail_for_period(period, fresh, &self.retained_history_days);
        let priced = priced.pricing.is_some();
        let counts = dashboard::overview_metrics(usage, period, &days, fresh, priced, lifetime);
        let active_days = activity.count(&activity.days, home::ActiveDaysRange::AllTime);
        let known = self
            .all_devices
            .prices(lifetime.map(|report| &report.activity_prices));
        let metric = CalendarMetric::Cost(known);
        let mut prices = std::collections::BTreeMap::new();
        for day in &activity.days {
            let Some(total) = day.total() else { continue };
            let (usd, unpriced) = metric.known_cost(day).unwrap_or((0.0, total));
            let date = if matches!(period, Period::Today | Period::Month) {
                day.date
            } else {
                day.date.with_day(1).unwrap_or(day.date)
            };
            let price = prices.entry(date).or_insert((0.0, 0));
            price.0 += usd;
            price.1 += unpriced;
        }
        Trends {
            period,
            bars: bars(period, &activity.days),
            prices,
            display: self.currency.display(),
            active_days: active_days.map(|(_, days)| days),
            streak: super::activity::activity_streaks(&activity.days)[0],
            active_ms: counts.active_ms,
            peak: match period {
                Period::AllTime => lifetime.map(|report| {
                    // The other devices can have made another day the largest one.
                    let days = activity.days.iter().filter_map(ChartDay::total);
                    days.max().unwrap_or(0).max(report.peak_tokens)
                }),
                _ => {
                    let days = usage.with(&self.all_devices).days(period);
                    days.iter().filter_map(ChartDay::total).max()
                }
            },
            warning: activity.warning,
            loading: !activity.ready,
        }
    }
}

/// Today shows the last seven days, This Month its days with usage, and other ranges whole months.
fn bars(period: Period, days: &[ChartDay]) -> Vec<(NaiveDate, u128)> {
    let totals = || days.iter().map(|day| (day.date, day.total().unwrap_or(0)));
    let Some(today) = days.last().map(|day| day.date) else {
        return Vec::new();
    };
    if totals().all(|(_, total)| total == 0) {
        return Vec::new();
    }
    let month = |date: NaiveDate| date.with_day(1).unwrap_or(date);
    match period {
        Period::Today => totals().skip(days.len().saturating_sub(7)).collect(),
        Period::Month => totals()
            .filter(|(date, total)| *total > 0 && month(*date) == month(today))
            .collect(),
        _ => {
            // The history can start inside a month, which would look like a quiet one.
            let whole = days
                .iter()
                .position(|day| day.date.day() == 1)
                .unwrap_or_default();
            let mut months: Vec<(NaiveDate, u128)> = Vec::new();
            for (date, total) in totals().skip(whole).filter(|(_, total)| *total > 0) {
                match months.last_mut() {
                    Some((last, sum)) if *last == month(date) => *sum += total,
                    _ => months.push((month(date), total)),
                }
            }
            months
        }
    }
}

/// A size in the design, at the chosen text size.
fn size(ui: &Ui, points: f32) -> f32 {
    egui::TextStyle::Body.resolve(ui.style()).size * points / 11.0
}

impl Trends {
    fn monthly(&self) -> bool {
        !matches!(self.period, Period::Today | Period::Month)
    }

    fn date(&self, date: NaiveDate) -> String {
        date.format(if self.monthly() { "%Y-%m" } else { "%Y-%m-%d" })
            .to_string()
    }

    /// Returns true when the Dashboard window should open.
    fn show(&self, ui: &mut Ui) -> bool {
        let look = Look::of(ui);
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.set_max_width(ui.available_width() - 2.0);
        ui.add_space(2.0);
        let empty = self.bars.is_empty();
        let title = if empty {
            self.warning.unwrap_or(if self.loading {
                phrase(ui, "Scanning usage history…")
            } else {
                phrase(ui, "No usage history yet")
            })
        } else if self.monthly() {
            phrase(ui, "By month")
        } else if self.period == Period::Month {
            phrase(ui, "This month")
        } else {
            phrase(ui, "Last 7 days")
        };
        let height = size(ui, 11.0) * 1.35;
        let width = ui.available_width();
        let (line, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let text = if empty {
            RichText::new(phrase(ui, title))
        } else {
            RichText::new(title.to_uppercase()).extra_letter_spacing(0.44)
        };
        let text = text.color(look.text.gamma_multiply(0.6));
        overflow_text::show(ui, line.with_max_x(line.right() - 20.0), text);
        if !empty {
            // An arrow with a filled head, as a font draws it.
            let at = |x, y| line.right_center() + vec2(x, y);
            let color = look.text.gamma_multiply(0.45);
            let painter = ui.painter();
            painter.line_segment([at(-8.5, 5.0), at(-3.0, -0.5)], (1.0, color));
            let head = vec![at(-5.0, -1.5), at(-1.5, -1.5), at(-1.5, 2.0)];
            let none = egui::Stroke::NONE;
            painter.add(egui::Shape::convex_polygon(head, color, none));
            if let Some(warning) = self.warning {
                ui.small(RichText::new(phrase(ui, warning)).color(look.muted));
            }
        }
        ui.add_space(GAP);

        let axis = size(ui, 10.0) * 1.35;
        let card = size(ui, 16.0) * 1.2 + 2.0 + size(ui, 10.0) * 1.2 + 16.0;
        let below = GAP + axis + GAP + 2.0 * card + 8.0;
        let plot = (ui.available_height() - below).max(PLOT);
        let opened = if empty {
            blank_plot(ui, plot, look);
            false
        } else {
            self.plot(ui, plot, look)
        };
        ui.add_space(GAP - 1.0);
        let (labels, _) = ui.allocate_exact_size(vec2(width, axis), Sense::hover());
        if let (Some(first), Some(last)) = (self.bars.first(), self.bars.last()) {
            let format = if self.monthly() { "%Y-%m" } else { "%-m/%-d" };
            let font = egui::FontId::proportional(size(ui, 10.0));
            let color = look.text.gamma_multiply(0.45);
            let label = |at, align, date: NaiveDate| {
                let text = date.format(format).to_string();
                ui.painter().text(at, align, text, font.clone(), color)
            };
            let labels = labels.shrink2(vec2(4.0, 0.0));
            label(labels.left_center(), Align2::LEFT_CENTER, first.0);
            label(labels.right_center(), Align2::RIGHT_CENTER, last.0);
        }
        ui.add_space(GAP);
        self.readings(ui, card, look);
        opened
    }

    fn plot(&self, ui: &mut Ui, height: f32, look: Look) -> bool {
        let language = desktop_locale::language(ui);
        let (outer, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        let chart = outer.shrink2(vec2(4.0, 6.0));
        let last = self.bars.len() - 1;
        let slot = chart.width() / self.bars.len() as f32;
        let picked = ui.data(|data| data.get_temp::<NaiveDate>(response.id));
        let picked = picked.and_then(|date| self.bars.iter().position(|bar| bar.0 == date));
        let mut active = response.hover_pos().map(|pos| {
            let index = ((pos.x - chart.left()) / slot).max(0.0) as usize;
            index.min(last)
        });
        if response.has_focus() {
            let from = picked.unwrap_or(last);
            let chosen = chart_key_delta(ui, response.id, |key| match key {
                egui::Key::ArrowLeft => Some(from.saturating_sub(1)),
                egui::Key::ArrowRight => Some((from + 1).min(last)),
                egui::Key::Home => Some(0),
                egui::Key::End => Some(last),
                _ => None,
            })
            .unwrap_or(from);
            ui.data_mut(|data| data.insert_temp(response.id, self.bars[chosen].0));
            active = active.or(Some(chosen));
        }
        let (date, total) = self.bars[active.unwrap_or(last)];
        let (usd, unpriced) = self.prices.get(&date).copied().unwrap_or((0.0, total));
        let cost = self.display.localized_cost(language, usd, total, unpriced);
        let date = self.date(date);
        response.widget_info(|| {
            let open = language.phrase("Open dashboard");
            let tokens = language.text(Text::Tokens);
            let name = format!(
                "{open} · {date} · {} {tokens} · {cost}",
                language.count(total)
            );
            egui::WidgetInfo::labeled(egui::Role::Button, true, name)
        });
        if response.hovered() {
            ui.painter().rect_filled(outer, 8, look.overlay(0.05));
        }
        if response.has_focus() {
            let ring = egui::Stroke::new(1.0, look.tint(look.accent, 0.5));
            ui.painter()
                .rect_stroke(outer, 8, ring, egui::StrokeKind::Inside);
        }

        let color = super::appearance::Palette::workspace(ui).chart_bar;
        let peak = self.bars.iter().map(|bar| bar.1).max().unwrap_or(0).max(1);
        let animated = motion::watched(ui);
        let mut top = chart.bottom();
        for (index, (date, total)) in self.bars.iter().enumerate() {
            let left = chart.left() + slot * (index as f32 + 0.15);
            let span = left..=left + slot * 0.7;
            let share = (*total as f64 / peak as f64) as f32;
            let share = motion::bar(ui, ("trend", date), share, animated);
            if *total == 0 {
                let opacity = if index == last { 0.32 } else { 0.24 };
                let line = egui::Stroke::new(1.0, color.gamma_multiply(opacity));
                ui.painter().hline(span, chart.bottom() - 0.5, line);
                continue;
            }
            let y = chart.bottom() - chart.height() * share;
            let bar = Rect::from_x_y_ranges(span, y..=chart.bottom());
            let strong = index == last || active == Some(index);
            let fill = color.gamma_multiply(if strong { 1.0 } else { 0.5 });
            ui.painter().rect_filled(bar, 2, fill);
            if active == Some(index) {
                top = y;
            }
        }
        if let Some(index) = active {
            let tokens = detail_tokens::Mode::read(ui).compact_count(total, language);
            let bar = pos2(chart.left() + slot * (index as f32 + 0.5), top);
            chart_tooltip(&response, bar, |ui| {
                let date = RichText::new(date).color(look.muted).small();
                let cost = RichText::new(cost).color(look.muted).small();
                centered(
                    ui,
                    [bold(ui, tokens).into(), cost.into(), date.into()].into_iter(),
                );
            });
        }
        response.clicked()
    }

    fn readings(&self, ui: &mut Ui, height: f32, look: Look) {
        let language = desktop_locale::language(ui);
        let mode = detail_tokens::Mode::read(ui);
        let count = |value: usize| language.count(value);
        let empty = self.bars.is_empty();
        let rows = [
            ("Active days", self.active_days.map(count)),
            ("Current streak", Some(count(self.streak))),
            ("Active time", self.active_ms.map(dashboard::duration_label)),
            (
                "Peak day",
                self.peak.map(|peak| mode.compact_count(peak, language)),
            ),
        ];
        let (area, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), 2.0 * height + 8.0),
            Sense::hover(),
        );
        let cell = vec2((area.width() - 8.0) / 2.0, height);
        for (index, (name, value)) in rows.into_iter().enumerate() {
            let step = vec2((index % 2) as f32, (index / 2) as f32) * (cell + vec2(8.0, 8.0));
            let card = Rect::from_min_size(area.min + step, cell);
            ui.painter().rect_filled(card, 8, look.overlay(0.04));
            let inside = card.shrink2(vec2(10.0, 8.0));
            let name = phrase(ui, name);
            let value = match value {
                _ if empty => String::new(),
                Some(value) => value,
                None => "—".into(),
            };
            let label = RichText::new(name).size(size(ui, 10.0));
            let label = label.color(look.text.gamma_multiply(0.55));
            let split = inside.top() + size(ui, 16.0) * 1.2 + 1.0;
            let reading = overflow_text::inside(ui, inside.with_min_y(split + 1.0), label);
            reading.widget_info(|| {
                let text = format!("{name}: {value}");
                egui::WidgetInfo::labeled(egui::Role::Label, true, text)
            });
            let value = bold(ui, value).size(size(ui, 16.0)).color(look.text);
            overflow_text::inside(ui, inside.with_max_y(split - 1.0), value);
        }
    }
}

/// The place of the chart before there is any usage.
fn blank_plot(ui: &mut Ui, height: f32, look: Look) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let rect = rect.shrink2(vec2(4.0, 6.0));
    let mut fade = egui::Mesh::default();
    let top = rect.bottom() - rect.height() * 0.7;
    fade.colored_vertex(pos2(rect.left(), top), egui::Color32::TRANSPARENT);
    fade.colored_vertex(pos2(rect.right(), top), egui::Color32::TRANSPARENT);
    fade.colored_vertex(rect.right_bottom(), look.line(0.06));
    fade.colored_vertex(rect.left_bottom(), look.line(0.06));
    fade.add_triangle(0, 1, 2);
    fade.add_triangle(0, 2, 3);
    ui.painter().add(egui::Shape::mesh(fade));
    let line = egui::Stroke::new(1.0, look.line(0.12));
    ui.painter().hline(rect.x_range(), rect.bottom(), line);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::core_counts;
    use eframe::egui::{Context, Event, Key, Modifiers, Pos2, RawInput, Shape};

    fn day(date: &str, tokens: u64) -> ChartDay {
        ChartDay {
            other_tokens: 0,
            date: date.parse().unwrap(),
            tokens: Some(core_counts(tokens, 0)),
        }
    }

    fn history(used: &[(&str, u64)]) -> Vec<ChartDay> {
        let first: NaiveDate = "2026-10-20".parse().unwrap();
        let used = |date: &str| used.iter().find(|day| day.0 == date).map_or(0, |day| day.1);
        let days = first.iter_days().take(65).map(|date| date.to_string());
        days.map(|date| day(&date, used(&date))).collect()
    }

    #[test]
    fn each_range_has_its_own_bars() {
        let days = history(&[
            ("2026-10-25", 5),
            ("2026-11-03", 10),
            ("2026-11-20", 20),
            ("2026-12-02", 30),
            ("2026-12-23", 40),
        ]);
        let shown = |period| {
            let bars = bars(period, &days).into_iter();
            bars.map(|(date, total)| (date.to_string(), total))
                .collect::<Vec<_>>()
        };
        let week = shown(Period::Today);
        assert_eq!(week.len(), 7);
        assert_eq!(week[0], ("2026-12-17".into(), 0));
        assert_eq!(week[6], ("2026-12-23".into(), 40));
        assert_eq!(
            shown(Period::Month),
            [("2026-12-02".into(), 30), ("2026-12-23".into(), 40)]
        );
        // October has only its last days here, so it isn't a month to compare.
        for period in [Period::AllTime, Period::Yesterday, Period::Last30] {
            assert_eq!(
                shown(period),
                [("2026-11-01".into(), 30), ("2026-12-01".into(), 70)]
            );
        }
        assert!(bars(Period::Today, &history(&[])).is_empty());
        assert!(bars(Period::AllTime, &[]).is_empty());
    }

    struct Window {
        ctx: Context,
        width: f32,
        zoom: f32,
        trends: Trends,
        opened: bool,
        name: Option<String>,
        texts: Vec<(String, Rect)>,
        time: f64,
    }

    impl Window {
        fn new(width: f32, zoom: f32, period: Period, used: &[(&str, u64)]) -> Self {
            let ctx = Context::default();
            ctx.enable_accesskit();
            Self {
                ctx,
                width,
                zoom,
                trends: Trends {
                    period,
                    bars: bars(period, &history(used)),
                    prices: Default::default(),
                    display: super::super::currency::Settings::open(std::path::Path::new(
                        "fixture",
                    ))
                    .display(),
                    active_days: Some(1_234),
                    streak: 365,
                    active_ms: Some(987_654_321),
                    peak: Some(987_654_321),
                    warning: None,
                    loading: false,
                },
                opened: false,
                name: None,
                texts: Vec::new(),
                time: 0.0,
            }
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.1;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.width, 480.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut output = self.ctx.run_ui(input, |ui| {
                for font in ui.style_mut().text_styles.values_mut() {
                    font.size *= self.zoom;
                }
                self.opened = self.trends.show(ui);
                assert!(ui.min_rect().right() <= self.width);
            });
            output.textures_delta.clear();
            let nodes = output.platform_output.accesskit_update.unwrap().nodes;
            let mut nodes = nodes.into_iter().map(|(_, node)| node);
            self.name = nodes
                .find(|node| node.role() == egui::accesskit::Role::Button)
                .and_then(|node| node.label().map(str::to_owned));
            let texts = output.shapes.iter().filter_map(|shape| match &shape.shape {
                Shape::Text(text) => Some((
                    text.galley.text().to_owned(),
                    text.galley.rect.translate(text.pos.to_vec2()),
                )),
                _ => None,
            });
            self.texts = texts.collect();
        }

        fn key(&mut self, key: Key) {
            for pressed in [true, false] {
                self.frame(vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }]);
            }
        }
    }

    #[test]
    fn the_keyboard_reads_each_day_and_opens_the_dashboard() {
        let used = [("2026-12-20", 1_200), ("2026-12-23", 40)];
        let mut window = Window::new(340.0, 1.0, Period::Today, &used);
        window.frame(vec![]);
        let name = "Open dashboard · 2026-12-23 · 40 tokens · No pricing available";
        assert_eq!(window.name.as_deref(), Some(name));
        window.key(Key::Tab);
        for _ in 0..3 {
            window.key(Key::ArrowLeft);
        }
        window.frame(vec![]);
        let name = "Open dashboard · 2026-12-20 · 1,200 tokens · No pricing available";
        assert_eq!(window.name.as_deref(), Some(name));
        assert!(window.texts.iter().any(|(text, _)| text == "2026-12-20"));
        window.key(Key::Home);
        assert!(window.name.as_deref().unwrap().contains("2026-12-17 · 0"));
        window.frame(vec![Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        assert!(window.opened);
        window.key(Key::Escape);
        window.frame(vec![]);
        assert!(!window.texts.iter().any(|(text, _)| text == "2026-12-17"));
    }

    #[test]
    fn the_readings_fit_narrow_windows_in_every_language() {
        let root = tempfile::tempdir().unwrap();
        for language in desktop_locale::Language::CHOICES {
            for (width, zoom) in [(212.5, 1.2), (320.0, 1.0), (340.0, 1.2)] {
                for used in [&[("2026-12-23", 40)][..], &[]] {
                    let mut window = Window::new(width, zoom, Period::AllTime, used);
                    desktop_locale::Settings::open(root.path(), &window.ctx, true)
                        .choose(language, &window.ctx);
                    window.frame(vec![]);
                    window.frame(vec![]);
                    for (text, rect) in &window.texts {
                        let place = format!("{language:?}, {width}, {text}: {rect:?}");
                        assert!(rect.bottom() <= 480.0, "{place}");
                        assert!(rect.left() >= 0.0, "{place}");
                    }
                    let blank = used.is_empty();
                    let shows = |text: &str| window.texts.iter().any(|(shown, _)| shown == text);
                    assert_ne!(shows(&language.count(365)), blank);
                    assert_eq!(shows(language.phrase("No usage history yet")), blank);
                }
            }
        }
    }
}
