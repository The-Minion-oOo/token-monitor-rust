use super::super::codex_limits::claude::{DashboardQuota, QUOTA_FILE, dashboard_quota};
use eframe::egui::{Context, ViewportId};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const RECHECK: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_secs(2);

pub(in crate::windows) struct Source {
    home: PathBuf,
    active: bool,
    session: Option<Session>,
}

impl Source {
    pub(in crate::windows) fn new(home: PathBuf) -> Self {
        Self {
            home,
            active: false,
            session: None,
        }
    }

    pub(in crate::windows) fn sync(
        &mut self,
        ctx: &Context,
        active: bool,
    ) -> Option<DashboardQuota> {
        if active != self.active {
            self.active = active;
            self.session = active
                .then(|| Session::start(self.home.clone(), ctx.clone()))
                .flatten();
        }
        self.session
            .as_ref()
            .and_then(|session| *session.quota.lock().expect("Dashboard Claude quota"))
    }
}

struct Session {
    quota: Arc<Mutex<Option<DashboardQuota>>>,
    stop: Arc<AtomicBool>,
    worker: JoinHandle<()>,
}

impl Session {
    fn start(home: PathBuf, ctx: Context) -> Option<Self> {
        let quota = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let output = Arc::clone(&quota);
        let cancelled = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .name("dashboard-claude-quota".into())
            .spawn(move || {
                let reset = Arc::new(AtomicBool::new(false));
                let mut watcher = None;
                let mut rebind = Instant::now();
                while !cancelled.load(Ordering::Acquire) {
                    let now = Instant::now();
                    if reset.swap(false, Ordering::AcqRel) || watcher.is_none() || now >= rebind {
                        watcher = watch(&home, Arc::clone(&reset)).ok();
                        rebind = now + RECHECK;
                    }
                    let current = dashboard_quota(&home);
                    let mut output = output.lock().expect("Dashboard Claude quota");
                    if *output != current {
                        *output = current;
                        ctx.request_repaint_of(ViewportId::ROOT);
                    }
                    drop(output);
                    if !cancelled.load(Ordering::Acquire) {
                        thread::park_timeout(if watcher.is_some() { RECHECK } else { RETRY });
                    }
                }
            })
            .ok()?;
        Some(Self {
            quota,
            stop,
            worker,
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.worker.thread().unpark();
    }
}

fn watch(home: &Path, reset: Arc<AtomicBool>) -> notify::Result<RecommendedWatcher> {
    let reader = thread::current();
    let tracked = home.canonicalize()?;
    let watched_path = tracked.clone();
    let mut watcher =
        notify::recommended_watcher(move |message: notify::Result<Event>| match message {
            Ok(event) if !event.need_rescan() => {
                if event.kind.is_access() {
                    return;
                }
                let removed_folder = matches!(
                    event.kind,
                    notify::EventKind::Remove(notify::event::RemoveKind::Folder)
                );
                if event.paths.iter().any(|path| {
                    path.as_os_str()
                        .as_encoded_bytes()
                        .eq_ignore_ascii_case(watched_path.as_os_str().as_encoded_bytes())
                        || (removed_folder && path.file_name() == watched_path.file_name())
                }) {
                    reset.store(true, Ordering::Release);
                    reader.unpark();
                } else if event.paths.iter().any(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.eq_ignore_ascii_case(QUOTA_FILE))
                }) {
                    reader.unpark();
                }
            }
            _ => {
                reset.store(true, Ordering::Release);
                reader.unpark();
            }
        })?;
    watcher.watch(&tracked, RecursiveMode::NonRecursive)?;
    Ok(watcher)
}
