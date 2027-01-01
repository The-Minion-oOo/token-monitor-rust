mod data;
mod worker;

use crate::desktop_locale::{Language, fill, language, phrase};
use crate::desktop_look::marks::{self, Mark};
use crate::desktop_look::{Look, bold, icons, outlined, rows};
use chrono::Utc;
use data::{Health, PROVIDERS, Provider};
use eframe::egui::{
    self, Color32, Context, OpenUrl, Rect, RichText, Role, Sense, Stroke, StrokeKind, TextStyle,
    TextWrapMode, Ui, WidgetInfo, WidgetText, pos2, vec2,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use worker::{Report, Request, Source, Worker};

/// How often the time since the last check moves on.
const AGE_REFRESH: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Refresh {
    #[default]
    Manual,
    OneMinute,
    TwoMinutes,
    FiveMinutes,
    FifteenMinutes,
    ThirtyMinutes,
}

impl Refresh {
    const ALL: [Self; 6] = [
        Self::Manual,
        Self::OneMinute,
        Self::TwoMinutes,
        Self::FiveMinutes,
        Self::FifteenMinutes,
        Self::ThirtyMinutes,
    ];

    fn minutes(self) -> Option<u64> {
        Some(match self {
            Self::Manual => return None,
            Self::OneMinute => 1,
            Self::TwoMinutes => 2,
            Self::FiveMinutes => 5,
            Self::FifteenMinutes => 15,
            Self::ThirtyMinutes => 30,
        })
    }

    fn label(self) -> String {
        match self.minutes() {
            None => "Manual".into(),
            Some(1) => "Every minute".into(),
            Some(minutes) => format!("Every {minutes} minutes"),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Saved {
    enabled: bool,
    refresh: Refresh,
    hidden: Vec<String>,
    order: Vec<String>,
}

impl Saved {
    fn ordered(&self) -> Vec<usize> {
        let mut ordered = Vec::with_capacity(PROVIDERS.len());
        for id in self
            .order
            .iter()
            .map(String::as_str)
            .chain(PROVIDERS.iter().map(|provider| provider.id))
        {
            if let Some(index) = PROVIDERS.iter().position(|provider| provider.id == id)
                && !ordered.contains(&index)
            {
                ordered.push(index);
            }
        }
        ordered
    }

    fn shown(&self) -> Vec<usize> {
        self.ordered()
            .into_iter()
            .filter(|&index| !self.hidden.iter().any(|id| id == PROVIDERS[index].id))
            .collect()
    }
}

pub(crate) struct Status {
    path: PathBuf,
    source: Source,
    saved: Saved,
    settings_error: bool,
    owner: Option<crate::profile_json::DirectoryLock>,
    visible: bool,
    active: bool,
    worker: Option<Worker>,
    sequence: u64,
    pending: Option<u64>,
    previous: Option<Instant>,
    report: Option<Report>,
    unavailable: bool,
    /// Whether each service has its logo.
    pub(crate) icons: bool,
}

impl Status {
    pub(crate) fn open(profile: &Path, benchmark: bool) -> Self {
        let path = profile.join("provider-status.json");
        let saved = crate::profile_json::read(&path);
        let settings_error = saved.is_err();
        Self {
            path,
            source: if benchmark {
                Source::Fixture(profile.join("provider-status-fixture.json"))
            } else {
                Source::Public
            },
            saved: saved.unwrap_or_default(),
            settings_error,
            owner: None,
            visible: false,
            active: false,
            worker: None,
            sequence: 0,
            pending: None,
            previous: None,
            report: None,
            unavailable: false,
            icons: true,
        }
    }

    fn cancel(&mut self) {
        if self.pending.take().is_some()
            && let Some(worker) = &self.worker
        {
            worker.request.send_replace(None);
        }
    }

    fn claim(&mut self) -> bool {
        if self.owner.is_some() {
            return true;
        }
        self.owner = self.path.parent().and_then(|profile| {
            crate::profile_json::lock_directory(profile, "provider-status.lock").ok()
        });
        if self.owner.is_none() {
            return false;
        }
        let current = crate::profile_json::read(&self.path);
        self.settings_error = current.is_err();
        self.saved = current.unwrap_or_default();
        true
    }

    fn save(&mut self, next: Saved) {
        if self.saved == next {
            return;
        }
        let previous = self.saved.clone();
        if !self.claim() {
            self.settings_error = true;
            return;
        }
        if self.saved != previous {
            return;
        }
        self.settings_error = crate::profile_json::write(&self.path, &next).is_err();
        if self.settings_error {
            return;
        }
        if self.saved.enabled != next.enabled || self.saved.hidden != next.hidden {
            self.cancel();
            self.previous = None;
            self.report = None;
            self.unavailable = false;
        }
        self.saved = next;
    }

    pub(crate) fn update(&mut self, ctx: &Context, visible: bool) -> bool {
        if visible && !self.visible && self.saved.enabled {
            self.claim();
        }
        self.visible = visible;
        let active = visible && self.saved.enabled && self.owner.is_some();
        let mut changed = active != self.active;
        self.active = active;
        if !active {
            self.cancel();
        }
        if let Some(worker) = &self.worker {
            for report in worker.reports.try_iter() {
                if self.pending == Some(report.revision) {
                    self.pending = None;
                    self.previous = Some(Instant::now());
                    self.report = Some(report);
                    self.unavailable = false;
                    changed = true;
                }
            }
        }
        if active
            && self.pending.is_none()
            && let Some(wait) = until_next(self.saved.refresh, self.previous, Instant::now())
        {
            if wait.is_zero() {
                changed |= self.check(ctx);
            } else {
                ctx.request_repaint_after(wait);
            }
        }
        changed
    }

    /// Whether the last check worked, once it has ended.
    pub(crate) fn outcome(&self) -> Option<bool> {
        self.pending.is_none().then_some(!self.unavailable)
    }

    pub(crate) fn check(&mut self, ctx: &Context) -> bool {
        if !self.active || self.pending.is_some() {
            return false;
        }
        let sources = self.saved.shown();
        if sources.is_empty() {
            return false;
        }
        if self.worker.is_none() {
            self.worker = Worker::start(ctx.clone(), self.source.clone()).ok();
        }
        let Some(worker) = &self.worker else {
            self.previous = Some(Instant::now());
            self.unavailable = true;
            return true;
        };
        self.sequence += 1;
        let revision = self.sequence;
        if worker
            .request
            .send(Some(Request { revision, sources }))
            .is_err()
        {
            self.worker = None;
            self.previous = Some(Instant::now());
            self.unavailable = true;
        } else {
            self.pending = Some(revision);
        }
        true
    }

    pub(crate) fn settings(&mut self, ui: &mut Ui) {
        let mut next = self.saved.clone();
        rows::switch_row(ui, "Enable provider status", &mut next.enabled);
        rows::note(
            ui,
            "Checks use the selected providers’ public status pages.",
        );
        ui.add_enabled_ui(next.enabled, |ui| {
            rows::menu_with(ui, "Refresh status", &next.refresh.label(), |ui| {
                for choice in Refresh::ALL {
                    ui.selectable_value(&mut next.refresh, choice, phrase(ui, &choice.label()));
                }
            });
            let mut ordered = next.ordered();
            let mut move_to = None;
            for (position, &index) in ordered.iter().enumerate() {
                let provider = &PROVIDERS[index];
                ui.push_id(provider.id, |ui| {
                    let mut shown = !next.hidden.iter().any(|id| id == provider.id);
                    rows::row(ui, provider.label, None, 80.0, |ui, _| {
                        if rows::switch(ui, provider.label, &mut shown) {
                            next.hidden.retain(|id| id != provider.id);
                            if !shown {
                                next.hidden.push(provider.id.into());
                            }
                        }
                        for (icon, way, enabled, target) in [
                            (
                                icons::CHEVRON_DOWN,
                                "Move {name} down",
                                position + 1 < ordered.len(),
                                position + 1,
                            ),
                            (
                                icons::CHEVRON_UP,
                                "Move {name} up",
                                position > 0,
                                position.wrapping_sub(1),
                            ),
                        ] {
                            let name = fill(ui, way, &[("name", &provider.label)]);
                            let button =
                                ui.add_enabled_ui(enabled, |ui| rows::icon_button(ui, icon, &name));
                            if button.inner.clicked() {
                                move_to = Some((position, target));
                            }
                        }
                    });
                });
            }
            if let Some((from, to)) = move_to {
                ordered.swap(from, to);
                next.order = ordered
                    .iter()
                    .map(|&index| PROVIDERS[index].id.into())
                    .collect();
            }
            if !next.order.is_empty() && ui.button(phrase(ui, "Reset provider order")).clicked() {
                next.order.clear();
            }
        });
        self.save(next);
        if self.settings_error {
            if self.owner.is_none() {
                ui.label(phrase(
                    ui,
                    "Provider status settings are in use or unavailable.",
                ));
            } else {
                ui.label(phrase(
                    ui,
                    "Could not read or save provider status settings.",
                ));
            }
        }
    }

    pub(crate) fn page(&mut self, ui: &mut Ui) {
        if !self.saved.enabled {
            ui.label(phrase(
                ui,
                "Enable provider status in Settings to check public status pages.",
            ));
            return;
        }
        if self.owner.is_none() {
            ui.label(phrase(
                ui,
                "Provider status is in use or its settings folder is unavailable.",
            ));
            if ui.button(phrase(ui, "Retry access")).clicked() {
                self.claim();
                ui.ctx().request_repaint();
            }
            return;
        }
        let sources = self.saved.shown();
        if sources.is_empty() {
            ui.add_space(12.0);
            let text = phrase(ui, "All services hidden");
            ui.label(RichText::new(text).color(Look::of(ui).muted));
            return;
        }
        if let Some(report) = &self.report {
            // The seconds only count on while the window is in use.
            let recent = Utc::now() - report.checked < chrono::TimeDelta::minutes(1);
            let wait = if recent && ui.input(|input| input.focused) {
                Duration::from_secs(1)
            } else {
                AGE_REFRESH
            };
            ui.ctx().request_repaint_after(wait);
        }
        egui::ScrollArea::vertical()
            .id_salt("provider-status")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in sources {
                    provider_row(ui, &PROVIDERS[index], self.row(ui, index), self.icons);
                }
            });
    }

    /// Check now and how the last check went. On Windows the window's refresh button shows both.
    #[cfg(test)]
    fn check_row(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            let check = egui::Button::new(phrase(ui, "Check now"));
            if ui.add_enabled(self.pending.is_none(), check).clicked() {
                self.check(ui.ctx());
            }
            if self.pending.is_some() {
                ui.spinner();
                ui.label(phrase(ui, "Checking status…"));
            } else if self.unavailable {
                ui.label(phrase(ui, "Status check failed"));
            } else if let Some(report) = &self.report {
                let time = report.checked.with_timezone(&chrono::Local);
                let time = time.format("%Y-%m-%d %H:%M");
                ui.small(fill(ui, "Checked {time}", &[("time", &time)]));
            }
        });
    }

    /// What the last check said about a provider.
    fn row(&self, ui: &Ui, index: usize) -> Row {
        let report = self.report.as_ref();
        let checked = report.and_then(|report| Some((report, report.readings.get(&index)?)));
        let Some((report, reading)) = checked else {
            let headline = if self.pending.is_some() {
                "Checking status…"
            } else if self.unavailable {
                "Status check failed"
            } else {
                "Not checked"
            };
            return Row {
                headline: phrase(ui, headline).to_owned(),
                ..Row::default()
            };
        };
        let now = Utc::now();
        let seconds = (now - report.checked).num_seconds().max(0);
        // Whole minutes and hours that have passed, however many.
        let age = match (seconds, seconds / 60, seconds / 3600) {
            (..60, ..) => fill(ui, "{seconds}s ago", &[("seconds", &seconds)]),
            (_, minutes, 0) => fill(ui, "{minutes}m ago", &[("minutes", &minutes)]),
            (_, _, hours) => fill(ui, "{hours}h ago", &[("hours", &hours)]),
        };
        let Some(reading) = reading else {
            return Row {
                headline: phrase(ui, "Status check failed").to_owned(),
                about: age,
                ..Row::default()
            };
        };
        let healthy = reading.health == Health::Operational;
        let language = language(ui);
        let components = reading.components.iter();
        let components = components.map(|name| one_language(name, language, true));
        let affected = components.collect::<Vec<_>>().join(", ");
        let headline = match &reading.incident {
            Some(title) => one_language(title, language, false),
            None if healthy && reading.maintenance_active => {
                phrase(ui, "Maintenance in progress").to_owned()
            }
            None if healthy => phrase(ui, "All systems operational").to_owned(),
            None => phrase(ui, reading.summary()).to_owned(),
        };
        let maintenance = reading.scheduled_maintenance + usize::from(reading.maintenance_active);
        let mut about: Vec<_> = [
            ("Affected: {count}", reading.components.len()),
            ("Incidents: {count}", reading.incidents),
            ("Maintenance: {count}", maintenance),
        ]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(text, count)| fill(ui, text, &[("count", &count)]))
        .collect();
        if healthy && about.is_empty() {
            about.push(phrase(ui, "No active issues").to_owned());
        }
        about.push(age);
        Row {
            health: Some(reading.health),
            headline,
            about: about.join(" · "),
            affected,
        }
    }

    pub(crate) fn evidence(&self) -> Value {
        let rows = self
            .saved
            .shown()
            .into_iter()
            .map(|index| {
                let reading = self
                    .report
                    .as_ref()
                    .and_then(|report| report.readings.get(&index));
                (
                    PROVIDERS[index].id.to_owned(),
                    match reading {
                        Some(Some(reading)) => json!(reading),
                        Some(None) => json!({ "health": "unavailable" }),
                        None => Value::Null,
                    },
                )
            })
            .collect::<serde_json::Map<_, _>>();
        json!({
            "enabled": self.saved.enabled,
            "active": self.active,
            "pending": self.pending.is_some(),
            "revision": self.report.as_ref().map(|report| report.revision),
            "refresh": self.saved.refresh,
            "rows": rows,
        })
    }
}

