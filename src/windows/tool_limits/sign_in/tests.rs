use super::*;
use crate::windows::tool_limits::minimax_code::Region;
use serde_json::json;
use sha2::{Digest, Sha256};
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
        let variables = [(HOME_VARIABLE, folder)].into();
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

/// Below the folder where apps keep their data.
const WORKBUDDY: &str = "CodeBuddyExtension/Data/Public/auth/";
const HERMES: &str = if cfg!(windows) {
    "AppData/Local/hermes"
} else {
    ".hermes"
};

#[test]
fn an_empty_computer_has_no_sign_in() {
    let computer = Computer::new();
    for source in [
        Source::OpenCode,
        Source::Cline,
        Source::Factory,
        Source::DeepSeek,
        Source::ZaiGlobal,
        Source::MiniMaxCode(Region::Global),
        Source::Web(web::Provider::Cursor),
        Source::Web(web::Provider::WorkBuddyCn),
    ] {
        assert!(reads(source));
        assert_eq!(computer.key(source), Err(Error::NoSignIn), "{source:?}");
    }
    for source in [
        Source::Web(web::Provider::Grok),
        Source::Web(web::Provider::Manus),
        Source::Web(web::Provider::MimoConsole),
        Source::Kiro,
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

#[cfg(app)]
#[test]
fn a_sign_in_behind_a_link_is_not_read() {
    let link = |link: &Path, target: &Path| {
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        crate::platform::testing::link_folder(target, link);
    };
    let real = Computer::new();
    real.write(".factory/.env", "FACTORY_API_KEY=fixture-key");
    real.write(&format!("{WORKBUDDY}workbuddy-desktop.info.logged-out"), "");
    assert!(real.key(Source::Factory).is_ok());

    let linked = Computer::new();
    let at = |path: &str| {
        linked
            .home
            .path()
            .join(path.replace('/', std::path::MAIN_SEPARATOR_STR))
    };
    link(&at(".factory"), &real.home.path().join(".factory"));
    link(&at(crate::platform::LOCAL_FOLDER), real.home.path());
    assert_eq!(linked.key(Source::Factory), Err(Error::NoSignIn));
    // The marker behind the link isn't looked at. Read there it would say signed out. Elsewhere
    // people keep the folder of the app data in another place through a link.
    if cfg!(windows) {
        let workbuddy = Source::Web(web::Provider::WorkBuddyCn);
        assert_eq!(linked.key(workbuddy), Err(Error::NoSignIn));
    }
}

#[test]
fn a_sign_in_is_not_looked_for_on_a_server_or_below_the_working_folder() {
    let workbuddy = Source::Web(web::Provider::WorkBuddyCn);
    for path in [
        r"\\server.invalid\share",
        r"\\?\UNC\server.invalid\share",
        "relative",
    ] {
        let remote = Computer::with(&[
            (LOCAL_VARIABLE, path),
            (ROAMING_VARIABLE, path),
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
fn opencode_messages_come_from_the_databases_of_this_computer() {
    let mut computer = Computer::new();
    let data = computer.home.path().join(".local/share/opencode");
    fs::create_dir_all(data.join("opencode-folder.db")).unwrap();
    for name in [
        "opencode.db",
        "opencode-dev.1.db",
        "opencode-.db",
        "opencode-a b.db",
        "other.db",
        "opencode.db-wal",
    ] {
        fs::write(data.join(name), "").unwrap();
    }
    let read = |computer: &Computer| {
        let files = opencode_files_with(&|name| computer.variables.get(name).cloned());
        let names = files
            .iter()
            .map(|path| path.file_name().unwrap().to_owned());
        names
            .map(|name| name.into_string().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(read(&computer), ["opencode-dev.1.db", "opencode.db"]);
    computer.variables.insert("OPENCODE_DB", "other.db".into());
    assert_eq!(read(&computer), ["other.db"]);
    for missing in [
        ":memory:",
        "missing.db",
        r"\\server.invalid\share\opencode.db",
    ] {
        computer.variables.insert("OPENCODE_DB", missing.into());
        assert!(read(&computer).is_empty(), "{missing}");
    }
}

#[test]
fn cursor_is_read_only_while_its_own_session_is_plain_text() {
    let computer = Computer::new();
    let place = format!("{ROAMING_FOLDER}/Cursor/User/globalStorage/state.vscdb");
    computer.write(&place, "");
    let read = |token: &str| {
        let path = computer.home.path().join(&place);
        fs::remove_file(&path).unwrap();
        let table = "CREATE TABLE ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB)";
        let row =
            |key: &str, value: &str| format!("INSERT INTO ItemTable VALUES ('{key}', '{value}')");
        let rows = [
            row("cursorAuth/refreshToken", "fixture-refresh"),
            row("cursorAuth/accessToken", token),
        ];
        crate::transcripts::write_fixture(&path, &[table, &rows[0], &rows[1]]);
        computer.key(Source::Web(web::Provider::Cursor))
    };
    let token = |subject: &str, seconds: i64| {
        let part = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
        let header = part(json!({"alg": "HS256"}));
        let ends = Utc::now().timestamp() + seconds;
        format!(
            "{header}.{}.fixture",
            part(json!({"sub": subject, "exp": ends}))
        )
    };
    let own = token("auth0|user_01", 60);
    let cookie = format!("WorkosCursorSessionToken=user_01%3A%3A{own}");
    assert_eq!(read(&own), Ok(cookie));
    assert_eq!(read(&token("auth0|user_01", -60)), Err(Error::Unauthorized));
    // One that Cursor sealed isn't opened, and nothing else is a session.
    let sealed = format!("cursor-safe-storage:{own}");
    for other in [&sealed, &token("someone", 60), "opaque", ""] {
        assert_eq!(read(other), Err(Error::NoSignIn), "{other}");
    }
}

#[test]
fn minimax_code_keeps_a_sign_in_for_each_region() {
    let mut computer = Computer::new();
    let [global, china] = [Region::Global, Region::China].map(Source::MiniMaxCode);
    let write = |computer: &Computer, folder: &str, region: &str, state: &str, minutes: i64| {
        let root = std::path::absolute(computer.home.path().join(folder)).unwrap();
        let auth = root.join("auth").display().to_string();
        let owner = Sha256::digest(format!("{auth}\0mcode-public"));
        let owner = URL_SAFE_NO_PAD.encode(owner);
        let ends = Utc::now().timestamp_millis() + minutes * 60_000;
        let record = json!({
            "tokenType": "Bearer", "accessToken": format!("fixture-{folder}-{region}"),
            "refreshToken": "fixture-refresh", "scopes": ["agent.default"],
            "expiresAtMs": ends, "generation": 3,
        });
        let mut records = json!({"another": {"accessToken": "fixture-other"}});
        records[format!("com.minimax.mcode.oauth.prod.{region}\0{owner}")] = record;
        let place = format!("{folder}/auth/prod/{region}/mcode-public");
        computer.write(&format!("{place}/auth.json"), json!({"records": records}));
        let generation = if state == "changing" { 4 } else { 3 };
        let state = if state == "changing" {
            "authenticated"
        } else {
            state
        };
        let state = json!({"status": state, "generation": generation});
        computer.write(&format!("{place}/auth-state.json"), state);
    };
    write(&computer, ".minimax", "en", "authenticated", 60);
    assert_eq!(computer.key(global).unwrap(), "fixture-.minimax-en");
    assert_eq!(computer.key(china), Err(Error::NoSignIn));
    // MiniMax Code renews an ended one.
    for (state, minutes, error) in [
        ("authenticated", 0, Error::Unauthorized),
        ("expired", 60, Error::Unauthorized),
        ("anonymous", 60, Error::Unauthorized),
        ("changing", 60, Error::Unavailable),
    ] {
        write(&computer, ".minimax", "en", state, minutes);
        assert_eq!(computer.key(global), Err(error), "{state}");
    }
    write(&computer, ".mavis-work", "en", "authenticated", 60);
    assert_eq!(computer.key(global).unwrap(), "fixture-.mavis-work-en");
    let own = computer.home.path().join(".minimax").display().to_string();
    computer.variables.insert("MINIMAX_DATA_DIR", own);
    assert_eq!(computer.key(global), Err(Error::Unavailable));
    let other = "https://example.com".into();
    computer
        .variables
        .insert("MCODE_OAUTH_TOKEN_ENDPOINT", other);
    assert_eq!(computer.key(global), Err(Error::NoSignIn));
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

/// A token of this person, issued and ending at these seconds.
fn hermes_token(person: &str, issued: i64, ends: i64) -> String {
    let part = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let claims = part(json!({"sub": person, "iat": issued, "exp": ends}));
    format!("{}.{claims}.fixture", part(json!({"alg": "RS256"})))
}

#[test]
fn hermes_uses_the_sign_in_of_its_profile_and_never_a_refresh_token() {
    let later = Utc::now().timestamp() + 3600;
    let token = |person, issued| hermes_token(person, issued, later);
    let nous = |token: &str| json!({"providers": {"nous": {"access_token": token, "refresh_token": "once"}}});
    let native = &format!("{HERMES}/auth.json");
    let mut computer = Computer::new();
    assert_eq!(computer.key(Source::Hermes), Err(Error::NoSignIn));
    let (first, second) = (token("one", 1), token("two", 1));
    computer.write(".hermes/auth.json", nous(&second));
    assert_eq!(computer.key(Source::Hermes), Ok(second.clone()));
    computer.write(native, nous(&first));
    assert_eq!(computer.key(Source::Hermes), Ok(first.clone()));

    // A profile has its own sign-in, or the one of the folder it belongs to.
    let home = |path: &str| computer.home.path().join(path).display().to_string();
    let profile = home(&format!("{HERMES}/profiles/work"));
    let other = home("elsewhere/profiles/work");
    computer.variables.insert("HERMES_HOME", profile);
    assert_eq!(computer.key(Source::Hermes), Ok(first.clone()));
    computer.write(&format!("{HERMES}/profiles/work/auth.json"), nous(&second));
    assert_eq!(computer.key(Source::Hermes), Ok(second.clone()));
    computer.variables.insert("HERMES_HOME", other);
    assert_eq!(computer.key(Source::Hermes), Err(Error::NoSignIn));
    computer.write("elsewhere/auth.json", nous(&first));
    assert_eq!(computer.key(Source::Hermes), Ok(first.clone()));
    computer.write(".hermes/auth.json", nous(&second));
    computer.variables.insert("HERMES_HOME", "~/.hermes".into());
    assert_eq!(computer.key(Source::Hermes), Ok(second));

    // A guest has no plan, and keeps the folder from using another account.
    computer.write(
        ".hermes/auth.json",
        json!({"providers": {"nous": {"auth_method": "anonymous"}}}),
    );
    computer.write(
        ".hermes/shared/nous_auth.json",
        json!({"access_token": first}),
    );
    assert_eq!(computer.key(Source::Hermes), Err(Error::NoSignIn));
    let ended = Utc::now().timestamp() + 30;
    computer.write(".hermes/auth.json", nous(&hermes_token("one", 1, ended)));
    computer.write(".hermes/shared/nous_auth.json", json!({}));
    assert_eq!(computer.key(Source::Hermes), Err(Error::Unauthorized));
}

#[test]
fn hermes_takes_a_newer_shared_sign_in_only_for_the_same_account() {
    let later = Utc::now().timestamp() + 3600;
    let token = |person, issued| hermes_token(person, issued, later);
    let computer = Computer::new();
    let shared = &format!("{HERMES}/shared/nous_auth.json");
    let own = token("one", 5);
    let entry = |token: &str, priority| json!({"access_token": token, "auth_type": "oauth", "priority": priority});
    let pool = json!([{"access_token": "key", "auth_type": "api_key"}, entry(&token("two", 9), 2), entry(&own, 1)]);
    computer.write(
        &format!("{HERMES}/auth.json"),
        json!({"credential_pool": {"nous": pool}}),
    );
    assert_eq!(computer.key(Source::Hermes), Ok(own.clone()));
    let renewed = token("one", 6);
    for (copy, expected) in [
        (json!({"access_token": renewed}), &renewed),
        (json!({"access_token": token("two", 6)}), &own),
        (json!({"access_token": token("one", 4)}), &own),
        (
            json!({"access_token": token("two", 6), "renewal": {"access_token": renewed}}),
            &renewed,
        ),
    ] {
        computer.write(shared, copy);
        assert_eq!(computer.key(Source::Hermes).as_ref(), Ok(expected));
    }
    computer.write(&format!("{HERMES}/auth.json"), json!({}));
    computer.write(shared, json!({"access_token": renewed}));
    assert_eq!(computer.key(Source::Hermes), Ok(renewed));
}

#[test]
fn cline_and_factory_read_their_own_files() {
    let computer = Computer::new();
    let file = ".cline/data/settings/providers.json";
    let entry = |token: &str| json!({"settings": {"auth": {"accessToken": token}}});
    for (first, second, expected) in [
        ("fixture-one", "fixture-two", Ok("workos:fixture-one")),
        ("", "WorkOS:fixture-two", Ok("workos:fixture-two")),
        ("", "", Err(Error::ClineSignedOut)),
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
        computer.write(
            &format!("{LOCAL_FOLDER}/{WORKBUDDY}workbuddy-desktop.info"),
            &saved,
        );
        computer.write(
            &format!("{LOCAL_FOLDER}/{WORKBUDDY}workbuddy-desktop-ai.info"),
            &saved,
        );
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
    let sealed = session(
        json!({"$wbEncrypted": 1, "envelope": "fixture"}),
        "",
        "",
        60,
    );
    assert_eq!(
        both(sealed),
        [
            Err(Error::AppSessionEncrypted),
            Err(Error::AppSessionEncrypted)
        ]
    );
    let incomplete = session(json!({"envelope": "fixture"}), "", "", 60);
    assert_eq!(
        both(incomplete),
        [Err(Error::NoSignIn), Err(Error::NoSignIn)]
    );
    assert_eq!(both(session(token(), "", "", 60)), [personal(), personal()]);
    computer.write(
        &format!("{LOCAL_FOLDER}/{WORKBUDDY}workbuddy-desktop.info.logged-out"),
        "",
    );
    assert_eq!(computer.read(cn), Err(Error::Unauthorized));
}
