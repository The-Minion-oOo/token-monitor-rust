//! The support report in Settings → General → About.
//!
//! [`Value`] has no variant for text read at run time. Names, paths, addresses
//! and messages cannot be written to the report without adding one.

use super::advanced_settings::version;
use super::appearance::{Palette, muted};
use super::limit_readings::{self, Status as LimitStatus};
use super::tool_limits::read_cli_version;
use super::{BenchmarkEvent, TrayApp, emit_benchmark};
use crate::collection::Cadence;
use crate::desktop_locale::{self, Language, Text};
use crate::desktop_look::{bold, icons, rows};
use crate::hub::Hub;
use crate::hub_client::{State, Status as HubStatus};
use crate::hub_endpoint::network;
use crate::usage::{Config, ModelReport, Snapshot, Tool};
use chrono::{DateTime, Local, SecondsFormat, TimeDelta, Utc};
use eframe::egui::{self, Context, RichText, Ui, ViewportId};
use semver::Version;
use std::collections::BTreeMap;
use std::fmt::{self, Display, Write};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::SystemInformation::{
    GlobalMemoryStatusEx, MEMORYSTATUSEX, OSVERSIONINFOW,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

const SCHEMA_VERSION: i64 = 1;
const CPU_SAMPLE: Duration = Duration::from_millis(500);
const TICKS_PER_SECOND: u64 = 10_000_000;
const PREVIEW_HEIGHT: f32 = 260.0;

enum Value {
    /// A word from this program's source.
    Code(&'static str),
    Flag(bool),
    Count(i64),
    Size(f64),
    Time(DateTime<Utc>),
    /// Release numbers, and whether a prerelease label was left out.
    Version([u64; 3], bool),
    Unknown,
}

impl Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Code(code) => f.write_str(code),
            Self::Flag(flag) => write!(f, "{flag}"),
            Self::Count(count) => write!(f, "{count}"),
            Self::Size(size) => write!(f, "{size:.1}"),
            Self::Time(time) => f.write_str(&time.to_rfc3339_opts(SecondsFormat::Millis, true)),
            Self::Version([major, minor, patch], prerelease) => {
                write!(f, "{major}.{minor}.{patch}")?;
                f.write_str(if *prerelease { "-prerelease" } else { "" })
            }
            Self::Unknown => f.write_str("unknown"),
        }
    }
}

macro_rules! value_from {
    ($($source:ty => $variant:ident),+ $(,)?) => {
        $(impl From<$source> for Value {
            fn from(value: $source) -> Self {
                Self::$variant(value)
            }
        })+
    };
}
value_from!(&'static str => Code, bool => Flag, i64 => Count, f64 => Size, DateTime<Utc> => Time);

impl From<[u64; 3]> for Value {
    fn from(version: [u64; 3]) -> Self {
        Self::Version(version, false)
    }
}

impl From<&Version> for Value {
    fn from(version: &Version) -> Self {
        Self::Version(
            [version.major, version.minor, version.patch],
            !version.pre.is_empty(),
        )
    }
}

impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Unknown, Into::into)
    }
}

#[derive(Default)]
struct Body(String);

impl Body {
    fn section(&mut self, title: &'static str) {
        let _ = write!(self.0, "\n[{title}]\n");
    }

    /// Indentation and list markers are part of the key.
    fn line(&mut self, key: &'static str, value: impl Into<Value>) {
        let _ = writeln!(self.0, "{key}: {}", value.into());
    }
}

/// Readings that can wait on a process or a disk, taken off the UI thread.
#[derive(Default)]
struct Measured {
    scanner: Option<Version>,
    os: Option<[u64; 3]>,
    started: Option<DateTime<Utc>>,
    cpu_percent: Option<f64>,
    /// Working set, its peak, and private memory in MB.
    memory: Option<[f64; 3]>,
    /// Total and free memory in MB.
    system_memory: Option<[f64; 2]>,
    /// Folders found and folders checked.
    sources: BTreeMap<Tool, [i64; 2]>,
}

impl Measured {
    fn read(config: &Config) -> Self {
        let begun = Instant::now();
        let before = process_times();
        let scanner = read_cli_version(&config.scanner)
            .as_deref()
            .and_then(version);
        let mut sources = BTreeMap::<_, [i64; 2]>::new();
        for (tool, path) in config.roots() {
            let [found, checked] = sources.entry(tool).or_default();
            *found += i64::from(crate::usage::wsl::path_is_available(&path) && path.is_dir());
            *checked += 1;
        }
        thread::sleep(CPU_SAMPLE.saturating_sub(begun.elapsed()));
        let after = process_times();
        Self {
            scanner,
            os: os_version(),
            started: after.and_then(|(started, _)| started),
            cpu_percent: before.zip(after).map(|((_, before), (_, after))| {
                let busy = after.saturating_sub(before) as f64 / TICKS_PER_SECOND as f64;
                100.0 * busy / begun.elapsed().as_secs_f64()
            }),
            memory: process_memory(),
            system_memory: system_memory(),
            sources,
        }
    }
}

