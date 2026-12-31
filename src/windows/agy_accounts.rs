//! Several Google accounts for the Antigravity CLI. Each one has a folder of its own, where the
//! installed `agy` signs in and renews that login by itself. A click puts one of them where the
//! CLI on this computer has its login, and what was there is kept in a folder first.
//!
//! The CLI can make an older copy of a login useless when it renews it. So the account it uses is
//! only read as the user has it, and no check runs while an account changes.

mod store;

use crate::atomic_file;
use crate::desktop_locale::phrase;
use crate::platform::in_background;
use crate::windows::codex_limits::account_switch::Button;
use crate::windows::codex_limits::login::{self, PENDING, SIGNED_IN};
use crate::windows::limit_checks::Origin;
use crate::windows::limit_settings::account_label;
use crate::windows::private_folder::{self, Place};
use crate::windows::tool_limits::cli;
use crate::windows::tray::AccountMenu;
use eframe::egui::{self, Context, Ui};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
pub(super) use store::valid_email;
use store::{Live, Login, System};

/// In a remote session the CLI has its login in a file.
pub(super) const REMOTE: [&str; 5] = [
    "SSH_TTY",
    "SSH_CLIENT",
    "SSH_CONNECTION",
    "WSL_DISTRO_NAME",
    "WSL_INTEROP",
];
const ACCOUNT: &str = "account.json";
const TIME_LIMIT: Duration = Duration::from_secs(5 * 60);
/// How often the login of the CLI is looked at, besides when the limits come on screen.
const LOOK: Duration = Duration::from_secs(5 * 60);

const MISSING: &str = "Install Antigravity CLI (agy) to add a Google account.";
const FAILED: &str = "Could not add the Google account.";
const NOT_STORED: &str = "Could not securely store this account.";
const NO_LOGIN: &str = "No supported Google login found. Sign in to the Antigravity CLI first.";
const CLOSED: &str = "Could not access the Antigravity CLI login store.";
const CHANGED: &str =
    "The CLI login changed during the switch. Check the current account and try again.";
const SIGNED_OUT: &str = "Sign in again";

/// Checks hold it to read, and a change of the accounts holds it alone.
static LOGINS: RwLock<()> = RwLock::new(());

pub(super) fn reading() -> RwLockReadGuard<'static, ()> {
    LOGINS.read().unwrap_or_else(PoisonError::into_inner)
}

impl From<store::Error> for &'static str {
    fn from(error: store::Error) -> Self {
        match error {
            store::Error::Unavailable => CLOSED,
            store::Error::Changed => CHANGED,
        }
    }
}

/// An account that is read. The one that the CLI uses has no folder here.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Profile {
    pub(super) slot: Option<u64>,
    pub(super) email: String,
    pub(super) home: Option<PathBuf>,
}

impl Profile {
    /// Whether the folder still has a login of this account.
    pub(super) fn has_login(&self) -> bool {
        let home = self.home.as_deref();
        home.is_none_or(|home| login_in(home).is_some_and(|own| own.email == self.email))
    }
}

fn login_in(home: &Path) -> Option<Login> {
    Login::parse(&store::read_file(&store::token_file(home)).ok()??)
}

/// Whose folder it is, also once the CLI has taken the login away.
#[derive(Deserialize, Serialize)]
struct Owner {
    email: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Saved {
    pub(super) slot: u64,
    pub(super) email: String,
    home: PathBuf,
}

/// The folder with the folders of the accounts.
#[derive(Clone)]
struct Homes(PathBuf);

impl Homes {
    fn list(&self) -> io::Result<Vec<Saved>> {
        let folders = match fs::read_dir(&self.0) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            folders => folders?,
        };
        let mut saved = Vec::new();
        for folder in folders {
            let home = folder?.path();
            let ours = private_folder::place(&self.0, SIGNED_IN, &home) == Place::Ours;
            if !ours || !private_folder::marked(&home) {
                continue;
            }
            let owner = store::read_file(&home.join(ACCOUNT)).ok().flatten();
            let owner = owner.and_then(|file| serde_json::from_slice::<Owner>(&file).ok());
            let slot = home.file_name().and_then(|name| name.to_str());
            let slot = slot.and_then(|name| name.strip_prefix(SIGNED_IN));
            let slot = slot.and_then(|number| u64::from_str_radix(number, 16).ok());
            if let (Some(slot), Some(Owner { email })) = (slot, owner)
                && valid_email(&email)
            {
                saved.push(Saved { slot, email, home });
            }
        }
        saved.sort_by(|a, b| a.email.cmp(&b.email));
        saved.dedup_by(|a, b| a.email == b.email);
        Ok(saved)
    }

