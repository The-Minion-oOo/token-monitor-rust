//! The sessions, projects and devices in the Dashboard while it shows other devices.

use super::appearance::Palette;
use super::dashboard_drawer::{self as drawer, Mark};
use super::dashboard_window::{DeviceSource, DeviceState, DeviceUsage};
use super::model_settings::Aliases;
use super::{dashboard_details, dashboard_work, detail_tokens, device_icons, sessions};
use crate::desktop_locale::{self, Text};
use crate::desktop_look::{self, bold_font, scaled};
use crate::device_kind::Kind;
use crate::hub_client::Endpoint;
use crate::hub_client::work::{DeviceWork, Reader, Request};
use crate::live_rate::{Rate, RateUnit};
use crate::projects::ProjectRange;
use crate::session_activity::State;
use crate::usage::{DevicesWork, HomeSession, WorkReport};
use chrono::{DateTime, NaiveDate, Utc};
use eframe::egui::{self, Align2, Context, Ui, pos2, vec2};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often the devices are asked for newer sessions.
const SPACING: Duration = Duration::from_secs(15);
/// Pages can come after the totals of a device. Devices that share none don't get any.
const RETRIES: u8 = 3;

type Works = Arc<Vec<Arc<DeviceWork>>>;

/// Reads what the other devices share while a page shows it.
#[derive(Default)]
pub(super) struct Desk {
    reader: Option<(DeviceSource, Reader)>,
    asked: Option<(Request, Instant)>,
    ready: Option<(Request, Result<Works, &'static str>)>,
    combined: Option<(Works, Option<Arc<WorkReport>>, Arc<DevicesWork>)>,
    titles_hidden: bool,
}

impl Desk {
    /// The sessions and projects that the devices chosen in `scope` share.
    pub(super) fn works(
        &mut self,
        scope: &DeviceState,
        range: ProjectRange,
        day: NaiveDate,
        endpoint: impl FnOnce() -> Option<Endpoint>,
        titles_hidden: bool,
        ctx: &Context,
    ) -> Option<Result<Works, &'static str>> {
        let source = scope.source()?;
        if self.titles_hidden != titles_hidden {
            *self = Self {
                titles_hidden,
                ..Self::default()
            };
        }
        if self.reader.as_ref().is_none_or(|(held, _)| *held != source) {
            let ctx = ctx.clone();
            let wake = move || ctx.request_repaint_of(egui::ViewportId::ROOT);
            *self = Self {
                reader: Some((source, Reader::start(endpoint()?, wake).ok()?)),
                titles_hidden,
                ..Self::default()
            };
        }
        let mut version = DefaultHasher::new();
        for peer in scope.peers() {
            (&peer.id, peer.observed_at, peer.received_at).hash(&mut version);
        }
        let request = Request {
            devices: scope.peers().map(|peer| peer.id.clone()).collect(),
            range,
            day,
            version: version.finish(),
            attempt: 0,
        };
        self.ask(request.clone(), Instant::now(), ctx);
        let (answered, works) = self.ready.as_ref()?;
        answered.same_choice(&request).then(|| works.clone())
    }

    fn ask(&mut self, mut request: Request, now: Instant, ctx: &Context) {
        let Some((_, reader)) = &self.reader else {
            return;
        };
        if let Some((answered, mut works)) = reader.reply() {
            if self.titles_hidden
                && let Ok(works) = &mut works
            {
                let works = works.iter_mut().map(Arc::make_mut);
                let rows = works.flat_map(|work| work.sessions.values_mut());
                for row in rows.filter_map(serde_json::Value::as_object_mut) {
                    row.remove("title");
                }
            }
            self.ready = Some((answered, works.map(Arc::new)));
        }
        if let Some((asked, at)) = &self.asked
            && asked.same_choice(&request)
        {
            if asked.version == request.version {
                let incomplete = self.ready.as_ref().is_some_and(|(answered, works)| {
                    let whole = |works: &Works| works.iter().all(|work| !work.incomplete);
                    answered == asked && !works.as_ref().is_ok_and(whole)
                });
                if !incomplete || asked.attempt >= RETRIES {
                    return;
                }
                request.attempt = asked.attempt + 1;
            }
            let wait = (*at + SPACING).saturating_duration_since(now);
            if !wait.is_zero() {
                ctx.request_repaint_after(wait);
                return;
            }
        }
        reader.ask(request.clone());
        self.asked = Some((request, now));
    }

