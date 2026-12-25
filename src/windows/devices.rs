//! The Devices view: what this computer and the devices on its Hub used in the date range.

use super::dashboard_window::{DeviceFeed, DeviceSource, DeviceUsage};
use super::device_icons;
use super::display_options::{Options, list_mark};
use super::home::{
    Section, section_open,
    usage_lines::{Line, empty, heading, percent},
};
use super::hub_receiver::{AGE_REFRESH, synced};
use super::page_header::Headline;
use super::project_rows::{self, Row};
use super::{Page, Period, TrayApp, dashboard, detail_tokens, model_label, overflow_text};
use crate::desktop_locale::{self, Text, fill, phrase};
use crate::desktop_look::marks::Mark;
use crate::desktop_look::{Look, icons};
use crate::desktop_ui::format_tokens;
use crate::hub::history::dashboard::DeviceHistories;
use crate::hub::{DeviceSummary, DeviceTool};
use crate::usage::{ModelReport, Tool};
use crate::windows::appearance::Palette;
use chrono::{DateTime, Local, NaiveDate, Utc};
use eframe::egui::{
    self, Align, Color32, Context, Layout, Rect, RichText, Sense, Stroke, Ui, pos2, vec2,
};
use std::sync::{Arc, OnceLock, Weak};
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows_sys::Win32::System::SystemInformation::{
    ComputerNamePhysicalDnsHostname, GetComputerNameExW,
};

const SYNCED: Color32 = Color32::from_rgb(115, 189, 245);
const STALE: Color32 = Color32::from_rgb(140, 151, 167);

#[derive(Default)]
pub(super) struct View {
    rows: Vec<Device>,
    /// What the rows were read from.
    read: Option<Inputs>,
    opened: Option<String>,
}

/// Everything the rows depend on, to read them again only after a change.
struct Inputs {
    /// Moves on with this computer's usage.
    usage: u64,
    day: NaiveDate,
    period: Period,
    feed: Option<(DeviceSource, bool, Weak<[DeviceSummary]>)>,
    /// The device in the feed that is this computer.
    local_id: Option<Arc<str>>,
    history: Option<Weak<DeviceHistories>>,
    /// What a device reported expires with time, so the rows are never older than its refresh.
    until: DateTime<Utc>,
}

impl Inputs {
    fn hold(&self, next: &Self) -> bool {
        let same_feed = match (&self.feed, &next.feed) {
            (Some((source, ready, devices)), Some((next_source, next_ready, next))) => {
                source == next_source && ready == next_ready && devices.ptr_eq(next)
            }
            (held, next) => held.is_none() && next.is_none(),
        };
        let same_history = match (&self.history, &next.history) {
            (Some(held), Some(next)) => held.ptr_eq(next),
            (held, next) => held.is_none() && next.is_none(),
        };
        let now = next.until - AGE_REFRESH;
        same_feed
            && same_history
            && self.local_id == next.local_id
            && (self.usage, self.day, self.period) == (next.usage, next.day, next.period)
            && now < self.until
            && self.until <= next.until
    }
}

struct Device {
    /// Empty for this computer.
    id: String,
    name: String,
    system: String,
    synced: Option<DateTime<Utc>>,
    stale: bool,
    usage: DeviceUsage,
    /// Its Hub hasn't said yet what it used, for example while it reconnects.
    waiting: bool,
    tools: Vec<DeviceTool>,
}

impl Device {
    fn local(&self) -> bool {
        self.id.is_empty()
    }

    /// Whether Home lists it. A device that used nothing takes no room there.
    fn on_home(&self) -> bool {
        self.waiting || self.tokens() > 0
    }

    fn tokens(&self) -> u64 {
        let tokens = self.usage.tokens.unwrap_or(0);
        u64::try_from(tokens).unwrap_or(u64::MAX)
    }
}

impl TrayApp {
    /// Whether the open view adds up days that another Hub keeps.
    pub(super) fn devices_need_history(&self) -> bool {
        let shown = match self.page {
            Page::Devices => true,
            Page::Usage => self.home_settings.shows(Section::Devices),
            _ => false,
        };
        self.visible && shown && self.period.derived().is_some()
    }