    /// Keeps a login in the folder of its account, or in a new one. Returns its slot.
    fn save(&self, login: &Login) -> io::Result<u64> {
        let saved = self.list()?;
        if let Some(own) = saved.iter().find(|own| own.email == login.email) {
            store::write_file(&store::token_file(&own.home), &login.contents)?;
            return Ok(own.slot);
        }
        let (folder, held) = login::new_folder(&self.0)?;
        let email = login.email.clone();
        // The owner comes first, so a login never stays that isn't listed.
        let owner = serde_json::to_vec(&Owner { email })?;
        atomic_file::write(&folder.path().join(ACCOUNT), &owner)?;
        store::write_file(&store::token_file(folder.path()), &login.contents)?;
        drop(held);
        let kept = folder.keep(SIGNED_IN);
        kept.map_err(|_| io::Error::from(io::ErrorKind::PermissionDenied))?;
        let mut saved = self.list()?.into_iter();
        let own = saved.find(|own| own.email == login.email);
        Ok(own.ok_or(io::ErrorKind::NotFound)?.slot)
    }
}

/// Whom the CLI on this computer is signed in as.
#[derive(Clone, Debug, PartialEq)]
enum Now {
    Nobody,
    Account(String),
    /// Any saved account could be the one.
    Unknown,
}

/// Something that happens away from the windows. Dropping it ends it and waits for that.
struct Task<T> {
    ended: Receiver<T>,
    cancelled: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl<T: Send + 'static> Task<T> {
    fn start(ctx: &Context, run: impl FnOnce(&AtomicBool) -> T + Send + 'static) -> Option<Self> {
        let (send, ended) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let ctx = ctx.clone();
        let run = move || {
            let _ = send.send(run(&stop));
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        };
        let worker = thread::Builder::new()
            .name("agy-accounts".into())
            .spawn(run);
        Some(Self {
            ended,
            cancelled,
            worker: Some(worker.ok()?),
        })
    }
}

impl<T> Task<T> {
    /// What it brought once it has ended, or nothing when it broke off.
    fn poll(&self) -> Option<Option<T>> {
        match self.ended.try_recv() {
            Err(TryRecvError::Empty) => None,
            ended => Some(ended.ok()),
        }
    }
}

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// What a change did.
struct Done {
    now: Option<Now>,
    /// The account that was added or removed, which isn't paused any more.
    fresh: Option<u64>,
}

type Ended = Result<Done, &'static str>;

/// Puts the account of this slot where the CLI has its login.
fn switch(homes: &Homes, live: &dyn Live, slot: u64) -> Ended {
    let _alone = LOGINS.write().unwrap_or_else(PoisonError::into_inner);
    let saved = homes.list().map_err(|_| NOT_STORED)?;
    let target = saved.into_iter().find(|own| own.slot == slot);
    let target = target.ok_or(SIGNED_OUT)?;
    let next = login_in(&target.home).filter(|own| own.email == target.email);
    let next = next.ok_or(SIGNED_OUT)?;
    let before = live.read().map_err(|_| CLOSED)?;
    let current = match &before.contents {
        Some(contents) => Some(Login::parse(contents).ok_or(NO_LOGIN)?),
        None => None,
    };
    if current.as_ref().map(|own| &own.email) != Some(&target.email) {
        // Without a copy to come back to, the login of the CLI stays.
        if let Some(current) = &current {
            homes.save(current).map_err(|_| NOT_STORED)?;
        }
        store::replace(live, &before, &next)?;
    }
    Ok(Done {
        now: Some(Now::Account(target.email)),
        fresh: None,
    })
}

/// Keeps the account of a finished sign-in.
fn add(homes: &Homes, live: &dyn Live, login: &Login, cancelled: &AtomicBool) -> Ended {
    let _alone = LOGINS.write().unwrap_or_else(PoisonError::into_inner);
    let before = live.read().map_err(|_| CLOSED)?;
    if cancelled.load(Ordering::Relaxed) {
        return Err(CANCELLED);
    }
    let slot = homes.save(login).map_err(|_| NOT_STORED)?;
    let current = before.contents.as_deref().map(Login::parse);
    let now = match current {
        None => Some(Now::Nobody),
        Some(Some(current)) => {
            // Else the next switch would keep the older login over this one.
            if current.email == login.email && current != *login {
                store::replace(live, &before, login)?;
            }
            Some(Now::Account(current.email))
        }
        Some(None) => None,
    };
    Ok(Done {
        now,
        fresh: Some(slot),
    })
}

