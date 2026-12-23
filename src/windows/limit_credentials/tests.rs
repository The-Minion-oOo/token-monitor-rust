use super::*;
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;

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
    credentials.accounts(check).map(Record::open).collect()
}

/// Changes the saved file as another program could.
fn edit(root: &Path, change: impl FnOnce(&mut Value)) {
    let path = root.join("limit-credentials.json");
    let mut saved = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    change(&mut saved);
    fs::write(path, serde_json::to_vec(&saved).unwrap()).unwrap();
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
        .map(|account| serde_json::from_value(account["protected"].clone()).unwrap())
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
            .map(|account| account.open().is_some())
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
        protected: seal(1, "zai", "example.test", &key("fixture")).unwrap(),
    };
    assert!(moved.unseal().is_some() && moved.open().is_none());
}

#[test]
fn values_from_another_user_or_damage_are_kept_aside() {
    let root = tempfile::tempdir().unwrap();
    let mut credentials = Credentials::open(root.path());
    for text in ["fixture-one", "fixture-two", "fixture-three"] {
        credentials.save(None, "deepseek", &key(text)).unwrap();
    }
    edit(root.path(), |saved| {
        // One flipped bit, and bytes this Windows user never encrypted.
        let byte = &mut saved["accounts"][0]["protected"][60];
        *byte = json!(byte.as_u64().unwrap() ^ 1);
        saved["accounts"][1]["protected"] = json!([1, 0, 0, 0, 208, 140, 157, 223]);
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
        br#"{"version":2,"next_id":1,"accounts":[]}"#,
        br#"{"version":1,"next_id":1,"accounts":[{"id":1,"check":"zai","host":"","protected":[1]}]}"#,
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

#[test]
fn accounts_are_added_replaced_and_removed() {
    let root = tempfile::tempdir().unwrap();
    let mut credentials = Credentials::open(root.path());
    let first = credentials.save(None, "zai", &key("fixture-one"));
    let second = credentials.save(None, "zai", &key("fixture-two"));
    assert_eq!((first, second), (Ok(1), Ok(2)));
    // The same credential isn't checked twice.
    assert_eq!(credentials.save(None, "zai", &key("fixture-one")), Ok(1));
    assert_eq!(credentials.save(Some(2), "zai", &key("fixture-two")), Ok(2));
    assert_eq!(credentials.save(Some(2), "zai", &key("fixture-one")), Ok(3));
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

    // A removed value is gone from the disk, and its slot isn't used again.
    let removed = credentials.accounts("zai").next().unwrap().clone();
    credentials.remove(removed.id).unwrap();
    let saved = Credentials::open(root.path()).saved.value;
    assert!(!saved.accounts.contains(&removed));
    let next = credentials.save(None, "zai", &key("fixture-more")).unwrap();
    assert!(saved.accounts.iter().all(|account| account.id < next));
}

#[test]
fn a_check_from_a_newer_version_is_kept_and_ignored() {
    let root = tempfile::tempdir().unwrap();
    let later = Record {
        id: 4,
        check: "later-provider".into(),
        host: "later.example.test".into(),
        protected: seal(4, "later-provider", "later.example.test", &key("fixture")).unwrap(),
    };
    let saved = Saved {
        next_id: 5,
        accounts: vec![later.clone()],
        ..Saved::default()
    };
    profile_json::write(&root.path().join("limit-credentials.json"), &saved).unwrap();
    let mut credentials = Credentials::open(root.path());
    assert!(later.open().is_none());
    assert_eq!(credentials.save(None, "zai", &key("fixture")), Ok(5));
    assert!(
        Credentials::open(root.path())
            .saved
            .value
            .accounts
            .contains(&later)
    );
    assert_eq!(files(root.path()).len(), 1);
}
