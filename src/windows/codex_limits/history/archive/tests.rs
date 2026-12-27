use super::*;
use crate::windows::codex_limits::history::{Sample, readings};
use crate::windows::hub_receiver::{AccountIdentity, AccountProvider};
use crate::windows::limit_checks::Wanted;
use crate::windows::limit_credentials::{Credentials, Record, tests::close};
use crate::windows::limit_readings::{Account, Counter, Provider, Spend, Window};
use crate::windows::tool_limits::Credential;
use chrono::TimeDelta;
use serde_json::Value;
use std::fs;

fn archive(path: PathBuf) -> Archive {
    Archive {
        path,
        file: Mutex::default(),
        closed: AtomicBool::default(),
        saved: Mutex::default(),
    }
}

fn save(credentials: &mut Credentials, replace: Option<u64>, text: &str) -> Record {
    let key = Credential::new(text.into(), String::new());
    let id = credentials.save(replace, "kimi", &key).unwrap();
    let mut accounts = credentials.accounts("kimi");
    accounts.find(|record| record.id == id).unwrap().clone()
}

fn job(origin: Origin) -> Job {
    Job {
        wanted: Wanted {
            tool: "kimi",
            check: "kimi",
            origin,
        },
        max_age: TimeDelta::minutes(5),
        cancelled: Default::default(),
        refused: None,
    }
}

/// Keeps a reading and returns what its chart shows, the newest first.
fn keep(
    archive: &Archive,
    job: &Job,
    person: Option<&str>,
    checked: DateTime<Utc>,
    used: f64,
) -> Vec<f64> {
    let windows = ["Orchard team", "Other"]
        .map(|label| Window::named(label.into(), None, Some(used), None, None));
    let kimi = Provider::find("kimi").unwrap();
    let mut quota = Quota::read(kimi, checked, job.max_age, windows.to_vec());
    let key = |id| AccountIdentity::from_verified_parts(AccountProvider::Factory, &[id]);
    quota.accounts = vec![Account {
        key: person.map(key),
        ..Default::default()
    }];
    archive.keep(job, &mut quota);
    let used = readings(&quota.history, &quota.windows[0]);
    used.into_iter().map(|reading| reading.1).collect()
}

#[test]
fn a_balance_keeps_what_was_spent_from_it() {
    let root = tempfile::tempdir().unwrap();
    let archive = archive(root.path().join("history.json"));
    let now = Utc::now();
    let kept = |sign_in: Option<[u8; 32]>, ago, left: f64| {
        let mut window = Window::named("Orchard team".into(), None, None, None, None);
        window.spend = Some(Spend {
            currency: "CNY".into(),
            counter: Some(Counter::Left(left)),
            ..Spend::default()
        });
        let job = job(Origin::SignIn);
        let kimi = Provider::find("kimi").unwrap();
        let checked = now - TimeDelta::seconds(ago);
        let mut quota = Quota::read(kimi, checked, job.max_age, vec![window]);
        quota.sign_in = sign_in;
        archive.keep(&job, &mut quota);
        quota.windows[0].spend.as_ref().unwrap().total
    };
    let first = Some([1; 32]);
    assert_eq!(kept(first, 9, 5.0), Some(0.0));
    assert_eq!(kept(first, 8, 3.5), Some(1.5));
    assert_eq!(kept(first, 7, 13.5), Some(1.5));
    // Another key is another account, and an unknown one has none.
    assert_eq!(kept(Some([2; 32]), 6, 1.0), Some(0.0));
    assert_eq!(kept(None, 5, 1.0), None);
    assert_eq!(kept(first, 4, 13.0), Some(2.0));
    let saved = fs::read_to_string(root.path().join("history.json")).unwrap();
    assert!(!saved.contains("Orchard"));
}