    /// Brings the rows up to date before the total above them is drawn.
    pub(super) fn read_devices(&mut self, ctx: &Context) {
        let now = Utc::now();
        let range = self.period.derived();
        let hosted = self.hub.as_ref().map(|hub| hub.address);
        let feed = match (self.hub_receiver.dashboard_devices(hosted), &self.hub) {
            (None, Some(hub)) => Some(self.dashboard_window.hub_devices(ctx, hub)),
            (feed, _) => feed,
        };
        let history =
            feed.as_ref()
                .filter(|_| range.is_some())
                .and_then(|feed| match feed.source {
                    DeviceSource::Hosted => self.dashboard_window.dashboard_hosted_history(),
                    DeviceSource::Connected(_) => self.hub_receiver.dashboard_history(true, ctx),
                });
        let inputs = Inputs {
            usage: self.usage_revision,
            day: Local::now().date_naive(),
            period: self.period,
            feed: feed
                .as_ref()
                .map(|feed| (feed.source, feed.ready, Arc::downgrade(&feed.devices))),
            local_id: feed.as_ref().and_then(|feed| feed.local_id.clone()),
            history: history.as_ref().map(Arc::downgrade),
            until: now + AGE_REFRESH,
        };
        if !matches!(&self.devices.read, Some(read) if read.hold(&inputs)) {
            let mut rows = vec![self.this_computer()];
            if let Some(feed) = &feed {
                let history = history.filter(|history| history.matches(&feed.devices));
                let history = history.as_deref();
                let peers = feed.peers();
                rows.extend(peers.map(|device| peer(feed, device, history, self.period, now)));
            }
            self.devices.set(rows);
            self.devices.read = Some(inputs);
        }
        // Home shows no ages.
        if self.page == Page::Devices {
            ctx.request_repaint_after(AGE_REFRESH);
        }
    }

    /// This computer reads its own usage, so its row matches the other views.
    fn this_computer(&self) -> Device {
        let usage = self.current_usage().detail_for_period(
            self.period,
            self.usage_freshness(),
            &self.retained_history_days,
        );
        let counts = usage.totals.into_iter().flatten();
        Device {
            id: String::new(),
            // Captures of test runs never show the real name.
            name: if self.benchmark {
                "benchmark-windows"
            } else {
                computer_name()
            }
            .to_owned(),
            system: format!("{} · Widget v{}", windows_name(), env!("CARGO_PKG_VERSION")),
            synced: self.hub_observed_at,
            stale: false,
            usage: DeviceUsage::from_local(
                usage.totals.map(|totals| totals.into_iter().sum()),
                dashboard::dashboard_price(&usage),
                None,
                usage.totals,
            ),
            waiting: false,
            tools: used(Tool::ALL.into_iter().zip(counts), usage.pricing),
        }
    }

    pub(super) fn devices_ui(&mut self, ui: &mut Ui) {
        self.sync_detail_visibility(ui.ctx());
        let (aliases, currency) = (&self.model_settings.aliases, self.currency.display());
        egui::ScrollArea::vertical()
            .id_salt("devices")
            .auto_shrink([false, false])
            .show(ui, |ui| self.devices.show(ui, aliases, currency));
    }
}

/// Another device with what it used in the period, as far as its Hub can still confirm it.
fn peer(
    feed: &DeviceFeed,
    device: &DeviceSummary,
    history: Option<&DeviceHistories>,
    period: Period,
    now: DateTime<Utc>,
) -> Device {
    let mut usage = DeviceUsage::default();
    let mut tools = Vec::new();
    if let Some(range) = period.derived() {
        let days =
            history.and_then(|history| history.device(&device.id)?.derived(device, range, now));
        if let Some(days) = days {
            usage.tokens = Some(0);
            days.values().for_each(|day| usage.add(Some(day)));
            let counts = usage.tools.into_iter().flatten();
            tools = used(Tool::ALL.into_iter().zip(counts), None);
        }
    } else {
        let key = period.hub_key();
        usage.add(feed.accounting(device, key, now));
        if usage.tokens.is_some() {
            tools = device.tools(key).to_vec();
        }
    }
    Device {
        id: device.id.clone(),
        name: device.name.clone(),
        system: device.system.clone(),
        synced: device.received_at,
        stale: device.stale,
        waiting: !feed.ready || (period.derived().is_some() && history.is_none()),
        usage,
        tools,
    }
}

