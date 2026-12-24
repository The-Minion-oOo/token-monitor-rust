use super::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;

struct Computer {
    home: tempfile::TempDir,
    variables: BTreeMap<&'static str, String>,
}

impl Computer {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().display().to_string();
        let variables = [("USERPROFILE", folder)].into();
        Self { home, variables }
    }

    fn with(variables: &[(&'static str, &str)]) -> Self {
        let mut computer = Self::new();
        let given = variables.iter();
        computer
            .variables
            .extend(given.map(|(name, value)| (*name, (*value).into())));
        computer
    }

    fn write(&self, path: &str, text: impl ToString) {
        let path = self.home.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text.to_string()).unwrap();
    }

    fn read(&self, source: Source) -> Result<(String, String), Error> {
        let read = read_with(source, &|name| self.variables.get(name).cloned())?;
        Ok((read.key.clone(), read.workspace.clone()))
    }

    fn key(&self, source: Source) -> Result<String, Error> {
        self.read(source).map(|(key, _)| key)
    }
}

const WORKBUDDY: &str = "AppData/Local/CodeBuddyExtension/Data/Public/auth/";

#[test]
fn an_empty_computer_has_no_sign_in() {
    let computer = Computer::new();
    for source in [
        Source::OpenCode,
        Source::Cline,
        Source::Factory,
        Source::DeepSeek,
        Source::ZaiGlobal,
        Source::Web(web::Provider::WorkBuddyCn),
    ] {
        assert!(reads(source));
        assert_eq!(computer.key(source), Err(Error::NoSignIn), "{source:?}");
    }
    for source in [
        Source::Web(web::Provider::Cursor),
        Source::Web(web::Provider::Grok),
        Source::Muse,
    ] {
        assert!(!reads(source));
    }
    assert!(fs::read_dir(computer.home.path()).unwrap().next().is_none());
}

#[test]
fn variables_come_in_the_desktop_order_and_stay_in_their_region() {
    let computer = Computer::with(&[
        ("DEEPSEEK_API_KEY", "  "),
        ("DEEPSEEK_KEY", " \"fixture-deepseek\" "),
        ("ZHIPU_API_KEY", "fixture-zhipu"),
        ("GLM_API_KEY", "fixture-glm"),
        ("MINIMAX_CODING_API_KEY", "fixture minimax"),
    ]);
    let key = |source| computer.key(source);
    assert_eq!(key(Source::DeepSeek).unwrap(), "fixture-deepseek");
    assert_eq!(key(Source::ZaiGlobal).unwrap(), "fixture-glm");
    assert_eq!(key(Source::ZaiChina), Err(Error::NoSignIn));
    // A value that can't be a key isn't sent.
    assert_eq!(key(Source::MiniMax), Err(Error::NoSignIn));

    let china = Computer::with(&[
        ("ZAI_API_KEY", "fixture-zai"),
        ("Z_AI_API_HOST", "https://open.bigmodel.cn"),
        ("MINIMAX_CODING_API_KEY", "fixture-minimax"),
        ("MINIMAX_API_REGION", "cn"),
        ("GITHUB_COPILOT_TOKEN", "gho_fixture"),
        ("COPILOT_ENTERPRISE_HOST", "github.example.test"),
        ("ZAI_TEAM_API_KEY", "fixture-team"),
    ]);
    assert_eq!(china.key(Source::ZaiChina).unwrap(), "fixture-zai");
    assert_eq!(china.key(Source::MiniMaxCn).unwrap(), "fixture-minimax");
    for source in [
        Source::ZaiGlobal,
        Source::MiniMax,
        Source::Copilot,
        // The team's organization and project are missing.
        Source::ZaiTeam,
    ] {
        assert_eq!(china.key(source), Err(Error::NoSignIn), "{source:?}");
    }
}