#[test]
fn a_reading_is_saved_without_names_until_its_account_is_removed() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("history.json");
    let now = Utc::now();
    // The first version kept only the accounts, under keys that could be guessed.
    fs::write(
        &path,
        r#"{"4f2a":[{"checked":"2026-01-01T00:00:00Z","windows":[]}]}"#,
    )
    .unwrap();
    let archive = archive(path.clone());
    archive.prune(now).unwrap();
    assert!(!path.exists());
    let mut credentials = Credentials::open(root.path());
    let mut save = |replace, text| save(&mut credentials, replace, text);
    let first = save(None, "fixture-one");
    let other = save(None, "fixture-two");
    let replaced = save(Some(first.id), "fixture-three");
    let kept_for = |job: &Job, person, ago, used| {
        keep(&archive, job, person, now - TimeDelta::seconds(ago), used)
    };
    let kept = |job: &Job, ago, used| kept_for(job, None, ago, used);
    assert_eq!(kept(&job(Origin::Saved(first)), 20, 10.0), [10.0]);
    let other_id = other.id;
    let other = job(Origin::Saved(other));
    assert_eq!(kept(&other, 15, 70.0), [70.0]);
    // Another credential for the same account goes on with its history.
    let replaced = job(Origin::Saved(replaced));
    assert_eq!(kept(&replaced, 10, 25.0), [25.0, 10.0]);
    // Nobody knows whose sign-in this is, unless the provider names the account.
    let local = job(Origin::SignIn);
    assert!(kept(&local, 9, 80.0).is_empty() && kept(&local, 8, 81.0).is_empty());
    assert_eq!(kept_for(&local, Some("ada"), 7, 30.0), [30.0]);
    assert_eq!(kept_for(&local, Some("grace"), 6, 40.0), [40.0]);
    assert_eq!(kept_for(&local, Some("ada"), 5, 31.0), [31.0, 30.0]);
    let cancelled = replaced;
    cancelled.cancelled.store(true, Ordering::Relaxed);
    assert!(kept(&cancelled, 1, 90.0).is_empty());
    let read = || fs::read_to_string(&path).unwrap();
    let saved: Value = serde_json::from_str(&read()).unwrap();
    assert_eq!(saved["accounts"].as_object().unwrap().len(), 4);
    assert!(!saved["accounts"].to_string().contains("90.0"));
    let person = AccountIdentity::from_verified_parts(AccountProvider::Factory, &["ada"]);
    // Neither names nor what someone who knows them could work out.
    let guesses = [
        hash(None, b"account", &[b"kimi", person.key.as_bytes()]).unwrap(),
        hash(None, b"saved", &[&other_id.to_le_bytes()]).unwrap(),
        hash(None, b"window", &[b"Orchard team"]).unwrap()[..16].into(),
    ];
    for private in ["Orchard".into(), "kimi".into(), person.key]
        .iter()
        .chain(&guesses)
    {
        assert!(!read().contains(private), "{private}");
    }

    // Another profile has other keys for the same account.
    let copy = self::archive(root.path().join("other.json"));
    let (first_secret, _) = archive.read().unwrap().unwrap();
    assert_ne!(first_secret, copy.read_or_start().unwrap().0);

    // Removing an account takes its readings away, also from a check that still runs.
    let kept_ids = credentials.ids().unwrap().into_iter();
    let kept_ids: Vec<_> = kept_ids.filter(|id| *id != other_id).collect();
    *archive.saved.lock().unwrap() = Some(kept_ids);
    archive.prune(now).unwrap();
    let (secret, file) = archive.read().unwrap().unwrap();
    let gone = owner(&secret, other_id).unwrap();
    assert_eq!(file.accounts.len(), 3);
    assert!(file.accounts.keys().all(|key| !key.starts_with(&gone)));
    assert!(kept(&other, 1, 71.0).is_empty());

    // Readings that are too old go without a new one, but not because of one wrong clock.
    archive.prune(now + TimeDelta::days(181)).unwrap();
    let (_, mut file) = archive.read().unwrap().unwrap();
    assert!(file.accounts.remove(SEEN).is_some() && file.accounts.len() == 3);
    for sample in file.accounts.values_mut().flatten() {
        sample.checked -= TimeDelta::days(181);
    }
    let last = file.accounts.keys().next().unwrap().clone();
    let sample = |hours| Sample {
        checked: now - TimeDelta::hours(hours),
        windows: Vec::new(),
        amounts: Vec::new(),
    };
    file.accounts
        .insert(last.clone(), vec![sample(30), sample(1)]);
    archive.write(file).unwrap();
    archive.prune(now).unwrap();
    let (_, file) = archive.read().unwrap().unwrap();
    assert_eq!(file.accounts.into_keys().collect::<Vec<_>>(), [last]);
    // Two starts a day apart agree, so the rest goes too, although nothing is read any more.
    archive.prune(now + TimeDelta::days(200)).unwrap();
    assert_eq!(archive.read().unwrap().unwrap().1.accounts.len(), 2);
    archive.prune(now + TimeDelta::days(201)).unwrap();
    assert!(!path.exists());
}

#[test]
fn removing_an_account_starts_the_clean_up() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("history.json");
    let secret = [7; 32];
    let key = |id| format!("{}/one", owner(&secret, id).unwrap());
    let sample =
        |used| crate::windows::codex_limits::history::tests::sample(Utc::now(), 0, used, None);
    let accounts = [1, 2].map(|id| (key(id), vec![sample(5.0)])).into();
    let secret = seal(SCOPE, &secret).unwrap();
    profile_json::write(&path, &File { secret, accounts }).unwrap();
    let left = |count| {
        let start = std::time::Instant::now();
        loop {
            let file = profile_json::read_limited::<File>(&path, FILE_LIMIT).unwrap();
            if file.accounts.len() == count {
                break file.accounts.into_keys().next().unwrap();
            }
            assert!(start.elapsed().as_secs() < 10);
            thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let archive = Archive::open(path.clone(), Some(vec![1, 2]));
    archive.follow(Some(vec![1, 2, 3]));
    left(2);
    archive.follow(Some(vec![2, 3]));
    assert_eq!(left(1), key(2));
}

#[test]
fn a_file_that_cant_be_used_is_left_alone_and_kept_beside_a_new_one() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("history.json");
    let archive = archive(path.clone());
    *archive.saved.lock().unwrap() = Some(Vec::new());
    let now = Utc::now();
    let job = job(Origin::SignIn);
    // Sealed for something else.
    let other = format!(
        r#"{{"secret":"{}","accounts":{{}}}}"#,
        seal("other", &[7; 32]).unwrap()
    );
    let newer = r#"{"version":2,"secret":"","accounts":{"a":{}}}"#;
    for (number, text) in [other.as_str(), newer, "{\"secret"].into_iter().enumerate() {
        fs::write(&path, text).unwrap();
        assert!(archive.prune(now).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), text);

        assert_eq!(keep(&archive, &job, Some("ada"), now, 30.0), [30.0]);
        let kept = path.with_extension(format!("unreadable-{}.json", number + 1));
        assert_eq!(fs::read_to_string(kept).unwrap(), text);
        assert_eq!(archive.read().unwrap().unwrap().1.accounts.len(), 1);
    }
}

