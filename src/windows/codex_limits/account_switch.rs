//! Signs Codex on this computer in to an account that was added here, after a click. The account
//! it had is kept in a folder of its own first.
//!
//! Codex renews its sign-in and can make an older copy useless that way. So the account that
//! Codex uses is only ever read through Codex's own folder, and no check runs during a switch.

use super::accounts::{Choice, Profile, Profiles, Saved};
use super::login::{self, SIGNED_IN};
use super::rpc;
use crate::atomic_file;
use crate::desktop_locale::{fill, language_of, phrase};
use crate::desktop_look::rows;
use crate::windows::limit_readings::Provider;
use crate::windows::limit_settings::account_label;
use crate::windows::private_folder::{self, Place};
use crate::windows::proxy;
use crate::windows::tray::AccountMenu;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use eframe::egui::{self, Context, Ui};
use serde_json::Value;
use std::cell::Cell;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver};
use std::sync::{PoisonError, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

const FILE: &str = "auth.json";
const FILE_LIMIT: u64 = 1024 * 1024;
/// A virus scanner or Codex itself can hold the file for a moment.
const TRIES: usize = 20;
/// How long the page trusts its last look at Codex's file.
const TRUST: Duration = Duration::from_secs(2);

const NO_SIGN_IN: &str = "This account has no sign-in that Codex can use. Add it again.";
const KEYRING: &str =
    "Codex keeps its sign-in in the password store of this computer, so it can’t be switched here.";
const API_KEY: &str = "Codex uses an API key on this computer, so its sign-in stays as it is.";
const UNREADABLE: &str = "Could not read the sign-in of Codex, so it stays as it is.";
const NOT_KEPT: &str = "Could not keep the account Codex uses now, so nothing was switched.";
const FAILED: &str = "Could not switch the Codex account. Codex still uses the one it had.";
const SWITCHED: &str = "Switched the Codex account. Restart Codex if it is open.";

/// Checks hold it to read, and a switch holds it alone.
static SIGN_INS: RwLock<()> = RwLock::new(());

/// Reads the limits of the account in `home`. With `codex`, the folder of Codex itself, they
/// come from there while Codex uses the same account.
pub(super) fn read(
    home: &Path,
    codex: Option<&Path>,
    cancelled: &AtomicBool,
    route: Option<&proxy::Route>,
) -> Result<rpc::Snapshot, rpc::Error> {
    let _checks = SIGN_INS.read().unwrap_or_else(PoisonError::into_inner);
    let codex = codex.filter(|codex| in_use(home, codex));
    rpc::read(codex.unwrap_or(home), cancelled, route)
}

/// Whether both folders are signed in to the same account and workspace.
pub(super) fn in_use(home: &Path, codex: &Path) -> bool {
    let identity = |home| Identity::of(&sign_in(home).ok()??);
    let own = identity(home);
    own.is_some() && own == identity(codex)
}

/// Who a sign-in is for. It is only compared and never saved or sent.
#[derive(PartialEq)]
struct Identity {
    account: String,
    email: String,
}

impl Identity {
    fn of(file: &[u8]) -> Option<Self> {
        let auth: Value = serde_json::from_slice(file).ok()?;
        let tokens = &auth["tokens"];
        let claims = tokens["id_token"].as_str().and_then(|token| {
            let claims = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
            serde_json::from_slice::<Value>(&claims).ok()
        });
        let claims = claims.unwrap_or_default();
        let first = |values: [&Value; 2]| {
            let mut texts = values.into_iter().filter_map(Value::as_str);
            let text = texts.find(|text| !text.trim().is_empty());
            text.unwrap_or_default().trim().to_lowercase()
        };
        let account = first([
            &tokens["account_id"],
            &claims["https://api.openai.com/auth"]["chatgpt_account_id"],
        ]);
        let email = first([
            &claims["email"],
            &claims["https://api.openai.com/profile"]["email"],
        ]);
        // Without a way to renew it, Codex can't use it for long.
        let renews = tokens["refresh_token"].as_str();
        let usable = renews.is_some_and(|token| !token.is_empty());
        (usable && !(account.is_empty() && email.is_empty())).then_some(Self { account, email })
    }
}

/// The sign-in file of a folder. `None` without one.
fn sign_in(home: &Path) -> io::Result<Option<Vec<u8>>> {
    let path = home.join(FILE);
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        // Replacing a link would leave the file behind it as it is.
        Ok(file) if !file.is_file() || file.len() > FILE_LIMIT => {
            return Err(io::ErrorKind::InvalidData.into());
        }
        file => _ = file?,
    }
    let mut content = Vec::new();
    fs::File::open(path)?
        .take(FILE_LIMIT)
        .read_to_end(&mut content)?;
    Ok(Some(content))
}

