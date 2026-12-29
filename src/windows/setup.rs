//! The setup a new installation opens with, after Javis v0.113.0. Replay setup in Settings opens it
//! again. The language and the look are tried right away. Nothing else changes before the last step.

mod scenes;
mod view;

pub(super) use scenes::fill;

use super::appearance::Restyle;
use super::collection_settings::Change;
use super::dashboard_backdrop::{self, Background};
use super::edge_dock::Shortcut;
use super::theme::{self, Choice};
use super::{Action, Period, TrayApp, UsageView, chrome, dashboard_display_mode, tray};
use crate::collection::Cadence;
use crate::desktop_locale::Language;
use crate::desktop_look::install_sans;
use crate::profile_json;
use crate::scanner_report::{ByTool, Tool};
use chrono::Local;
use eframe::egui::{Color32, Context, ViewportBuilder, ViewportCommand, ViewportId};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use view::View;
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HWND};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW,
};
use windows_sys::w;

const TITLE: &str = "Token Monitor Rust Setup";
const VERSION: u32 = 1;

/// The accents to pick from, on a dark and on a light background. The first is each theme's own.
const ACCENTS: [(&str, [Color32; 2]); 6] = [
    ("Monochrome", [theme::hex(0xecebe8), theme::hex(0x1f1e1c)]),
    ("Blue", [theme::hex(0x3b8eff), theme::hex(0x2563eb)]),
    ("Mint", [theme::hex(0xb7ead4), theme::hex(0x18794e)]),
    ("Iris", [theme::hex(0xa78bfa), theme::hex(0x7c3aed)]),
    ("Amber", [theme::hex(0xf4a073), theme::hex(0xd97706)]),
    ("Rose", [theme::hex(0xf47788), theme::hex(0xe11d48)]),
];

pub(super) fn id() -> ViewportId {
    ViewportId::from_hash_of("setup")
}

/// Whether the setup of a new installation was finished. A profile from before the setup has no
/// such file and never sees it by itself.
#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Saved {
    completed: bool,
    version: u32,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

/// Where the app shows itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Presence {
    main: bool,
    dock: bool,
    tray: bool,
}

#[derive(Clone, Copy)]
enum Surface {
    Main,
    Dock,
    Tray,
}

impl Presence {
    fn shows(self, surface: Surface) -> bool {
        match surface {
            Surface::Main => self.main,
            Surface::Dock => self.dock,
            Surface::Tray => self.tray,
        }
    }