/// One provider: its health, a headline and what is affected.
#[derive(Default)]
struct Row {
    /// `None` until a check has read it.
    health: Option<Health>,
    headline: String,
    about: String,
    affected: String,
}

fn provider_logo(provider: &Provider) -> Mark<'static> {
    Mark::Provider(match provider.id {
        "openai" => "codex",
        "github" => "copilot",
        "minimax-intl" => "minimax",
        id => id,
    })
}

/// The whole row opens the provider's own status page.
fn provider_row(ui: &mut Ui, provider: &Provider, row: Row, icons: bool) {
    let look = Look::of(ui);
    let body = TextStyle::Body.resolve(ui.style()).size;
    let size = |points: f32| body * points / 11.0;
    let [head, headline, about] = [16.0, 14.0, 12.0].map(size);
    let height = head + 5.0 + headline + 5.0 + about + 12.0;
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    ui.add_space(11.0);
    let health = phrase(ui, row.health.map_or("Unknown", Health::label));
    let name = [provider.label, health, &row.headline, &row.about];
    response.widget_info(|| WidgetInfo::labeled(Role::Link, ui.is_enabled(), name.join(", ")));
    let opens = fill(ui, "Open {name} status page", &[("name", &provider.label)]);
    let note = [opens, row.affected]
        .into_iter()
        .filter(|part| !part.is_empty());
    let note = note.collect::<Vec<_>>().join(" · ");
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_description(note.as_str()));
    if response.clicked() {
        ui.ctx().open_url(OpenUrl::new_tab(provider.page));
    }
    if ui.is_rect_visible(rect) {
        let color = match row.health {
            None => look.muted,
            Some(Health::Operational) => look.success,
            Some(Health::Degraded) => ui.visuals().warn_fg_color,
            Some(Health::Outage) => ui.visuals().error_fg_color,
        };
        let galley = |text: RichText, width: f32| {
            let cut = Some(TextWrapMode::Truncate);
            WidgetText::from(text).into_galley(ui, cut, width, TextStyle::Body)
        };
        let paint = ui.painter();
        let middle = rect.top() + head / 2.0;
        let pill = galley(
            RichText::new(health).size(size(9.0)).color(color),
            rect.width(),
        );
        let shape = pill.size() + vec2(14.0, 4.0);
        let shape =
            Rect::from_min_size(pos2(rect.right() - shape.x, middle - shape.y / 2.0), shape);
        let edge = if row.health.is_some() {
            look.tint(color, 0.32)
        } else {
            look.line(0.14)
        };
        paint.rect_stroke(shape, 6, Stroke::new(1.0, edge), StrokeKind::Inside);
        paint.galley(shape.min + vec2(7.0, 2.0), pill, color);
        let mut left = rect.left();
        if icons {
            let center = pos2(left + 7.0, middle);
            marks::paint(ui, provider_logo(provider), center, 14.0, look.text);
            left += 20.0;
        }
        let name = bold(ui, provider.label).size(size(12.0)).color(look.text);
        let name = galley(name, shape.left() - 8.0 - left);
        paint.galley(pos2(left, middle - name.size().y / 2.0), name, look.text);
        let line = |top: f32, height: f32, text: &str, points: f32, color: Color32| {
            let text = galley(
                RichText::new(text).size(size(points)).color(color),
                rect.width(),
            );
            let y = top + (height - text.size().y) / 2.0;
            paint.galley(pos2(rect.left(), y), text, color);
        };
        let top = rect.top() + head + 5.0;
        line(top, headline, &row.headline, 11.0, look.text);
        line(top + headline + 5.0, about, &row.about, 10.0, look.muted);
        let rule = Stroke::new(1.0, look.line(0.06));
        paint.hline(rect.x_range(), rect.bottom(), rule);
        if outlined(&response) {
            let ring = Stroke::new(1.0, look.tint(look.accent, 0.5));
            paint.rect_stroke(rect.shrink2(vec2(0.0, 1.0)), 5, ring, StrokeKind::Inside);
        }
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.on_hover_text(note);
}