/// Whether Codex reads its sign-in from the file, which it does unless its settings say
/// otherwise.
fn uses_file(codex: &Path) -> io::Result<bool> {
    let settings = match fs::read_to_string(codex.join("config.toml")) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        settings => settings?,
    };
    let own = settings
        .lines()
        .map(str::trim)
        .take_while(|line| !line.starts_with('['));
    let mut stores = own.filter_map(|line| {
        let (name, value) = line.split_once('=')?;
        let name = name.trim().trim_matches(['"', '\'']);
        (name == "cli_auth_credentials_store").then_some(value)
    });
    Ok(stores.all(|value| {
        let value = value.split('#').next().unwrap_or_default().trim();
        value.trim_matches(['"', '\'']) == "file"
    }))
}

fn write(home: &Path, sign_in: &[u8]) -> io::Result<()> {
    let path = home.join(FILE);
    let mut left = TRIES;
    loop {
        match atomic_file::write(&path, sign_in) {
            Err(_) if left > 0 => left -= 1,
            result => return result,
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// What a switch needs of the profiles.
pub(super) struct Job {
    /// The folder of Codex itself.
    pub(super) codex: PathBuf,
    pub(super) root: PathBuf,
    /// The account that Codex gets, and all accounts that were added here.
    pub(super) target: PathBuf,
    pub(super) added: Vec<PathBuf>,
}

/// Switches with `save`, which notes the switch and an account that is new here, and `undo`,
/// which goes back to what was saved before.
fn run(
    job: &Job,
    save: impl FnOnce(Option<(PathBuf, String)>) -> Result<Saved, &'static str>,
    undo: impl FnOnce(),
) -> Result<Saved, &'static str> {
    let _alone = SIGN_INS.write().unwrap_or_else(PoisonError::into_inner);
    let ours = |home: &Path| {
        private_folder::place(&job.root, SIGNED_IN, home) == Place::Ours
            && private_folder::marked(home)
            && private_folder::verify_account_files(home).is_ok()
    };
    if !ours(&job.target) {
        return Err(NO_SIGN_IN);
    }
    let next = sign_in(&job.target).ok().flatten().ok_or(NO_SIGN_IN)?;
    let wanted = Identity::of(&next).ok_or(NO_SIGN_IN)?;
    // The user can have the whole folder behind a link, but not the file.
    let codex = fs::create_dir_all(&job.codex).and_then(|()| job.codex.canonicalize());
    let codex = codex.map_err(|_| UNREADABLE)?;
    if !uses_file(&codex).map_err(|_| UNREADABLE)? {
        return Err(KEYRING);
    }
    let current = sign_in(&codex).map_err(|_| UNREADABLE)?;
    let mut new_home = None;
    if let Some(current) = &current {
        let own = Identity::of(current).ok_or(API_KEY)?;
        if own == wanted {
            return save(None);
        }
        let same = |home: &&PathBuf| {
            let kept = sign_in(home).ok().flatten();
            kept.and_then(|kept| Identity::of(&kept)).as_ref() == Some(&own)
        };
        match job.added.iter().filter(|home| ours(home)).find(same) {
            Some(home) => write(home, current).map_err(|_| NOT_KEPT)?,
            None => {
                let (folder, held) = login::new_home(&job.root).map_err(|_| NOT_KEPT)?;
                write(folder.path(), current).map_err(|_| NOT_KEPT)?;
                drop(held);
                let home = folder.keep(SIGNED_IN).map_err(|_| NOT_KEPT)?;
                new_home = Some((home, own.email));
            }
        }
    }
    let folder = new_home.as_ref().map(|(home, _)| home.clone());
    let forget = || {
        folder
            .iter()
            .for_each(|home| _ = private_folder::remove_owned(home))
    };
    // Saved first, so a computer that stops now doesn't lose the account that is replaced.
    let saved = save(new_home).inspect_err(|_| forget())?;
    let written = write(&codex, &next).is_ok() && sign_in(&codex).ok().flatten() == Some(next);
    if !written {
        // The file is replaced as a whole, so it still has what it had, unless Codex wrote it.
        undo();
        forget();
        return Err(FAILED);
    }
    Ok(saved)
}

#[derive(Default)]
pub(super) struct Switches {
    /// The account of this slot was clicked.
    asked: Option<u64>,
    running: Option<Switch>,
    /// The account that the last switch failed for, and why.
    failed: Option<(u64, &'static str)>,
    /// The slot of the account Codex uses, as of the last look at its file.
    current: Cell<Option<Look>>,
}

/// When Codex’s file was looked at, when it was written, and whose it is.
type Look = (Instant, Option<SystemTime>, Option<u64>);

struct Switch {
    slot: u64,
    ended: Receiver<Result<Saved, &'static str>>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for Switch {
    fn drop(&mut self) {
        // It is short, and the app must not end in the middle of it.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// A program on this computer that can be switched to another account.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::windows) enum Cli {
    Codex,
    Antigravity,
}

impl Cli {
    pub(in crate::windows) const ALL: [Self; 2] = [Self::Codex, Self::Antigravity];

    pub(in crate::windows) fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity CLI",
        }
    }

    /// The one whose limits a provider has.
    pub(in crate::windows) fn of(provider: Provider) -> Option<Self> {
        match provider.entry().id {
            "codex" => Some(Self::Codex),
            "antigravity" => Some(Self::Antigravity),
            _ => None,
        }
    }
}

/// The accounts that these programs can be switched to, each with its button.
pub(in crate::windows) type Buttons = Vec<(Cli, u64, Button)>;

/// What the button of an account says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::windows) enum Button {
    Switch,
    Switching,
    Failed(&'static str),
}

impl Button {
    pub(in crate::windows) fn text(self) -> &'static str {
        match self {
            Self::Switch => "Switch",
            Self::Switching => "Switching…",
            Self::Failed(_) => "Failed",
        }
    }
}

impl Profiles {
    pub(super) fn switching(&self) -> bool {
        self.switches.running.is_some()
    }

    pub(super) fn ask_switch(&mut self, slot: u64) {
        self.switches.asked = Some(slot);
        self.switches.failed = None;
    }

    /// The account that Codex uses, if it was added here. Before the first switch nothing is
    /// looked at.
    pub(in crate::windows) fn current(&self) -> Option<u64> {
        if !self.was_switched() {
            return None;
        }
        let last = self.switches.current.get();
        if let Some((at, _, slot)) = last
            && at.elapsed() < TRUST
        {
            return slot;
        }
        let codex = self.home(Choice::Default)?;
        let written = fs::metadata(codex.join(FILE)).and_then(|file| file.modified());
        let written = written.ok();
        let slot = match last {
            Some((_, before, slot)) if before == written => slot,
            _ => {
                let mut added = self.added();
                added.find_map(|(slot, home)| in_use(home, codex).then_some(slot))
            }
        };
        let look = (Instant::now(), written, slot);
        self.switches.current.set(Some(look));
        slot
    }

    /// The accounts that can be switched to, each with its button.
    pub(super) fn buttons(&self) -> Vec<(u64, Button)> {
        let current = self.current();
        let button = |slot| match (&self.switches.running, self.switches.failed) {
            (Some(running), _) if running.slot == slot => Button::Switching,
            (_, Some((failed, why))) if failed == slot => Button::Failed(why),
            _ => Button::Switch,
        };
        let slots = self.added().map(|(slot, _)| slot);
        let others = slots.filter(|&slot| Some(slot) != current);
        others.map(|slot| (slot, button(slot))).collect()
    }

    pub(super) fn menu(&self, ctx: &Context) -> AccountMenu {
        let current = self.current();
        let name = |choice| account_label(ctx, self.label(choice)).into_owned();
        let own = current.is_none().then(|| {
            let own = language_of(ctx).phrase(self.label(Choice::Default));
            (None, own.to_owned(), true)
        });
        let added = self.choices();
        let added = added.filter(|&choice| self.managed_home(choice).is_some());
        let added = added.map(|choice| {
            let slot = self.slot(choice);
            (Some(slot), name(choice), current == Some(slot))
        });
        AccountMenu {
            accounts: own.into_iter().chain(added).collect(),
            switching: self.switching(),
        }
    }

    pub(super) fn switch_ended(&self) -> Option<Option<&'static str>> {
        (!self.switching()).then(|| self.switches.failed.map(|(_, why)| why))
    }

    /// Starts the switch that was clicked. Returns whether one runs now.
    pub(super) fn start_switch(&mut self, ctx: &Context) -> bool {
        let Some(slot) = self.switches.asked.take() else {
            return false;
        };
        if self.switching() || self.signing_in() || self.removing() || !self.readable() {
            return false;
        }
        let Some((job, save, undo)) = self.switch_job(slot) else {
            return false;
        };
        let (send, ended) = mpsc::channel();
        let ctx = ctx.clone();
        let worker = thread::Builder::new()
            .name("codex-switch".into())
            .spawn(move || {
                let _ = send.send(run(&job, save, undo));
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            });
        self.message = None;
        match worker {
            Ok(worker) => {
                self.switches.running = Some(Switch {
                    slot,
                    ended,
                    worker: Some(worker),
                });
            }
            Err(_) => self.switch_failed(slot, FAILED),
        }
        self.switching()
    }

    fn switch_failed(&mut self, slot: u64, why: &'static str) {
        self.switches.failed = Some((slot, why));
        self.message = Some(why);
    }

    /// Takes the end of a switch. Returns whether Codex has another account now.
    pub(super) fn poll_switch(&mut self) -> bool {
        let Some(switch) = &self.switches.running else {
            return false;
        };
        let ended = match switch.ended.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return false,
            ended => ended.unwrap_or(Err(FAILED)),
        };
        let slot = switch.slot;
        self.switches.running = None;
        self.switches.current.set(None);
        match ended {
            Ok(saved) => {
                self.saved = saved;
                self.cancel();
                self.message = Some(SWITCHED);
                true
            }
            Err(why) => {
                self.switch_failed(slot, why);
                false
            }
        }
    }

    /// The button of an account that was added here, or that Codex uses it.
    pub(super) fn switch_ui(&mut self, ui: &mut Ui, choice: Choice) {
        if self.managed_home(choice).is_none() {
            return;
        }
        let slot = self.slot(choice);
        if self.current() == Some(slot) {
            rows::note(ui, "In use here");
            return;
        }
        let profile = self.shown(ui, choice);
        let label = fill(ui, "Use {profile} in Codex", &[("profile", &profile)]);
        let hint = "Codex on this computer then uses this account. The one it uses now stays in this list.";
        let button = ui.add_enabled(!self.switching(), egui::Button::new(label));
        if button.on_hover_text(phrase(ui, hint)).clicked() {
            self.ask_switch(slot);
        }
    }
}