#[test]
fn a_secret_that_does_not_open_now_keeps_its_history() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("history.json");
    let archive = archive(path.clone());
    let now = Utc::now();
    let job = job(Origin::SignIn);
    let kept = |ago, used| {
        let checked = now - TimeDelta::seconds(ago);
        keep(&archive, &job, Some("ada"), checked, used)
    };
    let switch = || {
        let mut saved: Value = profile_json::read(&path).unwrap();
        close(&mut saved["secret"]);
        profile_json::write(&path, &saved).unwrap();
    };
    let files = || fs::read_dir(root.path()).unwrap().count();
    assert_eq!(kept(9, 10.0), [10.0]);
    switch();
    let closed = fs::read(&path).unwrap();
    assert!(archive.prune(now).is_err() && kept(8, 20.0).is_empty());
    assert_eq!((fs::read(&path).unwrap(), files()), (closed.clone(), 1));
    assert!(archive.closed());
    // Without the file there is nothing to open.
    fs::remove_file(&path).unwrap();
    assert!(archive.prune(now).is_ok() && !archive.closed());
    fs::write(&path, &closed).unwrap();
    switch();
    assert_eq!(kept(7, 30.0), [30.0, 10.0]);
    assert!(!archive.closed());

    // Once it has nothing left to show, a new one starts beside it.
    fs::write(&path, &closed).unwrap();
    let file = fs::File::options().write(true).open(&path).unwrap();
    let old = now - VISIBLE - TimeDelta::hours(1);
    file.set_modified(old.into()).unwrap();
    drop(file);
    assert_eq!((kept(6, 40.0), files()), (vec![40.0], 2));
    let beside = path.with_extension("unreadable-1.json");
    assert_eq!(fs::read(beside).unwrap(), closed);
}

#[cfg(windows)]
#[test]
fn settings_dont_wait_while_a_reading_is_saved() {
    use tokio::net::windows::named_pipe::ServerOptions;
    let root = tempfile::tempdir().unwrap();
    let mut credentials = Credentials::open(root.path());
    let job = job(Origin::Saved(save(&mut credentials, None, "fixture")));
    // Reading this file takes until the server goes.
    let name = root.path().file_name().unwrap().display();
    let path = PathBuf::from(format!(r"\\.\pipe\token-monitor{name}"));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let archive = archive(path.clone());
    thread::scope(|scope| {
        let _runtime = runtime.enter();
        let server = ServerOptions::new().create(&path).unwrap();
        let saving = scope.spawn(|| keep(&archive, &job, None, Utc::now(), 30.0));
        let opened = async {
            let wait = std::time::Duration::from_secs(10);
            tokio::time::timeout(wait, server.connect()).await
        };
        runtime.block_on(opened).unwrap().unwrap();
        let [reads, waits] = [
            archive.file.try_lock().is_err(),
            archive.saved.try_lock().is_err(),
        ];
        server.disconnect().unwrap();
        assert!(saving.join().unwrap().is_empty());
        assert!(reads && !waits, "Settings would wait");
    });
}

#[test]
fn a_reading_without_its_known_account_is_left_out() {
    let root = tempfile::tempdir().unwrap();
    let archive = archive(root.path().join("history.json"));
    let mut credentials = Credentials::open(root.path());
    let named = job(Origin::Saved(save(&mut credentials, None, "fixture-one")));
    let unnamed = job(Origin::Saved(save(&mut credentials, None, "fixture-two")));
    let now = Utc::now();
    let kept = |job, person, ago, used| {
        let checked = now - TimeDelta::seconds(ago);
        keep(&archive, job, person, checked, used)
    };
    assert_eq!(kept(&named, Some("ada"), 9, 10.0), [10.0]);
    assert!(kept(&named, None, 8, 20.0).is_empty());
    assert_eq!(kept(&named, Some("ada"), 7, 30.0), [30.0, 10.0]);
    // A provider that never names the account keeps its one history.
    assert_eq!(kept(&unnamed, None, 6, 40.0), [40.0]);
    assert_eq!(kept(&unnamed, None, 5, 50.0), [50.0, 40.0]);
    assert_eq!(archive.read().unwrap().unwrap().1.accounts.len(), 2);
}
