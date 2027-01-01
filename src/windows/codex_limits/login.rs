//! Adds a Codex account with the sign-in of the installed Codex, in a new folder of its own.
//! Nothing here opens what Codex writes into the folder. Only [`super::account_switch`] does.

use super::accounts::{Profile, Profiles, Saved, TAKEN};
use super::rpc::{self, Error};
use crate::desktop_locale::{fill, language_of, phrase};
use crate::desktop_look::rows;
use crate::platform::in_background;
use crate::windows::private_folder::{self, PrivateFolder};
use crate::windows::proxy;
use eframe::egui::{self, Context, Ui};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// The start of the name of a folder without a finished sign-in, and of one with it.
pub(in crate::windows) const PENDING: &str = "pending-";
pub(in crate::windows) const SIGNED_IN: &str = "account-";
pub(super) const TIME_LIMIT: Duration = Duration::from_secs(10 * 60);
const OUTPUT_LIMIT: usize = 8000;
/// The only page of a sign-in that is offered as a link.
const PAGE: &str = "https://auth.openai.com/oauth/authorize?";

/// The sign-in that runs, and what the settings show of one.
#[derive(Default)]
pub(super) struct Logins {
    running: Option<Login>,
    /// The name for the next account.
    label: String,
    /// The button was clicked.
    pub(super) asked: bool,
}

struct Login {
    link: Option<String>,
    events: Receiver<Event>,
    cancelled: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

enum Event {
    Link(String),
    Ended(Result<Saved, &'static str>),
}

impl Login {
    fn start(
        executable: impl FnOnce() -> Option<PathBuf> + Send + 'static,
        root: PathBuf,
        label: String,
        route: Option<proxy::Route>,
        time_limit: Duration,
        ctx: &Context,
        save: impl FnOnce(Profile) -> Result<Saved, &'static str> + Send + 'static,
    ) -> Option<Self> {
        let (send, events) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let ctx = ctx.clone();
        let say = move |event| {
            let _ = send.send(event);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        };
        let run = move || {
            let ended = (|| {
                let exe = executable().ok_or(Error::Missing.message(super::Source::Codex))?;
                let folder = run(&exe, &root, route.as_ref(), time_limit, &stop, &say)?;
                let home = match folder.keep(SIGNED_IN) {
                    Ok(home) => home,
                    Err(folder) => {
                        end_setup(&exe, folder.path(), route.as_ref());
                        return Err("Could not keep the folder of the Codex account.");
                    }
                };
                let added = if stop.load(Ordering::Relaxed) {
                    Err("The sign-in was cancelled.")
                } else {
                    save(Profile::managed(label, home.clone()))
                };
                if added.is_err() {
                    end_setup(&exe, &home, route.as_ref());
                }
                added
            })();
            say(Event::Ended(ended));
        };
        let worker = thread::Builder::new().name("codex-login".into()).spawn(run);
        Some(Self {
            link: None,
            events,
            cancelled,
            worker: Some(worker.ok()?),
        })
    }

    /// Takes the approved sign-in link and reports when the command ends.
    fn poll(&mut self) -> Option<Result<Saved, &'static str>> {
        loop {
            match self.events.try_recv() {
                Ok(Event::Link(link)) => self.link = Some(link),
                Ok(Event::Ended(ended)) => return Some(ended),
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => return Some(Err(FAILED)),
            }
        }
    }