/// An account that Codex had and that is new here. It is called by its address, or by a number.
pub(super) fn kept(home: PathBuf, email: String, free: impl Fn(&str) -> bool) -> Profile {
    let mut names = std::iter::once(email).chain((1..).map(|number| format!("Codex {number}")));
    let label = names.find(|name| free(name)).unwrap_or_default();
    Profile::managed(label, home)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A sign-in as Codex writes it, with nothing real in it.
    pub(in crate::windows) fn auth(email: &str, account: &str, renewal: &str) -> String {
        let claims = serde_json::json!({
            "email": email,
            "https://api.openai.com/auth": {"chatgpt_account_id": account},
        });
        let claims = URL_SAFE_NO_PAD.encode(claims.to_string());
        serde_json::json!({
            "OPENAI_API_KEY": null,
            "tokens": {
                "id_token": format!("e30.{claims}.c2ln"),
                "access_token": "generated",
                "refresh_token": renewal,
                "account_id": account,
            },
        })
        .to_string()
    }

    struct Fixture {
        root: tempfile::TempDir,
        profiles: Profiles,
    }

    impl Fixture {
        /// Codex uses ada, and work was added here.
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let codex = root.path().join(".codex");
            fs::create_dir(&codex).unwrap();
            fs::write(codex.join(FILE), auth("ada@example.com", "one", "ada-1")).unwrap();
            let profiles = Profiles::open(root.path().join("profiles.json"), codex);
            let mut test = Self { root, profiles };
            test.add("Work", &auth("work@example.com", "two", "work-1"));
            test
        }

        fn add(&mut self, label: &str, sign_in: &str) -> PathBuf {
            let (folder, held) = login::new_home(&self.profiles.login_root()).unwrap();
            fs::write(folder.path().join(FILE), sign_in).unwrap();
            drop(held);
            let Ok(home) = folder.keep(SIGNED_IN) else {
                panic!("the folder stays")
            };
            self.profiles
                .add(Profile::managed(label.into(), home.clone()))
                .unwrap();
            home
        }

        fn codex(&self) -> PathBuf {
            self.root.path().join(".codex")
        }

        /// The renewal key names the exact copy.
        fn renewal(home: &Path) -> String {
            let auth: Value = serde_json::from_slice(&sign_in(home).unwrap().unwrap()).unwrap();
            auth["tokens"]["refresh_token"].as_str().unwrap().into()
        }

        fn home(&self, slot: u64) -> PathBuf {
            let mut added = self.profiles.added();
            added.find(|own| own.0 == slot).unwrap().1.to_owned()
        }

        fn switch(&mut self, slot: u64) -> bool {
            self.profiles.ask_switch(slot);
            assert!(self.profiles.start_switch(&Context::default()));
            let started = Instant::now();
            let mut switched = false;
            while self.profiles.switching() {
                assert!(started.elapsed() < Duration::from_secs(20));
                switched |= self.profiles.poll_switch();
                thread::sleep(Duration::from_millis(5));
            }
            switched
        }
    }

    #[test]
    fn codex_gets_the_account_and_the_newest_copy_of_the_other_is_kept() {
        let mut test = Fixture::new();
        assert_eq!(test.profiles.current(), None);
        assert_eq!(test.profiles.buttons(), [(2, Button::Switch)]);
        assert!(test.switch(2));
        assert_eq!(test.profiles.message, Some(SWITCHED));
        assert_eq!(Fixture::renewal(&test.codex()), "work-1");
        assert_eq!(test.profiles.current(), Some(2));
        // The account Codex had is new in the list, by its address.
        assert_eq!(test.profiles.name(3), Some("ada@example.com"));
        assert_eq!(Fixture::renewal(&test.home(3)), "ada-1");
        assert_eq!(test.profiles.buttons(), [(3, Button::Switch)]);

        // Codex renews its sign-in. Only that copy works now, so it is the one that is kept.
        let renewed = auth("work@example.com", "two", "work-2");
        fs::write(test.codex().join(FILE), renewed).unwrap();
        assert!(test.switch(3));
        assert_eq!(Fixture::renewal(&test.codex()), "ada-1");
        assert_eq!(Fixture::renewal(&test.home(2)), "work-2");
        assert_eq!(test.profiles.current(), Some(3));
        assert_eq!(test.profiles.added().count(), 2);

        // It is the same after a restart.
        let path = test.root.path().join("profiles.json");
        test.profiles = Profiles::open(path, test.codex());
        assert_eq!(test.profiles.current(), Some(3));
        // Switching to the account Codex has already changes no file.
        assert!(test.switch(3));
        assert_eq!(Fixture::renewal(&test.codex()), "ada-1");
    }

    #[test]
    fn an_account_in_use_is_read_from_the_folder_of_codex_only() {
        let mut test = Fixture::new();
        let beside = |test: &Fixture| -> Vec<_> {
            let beside = test.profiles.beside().into_iter();
            beside.map(|own| own.slot()).collect()
        };
        assert_eq!(beside(&test), [2]);
        assert!(test.switch(2));
        // The default profile already reads it. The account that was replaced has its own row.
        assert_eq!(beside(&test), [3]);
        assert_eq!(test.profiles.name(1), Some("Work"));
        assert!(in_use(&test.home(2), &test.codex()));
        assert!(!in_use(&test.home(3), &test.codex()));
        // Another sign-in in a terminal ends that.
        let other = auth("new@example.com", "three", "new-1");
        fs::write(test.codex().join(FILE), other).unwrap();
        test.profiles.switches.current.set(None);
        assert_eq!(test.profiles.current(), None);
        assert_eq!(beside(&test), [2, 3]);
        assert_eq!(test.profiles.name(1), None);
    }

    #[test]
    fn nothing_changes_when_codex_cant_be_switched() {
        let mut test = Fixture::new();
        let own = fs::read(test.codex().join(FILE)).unwrap();
        let failed = |test: &mut Fixture, slot, why| {
            assert!(!test.switch(slot));
            assert_eq!(test.profiles.message, Some(why));
            let button = test
                .profiles
                .buttons()
                .into_iter()
                .find(|own| own.0 == slot);
            assert_eq!(button, Some((slot, Button::Failed(why))));
            assert_eq!(test.profiles.current(), None);
        };
        let settings = test.codex().join("config.toml");
        for store in ["\"keyring\"", "\"auto\" # mine", "'keyring'"] {
            fs::write(&settings, format!("cli_auth_credentials_store = {store}\n")).unwrap();
            failed(&mut test, 2, KEYRING);
        }
        // Only the setting of Codex itself counts, not one of the same name in a section.
        let file = "cli_auth_credentials_store = \"file\"\n[x]\ncli_auth_credentials_store = 1\n";
        fs::write(&settings, file).unwrap();
        assert!(uses_file(&test.codex()).unwrap());

        let empty = test.add("Empty", "{}");
        failed(&mut test, 3, NO_SIGN_IN);
        fs::remove_file(empty.join(FILE)).unwrap();
        failed(&mut test, 3, NO_SIGN_IN);
        assert_eq!(fs::read(test.codex().join(FILE)).unwrap(), own);

        let key = r#"{"OPENAI_API_KEY":"generated"}"#;
        fs::write(test.codex().join(FILE), key).unwrap();
        failed(&mut test, 2, API_KEY);
        assert_eq!(fs::read_to_string(test.codex().join(FILE)).unwrap(), key);

        // Nothing is kept of a switch that didn't happen.
        assert_eq!(test.profiles.added().count(), 2);
        assert_eq!(fs::read_dir(test.profiles.login_root()).unwrap().count(), 2);
    }

    #[test]
    fn a_failed_write_keeps_the_account_and_removes_the_copy() {
        let mut test = Fixture::new();
        // A folder in place of the file can't be replaced.
        fs::remove_file(test.codex().join(FILE)).unwrap();
        fs::create_dir_all(test.codex().join(FILE).join("inside")).unwrap();
        assert!(!test.switch(2));
        assert_eq!(test.profiles.message, Some(UNREADABLE));
        assert_eq!(test.profiles.added().count(), 1);

        // Without a sign-in Codex simply gets the account.
        fs::remove_dir_all(test.codex().join(FILE)).unwrap();
        assert!(test.switch(2));
        assert_eq!(Fixture::renewal(&test.codex()), "work-1");
        assert_eq!(test.profiles.added().count(), 1);
    }

    #[test]
    fn a_switch_waits_for_a_check_and_a_removal_leaves_the_account_in_use() {
        let mut test = Fixture::new();
        let check = SIGN_INS.read().unwrap_or_else(PoisonError::into_inner);
        test.profiles.ask_switch(2);
        assert!(test.profiles.start_switch(&Context::default()));
        thread::sleep(Duration::from_millis(100));
        assert!(!test.profiles.poll_switch() && test.profiles.switching());
        assert_eq!(Fixture::renewal(&test.codex()), "ada-1");
        drop(check);
        let started = Instant::now();
        while !test.profiles.poll_switch() {
            assert!(started.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(5));
        }
        let exe = || -> Option<PathBuf> { panic!("Codex must not sign out") };
        let ctx = Context::default();
        test.profiles.remove(Choice::Saved(0), exe, None, &ctx);
        assert!(!test.profiles.removing());
        assert!(test.home(2).join(FILE).is_file());
    }
}
