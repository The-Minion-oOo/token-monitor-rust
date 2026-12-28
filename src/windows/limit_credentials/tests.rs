use super::*;
use crate::platform::testing::fixed;
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

fn key(text: &str) -> Credential {
    Credential::new(text.into(), String::new())
}

fn files(root: &Path) -> Vec<PathBuf> {
    let files = fs::read_dir(root).unwrap();
    let mut files: Vec<_> = files.map(|file| file.unwrap().path()).collect();
    files.sort();
    files
}

fn opened(credentials: &Credentials, check: &str) -> Vec<Option<Credential>> {
    let accounts = credentials.accounts(check);
    accounts.map(|account| account.open().ok()).collect()
}

/// Changes the saved file as another program could.
fn edit(root: &Path, change: impl FnOnce(&mut Value)) {
    let path = root.join("limit-credentials.json");
    let mut saved = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    change(&mut saved);
    fs::write(path, serde_json::to_vec(&saved).unwrap()).unwrap();
}

#[test]
fn the_saved_key_is_found_only_for_its_own_provider() {
    let root = tempfile::tempdir().unwrap();
    let mut credentials = Credentials::open(root.path());
    let entered = key("generated-key");
    let saved = credentials.save(None, "deepseek", &entered).unwrap();
    let path = root.path().join("limit-credentials.json");
    let before = fs::read(&path).unwrap();
    assert_eq!(
        credentials.matching_saved("deepseek", &entered),
        Some(saved)
    );
    assert_eq!(credentials.matching_saved("kimi", &entered), None);
    assert_eq!(
        credentials.matching_saved("deepseek", &key("other-generated-key")),
        None
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn a_saved_credential_comes_back_whole_and_leaves_nothing_readable() {
    let root = tempfile::tempdir().unwrap();
    let team: Credential = serde_json::from_value(json!({
        "key": "fixture-team-key",
        "workspace": "",
        "team": {"organization": "fixture-org", "project": "fixture-project"},
        "third_party": {
            "server": "https://relay.example.test", "user_id": "481516", "endpoint": "/balance",
            "remaining": "data.left", "used": "", "total": "", "currency": "USD",
            "divisor": "1", "api_key_header": true
        }
    }))
    .unwrap();
    let devin = Credential::new("fixture-bearer".into(), "example-workspace".into());
    let mut credentials = Credentials::open(root.path());
    // Opening and looking writes nothing.
    assert!(credentials.accounts("devin").next().is_none() && files(root.path()).is_empty());
    let checks = [
        ("zaiteam", &team),
        ("custom-balance", &team),
        ("devin", &devin),
    ];
    for (check, credential) in checks {
        credentials.save(None, check, credential).unwrap();
    }
    let credentials = Credentials::open(root.path());
    for (check, credential) in checks {
        assert!(
            opened(&credentials, check) == [Some(credential.clone())],
            "{check}"
        );
    }
    let host = |check| &credentials.accounts(check).next().unwrap().host;
    assert_eq!(host("devin"), "app.devin.ai");
    assert_eq!(host("custom-balance"), "");

    let path = root.path().join("limit-credentials.json");
    assert_eq!(files(root.path()), std::slice::from_ref(&path));
    let text = fs::read_to_string(path).unwrap();
    let saved: Value = serde_json::from_str(&text).unwrap();
    let sealed = saved["accounts"].as_array().unwrap().iter();
    let sealed: Vec<Vec<u8>> = sealed
        .map(|account| {
            STANDARD
                .decode(account["protected"].as_str().unwrap())
                .unwrap()
        })
        .collect();
    for private in [
        "fixture-team-key",
        "fixture-org",
        "fixture-project",
        "relay.example",
        "481516",
        "fixture-bearer",
        "example-workspace",
    ] {
        assert!(!text.contains(private), "{private}");
        let inside = |bytes: &Vec<u8>| {
            let mut parts = bytes.windows(private.len());
            parts.any(|part| part == private.as_bytes())
        };
        assert!(!sealed.iter().any(inside), "{private}");
    }
}

#[test]
fn a_value_copied_to_another_slot_check_or_host_does_not_open() {
    let root = tempfile::tempdir().unwrap();
    let mut credentials = Credentials::open(root.path());
    credentials.save(None, "zai", &key("fixture-one")).unwrap();
    credentials.save(None, "zai", &key("fixture-two")).unwrap();
    let copy = |change: &dyn Fn(&mut Value)| {
        // Each change starts from the file as it was saved.
        profile_json::write(&credentials.saved.path, &credentials.saved.value).unwrap();
        edit(root.path(), |saved| change(&mut saved["accounts"][0]));
        let copied = Credentials::open(root.path());
        let accounts = copied.saved.value.accounts.iter();
        accounts
            .map(|account| account.open().is_ok())
            .collect::<Vec<_>>()
    };
    assert_eq!(copy(&|_| ()), [true, true]);
    let other = serde_json::to_value(&credentials.saved.value.accounts[1]).unwrap();
    let changes: [&dyn Fn(&mut Value); 4] = [
        &|account| account["protected"] = other["protected"].clone(),
        &|account| account["check"] = json!("zai-cn"),
        &|account| account["host"] = json!("open.bigmodel.cn"),
        &|account| {
            account["check"] = json!("zai-cn");
            account["host"] = json!("open.bigmodel.cn");
        },
    ];
    for change in changes {
        assert_eq!(copy(change), [false, true]);
    }
    // A sealed credential whose own fields point elsewhere isn't sent either.
    let moved = Record {
        id: 1,
        check: "zai".into(),
        host: "example.test".into(),
        protected: seal(&scope(1, "zai", "example.test"), &key("fixture")).unwrap(),
        name: None,
    };
    assert!(moved.unseal().is_ok() && moved.open().is_err());
}

#[test]
fn damaged_values_are_kept_aside() {
    let root = tempfile::tempdir().unwrap();
    let mut credentials = Credentials::open(root.path());
    for text in ["fixture-one", "fixture-two", "fixture-three"] {
        credentials.save(None, "deepseek", &key(text)).unwrap();
    }
    edit(root.path(), |saved| {
        // One flipped bit, and bytes that were never encrypted.
        let sealed = &mut saved["accounts"][0]["protected"];
        let mut bytes = STANDARD.decode(sealed.as_str().unwrap()).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        *sealed = json!(STANDARD.encode(bytes));
        saved["accounts"][1]["protected"] = json!("AQAAANCMnd8=");
    });
    let mut credentials = Credentials::open(root.path());
    let before = credentials.saved.value.accounts.clone();
    let open = opened(&credentials, "deepseek");
    assert!(open == [None, None, Some(key("fixture-three"))]);
    // Looking changes nothing. Saving keeps those two, and only those, in another file.
    assert_eq!(files(root.path()).len(), 1);
    credentials
        .save(None, "kimi", &key("fixture-four"))
        .unwrap();
    let kept = root.path().join("limit-credentials.unreadable-1.json");
    assert!(load(&kept).unwrap().accounts == before[..2]);
    assert!(credentials.message().unwrap().contains("kept beside"));
    let credentials = Credentials::open(root.path());
    assert!(opened(&credentials, "deepseek") == [Some(key("fixture-three"))]);
    assert!(opened(&credentials, "kimi") == [Some(key("fixture-four"))]);

    for bytes in [
        &b"{"[..],
        br#"{"version":2,"accounts":[]}"#,
        br#"{"version":1,"accounts":[{"id":0,"check":"zai","host":"","protected":"AQ=="}]}"#,
    ] {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("limit-credentials.json"), bytes).unwrap();
        let mut credentials = Credentials::open(root.path());
        assert!(credentials.accounts("zai").next().is_none() && credentials.message().is_some());
        credentials.save(None, "zai", &key("fixture")).unwrap();
        let kept = root.path().join("limit-credentials.unreadable-1.json");
        assert_eq!(fs::read(kept).unwrap(), bytes);
    }
}

/// The system finds no key for it, as for another user or while its keys can't be read.
pub(in super::super) fn close(sealed: &mut Value) {
    let mut bytes = STANDARD.decode(sealed.as_str().unwrap()).unwrap();
    bytes[if cfg!(windows) { 24 } else { 4 }] ^= 1;
    *sealed = json!(STANDARD.encode(bytes));
}

#[test]
fn a_value_that_does_not_open_now_stays_where_it_is() {
    let root = tempfile::tempdir().unwrap();
    let mut credentials = Credentials::open(root.path());
    let id = credentials.save(None, "zai", &key("fixture-one")).unwrap();
    credentials.rename(id, "Bakery").unwrap();
    edit(root.path(), |saved| {
        close(&mut saved["accounts"][0]["protected"])
    });
    let mut credentials = Credentials::open(root.path());
    let closed = credentials.saved.value.accounts[0].clone();
    assert!(
        closed
            .unseal()
            .is_err_and(|error| error.kind() != io::ErrorKind::InvalidData)
    );
    assert!(closed.open().is_err());
    let other = credentials.save(None, "zai", &key("fixture-two")).unwrap();
    credentials
        .save(Some(other), "zai", &key("fixture-three"))
        .unwrap();
    assert_eq!((credentials.message(), files(root.path()).len()), (None, 1));
    assert!(credentials.saved.value.accounts[0] == closed);
    assert_eq!(credentials.name(id), Some("Bakery"));

    // It opens again as the same account, and in the place of another one it never does.
    edit(root.path(), |saved| {
        close(&mut saved["accounts"][0]["protected"])
    });
    let credentials = Credentials::open(root.path());
    let open = [Some(key("fixture-one")), Some(key("fixture-three"))];
    assert!(opened(&credentials, "zai") == open);
    let sealed = credentials.saved.value.accounts[0].protected.clone();
    edit(root.path(), |saved| {
        saved["accounts"][1]["protected"] = json!(sealed)
    });
    let open = [Some(key("fixture-one")), None];
    assert!(opened(&Credentials::open(root.path()), "zai") == open);

    // Removing one that doesn't open takes it away for good.
    edit(root.path(), |saved| {
        close(&mut saved["accounts"][0]["protected"])
    });
    let mut credentials = Credentials::open(root.path());
    credentials.remove(id).unwrap();
    assert!(
        !fs::read_to_string(&credentials.saved.path)
            .unwrap()
            .contains(&closed.protected)
    );
}

#[test]
fn accounts_are_added_replaced_and_removed() {
    let root = tempfile::tempdir().unwrap();
    let mut credentials = Credentials::open(root.path());
    let first = credentials.save(None, "zai", &key("fixture-one"));
    let second = credentials.save(None, "zai", &key("fixture-two"));
    assert!(first.is_ok() && second.is_ok() && first != second);
    // The same credential isn't checked twice, and a replaced one stays the same account.
    assert_eq!(credentials.save(None, "zai", &key("fixture-one")), first);
    let mut replace = |text| credentials.save(second.ok(), "zai", &key(text));
    assert_eq!(replace("fixture-two"), second);
    assert_eq!(replace("fixture-three"), second);
    assert_eq!(replace("fixture-one"), second);
    assert!(opened(&credentials, "zai") == [Some(key("fixture-one"))]);

    // Nothing incomplete is saved.
    for (check, credential) in [
        ("zai", key("")),
        ("zaiteam", key("fixture")),
        ("typesafe", key("fixture")),
        ("unknown", key("fixture")),
    ] {
        assert!(credentials.save(None, check, &credential).is_err());
    }
    let session = |user: &str| Credential::new("fixture-session".into(), user.into());
    let users = [
        "11111111-1111-4111-8111-111111111111",
        "22222222-2222-4222-8222-222222222222",
    ];
    for user in users {
        credentials.save(None, "grok", &session(user)).unwrap();
    }
    assert!(opened(&credentials, "grok") == [Some(session(users[1]))]);

    // Both regions of a provider count towards the same limit.
    for number in 1..ACCOUNTS {
        let check = if number % 2 == 0 { "zai" } else { "zai-cn" };
        credentials
            .save(None, check, &key(&format!("fixture-{number}")))
            .unwrap();
    }
    assert!(credentials.save(None, "zai", &key("fixture-more")).is_err());

    // A removed value is gone from the disk, and its id isn't used again.
    let removed = credentials.accounts("zai").next().unwrap().clone();
    credentials.remove(removed.id).unwrap();
    let saved = Credentials::open(root.path()).saved.value;
    assert!(!saved.accounts.contains(&removed));
    let next = credentials.save(None, "zai", &key("fixture-more")).unwrap();
    assert!(next != removed.id && saved.accounts.iter().all(|account| account.id != next));
}

#[test]
fn a_check_from_a_newer_version_is_kept_and_ignored() {
    let root = tempfile::tempdir().unwrap();
    let later = Record {
        id: 4,
        check: "later-provider".into(),
        host: "later.example.test".into(),
        protected: seal(
            &scope(4, "later-provider", "later.example.test"),
            &key("fixture"),
        )
        .unwrap(),
        name: None,
    };
    let saved = Saved {
        accounts: vec![later.clone()],
        ..Saved::default()
    };
    profile_json::write(&root.path().join("limit-credentials.json"), &saved).unwrap();
    let mut credentials = Credentials::open(root.path());
    assert!(later.open().is_err());
    credentials.save(None, "zai", &key("fixture")).unwrap();
    assert!(
        Credentials::open(root.path())
            .saved
            .value
            .accounts
            .contains(&later)
    );
    assert_eq!(files(root.path()).len(), 1);
}

#[test]
fn a_removed_or_replaced_credential_is_gone_from_every_file() {
    for replace in [false, true] {
        clear_every_file(replace);
    }
}

fn clear_every_file(replace: bool) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("limit-credentials.json");
    let aside = |number| {
        root.path()
            .join(format!("limit-credentials.unreadable-{number}.json"))
    };
    let mut credentials = Credentials::open(root.path());
    let mut save = |text| credentials.save(None, "zai", &key(text)).unwrap();
    let (first, last) = (save("fixture-one"), save("fixture-two"));
    // A copy with both accounts, one of a foreign user and the first one as it was damaged.
    let mut copy = serde_json::to_value(&credentials.saved.value).unwrap();
    let foreign = json!({"id": 1, "check": "zai", "host": "api.z.ai", "protected": "AQAAANCMnd8="});
    let mut damaged = foreign.clone();
    damaged["id"] = json!(first);
    let accounts = copy["accounts"].as_array_mut().unwrap();
    accounts.extend([foreign.clone(), damaged]);
    let second = accounts[1].clone();
    // The same credential under another account.
    let sealed = seal(&scope(9, "zai", "api.z.ai"), &key("fixture-one")).unwrap();
    accounts.push(json!({"id": 9, "check": "zai", "host": "api.z.ai", "protected": sealed}));
    profile_json::write(&aside(1), &copy).unwrap();
    // What a crash left while this file and another one were saved.
    let left = root.path().join(".token-monitor-1-0.tmp");
    fs::copy(&path, &left).unwrap();
    let other = root.path().join(".token-monitor-1-1.tmp");
    fs::write(&other, "{\"theme\": \"dark\"}").unwrap();

    // Replacing it clears the copies as well.
    if replace {
        let id = credentials.save(Some(first), "zai", &key("fixture-new"));
        assert_eq!(id, Ok(first));
    } else {
        credentials.remove(first).unwrap();
    }
    assert_eq!(credentials.message(), None);
    let kept: Value = profile_json::read(&aside(1)).unwrap();
    assert_eq!(kept["accounts"], json!([second, foreign]));
    assert!(!left.exists() && other.exists());
    let credentials = Credentials::open(root.path());
    let left = replace.then(|| Some(key("fixture-new")));
    let left: Vec<_> = [Some(key("fixture-two"))].into_iter().chain(left).collect();
    assert!(opened(&credentials, "zai") == left);

    // Another one with a file that can't be checked says so and keeps that file.
    let mut credentials = credentials;
    fs::write(aside(2), "{\"accounts\": [{\"id\": 2, \"prot").unwrap();
    if replace {
        let more = key("fixture-more");
        credentials.save(Some(last), "zai", &more).unwrap();
    } else {
        credentials.remove(last).unwrap();
    }
    assert!(credentials.message().unwrap().contains("can still hold"));
    let kept = opened(&credentials, "zai");
    assert!(aside(2).exists() && !kept.contains(&Some(key("fixture-two"))));
}