fn until_next(refresh: Refresh, previous: Option<Instant>, now: Instant) -> Option<Duration> {
    let Some(previous) = previous else {
        return Some(Duration::ZERO);
    };
    refresh.minutes().map(|minutes| {
        (previous + Duration::from_secs(minutes * 60)).saturating_duration_since(now)
    })
}

/// The page of DeepSeek writes Chinese and then English in brackets, whatever language it is
/// asked for. A component names its model before the Chinese part.
fn one_language(text: &str, language: Language, component: bool) -> String {
    let han = |letter: char| ('\u{3400}'..='\u{9fff}').contains(&letter);
    let parts = || {
        let inner = text.trim().strip_suffix([')', '）'])?;
        let (chinese, english) = inner.rsplit_once(['(', '（'])?;
        let both = chinese.contains(han) && !english.contains(han);
        both.then_some((chinese.trim(), english.trim()))
    };
    let Some((chinese, english)) = parts() else {
        return text.to_owned();
    };
    if language == Language::SimplifiedChinese {
        return chinese.to_owned();
    }
    if !component {
        return english.to_owned();
    }
    let model = chinese.split(han).next().unwrap_or_default();
    let mut words: Vec<_> = model.split_whitespace().collect();
    if words.last() == english.split_whitespace().next().as_ref() {
        words.pop();
    }
    words.push(english);
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_locale;
    use std::sync::mpsc;
    use tokio::sync::watch;

    #[test]
    fn a_text_in_two_languages_shows_one() {
        let name = "DeepSeek V4 Pro API服务(API Service)";
        let english = Language::English;
        let shown = one_language(name, english, true);
        assert_eq!(shown, "DeepSeek V4 Pro API Service");
        let chinese = one_language(name, Language::SimplifiedChinese, true);
        assert_eq!(chinese, "DeepSeek V4 Pro API服务");
        let title = "API 服务异常（Degraded API performance）";
        assert_eq!(
            one_language(title, english, false),
            "Degraded API performance"
        );
        for plain in ["Elevated errors (API)", "服务异常", ""] {
            assert_eq!(one_language(plain, english, false), plain);
        }
    }

    #[test]
    fn scheduling_refreshes_once_in_manual_mode_and_waits_until_due_otherwise() {
        let start = Instant::now();
        assert_eq!(
            until_next(Refresh::Manual, None, start),
            Some(Duration::ZERO)
        );
        assert_eq!(until_next(Refresh::Manual, Some(start), start), None);
        let minute = Duration::from_secs(60);
        assert_eq!(
            until_next(Refresh::OneMinute, Some(start), start),
            Some(minute)
        );
        assert_eq!(
            until_next(Refresh::OneMinute, Some(start), start + minute),
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn only_visible_enabled_sources_accept_the_current_completion() {
        let profile = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut status = Status::open(profile.path(), true);
        let (request, desired) = watch::channel(None);
        let (sender, reports) = mpsc::channel();
        status.worker = Some(Worker { request, reports });
        status.update(&ctx, true);
        assert!(desired.borrow().is_none());

        status.save(Saved {
            enabled: true,
            hidden: vec!["openai".into()],
            ..Saved::default()
        });
        status.update(&ctx, false);
        assert!(desired.borrow().is_none());
        status.update(&ctx, true);
        let first = desired.borrow().clone().unwrap();
        assert_eq!(first.sources.len(), PROVIDERS.len() - 1);
        assert!(
            first
                .sources
                .iter()
                .all(|&index| PROVIDERS[index].id != "openai")
        );
        assert!(!status.check(&ctx));

        status.update(&ctx, false);
        assert!(desired.borrow().is_none());
        let make_report = |revision| Report {
            revision,
            checked: chrono::Utc::now(),
            readings: Default::default(),
        };
        sender.send(make_report(first.revision)).unwrap();
        status.update(&ctx, true);
        let next = desired.borrow().clone().unwrap();
        assert_ne!(first.revision, next.revision);
        assert!(status.report.is_none());
        sender.send(make_report(next.revision)).unwrap();
        status.update(&ctx, true);
        assert_eq!(status.report.as_ref().unwrap().revision, next.revision);
        assert!(status.pending.is_none());

        let mut saved = status.saved.clone();
        saved.hidden = PROVIDERS
            .iter()
            .map(|provider| provider.id.to_owned())
            .collect();
        status.save(saved);
        status.update(&ctx, true);
        assert!(!status.check(&ctx));
        assert!(status.report.is_none());
        assert!(Status::open(profile.path(), true).saved.shown().is_empty());
    }

    #[test]
    fn saved_order_ignores_unknown_and_duplicate_sources() {
        let saved = Saved {
            order: vec![
                "zed".into(),
                "unknown".into(),
                "zed".into(),
                "openai".into(),
            ],
            ..Saved::default()
        };
        let ordered = saved.ordered();
        assert_eq!(ordered.len(), PROVIDERS.len());
        assert_eq!(PROVIDERS[ordered[0]].id, "zed");
        assert_eq!(PROVIDERS[ordered[1]].id, "openai");
    }

    #[test]
    fn scheduled_refresh_only_starts_on_the_visible_status_page() {
        let profile = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut status = Status::open(profile.path(), true);
        let (request, desired) = watch::channel(None);
        let (sender, reports) = mpsc::channel();
        status.worker = Some(Worker { request, reports });
        status.save(Saved {
            enabled: true,
            refresh: Refresh::OneMinute,
            ..Saved::default()
        });
        status.previous = Some(Instant::now());
        status.update(&ctx, true);
        assert!(desired.borrow().is_none());
        status.previous = Some(Instant::now() - Duration::from_secs(61));
        status.update(&ctx, false);
        assert!(desired.borrow().is_none());
        status.update(&ctx, true);
        let request = desired.borrow().clone().unwrap();
        sender
            .send(Report {
                revision: request.revision,
                checked: chrono::Utc::now(),
                readings: Default::default(),
            })
            .unwrap();
        status.update(&ctx, true);
        assert!(status.pending.is_none());
        assert_eq!(
            desired.borrow().as_ref().unwrap().revision,
            request.revision
        );
    }

    #[test]
    fn each_row_opens_its_page_and_says_what_is_affected() {
        use egui::{Event, Key, Modifiers, OutputCommand, Pos2, RawInput};

        let profile = tempfile::tempdir().unwrap();
        for language in desktop_locale::Language::CHOICES {
            for width in [212.5, 320.0, 480.0] {
                let ctx = Context::default();
                ctx.enable_accesskit();
                desktop_locale::Settings::open(profile.path(), &ctx, true).choose(language, &ctx);
                let mut status = Status::open(profile.path(), true);
                status.saved.enabled = true;
                status.claim();
                status.saved.enabled = true;
                let reading = data::Reading {
                    health: Health::Degraded,
                    incident: Some("Elevated errors on a long list of models".into()),
                    incidents: 1,
                    components: vec!["API".into(), "Console".into()],
                    ..Default::default()
                };
                let healthy = data::Reading::default();
                status.report = Some(Report {
                    revision: 1,
                    checked: Utc::now(),
                    readings: [(0, Some(reading)), (1, Some(healthy)), (2, None)].into(),
                });
                let mut frame = |key: Option<Key>| {
                    let press = |key| Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    };
                    let input = RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 400.0))),
                        events: key.map(press).into_iter().collect(),
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| {
                        status.page(ui);
                        assert!(ui.min_rect().right() <= width.ceil());
                    });
                    output.textures_delta.clear();
                    output.platform_output
                };
                frame(None);
                // Check now comes first where the page has it.
                frame(Some(Key::Tab));
                let output = frame(Some(Key::Enter));
                let page = PROVIDERS[0].page;
                let opened = |command: &OutputCommand| matches!(command, OutputCommand::OpenUrl(open) if open.url == page);
                assert!(output.commands.iter().any(opened), "{language:?} {width}");
                let nodes = output.accesskit_update.unwrap().nodes;
                let links: Vec<_> = nodes
                    .iter()
                    .filter(|(_, node)| node.role() == egui::accesskit::Role::Link)
                    .map(|(_, node)| (node.label().unwrap(), node.description().unwrap()))
                    .collect();
                let phrase = |text| language.phrase(text);
                let link = |index: usize| {
                    let label = format!("{}, ", PROVIDERS[index].label);
                    links
                        .iter()
                        .find(|link| link.0.starts_with(&label))
                        .unwrap()
                };
                assert!(link(0).0.contains(phrase("Degraded")));
                assert!(link(0).1.ends_with("API, Console"));
                assert!(link(1).0.contains(phrase("No active issues")));
                assert!(link(2).0.contains(phrase("Status check failed")));
                assert!(link(3).0.contains(phrase("Not checked")));
            }
        }
    }

    #[test]
    fn the_text_beside_check_now_says_how_the_check_went() {
        let profile = tempfile::tempdir().unwrap();
        for language in desktop_locale::Language::CHOICES {
            let ctx = Context::default();
            ctx.enable_accesskit();
            desktop_locale::Settings::open(profile.path(), &ctx, true).choose(language, &ctx);
            let mut status = Status::open(profile.path(), true);
            let checked = Utc::now();
            let time = checked.with_timezone(&chrono::Local);
            let time = time.format("%Y-%m-%d %H:%M").to_string();
            let checking = language.phrase("Checking status…").to_owned();
            let failed = language.phrase("Status check failed").to_owned();
            for (pending, unavailable, said) in [
                (Some(1), false, checking),
                (None, true, failed),
                (
                    None,
                    false,
                    language.phrase("Checked {time}").replace("{time}", &time),
                ),
            ] {
                (status.pending, status.unavailable) = (pending, unavailable);
                status.report = Some(Report {
                    revision: 1,
                    checked,
                    readings: Default::default(),
                });
                let screen_rect = Some(Rect::from_min_size(Default::default(), vec2(320.0, 80.0)));
                let input = egui::RawInput {
                    screen_rect,
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    status.check_row(ui);
                    assert!(ui.min_rect().right() <= 320.0);
                });
                output.textures_delta.clear();
                let nodes = output.platform_output.accesskit_update.unwrap().nodes;
                let shown = |node: &egui::accesskit::Node| node.value() == Some(&said);
                assert!(nodes.iter().any(|(_, node)| shown(node)), "{said}");
            }
        }
    }

    #[test]
    fn every_provider_has_a_logo() {
        for provider in &PROVIDERS {
            assert!(provider_logo(provider).logo().is_ok(), "{}", provider.id);
        }
    }

    #[test]
    fn second_instance_cannot_restore_disabled_status_from_old_settings() {
        let profile = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut primary = Status::open(profile.path(), true);
        primary.save(Saved {
            enabled: true,
            ..Saved::default()
        });
        let mut second = Status::open(profile.path(), true);
        let mut stale = second.saved.clone();
        stale.order.push("cursor".into());

        primary.save(Saved::default());
        second.save(stale.clone());
        second.update(&ctx, true);
        assert!(!second.active);
        assert!(second.worker.is_none());
        assert!(!Status::open(profile.path(), true).saved.enabled);

        drop(primary);
        second.save(stale);
        assert!(!second.saved.enabled);
        assert!(second.saved.order.is_empty());
    }
}
