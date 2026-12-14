use crate::desktop_usage::Reports;
use crate::profile_json;
use crate::scanner_report::{ModelReport, Tool};
use objc2_foundation::{NSBundle, NSFileManager, ns_string};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tokio::sync::watch;

const FILENAME: &str = "widget-usage.json";
const SCHEMA_VERSION: u8 = 1;
const MAX_SNAPSHOT_BYTES: u64 = 8_192;
const HEARTBEAT: i64 = 15 * 60;
const MIN_RELOAD_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Totals {
    tokens: String,
    estimated_usd: Option<f64>,
    unpriced_tokens: String,
}

impl Totals {
    fn new(tokens: u128, estimated_usd: f64, unpriced_tokens: u128) -> Self {
        Self {
            tokens: tokens.to_string(),
            estimated_usd: (estimated_usd.is_finite() && estimated_usd >= 0.0)
                .then_some(estimated_usd),
            unpriced_tokens: unpriced_tokens.to_string(),
        }
    }
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
struct Usage {
    combined: Totals,
    codex: Totals,
    claude: Totals,
}

impl From<&ModelReport> for Usage {
    fn from(report: &ModelReport) -> Self {
        let tool = |tool| {
            let row = report.tools.get(&tool).copied().unwrap_or_default();
            Totals::new(
                row.tokens.total().into(),
                row.cost_usd,
                row.unpriced_tokens.into(),
            )
        };
        let (cost, unpriced) = report.pricing_totals();
        Self {
            combined: Totals::new(report.tool_totals().into_iter().sum(), cost, unpriced),
            codex: tool(Tool::Codex),
            claude: tool(Tool::Claude),
        }
    }
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    schema_version: u8,
    updated_at: i64,
    day: String,
    stale: bool,
    today: Usage,
    month: Usage,
    all_time: Usage,
}

impl From<&Reports> for Snapshot {
    fn from([today, month, all_time]: &Reports) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            updated_at: chrono::Utc::now().timestamp(),
            day: today.day.to_string(),
            stale: false,
            today: today.into(),
            month: month.into(),
            all_time: all_time.into(),
        }
    }
}

impl Snapshot {
    fn same_contents(&self, other: &Self) -> bool {
        self.schema_version == other.schema_version
            && self.day == other.day
            && self.stale == other.stale
            && self.today == other.today
            && self.month == other.month
            && self.all_time == other.all_time
    }
}

struct Destination {
    path: PathBuf,
    refresh: Option<PathBuf>,
}

impl Destination {
    fn app_group() -> Option<Self> {
        if !objc2::available!(macos = 14.0) {
            return None;
        }
        let bundle = NSBundle::mainBundle();
        let group = bundle.objectForInfoDictionaryKey(ns_string!("TokenMonitorRustWidgetGroup"))?;
        let group = group.downcast::<objc2_foundation::NSString>().ok()?;
        let container = NSFileManager::defaultManager()
            .containerURLForSecurityApplicationGroupIdentifier(&group)?;
        let path = PathBuf::from(container.path()?.to_string()).join(FILENAME);
        let frameworks = PathBuf::from(bundle.privateFrameworksPath()?.to_string());
        Some(Self {
            path,
            refresh: Some(frameworks.join("libTokenMonitorRustWidgetRefresh.dylib")),
        })
    }

    fn request_reload(&self) {
        static BRIDGE: OnceLock<Option<libloading::Library>> = OnceLock::new();
        let Some(path) = &self.refresh else { return };
        // The bridge is bundled with the application and must stay loaded for its main queue task.
        let library = BRIDGE.get_or_init(|| unsafe { libloading::Library::new(path).ok() });
        if let Some(library) = library {
            unsafe {
                if let Ok(refresh) =
                    library.get::<unsafe extern "C" fn()>(b"token_monitor_rust_reload_widgets\0")
                {
                    refresh();
                }
            }
        }
    }
}

#[derive(Clone)]
enum Update {
    Record(Box<Snapshot>),
    Stale,
    Clear,
}