#[test]
fn a_removal_that_did_not_happen_is_an_error() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("limit-credentials.json");
    let mut credentials = Credentials::open(root.path());
    assert!(credentials.remove(1).is_err());
    let id = credentials.save(None, "zai", &key("fixture-one")).unwrap();
    assert!(credentials.remove(7).is_err());
    // A file that can't be replaced keeps the account in the list, for another try.
    let held = fixed(&path);
    assert!(credentials.remove(id).is_err());
    assert_eq!(opened(&credentials, "zai").len(), 1);
    drop(held);
    let copy = root.path().join("limit-credentials.unreadable-1.json");
    fs::copy(&path, &copy).unwrap();
    let held = fixed(&copy);
    assert!(credentials.remove(id).is_err());
    assert_eq!(opened(&credentials, "zai").len(), 1);
    drop(held);
    credentials.remove(id).unwrap();
    assert!(credentials.remove(id).is_err());

    fs::write(&path, "{").unwrap();
    let error = Credentials::open(root.path()).remove(1).unwrap_err();
    assert!(error.contains("nothing was removed"));
    assert_eq!(fs::read(&path).unwrap(), b"{");
}

#[test]
fn a_failed_save_leaves_no_copy_behind() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("limit-credentials.json");
    Credentials::open(root.path())
        .save(None, "zai", &key("fixture-one"))
        .unwrap();
    edit(root.path(), |saved| {
        saved["accounts"][0]["protected"] = json!("AQAAANCMnd8=");
    });
    let mut credentials = Credentials::open(root.path());
    let held = fixed(&path);
    for _ in 0..2 {
        assert!(credentials.save(None, "zai", &key("fixture-two")).is_err());
        assert_eq!(files(root.path()), std::slice::from_ref(&path));
    }
    drop(held);
    credentials.save(None, "zai", &key("fixture-two")).unwrap();
    assert_eq!(files(root.path()).len(), 2);
}