fn remove(account: &Saved) -> Ended {
    let _alone = LOGINS.write().unwrap_or_else(PoisonError::into_inner);
    private_folder::remove_owned(&account.home).map_err(|_| NOT_STORED)?;
    Ok(Done {
        now: None,
        fresh: Some(account.slot),
    })
}

/// The login of the CLI says whose it is. If it doesn't, the CLI itself can.
fn look(live: &dyn Live, exe: Option<PathBuf>, cancelled: &AtomicBool) -> Now {
    let _login = reading();
    let known = match live.read().map(|held| held.contents) {
        Ok(None) => return Now::Nobody,
        Ok(Some(contents)) => Login::parse(&contents).map(|own| own.email),
        Err(_) => None,
    };
    let asked = || Some(cli::antigravity_account(&exe?, None, cancelled)?.1);
    known.or_else(asked).map_or(Now::Unknown, Now::Account)
}

const CANCELLED: &str = "The sign-in was cancelled.";

/// Signs in with the installed CLI in a folder that goes afterwards.
fn sign_in(
    exe: &Path,
    homes: &Homes,
    time_limit: Duration,
    cancelled: &AtomicBool,
    offer: impl Fn(String) + Send + 'static,
) -> Result<Login, &'static str> {
    let (folder, held) = login::new_folder(&homes.0).map_err(|_| NOT_STORED)?;
    let mut command = cli::agy(exe, Some(folder.path())).map_err(|_| FAILED)?;
    command
        .arg("login")
        .current_dir(folder.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = in_background(&mut command).spawn().map_err(|_| FAILED)?;
    // A browser can keep the pipe open, so nothing waits for the reader.
    let output = child.stdout.take();
    let _reader = output.map(|pipe| login::pass_on(pipe, approved_link, offer));
    let ended = login::wait(&mut child, time_limit, cancelled, FAILED);
    drop(held);
    ended?;
    login_in(folder.path()).ok_or(FAILED)
}

/// The page of Google that a sign-in opens, which is the only link that is offered.
fn approved_link(word: &[u8]) -> Option<String> {
    let word = std::str::from_utf8(word).ok()?;
    let link = &word[word.find("https://")?..];
    if !link.is_ascii() || link.bytes().any(|byte| byte.is_ascii_control()) {
        return None;
    }
    let url = reqwest::Url::parse(link).ok()?;
    let google = url.host_str() == Some("accounts.google.com") && url.port().is_none();
    let plain = url.username().is_empty() && url.password().is_none();
    let page = ["/o/oauth2/auth", "/o/oauth2/v2/auth"].contains(&url.path());
    (google && plain && page).then(|| link.to_owned())
}

type Find = Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>;

pub(super) struct Accounts {
    homes: Homes,
    live: Arc<dyn Live>,
    /// Finds the CLI.
    find: Find,
    saved: Vec<Saved>,
    now: Option<Now>,
    looking: Option<Task<Now>>,
    looked: Option<Instant>,
    /// Whether the limits were on screen at the last look.
    shown: bool,
    signing_in: Option<Task<Ended>>,
    link: Arc<Mutex<Option<String>>>,
    /// The switch to this account, or the removal of one.
    changing: Option<(Option<u64>, Task<Ended>)>,
    /// The account that the last switch failed for, and why.
    failed: Option<(u64, &'static str)>,
    message: Option<&'static str>,
    fresh: Option<u64>,
}

impl Accounts {
    pub(super) fn open(state: &Path) -> Self {
        let find = Arc::new(|| cli::executable("agy"));
        Self::with(state, Arc::new(System::open()), find)
    }

    fn with(state: &Path, live: Arc<dyn Live>, find: Find) -> Self {
        let homes = Homes(state.join("antigravity-accounts"));
        // What a sign-in left behind when the app ended during it.
        private_folder::clean_up_owned(&homes.0, PENDING);
        let mut accounts = Self {
            homes,
            live,
            find,
            saved: Vec::new(),
            now: None,
            looking: None,
            looked: None,
            shown: false,
            signing_in: None,
            link: Arc::default(),
            changing: None,
            failed: None,
            message: None,
            fresh: None,
        };
        accounts.list();
        accounts
    }