fn used(
    counts: impl Iterator<Item = (Tool, u128)>,
    models: Option<&ModelReport>,
) -> Vec<DeviceTool> {
    counts
        .filter(|(_, tokens)| *tokens > 0)
        .map(|(tool, tokens)| {
            let models = models.and_then(|report| report.models.get(&tool));
            let models = models.into_iter().flatten().filter_map(|(model, usage)| {
                let tokens = usage.tokens.total();
                (tokens > 0).then(|| (model.clone(), tokens))
            });
            DeviceTool {
                id: tool.id().to_owned(),
                tokens: u64::try_from(tokens).unwrap_or(u64::MAX),
                models: models.collect(),
            }
        })
        .collect()
}

impl View {
    /// The largest total comes first. Equal ones put this computer first and offline ones last.
    /// Tokens without a tool form their own part.
    fn set(&mut self, mut rows: Vec<Device>) {
        for device in &mut rows {
            let known = device.tools.iter().map(|tool| tool.tokens).sum();
            let rest = device.tokens().saturating_sub(known);
            if rest > 0 {
                device.tools.push(DeviceTool {
                    id: String::new(),
                    tokens: rest,
                    models: Vec::new(),
                });
            }
            for tool in &mut device.tools {
                tool.models
                    .sort_by(|(a, more), (b, less)| less.cmp(more).then_with(|| a.cmp(b)));
            }
            device
                .tools
                .sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.id.cmp(&b.id)));
        }
        rows.sort_by_key(|device| {
            let tokens = std::cmp::Reverse(device.tokens());
            (tokens, !device.local(), device.stale)
        });
        self.rows = rows;
    }

    /// `local` with the usage that the other devices reported.
    pub(super) fn headline(&self, local: Headline) -> Headline {
        let peers = self.rows.iter().filter(|device| !device.local());
        peers.fold(local, |sum, peer| {
            let tokens = peer.usage.tokens.unwrap_or(0);
            let (usd, _, unpriced) = peer.usage.price.unwrap_or((0.0, tokens, tokens));
            Headline {
                tokens: sum.tokens.map(|total| total + tokens),
                cost: sum
                    .cost
                    .map(|(total, without)| (total + usd, without + unpriced)),
            }
        })
    }

    /// What to say about a total that leaves out a device without a reading.
    pub(super) fn note(&self, total: Headline) -> Option<Text> {
        let mut peers = self.rows.iter().filter(|device| !device.local());
        let partial = total.tokens.is_some() && peers.any(|peer| peer.usage.tokens.is_none());
        partial.then_some(Text::DashboardPartialDevices)
    }

    /// The section on Home. Returns true to open the Devices view.
    pub(super) fn home(&self, ui: &mut Ui, limit: usize) -> bool {
        let panel = ui.vertical(|ui| {
            let title = desktop_locale::text(ui, Text::DashboardDevices);
            heading(ui, title, None, icons::DEVICES);
            let listed = || self.rows.iter().filter(|device| device.on_home());
            let count = listed().count();
            if count == 0 {
                // This computer has no reading yet, or nothing was used.
                let read = self.rows.iter().any(|device| device.usage.tokens.is_some());
                return empty(
                    ui,
                    match read {
                        true => phrase(ui, "No devices yet"),
                        false => desktop_locale::text(ui, Text::CollectingUsage),
                    },
                );
            }
            let total = listed().map(|device| u128::from(device.tokens())).sum();
            let partial = listed().any(|device| device.waiting);
            for device in listed().take(limit) {
                let tokens = device.tokens().into();
                let line = Line {
                    name: &device.name,
                    badge: device.local().then_some("you"),
                    tokens: (!device.waiting).then_some(tokens),
                    // One device always has all of it.
                    share: (count > 1).then(|| (!partial).then(|| percent(tokens, total))),
                    quiet: device.stale,
                };
                let rect = line.show(ui, |ui, center, color| {
                    let options = Options::of(ui.ctx());
                    if options.tool_icons {
                        device_icons::paint_system(ui, &device.system, center, 10.0, color);
                    } else {
                        let color = if options.home_vendor_colors {
                            Look::of(ui).accent
                        } else {
                            Look::of(ui).overlay(0.5)
                        };
                        ui.painter().circle_filled(center, 4.0, color);
                    }
                });
                if device.stale {
                    let id = ui.scope_id().with(("home-device", &device.id));
                    let offline = phrase(ui, "Offline");
                    ui.interact(rect, id, Sense::hover()).widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Label, true, offline)
                    });
                }
            }
        });
        let label = phrase(ui, "Open devices");
        section_open(ui, panel.response.rect, "home-device-rows", label)
    }

    fn show(&mut self, ui: &mut Ui, aliases: &super::Aliases, currency: super::currency::Display) {
        let language = desktop_locale::language(ui);
        let peak = self.rows.iter().map(Device::tokens).max().unwrap_or(0);
        let now = Utc::now();
        for device in &self.rows {
            let expanded = self.opened.as_ref() == Some(&device.id);
            let tokens = device.usage.tokens;
            let cost = tokens.map_or_else(
                || "—".to_owned(),
                |tokens| {
                    let (usd, _, unpriced) = device.usage.price.unwrap_or((0.0, tokens, tokens));
                    currency.localized_cost(language, usd, tokens, unpriced)
                },
            );
            let share = device.tokens() as f64 / peak.max(1) as f64;
            let share = if device.tokens() == 0 {
                0.0
            } else {
                share.max(0.02)
            };
            let color = if device.stale { STALE } else { SYNCED };
            let synced = device.synced.map(|at| synced(at, now, language));
            let about = [Some(device.system.clone()), synced].into_iter().flatten();
            let about: Vec<_> = about.filter(|part| !part.is_empty()).collect();
            let about = about.join(" · ");
            let count = tokens.map_or_else(|| "—".into(), format_tokens);
            let row = Row {
                system: Some(&device.system),
                title: &device.name,
                badge: device.local().then_some("you"),
                tokens: tokens.map(|_| device.tokens()),
                cost: &cost,
                expanded,
                quiet: device.stale,
                spans: &[(color, 0.0..share as f32)],
                name: format!(
                    "{}, {}, {cost}",
                    device.name,
                    fill(ui, "{count} tokens", &[("count", &count)])
                ),
                description: Some(&about),
            }
            .show(ui, ("device", &device.id));
            if row.clicked() {
                row.request_focus();
                self.opened = (!expanded).then(|| device.id.clone());
                ui.ctx().request_repaint();
            }
            if expanded {
                device.detail(ui, &about, aliases);
            }
        }
    }
}