#[test]
fn a_file_that_could_not_be_read_back_is_not_written() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("limit-credentials.json");
    let mut credentials = Credentials::open(root.path());
    // A credential that opens and nearly fills the file.
    let large = Credential::new("fixture-large".into(), "x".repeat(3_140_000));
    credentials.saved.value = Saved {
        accounts: vec![Record {
            id: 1,
            check: "later-provider".into(),
            host: String::new(),
            protected: seal(&scope(1, "later-provider", ""), &large).unwrap(),
            name: None,
        }],
        ..Saved::default()
    };
    credentials.save(None, "zai", &key("fixture")).unwrap();
    let before = fs::read(&path).unwrap();
    let error = credentials.save(None, "zai", &key(&"k".repeat(8192)));
    assert!(error.unwrap_err().contains("too much space"));
    assert!(fs::read(&path).unwrap() == before && load(&path).is_ok());
}

#[test]
fn a_saved_credential_opens_after_fields_were_added() {
    let sealed = |value: Value| Record {
        id: 1,
        check: "zai".into(),
        host: "api.z.ai".into(),
        protected: STANDARD.encode(
            vault::protect(
                &serde_json::to_vec(&value).unwrap(),
                Some(scope(1, "zai", "api.z.ai").as_bytes()),
            )
            .unwrap(),
        ),
        name: None,
    };
    assert!(sealed(json!({"key": "fixture"})).open().ok() == Some(key("fixture")));
    let newer = json!({"key": "fixture", "team": {}, "third_party": {}, "later": [1]});
    assert!(sealed(newer).open().ok() == Some(key("fixture")));
}