    fn link(&self) -> Option<&str> {
        self.link.as_deref()
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn end_setup(exe: &Path, home: &Path, route: Option<&proxy::Route>) {
    // Cancelling the setup doesn't cancel signing out. Only the new home is used.
    let _ = super::removal::logout(Some(exe), home, route, &AtomicBool::new(false));
    let _ = private_folder::remove_owned(home);
}

pub(super) const FAILED: &str = "Codex didn’t finish the sign-in.";

/// Makes a folder for one account, which goes when it isn't kept. The second part holds its
/// place until it is dropped.
pub(in crate::windows) fn new_folder(
    root: &Path,
) -> std::io::Result<(PrivateFolder, Vec<fs::File>)> {
    let parent = root.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let _parent = private_folder::hold(parent)?;
    match fs::create_dir(root) {
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
        result => result?,
    }
    let folder = PrivateFolder::create(root, PENDING)?;
    private_folder::mark_owned(folder.path())?;
    let held = private_folder::hold(folder.path())?;
    Ok((folder, held))
}

/// The same with the settings of Codex.
pub(super) fn new_home(root: &Path) -> std::io::Result<(PrivateFolder, Vec<fs::File>)> {
    let (folder, held) = new_folder(root)?;
    std::io::Write::write_all(
        &mut fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(folder.path().join("config.toml"))?,
        b"cli_auth_credentials_store = \"file\"\n",
    )?;
    Ok((folder, held))
}

fn run(
    exe: &Path,
    root: &Path,
    route: Option<&proxy::Route>,
    time_limit: Duration,
    cancelled: &AtomicBool,
    say: &(impl Fn(Event) + Clone + Send + 'static),
) -> Result<PrivateFolder, &'static str> {
    let (folder, held) =
        new_home(root).map_err(|_| "Could not create a folder for the Codex account.")?;
    let mut command = Command::new(exe);
    rpc::in_managed_home(&mut command, folder.path())
        .arg("login")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(route) = route {
        route.apply(&mut command);
    }
    let offer = || {
        let say = say.clone();
        move |link| say(Event::Link(link))
    };
    let child = in_background(&mut command).spawn();
    let mut child = child.map_err(|_| Error::Start.message(super::Source::Codex))?;
    let mut readers = Vec::new();
    readers.extend(
        child
            .stdout
            .take()
            .map(|pipe| pass_on(pipe, approved_link, offer())),
    );
    readers.extend(
        child
            .stderr
            .take()
            .map(|pipe| pass_on(pipe, approved_link, offer())),
    );
    let ended = wait(&mut child, time_limit, cancelled, FAILED);
    // A browser can keep the pipes open, so nothing waits for the readers for long.
    let last = Instant::now();
    while last.elapsed() < Duration::from_millis(500)
        && readers.iter().any(|reader| !reader.is_finished())
    {
        thread::sleep(Duration::from_millis(5));
    }
    // Release the home before a failed sign-in drops and deletes the folder.
    drop(held);
    ended.map(|()| folder)
}

/// Waits for the sign-in of a CLI, and ends it when it was cancelled or takes too long.
pub(in crate::windows) fn wait(
    child: &mut Child,
    time_limit: Duration,
    cancelled: &AtomicBool,
    failed: &'static str,
) -> Result<(), &'static str> {
    let started = Instant::now();
    let ended = loop {
        match child.try_wait() {
            Ok(None) => (),
            Ok(Some(status)) if status.success() => break Ok(()),
            _ => break Err(failed),
        }
        if cancelled.load(Ordering::Relaxed) {
            break Err("The sign-in was cancelled.");
        }
        if started.elapsed() > time_limit {
            break Err("The sign-in took too long. Try again.");
        }
        thread::sleep(Duration::from_millis(50));
    };
    // Only the CLI itself. The browser it opened stays.
    let _ = child.kill();
    let _ = child.wait();
    ended
}

/// Reads what a CLI writes and offers the first link in it that `approved` lets through.
pub(in crate::windows) fn pass_on(
    mut pipe: impl Read + Send + 'static,
    approved: fn(&[u8]) -> Option<String>,
    offer: impl Fn(String) + Send + 'static,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut buffer = [0; 1024];
        let mut word = Vec::new();
        let mut oversized = false;
        let mut offered = false;
        while let Ok(length @ 1..) = pipe.read(&mut buffer) {
            if offered {
                continue;
            }
            for &byte in &buffer[..length] {
                if byte.is_ascii_whitespace() {
                    if !oversized && let Some(link) = approved(&word) {
                        offer(link);
                        offered = true;
                        break;
                    }
                    word.clear();
                    oversized = false;
                } else if word.len() == OUTPUT_LIMIT {
                    oversized = true;
                } else {
                    word.push(byte);
                }
            }
        }
    })
}