impl Device {
    /// The tools and models behind the bar, beside a line, above what the device runs.
    fn detail(&self, ui: &mut Ui, about: &str, aliases: &super::Aliases) {
        let look = Look::of(ui);
        let language = desktop_locale::language(ui);
        let mode = detail_tokens::Mode::read(ui);
        let palette = Palette::workspace(ui);
        let body = egui::TextStyle::Body.resolve(ui.style()).size;
        let size = |points: f32| body * points / 11.0;
        ui.spacing_mut().item_spacing.y = 0.0;
        let outer = ui.available_rect_before_wrap().x_range();
        ui.add_space(-project_rows::ROW_FOOTER);
        let top = ui.cursor().top();
        ui.add_space(5.0);
        let divider = |ui: &mut Ui| {
            ui.add_space(6.0);
            let y = ui.cursor().top();
            project_rows::draw_rule(ui, outer.min + 17.0..=outer.max, y);
            ui.add_space(6.0);
        };
        let text = |text: &str, points, color| RichText::new(text).size(size(points)).color(color);
        if self.tools.is_empty() {
            let empty = if self.usage.tokens.is_some() {
                "No tool usage in this period"
            } else {
                "Tool details are unavailable from this device."
            };
            let line = row(ui, size(10.0) * 1.35);
            overflow_text::show(ui, line, text(phrase(ui, empty), 10.0, look.muted));
        }
        for (index, tool) in self.tools.iter().enumerate() {
            if index > 0 {
                divider(ui);
            }
            let known = Tool::ALL.into_iter().find(|known| known.id() == tool.id);
            let name = match known {
                Some(known) => known.name(),
                None if tool.id.is_empty() => language.text(Text::RibbonUnclassified),
                None => &tool.id,
            };
            let line = row(ui, size(11.0) * 1.35);
            let count = mode.count(tool.tokens, language);
            let count = text(&count, 11.0, look.text.gamma_multiply(0.85));
            let left = value(ui, line, mode, count, tool.tokens);
            let center = pos2(line.left() + 4.5, line.center().y);
            match known {
                Some(known) => {
                    let colors = [look.muted, palette.tool_color(known)];
                    list_mark(ui, Mark::Tool(known), center, 9.0, colors);
                }
                None => {
                    let color = palette.vendor("default");
                    ui.painter().circle_filled(center, 4.5, color);
                }
            }
            let percent = 100.0 * tool.tokens as f64 / self.tokens().max(1) as f64;
            let percent = text(
                &format!("{percent:.0}%"),
                10.0,
                look.muted.gamma_multiply(0.6),
            );
            let percent = egui::WidgetText::from(percent).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            );
            let name = text(name, 11.0, look.muted);
            let wide = overflow_text::width(ui, &name);
            let room = Rect::from_x_y_ranges(line.left() + 15.0..=left - 12.0, line.y_range());
            let end = room.right() - percent.size().x - 6.0;
            let room = room.with_max_x((room.left() + wide).min(end).max(room.left()));
            overflow_text::show(ui, room, name);
            let at = pos2(room.right() + 6.0, line.center().y - percent.size().y / 2.0);
            ui.painter().galley(at, percent, look.muted);
            for (model, tokens) in &tool.models {
                ui.add_space(2.0);
                let line = row(ui, size(10.0) * 1.3);
                let count = if mode.enabled() {
                    mode.count(*tokens, language)
                } else {
                    mode.compact_count((*tokens).into(), language)
                };
                let count = text(&count, 10.0, look.muted.gamma_multiply(0.62));
                let left = value(ui, line, mode, count, *tokens);
                let room = Rect::from_x_y_ranges(line.left() + 15.0..=left - 10.0, line.y_range());
                let name = text(model_label(aliases, model), 10.0, look.muted);
                overflow_text::show(ui, room, name);
            }
        }
        divider(ui);
        let inset = egui::Margin {
            left: 17,
            ..Default::default()
        };
        egui::Frame::new().inner_margin(inset).show(ui, |ui| {
            let about = text(about, 9.0, look.muted);
            ui.add(egui::Label::new(about).wrap().selectable(false));
        });
        ui.add_space(2.0);
        let line = Stroke::new(1.0, look.line(0.08));
        let bottom = ui.cursor().top();
        ui.painter().vline(outer.min + 4.5, top..=bottom, line);
        ui.add_space(10.0);
        project_rows::draw_rule(ui, outer, ui.cursor().top());
        ui.add_space(8.0);
    }
}