#[test]
fn a_name_is_encrypted_and_stays_with_a_replaced_credential() {
    let root = tempfile::tempdir().unwrap();
    let mut credentials = Credentials::open(root.path());
    let first = credentials.save(None, "zai", &key("fixture-one")).unwrap();
    credentials.rename(first, " fixture-name ").unwrap();
    assert_eq!(credentials.name(first), Some("fixture-name"));
    let text = fs::read_to_string(root.path().join("limit-credentials.json")).unwrap();
    assert!(!text.contains("fixture"));
    let record = |credentials: &Credentials| credentials.accounts("zai").next().unwrap().unnamed();
    let before = record(&credentials);
    credentials.rename(first, "another").unwrap();
    assert!(record(&credentials) == before);
    let next = credentials
        .save(Some(first), "zai", &key("fixture-two"))
        .unwrap();
    let mut reopened = Credentials::open(root.path());
    assert_eq!(reopened.name(next), Some("another"));
    assert!(reopened.rename(next, &"n".repeat(65)).is_err());
    assert_eq!(next, first);
    assert!(reopened.rename(next ^ 1, "missing").is_err());
    reopened.rename(next, "").unwrap();
    assert_eq!(Credentials::open(root.path()).name(next), None);
}

impl Credentials {
    /// With a stand-in keyring that waits until the test answers for the user. The receiver
    /// tells when the app has the answer.
    pub(in crate::windows) fn behind_a_prompt(mut self) -> (Self, Sender<bool>, Receiver<()>) {
        let (answer, answers) = mpsc::channel();
        let (done, answered) = mpsc::channel();
        let answers = Mutex::new(answers);
        let open = Arc::new(AtomicBool::default());
        let is_open = Arc::clone(&open);
        self.keyring = Keyring {
            is_open: Arc::new(move || is_open.load(Ordering::Relaxed)),
            unlock: Arc::new(move |_| {
                let allowed = answers.lock().unwrap().recv().unwrap_or(false);
                open.store(allowed, Ordering::Relaxed);
                Ok(())
            }),
            ..Keyring::default()
        };
        self.read_names();
        let credentials = self.notify(move || _ = done.send(()));
        (credentials, answer, answered)
    }
}

#[test]
fn an_open_prompt_of_the_keyring_holds_nothing_up() {
    let root = tempfile::tempdir().unwrap();
    let mut credentials = Credentials::open(root.path());
    let id = credentials.save(None, "zai", &key("fixture")).unwrap();
    credentials.rename(id, "Bakery").unwrap();
    let (mut credentials, answer, answered) = Credentials::open(root.path()).behind_a_prompt();
    // The accounts are there without their names, and one prompt is enough for all of it.
    for _ in 0..3 {
        credentials.open_names();
        assert!(!credentials.answered(false));
        assert_eq!(
            (credentials.accounts("zai").count(), credentials.name(id)),
            (1, None)
        );
    }
    answer.send(false).unwrap();
    answered.recv().unwrap();
    // The start doesn't ask again by itself. A change does.
    credentials.open_names();
    assert!(credentials.answered(false));
    assert_eq!(credentials.name(id), None);
    assert!(!credentials.answered(true));
    answer.send(true).unwrap();
    answered.recv().unwrap();
    credentials.open_names();
    assert_eq!(credentials.name(id), Some("Bakery"));
    assert!(credentials.answered(true));
}