/// When this process started, and the CPU time it has used in 100 ns ticks.
fn process_times() -> Option<(Option<DateTime<Utc>>, u64)> {
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    let read = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    let [created, kernel, user] = [created, kernel, user]
        .map(|time| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime));
    let started = i64::try_from(created / 10)
        .ok()
        .and_then(|micros| DateTime::from_timestamp_micros(micros - 11_644_473_600_000_000));
    (read != 0).then_some((started, kernel + user))
}

fn megabytes(bytes: impl TryInto<u64>) -> f64 {
    bytes.try_into().unwrap_or_default() as f64 / (1024.0 * 1024.0)
}

fn process_memory() -> Option<[f64; 3]> {
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: size,
        ..Default::default()
    };
    // The extended counters start with the basic ones, and `cb` tells them apart.
    let read =
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), size) };
    (read != 0).then(|| {
        [
            counters.WorkingSetSize,
            counters.PeakWorkingSetSize,
            counters.PrivateUsage,
        ]
        .map(megabytes)
    })
}

fn system_memory() -> Option<[f64; 2]> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0)
        .then(|| [status.ullTotalPhys, status.ullAvailPhys].map(megabytes))
}

pub(super) fn os_version() -> Option<[u64; 3]> {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    (unsafe { RtlGetVersion(&mut info) } >= 0)
        .then(|| [info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber].map(u64::from))
}

/// Names a collection error. The message itself stays out of the report.
fn failure(message: &str) -> &'static str {
    [
        ("Could not start Tokscale", "scanner-start-failed"),
        ("scanner could not finish", "scanner-failed"),
        ("scanner stopped", "scanner-stopped"),
        ("interrupted", "scan-interrupted"),
        ("unreadable", "scanner-report-unreadable"),
        ("did not return", "scanner-report-incomplete"),
        ("missing", "scanner-report-incomplete"),
        ("too large", "scanner-report-too-large"),
        ("time zone", "time-zone-unavailable"),
        ("changed while the scanner", "sources-changed"),
        ("Could not save", "archive-write-failed"),
        ("could not be saved", "archive-write-failed"),
    ]
    .into_iter()
    .find(|(part, _)| message.contains(part))
    .map_or("other", |(_, code)| code)
}