#[test]
fn a_minimax_key_goes_to_the_region_its_variables_name() {
    for (value, china) in [
        ("https://api.minimaxi.com", true),
        ("https://api.minimaxi.com/v1", true),
        ("www.minimaxi.com", true),
        ("China", true),
        ("cn", true),
        ("https://api.minimax.io/v1", false),
        ("global", false),
        ("", false),
    ] {
        for variable in ["MINIMAX_API_HOST", "MINIMAX_API_REGION"] {
            let key = ("MINIMAX_CODING_API_KEY", "fixture-minimax");
            let computer = Computer::with(&[key, (variable, value)]);
            let found = |source| computer.key(source).is_ok();
            assert_eq!(found(Source::MiniMaxCn), china, "{value}");
            assert_eq!(found(Source::MiniMax), !china, "{value}");
        }
    }
}

#[test]
fn a_sign_in_behind_a_link_or_on_a_server_is_not_read() {
    let link = |link: &Path, target: &Path| {
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .args([link, target])
            .output()
            .unwrap();
        assert!(made.status.success());
    };
    let real = Computer::new();
    real.write(".factory/.env", "FACTORY_API_KEY=fixture-key");
    real.write(
        "CodeBuddyExtension/Data/Public/auth/workbuddy-desktop.info.logged-out",
        "",
    );
    assert!(real.key(Source::Factory).is_ok());

    let linked = Computer::new();
    let at = |path: &str| linked.home.path().join(path.replace('/', "\\"));
    link(&at(".factory"), &real.home.path().join(".factory"));
    link(&at("AppData/Local"), real.home.path());
    let workbuddy = Source::Web(web::Provider::WorkBuddyCn);
    assert_eq!(linked.key(Source::Factory), Err(Error::NoSignIn));
    // The marker behind the link isn't looked at. Read there it would say signed out.
    assert_eq!(linked.key(workbuddy), Err(Error::NoSignIn));

    for path in [
        r"\\server.invalid\share",
        r"\\?\UNC\server.invalid\share",
        "relative",
    ] {
        let remote = Computer::with(&[
            ("LOCALAPPDATA", path),
            ("APPDATA", path),
            ("XDG_DATA_HOME", path),
            ("CLINE_DIR", path),
        ]);
        for source in [workbuddy, Source::OpenCode, Source::Cline] {
            assert_eq!(remote.key(source), Err(Error::NoSignIn), "{path}");
        }
    }
}

#[test]
fn opencode_uses_only_its_own_go_key() {
    let mut computer = Computer::new();
    let file = ".local/share/opencode/auth.json";
    let entry = |kind, key| json!({"openai": {"type": "api", "key": "other"}, "opencode-go": {"type": kind, "key": key}});
    computer.write(file, entry("api", "fixture-go"));
    assert_eq!(computer.key(Source::OpenCode).unwrap(), "fixture-go");
    computer.write(file, entry("oauth", "fixture-go"));
    assert_eq!(computer.key(Source::OpenCode), Err(Error::NoSignIn));
    let given = json!({"opencode-go": {"key": "fixture-given"}});
    let variables = &mut computer.variables;
    variables.insert("OPENCODE_AUTH_CONTENT", given.to_string());
    assert_eq!(computer.key(Source::OpenCode).unwrap(), "fixture-given");
}