    fn list(&mut self) {
        match self.homes.list() {
            Ok(saved) => self.saved = saved,
            Err(_) => self.message = Some(NOT_STORED),
        }
        if self.saved.is_empty() {
            // Nothing asks for the login of the CLI then, so it would only grow old.
            self.now = None;
            self.looking = None;
            self.looked = None;
        }
    }

    /// Takes what has ended and looks at the login of the CLI when it is time. Returns whether
    /// the accounts have to be checked anew.
    /// Without `shown` the provider is off, and nothing looks at that login.
    pub(super) fn poll(&mut self, ctx: &Context, shown: Option<bool>) -> bool {
        let mut changed = false;
        let on = shown.is_some();
        let shown = shown.unwrap_or(false);
        let before = std::mem::replace(&mut self.shown, shown);
        let came = shown && !before;
        if let Some(ended) = self.signing_in.as_ref().and_then(Task::poll) {
            self.signing_in = None;
            let ended = ended.unwrap_or(Err(FAILED));
            let failed = ended.as_ref().err().copied();
            changed |= self.settle(ended);
            self.message = failed.filter(|why| *why != CANCELLED);
        }
        let ended = self.changing.as_ref();
        if let Some((slot, ended)) = ended.and_then(|(slot, task)| Some((*slot, task.poll()?))) {
            self.changing = None;
            let ended = ended.unwrap_or(Err(CLOSED));
            let failed = ended.as_ref().err().copied();
            self.failed = slot.zip(failed);
            self.message = failed;
            changed |= self.settle(ended);
        }
        if let Some(now) = self.looking.as_ref().and_then(Task::poll) {
            self.looking = None;
            let now = Some(now.unwrap_or(Now::Unknown));
            changed |= self.now != now;
            self.now = now;
        }
        let due = self.looked.is_none_or(|at| at.elapsed() >= LOOK) || came;
        let busy = self.looking.is_some() || self.changing.is_some();
        if on && due && !busy && !self.saved.is_empty() {
            self.looked = Some(Instant::now());
            let (live, find) = (Arc::clone(&self.live), Arc::clone(&self.find));
            self.looking = Task::start(ctx, move |stop| look(&*live, find(), stop));
        }
        changed
    }

    /// Also a change that failed can have moved something.
    fn settle(&mut self, ended: Ended) -> bool {
        // A look from before the change could bring back what was there.
        self.looking = None;
        self.looked = None;
        if let Ok(done) = ended {
            self.now = done.now.or(self.now.take());
            self.fresh = done.fresh.or(self.fresh);
        }
        self.list();
        true
    }

    /// The account that was added or removed since the last call.
    pub(super) fn take_fresh(&mut self) -> Option<u64> {
        self.fresh.take()
    }

    pub(super) fn saved(&self) -> &[Saved] {
        &self.saved
    }

    /// The address of the account that the CLI uses. It is known once an account is saved here.
    pub(super) fn current(&self) -> Option<&str> {
        match &self.now {
            Some(Now::Account(email)) => Some(email),
            _ => None,
        }
    }

    fn is_current(&self, own: &Saved) -> bool {
        self.current() == Some(&own.email)
    }

    pub(super) fn message(&self) -> Option<&'static str> {
        self.message
    }

    pub(super) fn signing_in(&self) -> bool {
        self.signing_in.is_some()
    }

    fn switching(&self) -> bool {
        matches!(self.changing, Some((Some(_), _)))
    }

    pub(super) fn busy(&self) -> bool {
        self.changing.is_some() || self.signing_in()
    }

    /// What is checked. `None` without saved accounts, when only the CLI itself is asked.
    pub(super) fn checks(&self, paused: impl Fn(u64) -> bool) -> Option<Vec<Origin>> {
        if self.saved.is_empty() {
            return None;
        }
        // Until it is known whose login the CLI has, a second copy of it could run.
        let current = match &self.now {
            None => return Some(Vec::new()),
            Some(Now::Unknown) => return Some(vec![Origin::Cli]),
            Some(Now::Nobody) => None,
            Some(Now::Account(email)) => Some(email),
        };
        let slot = |email: &String| {
            let own = self.saved.iter().find(|own| own.email == *email);
            own.map(|own| own.slot)
        };
        // Pausing never hides the account that the CLI uses.
        let live = current.map(|email| Profile {
            slot: slot(email),
            email: email.clone(),
            home: None,
        });
        let others = self.saved.iter();
        let others = others.filter(|own| Some(&own.email) != current && !paused(own.slot));
        let others = others.map(|own| Profile {
            slot: Some(own.slot),
            email: own.email.clone(),
            home: Some(own.home.clone()),
        });
        Some(live.into_iter().chain(others).map(Origin::Agy).collect())
    }