/// The app state the report reads.
struct Sources<'a> {
    language: [&'static str; 2],
    custom_scanner: bool,
    config: &'a Config,
    proxy: &'static str,
    connected_hub: &'a State,
    /// The connected Hub's network and transport.
    route: [&'static str; 2],
    hosted_hub: Option<&'a Hub>,
    collected_at: Option<DateTime<Utc>>,
    saved_snapshot: bool,
    history_reconciled: bool,
    collection_error: Option<&'static str>,
    history_error: Option<&'static str>,
    recent_models_error: Option<&'static str>,
    lifetime_error: Option<&'static str>,
    snapshot: Option<&'a Snapshot>,
    lifetime: Option<&'a ModelReport>,
    limits: Vec<limit_readings::State>,
}

impl Sources<'_> {
    fn findings(&self, measured: &Measured, now: DateTime<Utc>) -> Vec<[&'static str; 2]> {
        let status = self.connected_hub.status;
        let interval = TimeDelta::seconds(self.config.cadence.interval().as_secs() as i64);
        let stale = self.collection_error.is_none()
            && self
                .collected_at
                .is_some_and(|collected| now - collected > interval * 2);
        [
            self.collection_error
                .map(|error| ["collector-failed", failure(error)]),
            stale.then_some(["collector-stale", "none"]),
            measured
                .scanner
                .is_none()
                .then_some(["scanner-version-unavailable", "none"]),
            self.history_error
                .map(|error| ["history-failed", failure(error)]),
            self.recent_models_error
                .map(|error| ["recent-models-failed", failure(error)]),
            self.lifetime_error
                .map(|error| ["all-time-failed", failure(error)]),
            matches!(
                status,
                HubStatus::Reconnecting | HubStatus::Unauthorized | HubStatus::Rejected
            )
            .then(|| ["stream-disconnected", status.code()]),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn report(&self, measured: &Measured, now: DateTime<Utc>) -> String {
        let config = self.config;
        let findings = self.findings(measured, now);
        let mut body = Body("Token Monitor Diagnostic Report\n".into());
        body.line("schemaVersion", SCHEMA_VERSION);
        body.line("generatedAt", now);
        let offset = Local::now().offset().local_minus_utc();
        body.line("utcOffsetMinutes", i64::from(offset / 60));
        body.line("findingCount", findings.len() as i64);

        body.section("Environment");
        body.line("appVersion", env!("CARGO_PKG_VERSION"));
        body.line("appRuntime", "rust-desktop");
        body.line("tokscaleVersion", measured.scanner.as_ref());
        let bundled =
            std::env::current_exe().is_ok_and(|exe| exe.parent() == config.scanner.parent());
        body.line(
            "tokscaleSource",
            match (self.custom_scanner, bundled) {
                (true, _) => "custom",
                (_, true) => "bundled",
                _ => "token-monitor",
            },
        );
        body.line("platform", "win32");
        body.line("osName", "Windows");
        body.line("osVersion", measured.os);
        body.line(
            "architecture",
            match std::env::consts::ARCH {
                "x86_64" => "x64",
                "aarch64" => "arm64",
                other => other,
            },
        );
        let [chosen, resolved] = self.language;
        body.line("languageSetting", chosen);
        body.line("resolvedLocale", resolved);
        body.line(
            "appUptimeSeconds",
            measured
                .started
                .map(|started| (now - started).num_seconds().max(0)),
        );

        body.section("Configuration");
        body.line("preserveDeletedUsage", config.preserve_deleted);
        body.line("catpawEnabled", config.tracks(Tool::CatPaw));
        body.line("wslScanEnabled", config.scan_wsl);
        body.line("networkProxySource", self.proxy);

        self.hub(&mut body, now);

        body.section("Collector");
        body.line(
            "state",
            match (self.collection_error, self.collected_at) {
                (Some(_), _) => "failed",
                (None, Some(_)) => "idle",
                (None, None) => "running",
            },
        );
        body.line(
            "collectionMode",
            match config.cadence {
                Cadence::Live => "live",
                Cadence::Smart => "smart",
                _ => "interval",
            },
        );
        body.line("intervalMs", config.cadence.interval().as_millis() as i64);
        body.line("lastTickSuccessAt", self.collected_at);
        body.line("showingSavedUsage", self.saved_snapshot);
        body.line("historyReconciled", self.history_reconciled);
        for (key, error) in [
            ("lastFailureCode", self.collection_error),
            ("lastHistoryFailureCode", self.history_error),
            ("lastRecentModelsFailureCode", self.recent_models_error),
            ("lastAllTimeFailureCode", self.lifetime_error),
        ] {
            body.line(key, error.map_or("none", failure));
        }

        self.clients(&mut body, measured);

        body.section("Limits");
        body.line("enabled", !self.limits.is_empty());
        for limit in &self.limits {
            let [state, failure] = match limit.status {
                LimitStatus::Idle => ["unknown", ""],
                LimitStatus::Pending => ["pending", ""],
                LimitStatus::Ready => ["ok", ""],
                LimitStatus::NotSetUp | LimitStatus::AppSessionEncrypted => ["not-configured", ""],
                LimitStatus::SignedOut | LimitStatus::ClineSignedOut | LimitStatus::Rejected => {
                    ["failed", "unauthorized"]
                }
                LimitStatus::RateLimited => ["failed", "rateLimited"],
                LimitStatus::Unavailable => ["failed", "unavailable"],
                LimitStatus::Locked => ["failed", "keyringLocked"],
            };
            body.line("  - provider", limit.provider.entry().id);
            body.line("    state", state);
            let read = limit.quota.as_ref().map(|quota| quota.checked);
            body.line("    lastSuccessAt", read);
            if !failure.is_empty() {
                body.line("    failureCode", failure);
            }
        }

        body.section("Findings");
        if findings.is_empty() {
            body.0.push_str("- none\n");
        }
        for [code, detail] in findings {
            let _ = match detail {
                "none" => writeln!(body.0, "- {code}"),
                detail => writeln!(body.0, "- {code} detail={detail}"),
            };
        }

        body.section("Resources");
        body.line("cpuPercent", measured.cpu_percent);
        let [working, peak, private] = measured.memory.map_or([None; 3], |sizes| sizes.map(Some));
        body.line("workingSetMb", working);
        body.line("peakWorkingSetMb", peak);
        body.line("privateMemoryMb", private);
        let [total, free] = measured
            .system_memory
            .map_or([None; 2], |sizes| sizes.map(Some));
        body.line("systemTotalMemoryMb", total);
        body.line("systemFreeMemoryMb", free);
        body.0
    }

    fn hub(&self, body: &mut Body, now: DateTime<Utc>) {
        let status = self.connected_hub.status;
        let client = status != HubStatus::Disconnected;
        let hosted = self
            .hosted_hub
            .map(|hub| [network(hub.address.ip()), "http"]);
        let [target, transport] = if client {
            self.route
        } else {
            hosted.unwrap_or(["none"; 2])
        };
        let snapshot = self.connected_hub.snapshot.as_ref().filter(|_| client);
        body.section("Hub Runtime");
        body.line(
            "hubMode",
            match (client, hosted.is_some()) {
                (true, true) => "host-and-client",
                (true, false) => "client",
                (false, true) => "host",
                (false, false) => "local",
            },
        );
        body.line("hubTarget", target);
        body.line("hubTransport", transport);
        body.line("embeddedHubRunning", hosted.is_some());
        body.line(
            "streamState",
            if client {
                status.code()
            } else {
                "not-applicable"
            },
        );
        body.line(
            "hubStatsCacheAgeSeconds",
            if client {
                snapshot
                    .and_then(|snapshot| snapshot.published_at)
                    .map(|at| (now - at).num_seconds().max(0))
                    .into()
            } else {
                Value::Code("not-applicable")
            },
        );

        body.section("Hub Devices");
        let hosted = self.hosted_hub.filter(|_| !client).map(Hub::devices);
        let devices = snapshot
            .map(|snapshot| &*snapshot.devices)
            .or(hosted.as_deref());
        body.line("summaryAvailable", devices.is_some());
        if let Some(devices) = devices {
            let stale = devices.iter().filter(|device| device.stale).count();
            body.line("deviceCount", devices.len() as i64);
            body.line("staleDeviceCount", stale as i64);
        }
    }

    fn clients(&self, body: &mut Body, measured: &Measured) {
        let today = |tool| {
            let usage = self.snapshot?.tools.get(&tool);
            Some(usage.is_some_and(|tokens| tokens.total() > 0))
        };
        let all_time = |tool| {
            let usage = self.lifetime?.tools.get(&tool);
            Some(usage.is_some_and(|usage| usage.tokens.total() > 0))
        };
        let listed: Vec<_> = Tool::ALL
            .into_iter()
            .filter(|&tool| {
                measured.sources.contains_key(&tool)
                    || today(tool) == Some(true)
                    || all_time(tool) == Some(true)
            })
            .collect();
        body.section("Clients");
        body.line("clientCount", listed.len() as i64);
        for tool in listed {
            body.line("  - client", tool.id());
            body.line("    hasUsageToday", today(tool));
            body.line("    hasUsageAllTime", all_time(tool));
            if let Some(&[found, checked]) = measured.sources.get(&tool) {
                let state = if found > 0 { "detected" } else { "missing" };
                body.line("    sourceState", state);
                body.line("    detectedCount", found);
                body.line("    checkedCount", checked);
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
enum Status {
    #[default]
    Idle,
    Generated(DateTime<Local>),
    Copied,
    Failed,
}

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    preview: bool,
    text: String,
    status: Status,
    pending: Option<Receiver<Measured>>,
}

impl Panel {
    pub(super) fn generate(&mut self, ctx: &Context, config: Config) {
        if self.pending.is_some() {
            return;
        }
        self.open = true;
        let (send, receive) = mpsc::channel();
        let wake = ctx.clone();
        match thread::Builder::new()
            .name("support-report".into())
            .spawn(move || {
                let _ = send.send(Measured::read(&config));
                wake.request_repaint_of(ViewportId::ROOT);
            }) {
            Ok(_) => self.pending = Some(receive),
            Err(_) => self.status = Status::Failed,
        }
    }

    fn poll(&mut self) -> Option<Measured> {
        let result = match self.pending.as_ref()?.try_recv() {
            Err(TryRecvError::Empty) => return None,
            result => result.ok(),
        };
        self.pending = None;
        if result.is_none() {
            self.status = Status::Failed;
        }
        result
    }

    fn finish(&mut self, text: String) {
        self.text = text;
        self.preview = true;
        self.status = Status::Generated(Local::now());
    }

    pub(super) fn toggle(&mut self, ui: &mut Ui) {
        let text = desktop_locale::text(ui, Text::SupportToggle);
        let link = rows::link(icons::DIAGNOSTICS, text);
        if ui.add_enabled(self.pending.is_none(), link).clicked() {
            self.open = !self.open;
            self.preview &= self.open;
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, config: impl FnOnce() -> Config) {
        if !self.open {
            return;
        }
        let language = desktop_locale::language(ui);
        let palette = Palette::workspace(ui);
        let muted = muted(ui);
        let small = |key| RichText::new(language.text(key)).small();
        let busy = self.pending.is_some();
        crate::desktop_look::rows::rule(ui);
        ui.label(bold(ui, language.text(Text::SupportTitle)));
        ui.label(small(Text::SupportDescription).color(muted));
        let mut generate = false;
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                if self.text.is_empty() {
                    generate = ui
                        .button(small(if busy {
                            Text::SupportGenerating
                        } else {
                            Text::SupportGenerate
                        }))
                        .clicked();
                    return;
                }
                if ui.button(small(Text::SupportCopy)).clicked() {
                    ui.ctx().copy_text(self.text.clone());
                    self.status = Status::Copied;
                }
                let preview = if self.preview {
                    Text::SupportHidePreview
                } else {
                    Text::SupportPreview
                };
                if ui.link(small(preview)).clicked() {
                    self.preview = !self.preview;
                }
                generate = ui.link(small(Text::SupportRegenerate)).clicked();
            });
        });
        ui.label(small(Text::SupportPrivacy).color(muted));
        match self.status {
            _ if busy => {
                ui.label(small(Text::SupportGenerating).color(muted));
            }
            Status::Idle => {}
            Status::Generated(at) => {
                let time = at.format(match language {
                    Language::English => "%I:%M:%S %p",
                    _ => "%H:%M:%S",
                });
                let status = language
                    .text(Text::SupportGenerated)
                    .replace("{time}", &time.to_string());
                ui.label(RichText::new(status).small().color(palette.accent));
            }
            Status::Copied => {
                ui.label(small(Text::SupportCopied).color(palette.accent));
            }
            Status::Failed => {
                ui.label(small(Text::SupportError).color(ui.visuals().error_fg_color));
            }
        }
        if self.preview && !self.text.is_empty() {
            let title = language.text(Text::SupportPreviewTitle).to_uppercase();
            ui.label(RichText::new(title).small().color(muted));
            egui::Frame::new()
                .corner_radius(7)
                .inner_margin(8)
                .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                .show(ui, |ui| {
                    egui::ScrollArea::both()
                        .id_salt("support-report")
                        .max_height(PREVIEW_HEIGHT)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            let text = RichText::new(&self.text)
                                .small()
                                .family(egui::FontFamily::Monospace);
                            ui.add(egui::Label::new(text.color(muted)).extend());
                        });
                });
        }
        if generate {
            self.generate(ui.ctx(), config());
        }
    }
}