#[test]
fn opencode_2_keeps_its_go_key_in_its_database() {
    let mut computer = Computer::new();
    let data = ".local/share/opencode";
    let older = json!({"opencode-go": {"type": "api", "key": "fixture-older"}});
    computer.write(&format!("{data}/auth.json"), older);
    let table = "CREATE TABLE credential (id TEXT, integration_id TEXT, value TEXT, active INTEGER, time_created INTEGER)";
    let database = |name: &str, statements: &[String]| {
        let path = computer.home.path().join(data).join(name);
        let _ = fs::remove_file(&path);
        let statements: Vec<_> = statements.iter().map(String::as_str).collect();
        crate::transcripts::write_fixture(&path, &statements);
    };
    let row = |id: u8, service: &str, value: Value, active: &str| {
        format!("INSERT INTO credential VALUES ('{id}', '{service}', '{value}', {active}, {id})")
    };
    let key = |key: &str| json!({"type": "key", "key": key});
    let read = |computer: &Computer| computer.key(Source::OpenCode);

    // A 1.x database has no sign-ins, so the file still counts.
    database("opencode.db", &["CREATE TABLE session (id TEXT)".into()]);
    assert_eq!(read(&computer).unwrap(), "fixture-older");
    let rows = [
        table.into(),
        row(1, "opencode-go", key("fixture-chosen"), "1"),
        row(2, "opencode-go", key("fixture-imported"), "NULL"),
        row(3, "opencode-go", key("fixture-off"), "0"),
        row(4, "anthropic", key("fixture-other"), "1"),
    ];
    database("opencode-local.db", &[table.into(), rows[4].clone()]);
    database("opencode.db", &rows);
    assert_eq!(read(&computer).unwrap(), "fixture-chosen");
    database(
        "opencode.db",
        &[table.into(), rows[3].clone(), rows[4].clone()],
    );
    assert_eq!(read(&computer), Err(Error::NoSignIn));

    let console = |server: &str, expires: i64| {
        let about = json!({"orgID": "org_1", "accountID": "a", "server": server});
        let saved = json!({"type": "oauth", "access": "fixture-access", "refresh": "fixture-refresh", "expires": expires, "metadata": about});
        database(
            "opencode.db",
            &[table.into(), row(5, "opencode", saved, "1")],
        );
        let set = |name: &str| computer.variables.get(name).cloned();
        let read = read_with(Source::OpenCode, &set)?;
        Ok((read.key.clone(), read.team.organization.clone()))
    };
    let later = Utc::now().timestamp_millis() + 60_000;
    let expected = Ok(("fixture-access".into(), "org_1".into()));
    assert_eq!(console("https://opencode.ai", later), expected);
    assert_eq!(console("https://opencode.ai", 0), expected);
    assert_eq!(console("https://opencode.ai", 1), Err(Error::Unauthorized));
    assert_eq!(
        console("https://opencode.ai.example", later),
        Err(Error::NoSignIn)
    );

    computer
        .variables
        .insert("OPENCODE_DB", "opencode-local.db".into());
    assert_eq!(read(&computer), Err(Error::NoSignIn));
    computer.variables.insert("OPENCODE_DB", ":memory:".into());
    assert_eq!(read(&computer), Err(Error::NoSignIn));
    computer
        .variables
        .insert("OPENCODE_DB", "missing.db".into());
    assert_eq!(read(&computer).unwrap(), "fixture-older");
}

#[test]
fn a_grok_account_stays_the_same_when_its_token_is_renewed() {
    let mut computer = Computer::new();
    let token = |issuer: &str, subject: &str, renewed: u8| {
        let part = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
        let header = part(json!({"alg": "RS256"}));
        let claims = part(json!({"iss": issuer, "sub": subject, "iat": renewed}));
        format!("{header}.{claims}.fixture")
    };
    let entry = |token: &str| json!({"https://auth.x.ai::1": {"key": "older"}, "cursor::session": {"key": token}});
    let account = |computer: &Computer, token: &str| {
        computer.write(".grok/auth.json", entry(token));
        grok_account_with(&|name| computer.variables.get(name).cloned())
    };
    let cursor = "https://authentication.cursor.sh";
    let first = account(&computer, &token(cursor, "one", 1)).unwrap();
    // The key of Javis's app for the same account.
    let parts = ["oidc", cursor, "one"];
    assert_eq!(
        first,
        AccountIdentity::from_verified_parts(AccountProvider::Grok, &parts)
    );
    assert_eq!(
        account(&computer, &token(cursor, "one", 2)),
        Ok(first.clone())
    );
    for other in [
        token(cursor, "two", 1),
        token("https://example.com", "one", 1),
        "opaque".into(),
    ] {
        assert_ne!(account(&computer, &other).unwrap(), first);
    }
    assert_eq!(account(&computer, ""), Err(Error::NoSignIn));
    let missing = computer.home.path().join("other").display().to_string();
    computer.variables.insert("GROK_HOME", missing);
    assert_eq!(account(&computer, "opaque"), Err(Error::NoSignIn));
}