fn approved_link(word: &[u8]) -> Option<String> {
    let link = std::str::from_utf8(word).ok()?;
    if !link.is_ascii()
        || link.bytes().any(|byte| byte.is_ascii_control())
        || !link.starts_with(PAGE)
    {
        return None;
    }
    let url = reqwest::Url::parse(link).ok()?;
    (url.query().is_some_and(|query| !query.is_empty()) && url.fragment().is_none())
        .then(|| link.to_owned())
}

impl Profiles {
    pub(super) fn signing_in(&self) -> bool {
        self.logins.running.is_some()
    }
    pub(super) fn login_root(&self) -> PathBuf {
        self.path.with_file_name("codex-accounts")
    }

    /// Removes what a sign-in left behind when the app ended during it.
    pub(super) fn clean_up_logins(&self) {
        private_folder::clean_up_owned(&self.login_root(), PENDING);
    }

    /// Starts the sign-in with the installed Codex. An empty name gets a number.
    pub(super) fn sign_in(
        &mut self,
        executable: impl FnOnce() -> Option<PathBuf> + Send + 'static,
        route: Option<proxy::Route>,
        ctx: &Context,
    ) {
        if self.signing_in() || self.removing() || self.switching() {
            return;
        }
        let mut label = self.logins.label.trim().to_owned();
        if label.is_empty() {
            let language = language_of(ctx);
            let number = |number| language.fill("Account {number}", &[("number", &number)]);
            let mut free = (self.count() + 1..).map(number);
            let free = free.find(|label| self.check(label) != Err(TAKEN));
            label = free.unwrap_or_default();
        }
        let login = self.check(&label).and_then(|()| {
            Login::start(
                executable,
                self.login_root(),
                label,
                route,
                TIME_LIMIT,
                ctx,
                self.save_login(),
            )
            .ok_or(FAILED)
        });
        self.message = login.as_ref().err().copied();
        self.logins.running = login.ok();
    }

    /// Takes what a sign-in brought. Returns whether it added a profile.
    pub(super) fn poll_login(&mut self) -> bool {
        let Some(login) = &mut self.logins.running else {
            return false;
        };
        let Some(ended) = login.poll() else {
            return false;
        };
        self.logins.running = None;
        match ended {
            Ok(saved) => {
                self.saved = saved;
                self.logins.label.clear();
                self.message = Some("Added the Codex account.");
                true
            }
            Err(message) => {
                self.message = Some(message);
                false
            }
        }
    }