impl TrayApp {
    pub(super) fn poll_support_report(&mut self) {
        let Some(measured) = self.support_report.poll() else {
            return;
        };
        let report = Sources {
            language: self.language.tags(),
            custom_scanner: self.import_scanner.is_some(),
            config: &self.collection_settings.config(),
            proxy: self.codex_limits.proxy_source(),
            connected_hub: self.hub_receiver.state(),
            route: self.hub_receiver.route(),
            hosted_hub: self.hub.as_ref(),
            collected_at: self.hub_observed_at,
            saved_snapshot: self.snapshot_saved,
            history_reconciled: self.history_reconciled,
            collection_error: self.collection_error,
            history_error: self.history_error,
            recent_models_error: self.recent_models_error,
            lifetime_error: self.lifetime_error,
            snapshot: self.snapshot.as_ref(),
            lifetime: self.lifetime.as_ref(),
            limits: self.limit_states(),
        }
        .report(&measured, Utc::now());
        if self.benchmark {
            emit_benchmark(BenchmarkEvent::SupportReport {
                report: report.clone(),
            });
        }
        self.support_report.finish(report);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::{codex_limits, hub_receiver};
    use super::*;
    use crate::hub::HubSettings;
    use crate::usage::{ModelUsage, Session, Tokens};
    use chrono::TimeZone;
    use std::io::{Read, Write as _};
    use std::net::TcpStream;
    use std::path::Path;

    /// One of each kind of state, with an account key that must stay out.
    fn limit_states(now: DateTime<Utc>) -> Vec<limit_readings::State> {
        use hub_receiver::{AccountIdentity, AccountProvider};
        let read = |provider| {
            let mut quota = limit_readings::Quota::read(provider, now, TimeDelta::minutes(5), []);
            quota.accounts.push(limit_readings::Account {
                key: Some(AccountIdentity {
                    provider: AccountProvider::Codex,
                    key: "private-secret-token".into(),
                }),
                ..Default::default()
            });
            quota
        };
        [
            ("codex", LimitStatus::Ready, true),
            ("antigravity", LimitStatus::RateLimited, true),
            ("volcengine", LimitStatus::NotSetUp, false),
            ("deepseek", LimitStatus::Rejected, false),
        ]
        .map(|(id, status, loaded)| {
            let provider = limit_readings::Provider::find(id).unwrap();
            limit_readings::State {
                provider,
                status,
                quota: loaded.then(|| read(provider)),
                account: (id == "deepseek").then_some(7_340_033),
                signed_in: false,
            }
        })
        .into()
    }

    pub(in crate::windows) fn config(root: &Path) -> Config {
        Config {
            agent_archive: None,
            scanner: root.join("scanner.exe"),
            cache: root.join("cache"),
            home: root.into(),
            scanner_home: root.into(),
            codex_home: root.join(".codex"),
            claude_home: root.join(".claude"),
            cursor_cache: root.join("cursor"),
            cursor_error: None,
            antigravity_cache: root.join("antigravity"),
            antigravity_cache_ready: true,
            amp_exports: root.join("amp"),
            amp_mirror: Default::default(),
            untracked: [Tool::CatPaw].into(),
            codex_work: Default::default(),
            hide_titles: Default::default(),
            calm_sessions: Default::default(),
            scan_wsl: true,
            codex_work_walk: Default::default(),
            whole_reports: Default::default(),
            kept: Default::default(),
            tokscale_inputs: Default::default(),
            left_out: Default::default(),
            wsl_sources: Default::default(),
            extra_roots: BTreeMap::new(),
            cadence: Cadence::Smart,
            auto_prices: false,
            trend_interval: std::time::Duration::from_secs(900),
            preserve_deleted: true,
        }
    }

    fn sources<'a>(config: &'a Config, hub: &'a State) -> Sources<'a> {
        Sources {
            language: ["auto", "en"],
            custom_scanner: true,
            config,
            proxy: "inherited",
            connected_hub: hub,
            route: ["none"; 2],
            hosted_hub: None,
            collected_at: None,
            saved_snapshot: false,
            history_reconciled: false,
            collection_error: None,
            history_error: None,
            recent_models_error: None,
            lifetime_error: None,
            snapshot: None,
            lifetime: None,
            limits: Vec::new(),
        }
    }

    fn tokens(input: u64) -> Tokens {
        Tokens {
            input,
            ..Default::default()
        }
    }

    #[test]
    fn report_lists_generated_state_in_a_fixed_format() {
        let now = Utc.with_ymd_and_hms(2026, 3, 4, 12, 0, 0).unwrap();
        let config = config(Path::new("generated"));
        let hub = State::default();
        let snapshot = Snapshot {
            day: now.date_naive(),
            total: 7_654_321,
            tools: BTreeMap::from([(Tool::Codex, tokens(7_654_321))]),
            sessions: Vec::new(),
        };
        let lifetime = ModelReport {
            unsorted: Default::default(),
            day: now.date_naive(),
            tools: [Tool::Codex, Tool::Goose]
                .map(|tool| {
                    let usage = ModelUsage {
                        tokens: tokens(8_765_432),
                        ..Default::default()
                    };
                    (tool, usage)
                })
                .into(),
            models: BTreeMap::new(),
            timing: None,
        };
        let measured = Measured {
            scanner: Version::parse("4.25.0").ok(),
            os: Some([10, 0, 26300]),
            started: Some(now - TimeDelta::seconds(90)),
            cpu_percent: Some(1.25),
            memory: Some([120.0, 180.5, 95.25]),
            system_memory: Some([32_000.0, 16_000.0]),
            sources: BTreeMap::from([(Tool::Codex, [1, 2]), (Tool::Claude, [0, 2])]),
        };
        let report = Sources {
            collected_at: Some(now - TimeDelta::minutes(21)),
            history_reconciled: true,
            history_error: Some("Some history days could not be saved."),
            snapshot: Some(&snapshot),
            lifetime: Some(&lifetime),
            limits: limit_states(now),
            ..sources(&config, &hub)
        }
        .report(&measured, now);
        let offset = Local::now().offset().local_minus_utc() / 60;
        let version = env!("CARGO_PKG_VERSION");
        let architecture = if cfg!(target_arch = "x86_64") {
            "x64"
        } else {
            "arm64"
        };
        assert_eq!(
            report,
            format!(
                "\
Token Monitor Diagnostic Report
schemaVersion: 1
generatedAt: 2026-03-04T12:00:00.000Z
utcOffsetMinutes: {offset}
findingCount: 2

[Environment]
appVersion: {version}
appRuntime: rust-desktop
tokscaleVersion: 4.25.0
tokscaleSource: custom
platform: win32
osName: Windows
osVersion: 10.0.26300
architecture: {architecture}
languageSetting: auto
resolvedLocale: en
appUptimeSeconds: 90

[Configuration]
preserveDeletedUsage: true
catpawEnabled: false
wslScanEnabled: true
networkProxySource: inherited

[Hub Runtime]
hubMode: local
hubTarget: none
hubTransport: none
embeddedHubRunning: false
streamState: not-applicable
hubStatsCacheAgeSeconds: not-applicable

[Hub Devices]
summaryAvailable: false

[Collector]
state: idle
collectionMode: smart
intervalMs: 600000
lastTickSuccessAt: 2026-03-04T11:39:00.000Z
showingSavedUsage: false
historyReconciled: true
lastFailureCode: none
lastHistoryFailureCode: archive-write-failed
lastRecentModelsFailureCode: none
lastAllTimeFailureCode: none

[Clients]
clientCount: 3
  - client: codex
    hasUsageToday: true
    hasUsageAllTime: true
    sourceState: detected
    detectedCount: 1
    checkedCount: 2
  - client: claude
    hasUsageToday: false
    hasUsageAllTime: false
    sourceState: missing
    detectedCount: 0
    checkedCount: 2
  - client: goose
    hasUsageToday: false
    hasUsageAllTime: true

[Limits]
enabled: true
  - provider: codex
    state: ok
    lastSuccessAt: 2026-03-04T12:00:00.000Z
  - provider: antigravity
    state: failed
    lastSuccessAt: 2026-03-04T12:00:00.000Z
    failureCode: rateLimited
  - provider: volcengine
    state: not-configured
    lastSuccessAt: unknown
  - provider: deepseek
    state: failed
    lastSuccessAt: unknown
    failureCode: unauthorized

[Findings]
- collector-stale
- history-failed detail=archive-write-failed

[Resources]
cpuPercent: 1.2
workingSetMb: 120.0
peakWorkingSetMb: 180.5
privateMemoryMb: 95.2
systemTotalMemoryMb: 32000.0
systemFreeMemoryMb: 16000.0
"
            )
        );
    }

    #[test]
    fn private_app_state_stays_out_of_the_report() {
        const SECRET: &str = "private-secret-token";
        const ERROR: &str = "private.person@example.com failed in C:\\private-error";
        let profile = tempfile::tempdir().unwrap();
        let root = profile.path().join("private-user");
        let source = root.join("private-source");
        std::fs::create_dir_all(&source).unwrap();
        let ctx = Context::default();
        let now = Utc::now();
        let day = Local::now().date_naive();

        let mut config = config(&root);
        config.scanner = root.join("private-scanner.exe");
        config.cursor_error = Some(ERROR);
        config.extra_roots = BTreeMap::from([(Tool::Qwen, vec![source])]);
        let mut measured = Measured::read(&config);
        assert!(measured.scanner.is_none());
        assert!(measured.os.is_some() && measured.memory.is_some());
        assert!(measured.started.is_some_and(|started| started <= now));
        assert_eq!(measured.sources[&Tool::Qwen][1], 1);
        measured.scanner = Version::parse("4.25.0-private-build+private-machine").ok();

        let snapshot = Snapshot {
            day,
            total: 73_519_246,
            tools: BTreeMap::from([(Tool::Codex, tokens(73_519_246))]),
            sessions: vec![Session {
                tool: Tool::Codex,
                id: "private-session".into(),
                last_active_ms: Some(now.timestamp_millis()),
                tokens: tokens(73_519_246),
                models: BTreeMap::from([("private-model".into(), tokens(73_519_246))]),
                projects: ["C:\\private-project".to_owned()].into(),
                local_cost: Default::default(),
                native_total: None,
                recorded_calls: None,
                metadata: Default::default(),
            }],
        };
        let usage = ModelUsage {
            tokens: tokens(84_620_357),
            ..Default::default()
        };
        let lifetime = ModelReport {
            unsorted: Default::default(),
            day,
            tools: BTreeMap::from([(Tool::Codex, usage)]),
            models: BTreeMap::from([(
                Tool::Codex,
                BTreeMap::from([("private-model".to_owned(), usage)]),
            )]),
            timing: None,
        };

        std::fs::write(
            root.join("codex-proxy.json"),
            r#"{"address":"http://private-proxy.example:8080","bypass":"private-bypass.example"}"#,
        )
        .unwrap();
        let limits = codex_limits::Limits::new(
            codex_limits::Source::Codex,
            root.join("private-codex-home"),
            root.join("private-history.json"),
            Default::default(),
        );

        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        hub.publish_and_wait(&snapshot, now, false);
        let device = serde_json::json!({
            "deviceId": "private-device-id", "hostname": "PRIVATE-HOST",
            "platform": "private-platform", "deviceKind": "private-kind",
            "agentVersion": "private-agent", "osName": "private-os",
            "today": { "totalTokens": 17, "models": { "private-model": 17 } },
        })
        .to_string();
        let mut socket = TcpStream::connect(hub.address).unwrap();
        write!(
            socket,
            "POST /api/ingest HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\
             Authorization: Bearer {SECRET}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{device}",
            device.len()
        )
        .unwrap();
        let mut reply = String::new();
        socket.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");

        let mut receiver = hub_receiver::Receiver::open(&root, &ctx);
        receiver.benchmark_profiles(
            hub_receiver::Command::Save {
                id: None,
                name: "private-hub-name".into(),
                address: format!("http://{}", hub.address),
                secret: SECRET.into(),
            },
            &ctx,
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while receiver.state().snapshot.is_none() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
            receiver.poll(&ctx, false, false);
        }
        // Prove the private values reached the state the report reads.
        let devices = &receiver.state().snapshot.as_ref().unwrap().devices;
        assert!(devices.iter().any(|device| device.name == "PRIVATE-HOST"));

        let empty = State::default();
        let filled = |connected_hub, route| Sources {
            proxy: limits.proxy_source(),
            route,
            hosted_hub: Some(&hub),
            collected_at: Some(now),
            saved_snapshot: true,
            collection_error: Some(ERROR),
            history_error: Some(ERROR),
            recent_models_error: Some(ERROR),
            lifetime_error: Some(ERROR),
            snapshot: Some(&snapshot),
            lifetime: Some(&lifetime),
            limits: limit_states(now),
            ..sources(&config, connected_hub)
        };
        let connected = filled(receiver.state(), receiver.route()).report(&measured, now);
        for line in [
            "tokscaleVersion: 4.25.0-prerelease",
            "networkProxySource: setting",
            "hubMode: host-and-client",
            "hubTarget: loopback",
            "streamState: connected",
            "deviceCount: 2",
            "lastFailureCode: other",
            "  - client: qwen",
            "- collector-failed detail=other",
        ] {
            assert!(
                connected.lines().any(|text| text == line),
                "{line}\n{connected}"
            );
        }
        let hosted = filled(&empty, ["none"; 2]).report(&measured, now);
        assert!(hosted.contains("hubMode: host\n") && hosted.contains("deviceCount: 2\n"));

        for report in [connected, hosted] {
            assert!(!report.to_lowercase().contains("private-"), "{report}");
            // Paths, URLs and email addresses need one of these.
            assert!(!report.contains(['\\', '/', '@']), "{report}");
            for value in [
                hub.address.to_string(),
                hub.address.ip().to_string(),
                snapshot.total.to_string(),
                usage.tokens.total().to_string(),
                "7340033".into(), // The slot of a saved credential.
            ] {
                assert!(!report.contains(&value), "{value}\n{report}");
            }
        }
    }

    #[test]
    fn collection_errors_become_codes() {
        for (message, code) in [
            (
                "Could not start Tokscale. Check the scanner path.",
                "scanner-start-failed",
            ),
            (
                "The scanner could not finish this report.",
                "scanner-failed",
            ),
            (
                "The scanner stopped before returning a report.",
                "scanner-stopped",
            ),
            (
                "Could not save usage to the local history.",
                "archive-write-failed",
            ),
            (
                "Cursor export folders changed while the scanner was reading them.",
                "sources-changed",
            ),
            ("A message added later.", "other"),
        ] {
            assert_eq!(failure(message), code);
        }
    }

    #[test]
    fn copies_only_after_a_click_and_keeps_the_controls_inside_a_narrow_window() {
        use egui::{Event, OutputCommand, PointerButton, Pos2, Rect, epaint::Shape};

        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let bounds = Rect::from_min_size(Pos2::ZERO, egui::vec2(316.0, 700.0));
        let mut panel = Panel {
            open: true,
            ..Default::default()
        };
        let frame = |panel: &mut Panel, events| {
            let input = egui::RawInput {
                screen_rect: Some(bounds),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                panel.toggle(ui);
                panel.ui(ui, || config(root.path()));
            });
            output.textures_delta.clear();
            let labels: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|draw| match &draw.shape {
                    Shape::Text(text) => Some((
                        text.galley.text().to_owned(),
                        text.galley.rect.translate(text.pos.to_vec2()),
                    )),
                    _ => None,
                })
                .collect();
            (labels, output.platform_output.commands)
        };
        let shows = |labels: &[(String, Rect)], text: &str| {
            labels.iter().any(|(label, _)| label.contains(text))
        };
        let click = |panel: &mut Panel, label: &str| {
            let (labels, before) = frame(panel, Vec::new());
            assert!(before.is_empty());
            let (_, rect) = labels.iter().find(|(text, _)| text == label).unwrap();
            assert!(bounds.contains_rect(*rect), "{label}");
            // A wrapped label starts at the left edge of its row.
            let pos = rect.right_center() - egui::vec2(4.0, 0.0);
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(panel, vec![Event::PointerMoved(pos), button(true)]);
            let (_, commands) = frame(panel, vec![button(false)]);
            (frame(panel, Vec::new()).0, commands)
        };