    /// Without the main window the tray icon has to stay, or nothing could open the app.
    fn toggled(mut self, surface: Surface) -> Self {
        match surface {
            Surface::Main => {
                self.main = !self.main;
                self.tray |= !self.main;
            }
            Surface::Dock => self.dock = !self.dock,
            Surface::Tray => {
                self.tray = !self.tray;
                self.main |= !self.tray;
            }
        }
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Choices {
    language: Language,
    currency: &'static str,
    presence: Presence,
    /// `None` for a look that isn't on offer here, such as a transparent window.
    material: Option<Background>,
    theme: Choice,
    /// A row of `ACCENTS`, or `None` for a color of my own.
    accent: Option<usize>,
    cadence: Cadence,
    /// `None` where this copy can't be registered with Windows.
    login: Option<bool>,
    /// Whether the app asks GitHub for new releases.
    updates: bool,
}

impl Choices {
    /// The look to apply. A replay only touches what was changed in it, so that colors chosen in
    /// Settings stay.
    fn restyle(&self, start: &Self, first: bool) -> Restyle {
        let theme = (first || self.theme != start.theme).then_some(self.theme);
        let accent = theme.is_some() || self.accent != start.accent;
        Restyle {
            material: self
                .material
                .filter(|_| first || self.material != start.material),
            theme,
            accent: self
                .accent
                .filter(|_| accent)
                .map(|accent| ACCENTS[accent].1),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Scan {
    #[default]
    Running,
    /// Some numbers are there, but not the whole month.
    Partial,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Service {
    Tool(Tool),
    /// A service with limits that isn't a tool of its own.
    Provider(&'static str, &'static str),
}

impl Service {
    fn name(self) -> &'static str {
        match self {
            Self::Tool(tool) => tool.name(),
            Self::Provider(_, label) => label,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Found {
    service: Service,
    /// This month.
    tokens: u128,
    accounts: usize,
    limits: bool,
    /// What is left of the tightest limit, in percent.
    left: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Discovery {
    scan: Scan,
    tools: Vec<Found>,
    tokens: u128,
}

/// One reading of a service: how many accounts it has and what is left of each limit.
struct Reading {
    service: Service,
    accounts: usize,
    left: Vec<Option<f64>>,
}

impl Discovery {
    /// The tools with usage or limits, the busiest first. `earlier` is the usage of all time.
    fn new(
        scan: Scan,
        month: Option<ByTool<u128>>,
        earlier: Option<ByTool<u128>>,
        readings: impl IntoIterator<Item = Reading>,
    ) -> Self {
        let count = |totals: Option<ByTool<u128>>, tool: Tool| {
            totals.map_or(0, |totals| totals[tool.index()])
        };
        let mut tools: Vec<_> = Tool::ALL
            .into_iter()
            .filter(|&tool| count(month, tool) > 0 || count(earlier, tool) > 0)
            .map(|tool| Found {
                service: Service::Tool(tool),
                tokens: count(month, tool),
                accounts: 0,
                limits: false,
                left: None,
            })
            .collect();
        for reading in readings {
            let known = tools
                .iter()
                .position(|found| found.service == reading.service);
            let index = known.unwrap_or_else(|| {
                tools.push(Found {
                    service: reading.service,
                    tokens: 0,
                    accounts: 0,
                    limits: false,
                    left: None,
                });
                tools.len() - 1
            });
            let found = &mut tools[index];
            found.limits = true;
            found.accounts += reading.accounts.max(1);
            let left = reading.left.into_iter().flatten().chain(found.left);
            found.left = left.reduce(f64::min);
        }
        tools.sort_by(|a, b| {
            let busy = b.tokens.cmp(&a.tokens).then(b.accounts.cmp(&a.accounts));
            busy.then_with(|| a.service.name().cmp(b.service.name()))
        });
        Self {
            scan,
            tokens: tools.iter().map(|found| found.tokens).sum(),
            tools,
        }
    }
}

/// What a person did in the window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Event {
    Replay,
    /// The language or the look changed.
    Try,
    Finish,
    Skip,
}

pub(super) struct Setup {
    path: PathBuf,
    /// The setup of a new installation wasn't finished yet.
    due: bool,
    sender: Sender<Action>,
    open: Option<Arc<Mutex<View>>>,
    window: Option<HWND>,
    native: dashboard_backdrop::Native,
}

impl Setup {
    /// `new_profile` says that no version has used the profile yet.
    pub(super) fn open(root: &Path, sender: Sender<Action>, new_profile: bool) -> Self {
        let path = root.join("setup.json");
        let started = || path.try_exists().unwrap_or_default();
        let unfinished = || profile_json::read::<Saved>(&path).is_ok_and(|saved| !saved.completed);
        let mut setup = Self {
            due: new_profile || (started() && unfinished()),
            path,
            sender,
            open: None,
            window: None,
            native: dashboard_backdrop::Native::default(),
        };
        if new_profile {
            // The next start finds a used profile. This says that the setup is still due.
            let _ = setup.save(false);
        }
        setup
    }

    fn save(&mut self, completed: bool) -> io::Result<()> {
        let extra =
            profile_json::read::<Saved>(&self.path).map_or_else(|_| Map::new(), |s| s.extra);
        let saved = Saved {
            completed,
            version: if completed { VERSION } else { 0 },
            extra,
        };
        self.due &= !completed;
        profile_json::write(&self.path, &saved)
    }

    pub(super) fn is_due(&self) -> bool {
        self.due
    }

    pub(super) fn shown(&self) -> bool {
        self.open.is_some()
    }

    /// Whether the main window waits for the setup of a new installation.
    pub(super) fn holds_main(&self) -> bool {
        self.due && self.shown()
    }

    fn show(&mut self, ctx: &Context, choices: Choices, wsl: Option<bool>) {
        install_sans(ctx);
        let view = View::new(self.due, choices, wsl);
        self.open = Some(Arc::new(Mutex::new(view)));
        let paint = ViewportCommand::RequestPaintWhileHidden;
        ctx.send_viewport_cmd_to(ViewportId::ROOT, paint);
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    pub(super) fn focus(&self, ctx: &Context) {
        ctx.send_viewport_cmd_to(id(), ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(id(), ViewportCommand::Focus);
    }

    fn close(&mut self, ctx: &Context) {
        if self.open.take().is_some() {
            self.window = None;
            self.native = dashboard_backdrop::Native::default();
            ctx.send_viewport_cmd_to(id(), ViewportCommand::Close);
            let paint = ViewportCommand::RequestPaintWhileHidden;
            ctx.send_viewport_cmd_to(ViewportId::ROOT, paint);
            ctx.request_repaint_of(ViewportId::ROOT);
        }
    }

    /// Whether this is a first setup, what it started with and what is chosen now.
    fn choices(&self) -> Option<(bool, Choices, Choices)> {
        let view = self.open.as_ref()?.lock().expect("Setup");
        Some((view.first, view.start, view.now))
    }

    fn edit(&self, ctx: &Context, edit: impl FnOnce(&mut View) -> bool) {
        if let Some(view) = &self.open
            && edit(&mut view.lock().expect("Setup"))
        {
            ctx.request_repaint_of(id());
        }
    }

    pub(super) fn declare(&self, ctx: &Context) {
        let Some(view) = &self.open else {
            return;
        };
        let builder = ViewportBuilder::default()
            .with_title(TITLE)
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_maximize_button(false)
            .with_minimize_button(false)
            .with_inner_size(view::SIZE);
        let view = Arc::clone(view);
        let sender = self.sender.clone();
        ctx.show_viewport_deferred(id(), builder, move |ui, _| {
            let event = view.lock().expect("Setup").window(ui);
            if let Some(event) = event
                && sender.send(Action::Setup(event)).is_ok()
            {
                ui.ctx().request_repaint_of(ViewportId::ROOT);
            }
        });
    }

    /// Gives the window the material of the main window.
    pub(super) fn sync_window(
        &mut self,
        ctx: &Context,
        root: Option<HWND>,
        background: Background,
        dark: bool,
        tint_alpha: u8,
    ) {
        if self.open.is_none() {
            return;
        }
        let Some(root) = root else {
            return;
        };
        if self.window.is_none() {
            self.window = dashboard_display_mode::find_titled(root, TITLE);
            if let Some(window) = self.window {
                chrome::attribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND);
                chrome::set_icon(window);
            }
        }
        let Some(window) = self.window else {
            // The window opens after the next frame of the main window.
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        };
        let native = &mut self.native;
        let shown = native.sync_window(window, background, Background::Solid, dark, tint_alpha);
        if let Some(wait) = native.policy_wait() {
            ctx.request_repaint_after(wait);
        }
        let alpha = shown.map_or(u8::MAX, |shown| shown.alpha());
        self.edit(ctx, |view| {
            std::mem::replace(&mut view.alpha, alpha) != alpha
        });
    }
}

fn wsl_installed() -> bool {
    let mut key = std::ptr::null_mut();
    let path = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Lxss");
    // Only asks whether the key exists. No distribution is read or started.
    unsafe {
        let found = RegOpenKeyExW(HKEY_CURRENT_USER, path, 0, KEY_READ, &mut key) == ERROR_SUCCESS;
        if found {
            RegCloseKey(key);
        }
        found
    }
}

impl TrayApp {
    pub(super) fn open_setup(&mut self, ctx: &Context) {
        if self.setup.shown() {
            self.setup.focus(ctx);
            return;
        }
        self.startup.refresh();
        let login = self.startup.enabled();
        let saved = self.setup_choices(login);
        let choices = if self.setup.is_due() {
            Choices {
                language: Language::System,
                presence: Presence {
                    main: true,
                    dock: false,
                    tray: true,
                },
                material: Some(Background::Accent),
                theme: Choice::System,
                accent: Some(0),
                cadence: Cadence::Live,
                ..saved
            }
        } else {
            saved
        };
        let wsl = if self.collection_settings.config().scan_wsl {
            Some(true)
        } else {
            (!cfg!(test) && wsl_installed()).then_some(false)
        };
        self.setup.show(ctx, choices, wsl);
        self.try_setup(ctx);
    }

    fn setup_choices(&self, login: Option<bool>) -> Choices {
        let presence = self.tray.presence();
        let (material, theme, accent) = self.appearance.look();
        Choices {
            language: self.language.choice(),
            currency: self.currency.code(),
            presence: Presence {
                main: !presence.tray_only,
                dock: self.edge_dock.enabled(),
                tray: presence.show_icon,
            },
            material,
            theme,
            accent: ACCENTS.iter().position(|(_, pair)| pair.contains(&accent)),
            cadence: self.collection_settings.config().cadence,
            login,
            updates: self.release_check.automatic(),
        }
    }

    pub(super) fn handle_setup(&mut self, event: Event, ctx: &Context) {
        match event {
            Event::Replay => self.open_setup(ctx),
            Event::Try => self.try_setup(ctx),
            Event::Finish => self.finish_setup(ctx),
            Event::Skip => self.skip_setup(ctx),
        }
    }

    fn try_setup(&mut self, ctx: &Context) {
        if let Some((first, start, now)) = self.setup.choices() {
            self.language.preview(now.language, ctx);
            let restyle = now.restyle(&start, first);
            self.appearance.try_look(ctx, Some(restyle));
            ctx.request_repaint_of(id());
        }
    }

    /// Saves every choice. If one can't be saved, the window stays open and says so.
    fn finish_setup(&mut self, ctx: &Context) {
        let Some((first, start, now)) = self.setup.choices() else {
            return;
        };
        let language_saved =
            !(first || now.language != start.language) || self.language.choose(now.language, ctx);
        let mut saved = language_saved;
        if now.currency != self.currency.code() {
            saved &= self.currency.choose(now.currency);
        }
        saved &= self.appearance.keep_look(ctx, now.restyle(&start, first));
        if first || now.cadence != start.cadence {
            let change = self.collection_settings.set_cadence(now.cadence);
            saved &= self.collection_settings.config().cadence == now.cadence;
            if change != Change::None {
                self.change_collection(change, ctx);
            }
        }
        if now.updates != start.updates {
            saved &= self.release_check.set_automatic(now.updates);
        }
        if let Some(login) = now.login.filter(|_| now.login != start.login) {
            saved &= self.startup.set(login);
        }
        if (first || now.presence.dock != start.presence.dock)
            && now.presence.dock != self.edge_dock.enabled()
        {
            saved &= self.edge_dock.apply_shortcut(Shortcut::Toggle).is_ok();
            self.tray.sync_dock(&self.edge_dock);
        }
        let previous = self.tray.presence();
        let next = tray::Presence {
            show_icon: now.presence.tray,
            tray_only: !now.presence.main,
        };
        let presence_changed = first || now.presence != start.presence;
        if presence_changed && next != previous {
            saved &= self.tray.set_presence(next);
        }
        // The setup of a new installation is only over once every choice is kept.
        if first && saved {
            saved = self.setup.save(true).is_ok();
            if saved {
                self.start_prices();
            }
        }
        self.configure_limits();
        self.sync_quota_sources();
        if !saved {
            // What could be saved is the new start, so that Skip doesn't take it back.
            let mut kept = self.setup_choices(self.startup.enabled());
            if !language_saved {
                kept.language = start.language;
            }
            self.setup.edit(ctx, |view| {
                view.start = kept;
                view.failed = true;
                true
            });
            self.try_setup(ctx);
            self.sync_tray_presence(ctx, previous);
            return;
        }
        self.setup.close(ctx);
        self.sync_tray_presence(ctx, previous);
        if !self.tray.presence().tray_only {
            self.set_visible(ctx, true);
        }
    }

    /// Takes back what was only tried. After a new installation the shown language stays.
    fn skip_setup(&mut self, ctx: &Context) {
        let Some((first, start, now)) = self.setup.choices() else {
            return;
        };
        self.appearance.try_look(ctx, None);
        if first {
            self.language.choose(now.language, ctx);
            let _ = self.setup.save(true);
            self.start_prices();
            self.configure_limits();
            self.sync_quota_sources();
        } else {
            self.language.preview(start.language, ctx);
        }
        self.setup.close(ctx);
        if first && !self.tray.presence().tray_only {
            self.set_visible(ctx, true);
        }
    }

    /// Shows the tools found so far.
    pub(super) fn publish_setup(&mut self, ctx: &Context) {
        if !self.setup.shown() {
            return;
        }
        let live = self.snapshot.as_ref().filter(|_| !self.snapshot_saved);
        let failed = self.collection_error.is_some() || self.history_error.is_some();
        let scan = match live {
            _ if failed => Scan::Done,
            None => Scan::Running,
            Some(_) if self.history_reconciled => Scan::Done,
            Some(_) => Scan::Partial,
        };
        let usage = UsageView::current(
            Local::now().date_naive(),
            live,
            self.history.as_ref(),
            self.recent_models.as_ref(),
            self.lifetime.as_ref(),
        );
        let month = usage.for_period(Period::Month).totals;
        let month = month.or_else(|| usage.for_period(Period::Today).totals);
        let earlier = usage.for_period(Period::AllTime).totals;
        let readings = self.surface_readings.0.iter().map(|quota| Reading {
            service: quota.provider.tool().map_or(
                Service::Provider(quota.provider.logo(), quota.provider.label()),
                Service::Tool,
            ),
            accounts: quota.accounts.len(),
            left: quota.windows.iter().map(|window| window.left()).collect(),
        });
        let found = Discovery::new(scan, month, earlier, readings);
        self.setup.edit(ctx, |view| {
            let changed = view.found != found;
            view.found = found;
            changed
        });
    }
}

#[cfg(test)]
mod tests;