    pub(super) fn login_ui(&mut self, ui: &mut Ui) {
        if let Some(login) = &self.logins.running {
            rows::note(ui, "Finish the sign-in in the browser.");
            let link = login.link();
            let mut cancel = false;
            ui.horizontal_wrapped(|ui| {
                if let Some(link) = link {
                    if ui.button(phrase(ui, "Open sign-in page")).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(link));
                    }
                    if ui.button(phrase(ui, "Copy link")).clicked() {
                        ui.ctx().copy_text(link.to_owned());
                    }
                }
                cancel = ui.button(phrase(ui, "Cancel")).clicked();
            });
            if cancel {
                login.cancelled.store(true, Ordering::Relaxed);
            }
            return;
        }
        let label = ui.label(phrase(ui, "Profile name"));
        let number = self.count() + 1;
        let hint = fill(ui, "Account {number}", &[("number", &number)]);
        ui.add(
            egui::TextEdit::singleline(&mut self.logins.label)
                .id_salt("codex-login-name")
                .hint_text(hint)
                .char_limit(64),
        )
        .labelled_by(label.id);
        if ui.button(phrase(ui, "Add Codex account")).clicked() {
            self.logins.asked = true;
        }
        rows::note(
            ui,
            "Runs the sign-in of the installed Codex in a new folder of this app. Your own Codex sign-in stays as it is.",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_look::rows::clicked;
    use crate::platform::testing::stand_in;

    struct Fixture {
        root: tempfile::TempDir,
        profiles: Profiles,
        ctx: Context,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let default = root.path().join("default");
            fs::create_dir(&default).unwrap();
            let profiles = Profiles::open(root.path().join("profiles.json"), default);
            let ctx = Context::default();
            Self {
                root,
                profiles,
                ctx,
            }
        }

        /// Starts a sign-in with a stand-in for Codex.
        fn sign_in(&mut self, [batch, shell]: [&str; 2]) {
            let exe = self.root.path().join("codex.cmd");
            let batch = format!("echo %*>\"%~dp0args.txt\"\r\n{batch}");
            let shell = format!("echo \"$*\" > \"$here/args.txt\"\n{shell}");
            stand_in(&exe, &batch, &shell);
            self.profiles.sign_in(move || Some(exe), None, &self.ctx);
        }

        fn until(&mut self, done: impl Fn(&Self) -> bool) -> bool {
            let started = Instant::now();
            let mut added = false;
            while !done(self) {
                assert!(started.elapsed() < Duration::from_secs(20));
                added |= self.profiles.poll_login();
                thread::sleep(Duration::from_millis(5));
            }
            added
        }

        fn end(&mut self) -> bool {
            self.until(|own| own.profiles.logins.running.is_none())
        }

        fn folders(&self) -> Vec<String> {
            let folders = fs::read_dir(self.profiles.login_root()).unwrap();
            let names = folders.map(|own| own.unwrap().file_name().into_string().unwrap());
            names.collect()
        }

        fn click(&mut self, name: &str) {
            let profiles = &mut self.profiles;
            clicked(Some(name), |ui| profiles.login_ui(ui));
        }
    }

    const SIGNS_IN: [&str; 2] = [
        "echo Starting local login server on http://localhost:1455.\r\n\
         echo https://auth.openai.com/oauth/authorize?state=fixture 1>&2\r\n\
         echo {\"tokens\":\"fixture-token\"}>\"%CODEX_HOME%\\auth.json\"",
        "echo Starting local login server on http://localhost:1455.\n\
         echo 'https://auth.openai.com/oauth/authorize?state=fixture' >&2\n\
         echo '{\"tokens\":\"fixture-token\"}' > \"$CODEX_HOME/auth.json\"",
    ];
    /// Prints the link and stays until it is ended.
    const WAITS: [&str; 2] = [
        "echo https://auth.openai.com/oauth/authorize?state=fixture 1>&2\r\n:a\r\ngoto a",
        "echo 'https://auth.openai.com/oauth/authorize?state=fixture' >&2\nsleep 60",
    ];

    #[test]
    fn a_sign_in_adds_an_account_in_a_folder_of_its_own() {
        let mut test = Fixture::new();
        test.sign_in(SIGNS_IN);
        assert!(test.end());
        assert_eq!(test.profiles.message, Some("Added the Codex account."));
        let args = fs::read_to_string(test.root.path().join("args.txt")).unwrap();
        assert!(args.trim().ends_with(" login"));
        assert!(args.contains("cli_auth_credentials_store"));
        let beside = test.profiles.beside();
        assert_eq!(
            (beside.len(), test.profiles.name(2)),
            (1, Some("Account 2"))
        );
        assert!(beside[0].home.join("auth.json").is_file());
        assert!(!test.root.path().join("default/auth.json").exists());
        let folders = test.folders();
        assert!(folders.len() == 1 && folders[0].starts_with(SIGNED_IN));
        // It stays at the next start, and nothing of the sign-in is in the saved list.
        let path = test.root.path().join("profiles.json");
        assert!(!fs::read_to_string(&path).unwrap().contains("fixture"));
        let again = Profiles::open(path, test.root.path().join("default"));
        assert!(again.beside()[0].home.join("auth.json").is_file());
        assert_eq!(
            again.managed_home(super::super::accounts::Choice::Saved(0)),
            Some(beside[0].home.as_path())
        );

        // A name that is taken starts nothing.
        test.profiles.logins.label = "account 2".into();
        test.sign_in(SIGNS_IN);
        assert_eq!(test.profiles.message, Some(TAKEN));
        assert!(test.profiles.logins.running.is_none() && test.folders().len() == 1);
    }

    #[test]
    fn review_a_a_successful_login_is_signed_out_when_saving_the_profile_fails() {
        let root = tempfile::tempdir().unwrap();
        let exe = root.path().join("codex.cmd");
        stand_in(
            &exe,
            "echo %*>>\"%~dp0args.txt\"\r\necho %CODEX_HOME%>>\"%~dp0homes.txt\"\r\nexit /b 0",
            "echo \"$*\" >> \"$here/args.txt\"\necho \"$CODEX_HOME\" >> \"$here/homes.txt\"",
        );
        let login_root = root.path().join("accounts");
        let mut login = Login::start(
            move || Some(exe),
            login_root.clone(),
            "Fixture".into(),
            None,
            Duration::from_secs(5),
            &Context::default(),
            |_| Err("Fixture could not save."),
        )
        .unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        let result = loop {
            if let Some(result) = login.poll() {
                break result;
            }
            assert!(Instant::now() < end);
            thread::sleep(Duration::from_millis(10));
        };
        assert!(matches!(result, Err("Fixture could not save.")));
        assert_eq!(fs::read_dir(login_root).unwrap().count(), 0);
        let args = fs::read_to_string(root.path().join("args.txt")).unwrap();
        assert_eq!(args.lines().count(), 2, "{args}");
        let mut commands = args
            .lines()
            .filter_map(|line| line.split_whitespace().last());
        assert_eq!(commands.next(), Some("login"));
        assert_eq!(commands.next(), Some("logout"));
        let homes = fs::read_to_string(root.path().join("homes.txt")).unwrap();
        assert!(
            homes
                .lines()
                .all(|path| Path::new(path).starts_with(root.path()))
        );
    }

    #[test]
    fn an_unfinished_sign_in_leaves_no_folder() {
        let mut test = Fixture::new();
        test.sign_in([
            "echo Codex says no\r\necho x>\"%CODEX_HOME%\\auth.json\"\r\nexit /b 1",
            "echo Codex says no\necho x > \"$CODEX_HOME/auth.json\"\nexit 1",
        ]);
        assert!(!test.end());
        assert_eq!(test.profiles.message, Some(FAILED));
        assert!(test.profiles.beside().is_empty() && test.folders().is_empty());

        // The link shows while it runs, and cancelling ends it.
        test.sign_in(WAITS);
        let linked = |own: &Fixture| {
            own.profiles
                .logins
                .running
                .as_ref()
                .unwrap()
                .link()
                .is_some()
        };
        test.until(linked);
        assert_eq!(test.folders().len(), 1);
        test.click("Cancel");
        assert!(!test.end() && test.folders().is_empty());
        assert_eq!(test.profiles.message, Some("The sign-in was cancelled."));

        // So does the end of the app.
        test.sign_in(WAITS);
        test.until(linked);
        test.profiles.logins.running = None;
        assert!(test.folders().is_empty());

        test.profiles.sign_in(|| None, None, &test.ctx);
        assert!(!test.end());
        assert!(
            test.profiles
                .message
                .unwrap()
                .starts_with("Codex was not found.")
        );
    }

    #[test]
    fn a_sign_in_takes_only_so_long_and_links_only_to_its_page() {
        let test = Fixture::new();
        let exe = test.root.path().join("codex.cmd");
        stand_in(&exe, WAITS[0], WAITS[1]);
        let stop = AtomicBool::new(false);
        let ended = run(&exe, test.root.path(), None, Duration::ZERO, &stop, &|_| ());
        assert_eq!(ended.err(), Some("The sign-in took too long. Try again."));

        for (output, link) in [
            ("open https://auth.openai.com/oauth/authorize?a=1", None),
            (
                "Diagnostics only: private-fixture\nhttps://auth.openai.com/oauth/authorize?a=1\n",
                Some("https://auth.openai.com/oauth/authorize?a=1"),
            ),
            (
                "https://auth.openai.com.example/oauth/authorize?a=1\n",
                None,
            ),
            ("http://auth.openai.com/oauth/authorize?a=1\n", None),
            (
                "https://auth.openai.com/oauth/authorize?a=1#private-fixture\n",
                None,
            ),
        ] {
            let (send, events) = mpsc::channel();
            pass_on(output.as_bytes(), approved_link, move |link| {
                let _ = send.send(link);
            })
            .join()
            .unwrap();
            let mut seen = events.into_iter();
            assert_eq!(seen.next().as_deref(), link);
            assert!(seen.next().is_none());
        }
    }
}