    /// The accounts that the CLI can be switched to, each with its button.
    pub(super) fn buttons(&self, paused: impl Fn(u64) -> bool) -> Vec<(u64, Button)> {
        let button = |slot| match (&self.changing, self.failed) {
            (Some((Some(running), _)), _) if *running == slot => Button::Switching,
            (_, Some((failed, why))) if failed == slot => Button::Failed(why),
            _ => Button::Switch,
        };
        let others = self.saved.iter();
        let others = others.filter(|own| !self.is_current(own) && !paused(own.slot));
        others.map(|own| (own.slot, button(own.slot))).collect()
    }

    pub(super) fn menu(&self, ctx: &Context, paused: impl Fn(u64) -> bool) -> AccountMenu {
        let name = |email: &str| account_label(ctx, email).into_owned();
        let others = self.saved.iter();
        let others = others.filter(|own| !self.is_current(own) && !paused(own.slot));
        let others = others.map(|own| (Some(own.slot), own.email.as_str(), false));
        // The one in use may not be saved yet. A switch saves it first.
        let current = self.current().filter(|_| !self.saved.is_empty());
        let current = current.map(|email| (None, email, true));
        let mut accounts: Vec<_> = others.chain(current).collect();
        accounts.sort_by_key(|own| own.1);
        AccountMenu {
            accounts: accounts
                .into_iter()
                .map(|(slot, email, current)| (slot, name(email), current))
                .collect(),
            switching: self.switching(),
        }
    }

    /// Why the last switch failed, once it has ended.
    pub(super) fn switch_ended(&self) -> Option<Option<&'static str>> {
        (!self.switching()).then(|| self.failed.map(|(_, why)| why))
    }

    pub(super) fn switch(&mut self, slot: u64, ctx: &Context) {
        if self.busy() {
            return;
        }
        let (homes, live) = (self.homes.clone(), Arc::clone(&self.live));
        self.change(Some(slot), ctx, move || switch(&homes, &*live, slot));
    }

    pub(super) fn remove(&mut self, slot: u64, ctx: &Context) {
        let own = self.saved.iter().find(|own| own.slot == slot).cloned();
        if let Some(own) = own.filter(|_| !self.busy()) {
            self.change(None, ctx, move || remove(&own));
        }
    }

    fn change(
        &mut self,
        slot: Option<u64>,
        ctx: &Context,
        run: impl FnOnce() -> Ended + Send + 'static,
    ) {
        (self.failed, self.message) = (None, None);
        self.changing = Task::start(ctx, |_| run()).map(|task| (slot, task));
        if self.changing.is_none() {
            self.failed = slot.map(|slot| (slot, CLOSED));
            self.message = Some(CLOSED);
        }
    }

    pub(super) fn add(&mut self, ctx: &Context) {
        if self.busy() {
            return;
        }
        // Each sign-in has a link of its own.
        self.link = Arc::default();
        let (homes, live) = (self.homes.clone(), Arc::clone(&self.live));
        let (find, link) = (Arc::clone(&self.find), Arc::clone(&self.link));
        let shown = ctx.clone();
        let offer = move |found| {
            *link.lock().unwrap_or_else(PoisonError::into_inner) = Some(found);
            shown.request_repaint_of(egui::ViewportId::ROOT);
        };
        self.signing_in = Task::start(ctx, move |stop| {
            let exe = find().ok_or(MISSING)?;
            let login = sign_in(&exe, &homes, TIME_LIMIT, stop, offer)?;
            add(&homes, &*live, &login, stop)
        });
        self.message = self.signing_in.is_none().then_some(FAILED);
    }

    /// What the settings show while a sign-in runs.
    pub(super) fn sign_in_ui(&self, ui: &mut Ui) {
        let Some(running) = &self.signing_in else {
            return;
        };
        crate::desktop_look::rows::note(ui, "Finish the sign-in in the browser.");
        let link = self.link.lock().unwrap_or_else(PoisonError::into_inner);
        ui.horizontal_wrapped(|ui| {
            if let Some(link) = &*link {
                if ui.button(phrase(ui, "Open sign-in page")).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(link));
                }
                if ui.button(phrase(ui, "Copy link")).clicked() {
                    ui.ctx().copy_text(link.clone());
                }
            }
            if ui.button(phrase(ui, "Cancel")).clicked() {
                running.cancelled.store(true, Ordering::Relaxed);
            }
        });
    }
}

#[cfg(test)]
mod tests;
