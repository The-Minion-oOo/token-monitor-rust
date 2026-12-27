//! The sessions, projects and devices in the Dashboard while it shows other devices.

use super::appearance::Palette;
use super::dashboard_drawer::{self as drawer, Mark};
use super::dashboard_window::{DeviceSource, DeviceState, DeviceUsage};
use super::dashboard_work::{Data, cost_text};
use super::model_settings::Aliases;
use super::{currency, dashboard_details, dashboard_work, detail_tokens, device_icons};
use crate::desktop_locale::{self, Text};
use crate::desktop_look::{self, bold_font, scaled};
use crate::device_kind::Kind;
use crate::hub_client::Endpoint;
use crate::hub_client::work::{DeviceWork, Reader, Request};
use crate::projects::ProjectRange;
use crate::usage::{DevicesWork, HomeSession, SessionCost, WorkReport};
use chrono::{NaiveDate, Utc};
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
}

impl Desk {
    /// The sessions and projects that the devices chosen in `scope` share.
    pub(super) fn works(
        &mut self,
        scope: &DeviceState,
        range: ProjectRange,
        day: NaiveDate,
        endpoint: impl FnOnce() -> Option<Endpoint>,
        ctx: &Context,
    ) -> Option<Result<Works, &'static str>> {
        let source = scope.source()?;
        if self.reader.as_ref().is_none_or(|(held, _)| *held != source) {
            let ctx = ctx.clone();
            let wake = move || ctx.request_repaint_of(egui::ViewportId::ROOT);
            *self = Self {
                reader: Some((source, Reader::start(endpoint()?, wake).ok()?)),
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
        if let Some((answered, works)) = reader.reply() {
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
    pub usage: DeviceUsage,
}

/// What the Dashboard shows below the total of the devices.
#[derive(Clone)]
pub(super) struct Frame {
    /// `None` until it is known.
    pub work: Option<Arc<DevicesWork>>,
    pub error: bool,
    /// What runs on this computer, if it is one of the devices.
    pub live: Arc<[HomeSession]>,
    /// Whether the range includes what runs now.
    pub current: bool,
    pub aliases: Aliases,
    pub devices: Vec<Device>,
}

impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        self.work.as_ref().map(Arc::as_ptr) == other.work.as_ref().map(Arc::as_ptr)
            && self.error == other.error
            && self.live == other.live
            && self.current == other.current
            && self.aliases == other.aliases
            && self.devices == other.devices
    }
}

impl Frame {
    pub(super) fn draw(
        &self,
        ui: &mut Ui,
        usage: &DeviceUsage,
        display: currency::Display,
        list: &mut dashboard_work::View,
        details: &mut dashboard_details::View,
    ) {
        let report = self.work.as_ref().map(|work| &work.report);
        let data = Data {
            report,
            error: self.error,
            totals: report.map(|report| report.projects.totals),
            range_cost: usage.price,
            parts: usage.parts,
            attribution: None,
            live: &self.live,
            current: self.current,
            rate: None,
            aliases: &self.aliases,
            devices: Some(&self.devices),
            display,
            now: Utc::now(),
        };
        list.rows.update(&data);
        if let Some((item, opener)) = list.draw(ui, &data) {
            details.open(item, opener);
        }
        if self.work.as_ref().is_some_and(|work| work.partial) {
            ui.add_space(6.0);
            ui.small(desktop_locale::text(ui, Text::DashboardPartialDevices));
        }
        details.draw(ui, &data, &list.rows);
    }
}

pub(super) fn device_mark(ui: &Ui, device: &Device) -> Mark {
    match &device.name {
        Some((id, _)) => Mark::Peer(device_icons::peer(ui.ctx(), id, device.kind)),
        None => Mark::Device,
    }
}

/// The devices, the one with the most usage first.
pub(super) fn device_rows(
    ui: &mut Ui,
    devices: &[Device],
    display: currency::Display,
) -> Option<(dashboard_details::Item, egui::Id)> {
    let language = desktop_locale::language(ui);
    let palette = Palette::workspace(ui);
    let units = detail_tokens::Mode::read(ui);
    let mut rows: Vec<_> = devices.iter().collect();
    rows.sort_by_key(|device| std::cmp::Reverse(device.usage.tokens));
    let total: u128 = rows.iter().filter_map(|device| device.usage.tokens).sum();
    let mut open = None;
    for device in rows {
        let name = match &device.name {
            Some((_, name)) => name,
            None => language.text(Text::DashboardThisDevice),
        };
        let used = device.usage.tokens;
        let tokens = used.map_or_else(|| "—".into(), |used| units.compact_count(used, language));
        let share = used.map_or(0.0, |used| used as f64 / total.max(1) as f64);
        let cost = device.usage.price.map_or_else(
            || "—".into(),
            |(usd, _, unpriced)| {
                let unpriced = u64::try_from(unpriced).unwrap_or(u64::MAX);
                cost_text(language, display, &SessionCost { usd, unpriced })
            },
        );
        let label = format!("{name} · {tokens} · {cost}");
        let id = device.name.as_ref().map(|(id, _)| id.as_str());
        let click = drawer::click_row(ui, ("work-device", id), 53.0, &label);
        let rect = click.rect.shrink2(vec2(8.0, 7.0));
        let icon = pos2(rect.left() + 7.0, rect.center().y);
        device_mark(ui, device).paint(ui, icon, 13.0, click.hovered());
        let left = rect.left() + 24.0;
        let right = dashboard_work::paint_figures(ui, rect, &tokens, &cost) - 10.0;
        let text = |y, text: &str, font, color| {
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
        text(top, name, bold_font(ui, 12.0), palette.text);
        let small = desktop_look::font(ui, 10.5);
        let percent = format!("{:.0}%", share * 100.0);
        text(top + scaled(ui, 16.0), &percent, small, palette.secondary);
        let track =
            egui::Rect::from_min_max(pos2(left, rect.bottom() - 3.5), pos2(right, rect.bottom()));
        drawer::bar(ui, track, share as f32, palette.accent);
        if click.clicked() {
            open = Some((
                dashboard_details::Item::ScopedDevice(id.map(str::to_owned)),
                click.id,
            ));
        }
    }
    open
}