    /// The same with the sessions of this computer, if it is one of the devices.
    pub(super) fn together(
        &mut self,
        works: &Works,
        local: Option<&Arc<WorkReport>>,
        range: ProjectRange,
        day: NaiveDate,
    ) -> Arc<DevicesWork> {
        let same = |held: &Option<Arc<WorkReport>>| {
            held.as_ref().map(Arc::as_ptr) == local.map(Arc::as_ptr)
        };
        if let Some((held, own, combined)) = &self.combined
            && Arc::ptr_eq(held, works)
            && same(own)
            && (combined.report.projects.range, combined.report.projects.day) == (range, day)
        {
            return Arc::clone(combined);
        }
        let combined = DevicesWork::new(local.map(AsRef::as_ref), works, range, day);
        let combined = Arc::new(combined);
        self.combined = Some((Arc::clone(works), local.cloned(), Arc::clone(&combined)));
        combined
    }
}

/// What one device used.
#[derive(Clone, PartialEq)]
pub(super) struct Device {
    /// The ID and the name. `None` is this computer.
    pub name: Option<(String, String)>,
    /// What it says it is.
    pub kind: Kind,
    pub system: String,
    pub stale: bool,
    pub observed_at: Option<DateTime<Utc>>,
    pub usage: DeviceUsage,
    pub rate: Option<(Rate, Instant)>,
    pub work: Work,
}

/// What a device works on.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Work {
    /// The sessions that run or wait.
    pub active: usize,
    /// The project of the latest session, or its title.
    pub latest: Option<String>,
    /// The projects with a running session, as they are named in lists.
    pub projects: Vec<String>,
}

impl Work {
    pub(super) fn of<'a>(
        sessions: impl IntoIterator<Item = &'a HomeSession>,
        now: DateTime<Utc>,
    ) -> Self {
        let mut work = Self::default();
        let mut newest = None;
        for session in sessions {
            let state = session.state(now);
            work.active += usize::from(state != State::Idle);
            if let Some(project) = session.project.as_ref().filter(|_| state == State::Running)
                && !work.projects.contains(project)
            {
                work.projects.push(project.clone());
            }
            let label = session.project.as_ref().or(session.title.as_ref());
            if label.is_some() && (newest.is_none() || session.last_active_ms > newest) {
                newest = session.last_active_ms;
                work.latest = label.cloned();
            }
        }
        work
    }
}

impl Device {
    pub(super) fn live_rate(&self, now: Instant) -> Option<f64> {
        self.rate
            .filter(|(_, expiry)| now < *expiry)
            .map(|(rate, _)| rate.value(RateUnit::TokensPerSecond))
    }
}

/// What the Dashboard shows below the total of the devices.
#[derive(Default)]
pub(super) struct Frame {
    /// `None` until it is known.
    pub work: Option<Arc<DevicesWork>>,
    pub error: bool,
    /// What runs on this computer, if it is one of the devices.
    pub live: Arc<[HomeSession]>,
    pub aliases: Aliases,
    pub devices: Vec<Device>,
}

pub(super) fn device_mark(ui: &Ui, device: &Device) -> Mark {
    match &device.name {
        Some((id, _)) => Mark::Peer(device_icons::peer(ui.ctx(), id, device.kind)),
        None => Mark::Device,
    }
}