/// The next line of the detail, inside its margin.
fn row(ui: &mut Ui, height: f32) -> Rect {
    let size = vec2(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    rect.with_min_x(rect.left() + 17.0)
}

/// Draws a count at the end of `line` and returns where it starts.
fn value(ui: &mut Ui, line: Rect, mode: detail_tokens::Mode, count: RichText, tokens: u64) -> f32 {
    let builder = egui::UiBuilder::new()
        .max_rect(line)
        .layout(Layout::right_to_left(Align::Center));
    let mut area = ui.new_child(builder);
    mode.label(&mut area, count, || format_tokens(tokens))
        .rect
        .left()
}

/// The name this computer has on the network. It stays on this screen.
pub(super) fn computer_name() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        if cfg!(test) {
            return "TEST-PC".into();
        }
        let mut name = [0_u16; 256];
        let mut length = name.len() as u32;
        let read = unsafe {
            GetComputerNameExW(
                ComputerNamePhysicalDnsHostname,
                name.as_mut_ptr(),
                &mut length,
            )
        };
        let name = name.get(..length as usize).filter(|_| read != 0);
        let name = name.map(String::from_utf16_lossy);
        // The variable has at most 15 characters of it. A test run can set another name there.
        let short = std::env::var("COMPUTERNAME").ok().filter(|short| {
            let known = name.as_deref().unwrap_or_default().to_uppercase();
            !short.trim().is_empty() && !known.starts_with(&short.to_uppercase())
        });
        short.or(name).unwrap_or_else(|| "Windows".into())
    })
}