        let (labels, _) = click(&mut panel, "Generate report");
        assert!(shows(&labels, "Generating diagnostic report…"));
        let deadline = Instant::now() + Duration::from_secs(10);
        while panel.poll().is_none() {
            assert!(panel.pending.is_some() && Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        panel.finish("generated report".into());

        let (labels, commands) = click(&mut panel, "Copy report");
        assert_eq!(
            commands,
            [OutputCommand::CopyText("generated report".into())]
        );
        assert!(shows(&labels, "Diagnostic report copied."));
        assert!(shows(&labels, "REPORT PREVIEW") && shows(&labels, "generated report"));
        let (labels, commands) = click(&mut panel, "Hide preview");
        assert!(!shows(&labels, "generated report"));
        assert!(
            !commands
                .iter()
                .any(|command| matches!(command, OutputCommand::CopyText(_)))
        );
        let (labels, _) = click(&mut panel, "Diagnostics");
        assert!(!shows(&labels, "Copy report"));
    }

    #[test]
    fn panel_text_is_localized() {
        for key in [
            Text::SupportToggle,
            Text::SupportTitle,
            Text::SupportDescription,
            Text::SupportGenerate,
            Text::SupportCopy,
            Text::SupportPreview,
            Text::SupportPrivacy,
            Text::SupportGenerating,
            Text::SupportGenerated,
            Text::SupportCopied,
            Text::SupportError,
            Text::SupportPreviewTitle,
            Text::SupportHidePreview,
            Text::SupportRegenerate,
        ] {
            let english = Language::English.text(key);
            for tag in ["zh-TW", "zh-CN", "ko", "ja", "pt-BR", "es"] {
                let language = Language::choice(tag).unwrap();
                assert_ne!(language.text(key), english);
                assert_eq!(
                    language.text(key).contains("{time}"),
                    english.contains("{time}")
                );
            }
        }
    }
}