pub(super) struct Publisher {
    consent_path: PathBuf,
    sharing: bool,
    updates: Option<watch::Sender<Update>>,
    failed: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Publisher {
    pub(super) fn open(
        profile: &Path,
        fixture: bool,
        default_profile: bool,
        ctx: &eframe::egui::Context,
    ) -> Option<Self> {
        let destination = if fixture {
            Destination {
                path: profile.join("widget-fixture").join(FILENAME),
                refresh: None,
            }
        } else if default_profile {
            Destination::app_group()?
        } else {
            return None;
        };
        Self::start(destination, ctx)
    }

    fn start(destination: Destination, ctx: &eframe::egui::Context) -> Option<Self> {
        let lock =
            profile_json::lock_directory(destination.path.parent()?, ".widget-usage.lock").ok()?;
        let consent_path = destination.path.with_file_name("widget-sharing.json");
        let sharing = profile_json::read(&consent_path).unwrap_or(false);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .ok()?;
        let (updates, mut inbox) = watch::channel(Update::Clear);
        let failed = Arc::new(AtomicBool::new(false));
        let status = failed.clone();
        let ctx = ctx.clone();
        let worker = thread::Builder::new()
            .name("widget snapshot".into())
            .spawn(move || {
                let _lock = lock;
                runtime.block_on(async {
                    let mut stored: Option<Snapshot> =
                        profile_json::read_limited(&destination.path, MAX_SNAPSHOT_BYTES).ok();
                    let mut last_reload = None::<Instant>;
                    let mut reload_pending = false;
                    let mut retry = Duration::ZERO;
                    loop {
                        let change = tokio::select! {
                            biased;
                            change = inbox.changed() => Some(change),
                            _ = tokio::time::sleep(retry), if !retry.is_zero() => None,
                        };
                        let update = match change {
                            Some(Ok(())) => inbox.borrow_and_update().clone(),
                            Some(Err(_)) => break,
                            None => Update::Clear,
                        };
                        let clear = matches!(update, Update::Clear);
                        let result = apply_update(&destination.path, &mut stored, update);
                        let failed = result.is_err();
                        retry = if clear && failed {
                            (retry * 2).clamp(Duration::from_secs(1), Duration::from_secs(60))
                        } else {
                            Duration::ZERO
                        };
                        if status.swap(failed, Ordering::Relaxed) != failed {
                            ctx.request_repaint();
                        }
                        reload_pending |= result.unwrap_or(false);
                        if reload_pending
                            && (clear
                                || last_reload
                                    .is_none_or(|when| when.elapsed() >= MIN_RELOAD_INTERVAL))
                        {
                            destination.request_reload();
                            last_reload = Some(Instant::now());
                            reload_pending = false;
                        }
                    }
                });
            })
            .ok()?;
        let publisher = Self {
            consent_path,
            sharing,
            updates: Some(updates),
            failed,
            worker: Some(worker),
        };
        if !sharing {
            publisher.update(Update::Clear);
        }
        Some(publisher)
    }

    fn update(&self, update: Update) {
        if let Some(updates) = &self.updates {
            updates.send_replace(update);
        }
    }

    pub(super) fn record(&self, reports: &Reports) {
        if self.sharing {
            self.update(Update::Record(Box::new(Snapshot::from(reports))));
        }
    }

    pub(super) fn stale(&self) {
        if self.sharing {
            self.update(Update::Stale);
        }
    }

    pub(super) fn set_sharing(&mut self, enable: bool) -> bool {
        if self.sharing == enable {
            return false;
        }
        if profile_json::write(&self.consent_path, &enable).is_err() {
            self.failed.store(true, Ordering::Relaxed);
            return false;
        }
        self.failed.store(false, Ordering::Relaxed);
        self.sharing = enable;
        if !enable {
            self.update(Update::Clear);
        }
        true
    }

    pub(super) fn sharing(&self) -> bool {
        self.sharing
    }

    pub(super) fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        self.updates.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn apply_update(path: &Path, stored: &mut Option<Snapshot>, update: Update) -> io::Result<bool> {
    let next = match update {
        Update::Record(snapshot) => *snapshot,
        Update::Stale => match stored {
            Some(snapshot) => Snapshot {
                stale: true,
                ..snapshot.clone()
            },
            None => return Ok(false),
        },
        Update::Clear => {
            let removed = match fs::remove_file(path) {
                Ok(()) => true,
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Err(error) => return Err(error),
            };
            let was_stored = stored.take().is_some();
            return Ok(removed || was_stored);
        }
    };
    let changed = stored.as_ref().is_none_or(|old| !old.same_contents(&next));
    let heartbeat = stored.as_ref().is_some_and(|old| {
        let age = next.updated_at.saturating_sub(old.updated_at);
        !(0..HEARTBEAT).contains(&age)
    });
    if changed || heartbeat {
        profile_json::write(path, &next)?;
        *stored = Some(next);
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consent_is_scoped_to_the_widget_destination() {
        let temp = tempfile::tempdir().unwrap();
        let ctx = eframe::egui::Context::default();
        let profile = temp.path().join("profile");
        let mut fixture = Publisher::open(&profile, true, false, &ctx).unwrap();
        assert!(fixture.set_sharing(true));
        drop(fixture);
        let group = Destination {
            path: temp.path().join("group").join(FILENAME),
            refresh: None,
        };
        let live = Publisher::start(group, &ctx).unwrap();
        assert!(!live.sharing());
        assert!(
            Publisher::open(&profile, true, false, &ctx)
                .unwrap()
                .sharing()
        );
    }
}