/// Such as "Windows 11 26H2".
fn windows_name() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        let build = super::support_report::os_version().map_or(0, |version| version[2]);
        let name = if build >= 22_000 {
            "Windows 11"
        } else {
            "Windows 10"
        };
        let mut version = [0_u16; 32];
        let mut bytes = size_of_val(&version) as u32;
        let read = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                windows_sys::w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
                windows_sys::w!("DisplayVersion"),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                version.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        let version = String::from_utf16_lossy(&version);
        let version = version.trim_end_matches('\0');
        if read == ERROR_SUCCESS && !version.is_empty() {
            format!("{name} {version}")
        } else {
            name.to_owned()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Key, Modifiers, Pos2, RawInput, Shape};
    use serde_json::json;

    fn view() -> View {
        let now = Utc::now();
        let reported = json!([
            {"deviceId": "studio", "hostname": "Studio", "platform": "darwin", "updatedAt": now,
             "periods": {"today": {
                "totalTokens": 1_200, "costUsd": 0.5, "unpricedTokens": 100,
                "clients": {"codex": 900, "newtool": 200},
                "clientModels": {"codex": {"gpt-5.4": 300, "gpt-5.4-codex-with-a-long-name": 600}},
             }}},
            {"deviceId": "laptop", "hostname": "Travel laptop", "platform": "win32", "stale": true},
        ]);
        let device = |summary: &DeviceSummary| {
            let mut usage = DeviceUsage::default();
            usage.add(summary.accounting("today", now));
            Device {
                id: summary.id.clone(),
                name: summary.name.clone(),
                system: summary.system.clone(),
                synced: summary.received_at,
                stale: summary.stale,
                usage,
                waiting: false,
                tools: summary.tools("today").to_vec(),
            }
        };
        let devices = DeviceSummary::read(&reported, now);
        let local = Device {
            id: String::new(),
            name: "This one".into(),
            system: "Windows 11 26H2 · Widget v1".into(),
            synced: Some(now),
            stale: false,
            usage: DeviceUsage::from_local(Some(290), Some((0.25, 290, 0)), None, None),
            waiting: false,
            tools: used([(Tool::Claude, 290)].into_iter(), None),
        };
        let mut view = View::default();
        let peers = devices.iter().rev().map(device);
        view.set(std::iter::once(local).chain(peers).collect());
        view
    }

    #[test]
    fn a_device_shows_no_old_totals_while_its_hub_reconnects() {
        let now = Utc::now();
        let reported = json!([{"deviceId": "studio", "updatedAt": now,
            "periods": {"today": {"totalTokens": 900, "clients": {"codex": 900}}}}]);
        let mut feed = DeviceFeed {
            source: DeviceSource::Connected(Default::default()),
            local_id: None,
            devices: DeviceSummary::read(&reported, now).into(),
            published_at: Some(now),
            ready: true,
        };
        let shown = |feed: &DeviceFeed| {
            let device = peer(feed, &feed.devices[0], None, Period::Today, now);
            (device.usage.tokens, device.tools.len())
        };
        assert_eq!(shown(&feed), (Some(900), 1));
        feed.ready = false;
        assert_eq!(shown(&feed), (None, 0));

        // Home keeps its row, also until the Hub sent the days of a longer range.
        let row = |feed: &DeviceFeed, history: Option<&DeviceHistories>, period| {
            let device = peer(feed, &feed.devices[0], history, period, now);
            (device.on_home(), device.usage.tokens)
        };
        let history = DeviceHistories::read(&json!({"devices": []})).unwrap();
        for period in [Period::Today, Period::Week, Period::Month] {
            assert_eq!(row(&feed, None, period), (true, None), "{period:?}");
        }
        feed.ready = true;
        assert_eq!(row(&feed, None, Period::Week), (true, None));
        // A connected Hub without a reading for the range leaves nothing to wait for.
        assert_eq!(row(&feed, Some(&history), Period::Week), (false, None));
        assert_eq!(row(&feed, None, Period::Month), (false, None));
    }

    #[test]
    fn rows_are_read_again_only_after_a_change() {
        let root = tempfile::tempdir().unwrap();
        let config = crate::usage::Config::fixture(root.path());
        std::fs::create_dir_all(config.state_root()).unwrap();
        let options = crate::windows::Options {
            config,
            benchmark: true,
            claude_statusline: false,
            claude_history_profile: None,
            tray_start: false,
            hub: None,
            isolated_profile: true,
            new_profile: true,
            scanner_override: None,
        };
        let ctx = Context::default();
        let mut app = TrayApp::new(ctx.clone(), options, None).unwrap();
        let read = |app: &mut TrayApp| {
            // A row that was kept still has this name.
            let kept = app
                .devices
                .rows
                .first()
                .is_some_and(|row| row.name == "kept");
            app.read_devices(&ctx);
            let again = app.devices.rows[0].name != "kept";
            app.devices.rows[0].name = "kept".into();
            again || !kept
        };
        assert!(read(&mut app) && !read(&mut app));
        app.usage_revision += 1;
        assert!(read(&mut app) && !read(&mut app));
        app.period = Period::Week;
        assert!(read(&mut app) && !read(&mut app));
        app.reset_collection();
        assert!(read(&mut app) && !read(&mut app));
        app.devices.read.as_mut().unwrap().until = Utc::now();
        assert!(read(&mut app) && !read(&mut app));

        let devices: Arc<[DeviceSummary]> = Arc::default();
        let none = json!({"devices": []});
        let histories = || Arc::new(DeviceHistories::read(&none).unwrap());
        let history = histories();
        let source = DeviceSource::Hosted;
        let feed = |ready, devices: &Arc<_>| Some((source, ready, Arc::downgrade(devices)));
        let until = Utc::now() + AGE_REFRESH;
        let inputs = |feed, history: Option<&Arc<_>>| Inputs {
            usage: 0,
            day: Local::now().date_naive(),
            period: Period::Week,
            feed,
            local_id: None,
            history: history.map(Arc::downgrade),
            until,
        };
        let held = inputs(feed(true, &devices), Some(&history));
        assert!(held.hold(&inputs(feed(true, &devices), Some(&history))));
        let other = DeviceSummary::read(&json!([{"deviceId": "studio"}]), Utc::now()).into();
        for next in [
            inputs(feed(false, &devices), Some(&history)),
            inputs(feed(true, &other), Some(&history)),
            inputs(feed(true, &devices), None),
            inputs(feed(true, &devices), Some(&histories())),
            inputs(None, Some(&history)),
        ] {
            assert!(!held.hold(&next));
        }
    }

    #[test]
    fn devices_rank_by_usage_and_add_to_the_total() {
        let mut view = view();
        let names: Vec<_> = view
            .rows
            .iter()
            .map(|device| device.name.as_str())
            .collect();
        assert_eq!(names, ["Studio", "This one", "Travel laptop"]);
        let tools = &view.rows[0].tools;
        let shown: Vec<_> = tools.iter().map(|tool| (&*tool.id, tool.tokens)).collect();
        assert_eq!(shown, [("codex", 900), ("newtool", 200), ("", 100)]);
        assert_eq!(tools[0].models[0].1, 600);

        let local = Headline {
            tokens: Some(290),
            cost: Ok((0.25, 0)),
        };
        let total = view.headline(local);
        assert_eq!(total.tokens, Some(1_490));
        assert_eq!(total.cost, Ok((0.75, 100)));
        let unread = Headline {
            tokens: None,
            cost: Err("Reading"),
        };
        assert_eq!(view.headline(unread), unread);

        // The laptop has no reading for today.
        assert!(view.rows[2].usage.tokens.is_none());
        assert!(view.note(total).is_some());
        assert!(view.note(unread).is_none());
        view.rows[2].usage = DeviceUsage::from_local(Some(0), None, None, None);
        assert!(view.note(view.headline(local)).is_none());
    }

    #[test]
    fn home_lists_the_devices_with_usage_and_shares_all_of_it() {
        let ctx = Context::default();
        let texts = |view: &View, limit| {
            // Another number under a known name would roll.
            ctx.data_mut(|data| data.clear());
            let mut opened = false;
            let mut draw = || {
                super::super::usage_rows::tests::frame(&ctx, Vec::new(), |ui| {
                    opened |= view.home(ui, limit);
                })
            };
            // The first frames settle the layout, and then nothing asks for another.
            draw();
            draw();
            let (texts, next) = draw();
            assert!(!opened && next > AGE_REFRESH, "{next:?}");
            texts.into_iter().map(|(text, _)| text).collect::<Vec<_>>()
        };
        let mut view = view();
        // The laptop reported nothing for today, so it has no row.
        let shown = texts(&view, 4);
        let wanted = [
            "DEVICES", "81%", "Studio", "1.2K", "19%", "This one", "YOU", "290",
        ];
        assert_eq!(shown.len(), wanted.len(), "{shown:?}");
        for text in wanted {
            assert!(shown.iter().any(|shown| shown == text), "{text}: {shown:?}");
        }
        // A device beyond the row count still counts in the share.
        let one = texts(&view, 1);
        assert!(one.contains(&"81%".to_owned()) && !one.contains(&"This one".to_owned()));
        // Equal devices put this computer first and offline ones last.
        view.rows[2].usage = DeviceUsage::from_local(Some(1_200), None, None, None);
        view.rows[1].usage = DeviceUsage::from_local(Some(1_200), None, None, None);
        let rows = std::mem::take(&mut view.rows);
        view.set(rows);
        let order: Vec<_> = view.rows.iter().map(|row| row.name.clone()).collect();
        assert_eq!(order, ["This one", "Studio", "Travel laptop"]);
        // While the Hub reconnects, its devices stay with a dash, and no share is known.
        let mut waiting = self::view();
        for peer in waiting.rows.iter_mut().filter(|row| !row.local()) {
            peer.usage = DeviceUsage::default();
            peer.waiting = true;
        }
        let rows = std::mem::take(&mut waiting.rows);
        waiting.set(rows);
        let mut shown = texts(&waiting, 4);
        shown.sort();
        let wanted = [
            "290",
            "DEVICES",
            "Studio",
            "This one",
            "Travel laptop",
            "YOU",
            "—",
            "—",
            "—",
            "—",
            "—",
        ];
        assert_eq!(shown, wanted);
        // A share says nothing about one device.
        view.rows.retain(Device::local);
        let alone = texts(&view, 4);
        assert!(alone.iter().all(|text| !text.ends_with('%')), "{alone:?}");
        view.rows[0].usage = DeviceUsage::from_local(Some(0), None, None, None);
        assert_eq!(texts(&view, 4), ["DEVICES", "No devices yet"]);
    }

    #[test]
    fn the_keyboard_opens_one_device_and_its_detail_fits() {
        let root = tempfile::tempdir().unwrap();
        let money = super::super::currency::Settings::open(root.path());
        for language in desktop_locale::Language::CHOICES {
            for (width, zoom) in [(212.5, 1.2), (320.0, 1.0), (480.0, 1.2)] {
                let mut view = view();
                let ctx = Context::default();
                desktop_locale::Settings::open(root.path(), &ctx, true).choose(language, &ctx);
                let mut time = 0.0;
                let mut frame = |key: Option<Key>| {
                    time += 0.1;
                    let press = |pressed| {
                        key.map(|key| Event::Key {
                            key,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: Modifiers::NONE,
                        })
                    };
                    let input = RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.0))),
                        time: Some(time),
                        events: [press(true), press(false)].into_iter().flatten().collect(),
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| {
                        for font in ui.style_mut().text_styles.values_mut() {
                            font.size *= zoom;
                        }
                        let currency = money.display();
                        view.show(ui, &Default::default(), currency);
                        let right = ui.min_rect().right();
                        assert!(right <= width.ceil(), "{language:?} {width} {right}");
                    });
                    output.textures_delta.clear();
                    let text = output.shapes.iter().filter_map(|shape| match &shape.shape {
                        Shape::Text(text) => Some(text.galley.text().to_owned()),
                        _ => None,
                    });
                    text.collect::<Vec<_>>()
                };
                let shows =
                    |texts: &[String], wanted: &str| texts.iter().any(|text| text == wanted);
                assert!(!shows(&frame(None), "Codex"));
                frame(Some(Key::Tab));
                frame(Some(Key::Enter));
                let open = frame(None);
                let rest = language.text(Text::RibbonUnclassified);
                for text in ["Codex", "newtool", rest, "gpt-5.4", "75%"] {
                    assert!(shows(&open, text), "{language:?} {text}: {open:?}");
                }
                // The device that reported nothing says so instead of showing zero.
                frame(Some(Key::Tab));
                frame(Some(Key::Tab));
                frame(Some(Key::Enter));
                let open = frame(None);
                assert!(!shows(&open, "Codex") && shows(&open, "—"));
                let missing = "Tool details are unavailable from this device.";
                assert!(
                    shows(&open, language.phrase(missing)),
                    "{language:?}: {open:?}"
                );
            }
        }
    }
}