#[test]
fn cline_and_factory_read_their_own_files() {
    let computer = Computer::new();
    let file = ".cline/data/settings/providers.json";
    let entry = |token: &str| json!({"settings": {"auth": {"accessToken": token}}});
    for (first, second, expected) in [
        ("fixture-one", "fixture-two", Ok("workos:fixture-one")),
        ("", "WorkOS:fixture-two", Ok("workos:fixture-two")),
        ("", "", Err(Error::Unauthorized)),
    ] {
        let providers = json!({"cline": entry(first), "cline-pass": entry(second)});
        computer.write(file, json!({"providers": providers}));
        assert_eq!(computer.key(Source::Cline), expected.map(String::from));
    }
    computer.write(file, "{");
    assert_eq!(computer.key(Source::Cline), Err(Error::NoSignIn));

    for (line, expected) in [
        ("FACTORY_API_KEY=fixture-key", Some("fixture-key")),
        (
            "OTHER=1\r\n  export FACTORY_API_KEY = 'fixture-key' # mine\r\n",
            Some("fixture-key"),
        ),
        ("FACTORY_API_KEY=\"fixture-key\"", Some("fixture-key")),
        ("# FACTORY_API_KEY=fixture-key", None),
        ("FACTORY_API_KEY_OLD=fixture-key", None),
        ("FACTORY_API_KEY=", None),
    ] {
        computer.write(".factory/.env", line);
        let expected = expected.map(String::from).ok_or(Error::NoSignIn);
        assert_eq!(computer.key(Source::Factory), expected, "{line}");
    }
}

#[test]
fn a_workbuddy_session_stays_with_its_site_until_it_ends() {
    let computer = Computer::new();
    let (cn, ai) = (
        Source::Web(web::Provider::WorkBuddyCn),
        Source::Web(web::Provider::WorkBuddyInternational),
    );
    let session = |token: Value, domain: &str, enterprise: &str, minutes: i64| {
        let expires = Utc::now().timestamp_millis() + minutes * 60_000;
        json!({
            "auth": {"accessToken": token, "domain": domain, "expiresAt": expires},
            "account": {"uid": "user-1", "enterpriseId": enterprise}
        })
    };
    let token = || json!("fixture-token");
    let both = |saved: Value| {
        computer.write(&format!("{WORKBUDDY}workbuddy-desktop.info"), &saved);
        computer.write(&format!("{WORKBUDDY}workbuddy-desktop-ai.info"), &saved);
        [cn, ai].map(|source| computer.read(source))
    };
    let personal = || Ok(("fixture-token".into(), String::new()));
    let team = Ok(("fixture-token".into(), "team-1/user-1".into()));
    assert_eq!(both(session(token(), "", "", 60)), [personal(), personal()]);
    let ai_only = [Err(Error::NoSignIn), team];
    assert_eq!(
        both(session(token(), "www.workbuddy.ai", "team-1", 60)),
        ai_only
    );
    let cn_only = [personal(), Err(Error::NoSignIn)];
    assert_eq!(both(session(token(), "www.codebuddy.cn", "", 60)), cn_only);
    let ended = [Err(Error::Unauthorized), Err(Error::Unauthorized)];
    assert_eq!(both(session(token(), "", "", 0)), ended);
    // A newer app seals the token. It isn't opened.
    let sealed = session(json!({"$wbEncrypted": "fixture"}), "", "", 60);
    assert_eq!(both(sealed), [Err(Error::NoSignIn), Err(Error::NoSignIn)]);
    assert_eq!(both(session(token(), "", "", 60)), [personal(), personal()]);
    computer.write(&format!("{WORKBUDDY}workbuddy-desktop.info.logged-out"), "");
    assert_eq!(computer.read(cn), Err(Error::Unauthorized));
}