/// The devices, the ones that work first. A click shows only that device, and opens its details
/// once it is the only one.
pub(super) fn device_rows(
    ui: &mut Ui,
    devices: &[Device],
) -> Option<(dashboard_details::Item, egui::Id)> {
    let language = desktop_locale::language(ui);
    let units = detail_tokens::Mode::read(ui);
    let mut rows: Vec<_> = devices.iter().collect();
    rows.sort_by(|a, b| {
        let first = |device: &Device| {
            (
                device.work.active,
                device.usage.tokens,
                device.name.is_none(),
            )
        };
        let name = |device: &Device| device.name.as_ref().map(|(_, name)| name.clone());
        first(b).cmp(&first(a)).then_with(|| name(a).cmp(&name(b)))
    });
    let total: u128 = rows.iter().filter_map(|device| device.usage.tokens).sum();
    let now = Instant::now();
    let mut open = None;
    for device in rows {
        let here = device.name.is_none();
        let name = match &device.name {
            Some((_, name)) => name,
            None => language.text(Text::DashboardThisDevice),
        };
        let used = device.usage.tokens;
        let tokens = used.map_or_else(|| "—".into(), |used| units.compact_count(used, language));
        let share = used.map_or(0.0, |used| used as f64 / total.max(1) as f64);
        let percent = used.map_or_else(|| "—".to_owned(), |_| format!("{:.0}%", share * 100.0));
        let active = device.work.active;
        let running = (active > 0).then(|| {
            language.fill(
                "{count} active",
                &[("count", &language.count(active as u128))],
            )
        });
        let rate = device
            .live_rate(now)
            .filter(|value| *value > 0.0)
            .map(|value| format!("{} tok/s", super::token_rate::amount(ui, value)));
        let system = (!device.system.is_empty()).then(|| device.system.clone());
        let doing = device.work.latest.clone().or(system);
        let detail: Vec<_> = [running, rate, doing].into_iter().flatten().collect();
        let detail = match detail.is_empty() {
            true => "—".to_owned(),
            false => detail.join(" · "),
        };
        let label = format!("{name} · {detail} · {tokens} · {percent}");
        let id = device.name.as_ref().map(|(id, _)| id.as_str());
        let click = drawer::click_row(ui, ("work-device", id), 53.0, &label);
        let rect = click.rect.shrink2(vec2(8.0, 7.0));
        ui.scope(|ui| {
            // One that stopped reporting steps back.
            if device.stale {
                ui.multiply_opacity(0.6);
            }
            let palette = Palette::workspace(ui);
            let icon = pos2(rect.left() + 7.0, rect.center().y);
            device_mark(ui, device).paint(ui, icon, 13.0, click.hovered());
            if active > 0 {
                sessions::live_dot(ui, icon, palette);
            }
            let left = rect.left() + 24.0;
            let right = dashboard_work::paint_figures(ui, rect, &tokens, &percent) - 10.0;
            let text = |left: f32, y, text: &str, font, color| {
                drawer::text(
                    ui,
                    pos2(left, y),
                    Align2::LEFT_CENTER,
                    text,
                    font,
                    color,
                    right - left,
                )
            };
            let top = rect.top() + scaled(ui, 8.0);
            let title = text(left, top, name, bold_font(ui, 12.0), palette.text);
            let small = desktop_look::font(ui, 10.5);
            let end = title.right() + 6.0;
            if here {
                let badge = language.phrase("YOU");
                let badge = text(
                    end + 5.0,
                    top,
                    badge,
                    desktop_look::font(ui, 9.5),
                    palette.text,
                );
                let around = badge.expand2(vec2(5.0, 1.5));
                ui.painter()
                    .rect_filled(around, 8, palette.text.gamma_multiply(0.06));
            }
            text(
                left,
                top + scaled(ui, 16.0),
                &detail,
                small,
                palette.secondary,
            );
            let track = egui::Rect::from_min_max(
                pos2(left, rect.bottom() - 3.5),
                pos2(right, rect.bottom()),
            );
            drawer::bar(ui, track, share as f32, palette.accent);
        });
        if click.clicked() {
            let id = id.map(str::to_owned);
            let item = match devices.len() {
                1 => dashboard_details::Item::ScopedDevice(id),
                _ => dashboard_details::Item::OnlyDevice(id),
            };
            open = Some((item, click.id));
        }
    }
    open
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_activity::Live;
    use crate::usage::{Session, Tool};

    #[test]
    fn a_device_names_the_project_of_its_latest_session() {
        let now = Utc::now();
        let row = |minutes: i64, state, project: &str| {
            let session = Session {
                tool: Tool::Claude,
                id: project.into(),
                last_active_ms: Some(now.timestamp_millis() - minutes * 60_000),
                tokens: Default::default(),
                models: Default::default(),
                projects: Default::default(),
                local_cost: Default::default(),
                native_total: None,
                recorded_calls: None,
                metadata: Default::default(),
            };
            let live = Live {
                state,
                ..Live::default()
            };
            let mut row = HomeSession::fixture(&session, Default::default(), live);
            row.project = Some(project.into());
            row
        };
        let work = Work::of(
            &[
                row(3, State::Running, "orchard"),
                row(1, State::Idle, "harbor"),
                row(4, State::Waiting, "ledger"),
            ],
            now,
        );
        assert_eq!(work.active, 2);
        assert_eq!(work.latest.as_deref(), Some("harbor"));
        assert_eq!(work.projects, ["orchard"]);
        assert_eq!(Work::of(&[], now), Work::default());
    }
}
