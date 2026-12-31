use super::store::tests::{Fake, login};
use super::*;
use crate::platform::testing::stand_in;

const HOME: &str = "home@example.com";
const WORK: &str = "work@example.com";

struct Fixture {
    root: tempfile::TempDir,
    live: Arc<Fake>,
    accounts: Accounts,
    ctx: Context,
}

fn open(root: &Path, live: &Arc<Fake>) -> Accounts {
    let exe = root.join("agy.cmd");
    let find = Arc::new(move || exe.is_file().then(|| exe.clone()));
    Accounts::with(root, Arc::clone(live) as Arc<dyn Live>, find)
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let live = Arc::new(Fake::default());
        let accounts = open(root.path(), &live);
        Self {
            accounts,
            root,
            live,
            ctx: Context::default(),
        }
    }

    /// The CLI on this computer is signed in to this account.
    fn uses(&self, email: &str, renewal: &str) {
        *self.live.contents.lock().unwrap() = Some(login(email, renewal));
    }

    fn live(&self) -> Option<Login> {
        Login::parse(self.live.contents.lock().unwrap().as_ref()?)
    }

    fn renewal(&self, email: &str) -> Option<Vec<u8>> {
        let saved = self.accounts.homes.list().unwrap();
        let own = saved.iter().find(|own| own.email == email)?;
        Some(login_in(&own.home)?.contents)
    }

    /// Saves an account as a sign-in does.
    fn save(&mut self, email: &str, renewal: &str) -> u64 {
        let login = Login::parse(&login(email, renewal)).unwrap();
        let slot = self.accounts.homes.save(&login).unwrap();
        self.accounts.list();
        self.accounts.looked = None;
        slot
    }

    /// Goes on until nothing runs any more. Returns whether the checks changed.
    fn settle(&mut self) -> bool {
        let started = Instant::now();
        let mut changed = false;
        loop {
            changed |= self.accounts.poll(&self.ctx, Some(true));
            let accounts = &self.accounts;
            if !accounts.busy() && accounts.looking.is_none() {
                return changed;
            }
            assert!(started.elapsed() < Duration::from_secs(30));
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn checks(&self, paused: &[u64]) -> Option<Vec<(Option<u64>, String, bool)>> {
        let checks = self.accounts.checks(|slot| paused.contains(&slot))?;
        let of = |origin| match origin {
            Origin::Agy(own) => (own.slot, own.email, own.home.is_none()),
            _ => (None, String::new(), true),
        };
        Some(checks.into_iter().map(of).collect())
    }

    /// The CLI of the test. Its sign-in writes what `next.json` has.
    fn cli(&self, batch: &str, shell: &str) {
        let batch = format!(
            "if \"%1\"==\"login\" goto login\r\nexit /b 1\r\n:login\r\n\
             echo %HOME%^|%USERPROFILE%^|%AGY_CLI_FORCE_FILE_TOKEN_STORAGE%^|%CD%>\"%~dp0seen.txt\"\r\n\
             mkdir \"%USERPROFILE%\\.gemini\\antigravity-cli\"\r\n{batch}"
        );
        let shell = format!(
            "[ \"$1\" = login ] || exit 1\n\
             echo \"$HOME|$USERPROFILE|$AGY_CLI_FORCE_FILE_TOKEN_STORAGE|$PWD\" > \"$here/seen.txt\"\n\
             mkdir -p \"$HOME/.gemini/antigravity-cli\"\n{shell}"
        );
        stand_in(&self.root.path().join("agy.cmd"), &batch, &shell);
    }

    fn folders(&self) -> Vec<String> {
        let folders = fs::read_dir(self.root.path().join("antigravity-accounts"));
        let folders = folders.into_iter().flatten().flatten();
        folders
            .map(|folder| folder.file_name().into_string().unwrap())
            .collect()
    }
}

const SIGNS_IN: [&str; 2] = [
    "echo Open https://accounts.google.com/o/oauth2/v2/auth?client_id=generated to go on\r\n\
     copy \"%~dp0next.json\" \"%USERPROFILE%\\.gemini\\antigravity-cli\\antigravity-oauth-token\" >nul",
    "echo Open https://accounts.google.com/o/oauth2/v2/auth?client_id=generated to go on\n\
     cp \"$here/next.json\" \"$HOME/.gemini/antigravity-cli/antigravity-oauth-token\"",
];

#[test]
fn nothing_opens_the_login_of_the_cli_before_an_account_is_saved() {
    let mut test = Fixture::new();
    test.uses(HOME, "home");
    assert!(!test.settle());
    assert_eq!(*test.live.reads.lock().unwrap(), 0);
    assert!(test.checks(&[]).is_none() && test.accounts.current().is_none());
    assert!(test.accounts.menu(&test.ctx, |_| false).accounts.is_empty());

    let work = test.save(WORK, "work");
    // Until it is known who the CLI is signed in as, no copy of a login runs.
    assert_eq!(test.checks(&[]), Some(Vec::new()));
    assert!(test.settle());
    let shown = [
        (None, HOME.to_owned(), true),
        (Some(work), WORK.to_owned(), false),
    ];
    assert_eq!(test.checks(&[]).unwrap(), shown);
    assert_eq!(test.checks(&[work]).unwrap(), shown[..1]);
    let menu = |paused: &[u64]| {
        let menu = test.accounts.menu(&test.ctx, |slot| paused.contains(&slot));
        menu.accounts
    };
    let own = [
        (None, HOME.to_owned(), true),
        (Some(work), WORK.to_owned(), false),
    ];
    assert_eq!(menu(&[]), own);
    assert_eq!(menu(&[work]), own[..1]);
}

#[test]
fn a_switch_keeps_the_login_of_the_cli_first_and_the_way_back_works() {
    let mut test = Fixture::new();
    test.uses(HOME, "home");
    let work = test.save(WORK, "work");
    test.settle();
    assert_eq!(test.accounts.buttons(|_| false), [(work, Button::Switch)]);
    assert!(test.accounts.buttons(|_| true).is_empty());
    test.accounts.switch(work, &test.ctx);
    assert_eq!(
        test.accounts.buttons(|_| false),
        [(work, Button::Switching)]
    );
    assert!(test.settle());
    assert_eq!(test.live().unwrap().email, WORK);
    assert_eq!(test.accounts.current(), Some(WORK));
    assert_eq!(test.accounts.switch_ended(), Some(None));
    assert_eq!(test.renewal(HOME), Some(login(HOME, "home")));

    // The CLI renewed its login since, so that one is kept over the older copy.
    test.uses(WORK, "renewed");
    let home = test.accounts.saved()[0].slot;
    test.accounts.switch(home, &test.ctx);
    test.settle();
    assert_eq!(test.live().unwrap().email, HOME);
    assert_eq!(test.renewal(WORK), Some(login(WORK, "renewed")));
    // Another start finds both again.
    let again = open(test.root.path(), &test.live);
    assert_eq!(again.saved(), test.accounts.saved());
    assert_eq!(again.saved().len(), 2);
}

#[test]
fn a_switch_that_cannot_work_leaves_the_login_of_the_cli() {
    let mut test = Fixture::new();
    test.uses(HOME, "home");
    let work = test.save(WORK, "work");
    test.settle();
    let fails = |test: &mut Fixture, why| {
        test.accounts.switch(work, &test.ctx);
        test.settle();
        assert_eq!(test.accounts.message(), Some(why));
        assert_eq!(test.accounts.switch_ended(), Some(Some(why)));
        let failed = [(work, Button::Failed(why))];
        assert_eq!(test.accounts.buttons(|_| false), failed);
    };
    // A login that isn't of a Google account of a person can't be kept.
    let other = br#"{"auth_method":"enterprise"}"#.to_vec();
    *test.live.contents.lock().unwrap() = Some(other.clone());
    fails(&mut test, NO_LOGIN);
    assert_eq!(*test.live.contents.lock().unwrap(), Some(other));
    // It could be any of them, so only the CLI itself is asked.
    assert_eq!(test.checks(&[]), Some(vec![(None, String::new(), true)]));

    test.uses(HOME, "home");
    *test.live.closed.lock().unwrap() = true;
    fails(&mut test, CLOSED);
    *test.live.closed.lock().unwrap() = false;
    *test.live.stuck.lock().unwrap() = true;
    fails(&mut test, CHANGED);
    assert_eq!(test.live().unwrap().email, HOME);
    *test.live.stuck.lock().unwrap() = false;

    // The CLI took the login out of the folder. The account is still listed.
    let own = test.accounts.saved().iter().find(|own| own.slot == work);
    fs::remove_file(store::token_file(&own.unwrap().home)).unwrap();
    fails(&mut test, SIGNED_OUT);
    let profile = test.accounts.checks(|_| false).unwrap();
    assert!(profile.iter().any(|own| {
        matches!(own, Origin::Agy(own) if own.slot == Some(work) && !own.has_login())
    }));
}

#[test]
fn a_removed_account_loses_only_its_own_folder() {
    let mut test = Fixture::new();
    let work = test.save(WORK, "work");
    let home = test.save(HOME, "home");
    test.settle();
    // Without a login of the CLI both are read from their folders.
    let both = [(Some(home), HOME, false), (Some(work), WORK, false)];
    let both = both.map(|(slot, email, live)| (slot, email.to_owned(), live));
    assert_eq!(test.checks(&[]).unwrap(), both);
    let foreign = test.root.path().join("antigravity-accounts/account-0");
    fs::create_dir(&foreign).unwrap();
    test.accounts.remove(work, &test.ctx);
    assert!(test.settle());
    assert_eq!(test.accounts.take_fresh(), Some(work));
    assert_eq!(test.accounts.take_fresh(), None);
    assert_eq!(test.checks(&[]).unwrap(), both[..1]);
    assert!(foreign.is_dir() && test.folders().len() == 2);
}

#[test]
fn a_sign_in_uses_a_folder_that_goes_and_renews_a_login_in_use() {
    let mut test = Fixture::new();
    test.accounts.add(&test.ctx);
    test.settle();
    assert_eq!(test.accounts.message(), Some(MISSING));

    test.uses(HOME, "home");
    test.cli(SIGNS_IN[0], SIGNS_IN[1]);
    let next = test.root.path().join("next.json");
    fs::write(&next, login(WORK, "work")).unwrap();
    test.accounts.add(&test.ctx);
    assert!(test.accounts.signing_in());
    assert!(test.settle());
    assert_eq!(test.accounts.message(), None);
    let link = test.accounts.link.lock().unwrap().clone();
    let page = "https://accounts.google.com/o/oauth2/v2/auth?client_id=generated";
    assert_eq!(link.as_deref(), Some(page));
    // The CLI saw only the new folder, and that is gone.
    let seen = fs::read_to_string(test.root.path().join("seen.txt")).unwrap();
    let seen: Vec<_> = seen.trim().split('|').collect();
    assert!(seen[0].contains(PENDING) && seen[0] == seen[1] && seen[2] == "true");
    assert!(Path::new(seen[3]).file_name() == Path::new(seen[0]).file_name());
    let folders = test.folders();
    assert!(folders.len() == 1 && folders[0].starts_with(SIGNED_IN));
    assert_eq!(test.live().unwrap().email, HOME);
    assert_eq!(test.renewal(WORK), Some(login(WORK, "work")));
    let slot = test.accounts.saved()[0].slot;
    assert_eq!(test.accounts.take_fresh(), Some(slot));

    // Signing in again to the account in use renews the login of the CLI too.
    fs::write(&next, login(HOME, "newer")).unwrap();
    test.accounts.add(&test.ctx);
    test.settle();
    assert_eq!(test.accounts.saved().len(), 2);
    let expected = Login::parse(&login(HOME, "newer")).unwrap();
    assert!(test.live().unwrap().contents != login(HOME, "home"));
    let before = test.live.read().unwrap();
    // It is in place already, so putting it there changes nothing.
    store::replace(&*test.live, &before, &expected).unwrap();
    assert!(before == test.live.read().unwrap());
}

#[test]
fn a_sign_in_ends_while_the_provider_is_off() {
    let mut test = Fixture::new();
    test.cli(SIGNS_IN[0], SIGNS_IN[1]);
    let next = test.root.path().join("next.json");
    fs::write(&next, login(WORK, "work")).unwrap();
    test.accounts.add(&test.ctx);
    let started = Instant::now();
    while !test.accounts.poll(&test.ctx, None) {
        assert!(started.elapsed() < Duration::from_secs(30));
        thread::sleep(Duration::from_millis(2));
    }
    assert!(!test.accounts.signing_in() && !test.accounts.busy());
    assert_eq!(test.accounts.saved().len(), 1);
    // Nothing looks at the login of the CLI until the provider is on.
    test.accounts.poll(&test.ctx, None);
    assert!(test.accounts.looking.is_none());
    test.accounts.poll(&test.ctx, Some(false));
    assert!(test.accounts.looking.is_some());
}

#[test]
fn a_sign_in_that_fails_or_is_cancelled_keeps_nothing() {
    let mut test = Fixture::new();
    test.cli("exit /b 3", "exit 3");
    test.accounts.add(&test.ctx);
    test.settle();
    assert_eq!(test.accounts.message(), Some(FAILED));
    // It said that it was done and left no login.
    test.cli("exit /b 0", "exit 0");
    test.accounts.add(&test.ctx);
    test.settle();
    assert_eq!(test.accounts.message(), Some(FAILED));

    test.cli("ping -n 30 127.0.0.1 >nul", "exec sleep 30");
    test.accounts.add(&test.ctx);
    let running = test.accounts.signing_in.as_ref().unwrap();
    running.cancelled.store(true, Ordering::Relaxed);
    test.settle();
    assert_eq!(test.accounts.message(), None);
    let homes = test.accounts.homes.clone();
    let exe = test.root.path().join("agy.cmd");
    let never = AtomicBool::new(false);
    let ended = sign_in(&exe, &homes, Duration::from_millis(50), &never, |_| ());
    let late = "The sign-in took too long. Try again.";
    assert_eq!(ended.err(), Some(late));
    // Windows lets go of the folder once what the CLI started has ended.
    drop(test.accounts);
    test.accounts = open(test.root.path(), &test.live);
    assert!(test.accounts.saved().is_empty());
    assert!(
        !test
            .folders()
            .iter()
            .any(|name| name.starts_with(SIGNED_IN))
    );
}

#[test]
fn only_the_page_of_google_is_offered_as_a_link() {
    let link = |text: &str| approved_link(text.as_bytes());
    for page in ["/o/oauth2/auth?a=b", "/o/oauth2/v2/auth?a=b"] {
        let page = format!("https://accounts.google.com{page}");
        assert_eq!(link(&page).as_ref(), Some(&page));
        assert_eq!(link(&format!("Open:{page}")).as_ref(), Some(&page));
    }
    for other in [
        "http://accounts.google.com/o/oauth2/auth",
        "https://accounts.google.com.example.com/o/oauth2/auth",
        "https://accounts.google.com:8443/o/oauth2/auth",
        "https://user@accounts.google.com/o/oauth2/auth",
        "https://accounts.google.com/o/oauth2/auth/other",
        "https://accounts.google.com/o/oauth2/auth\u{1b}[0m",
        "accounts.google.com",
    ] {
        assert_eq!(link(other), None, "{other}");
    }
}
