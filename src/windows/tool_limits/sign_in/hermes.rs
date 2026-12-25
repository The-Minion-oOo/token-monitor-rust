//! The Nous Portal sign-in that Hermes Agent keeps in its `auth.json`. A refresh token works
//! once, and using one again ends the session, so only the access token is taken. Hermes
//! renews it.

use super::{claims, document, file, text};
use crate::windows::tool_limits::Error;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) fn token(set: &dyn Fn(&str) -> Option<String>, user: &Path) -> Result<String, Error> {
    let [homes, shared] = folders(set, user);
    // A profile's own sign-in counts before the one of the folder it belongs to.
    let mut own = None;
    for home in homes {
        let saved = match file(&home.join("auth.json")) {
            Err(Error::NoSignIn) => continue,
            saved => document(&saved?)?,
        };
        if sign_in(&saved.0).is_some() {
            own = Some(saved);
            break;
        }
    }
    let shared = shared.iter().find_map(|folder| {
        let saved = document(&file(&folder.join("nous_auth.json")).ok()?).ok()?;
        (!text(&saved.0["access_token"]).is_empty() && !guest(&saved.0)).then_some(saved)
    });
    let own = own.as_ref().and_then(|saved| sign_in(&saved.0));
    let shared = shared.as_ref().map(|saved| &saved.0);
    let state = match (own, shared) {
        (Some(own), Some(shared)) => newer(own, shared),
        (own, shared) => own.or(shared).ok_or(Error::NoSignIn)?,
    };
    if guest(state) {
        return Err(Error::NoSignIn);
    }
    let token = text(&state["access_token"]);
    let expires = time(&state["expires_at"])
        .or_else(|| DateTime::from_timestamp(claims(token)?.0["exp"].as_f64()? as i64, 0));
    // Hermes renews it when it has less than this left.
    if expires.is_some_and(|at| (at - Utc::now()).num_seconds() < 60) {
        return Err(Error::Unauthorized);
    }
    Ok(token.into())
}

/// The folders with an `auth.json`, and those with the copy that all profiles share.
fn folders(set: &dyn Fn(&str) -> Option<String>, user: &Path) -> [Vec<PathBuf>; 2] {
    let expand = |path: String| match path.strip_prefix('~') {
        Some("") => user.to_owned(),
        Some(rest) if rest.starts_with(['/', '\\']) => user.join(&rest[1..]),
        _ => path.into(),
    };
    let older = user.join(".hermes");
    // Only Windows has another place for it.
    let native = if cfg!(windows) {
        let local = set("LOCALAPPDATA").map(PathBuf::from);
        let local = local.unwrap_or_else(|| user.join("AppData/Local"));
        local.join("hermes")
    } else {
        older.clone()
    };
    let (homes, roots) = if let Some(home) = set("HERMES_HOME").map(expand) {
        let plain = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
        let root = if plain(&home).starts_with(plain(&native)) {
            native
        } else {
            let profiles = home.parent().filter(|path| path.ends_with("profiles"));
            profiles.and_then(Path::parent).unwrap_or(&home).to_owned()
        };
        (vec![home, root.clone()], vec![root])
    } else {
        let used = |home: &Path| home.join("state.db").is_file();
        let mut homes = vec![native];
        if homes[0] != older && (used(&older) || !used(&homes[0])) {
            homes.push(older);
        }
        (homes.clone(), homes)
    };
    let shared = match set("HERMES_SHARED_AUTH_DIR") {
        Some(folder) => vec![expand(folder)],
        None => roots.iter().map(|root| root.join("shared")).collect(),
    };
    [homes, shared]
}

fn sign_in(saved: &Value) -> Option<&Value> {
    let places = [
        &saved["providers"]["nous"],
        &saved["systems"]["nous_portal"],
    ];
    // A guest has no account, but it is still the sign-in of this folder.
    let own = |state: &&Value| guest(state) || !text(&state["access_token"]).is_empty();
    places.into_iter().find(own).or_else(|| {
        let pool = saved["credential_pool"]["nous"].as_array()?.iter();
        let usable = pool.filter(|entry| {
            let kind = text(&entry["auth_type"]).to_ascii_lowercase();
            let renewed = !text(&entry["refresh_token"]).is_empty();
            !text(&entry["access_token"]).is_empty() && (kind.starts_with("oauth") || renewed)
        });
        // Hermes takes the first of the best ones.
        usable.rev().max_by_key(|entry| {
            let priority = entry["priority"].as_i64().unwrap_or_default();
            let expires = |name| time(&entry[name]);
            let key = expires("agent_key_expires_at");
            (key, expires("expires_at"), std::cmp::Reverse(priority))
        })
    })
}

fn guest(state: &Value) -> bool {
    state["auth_method"] == "anonymous"
}

/// Another profile can have renewed the sign-in. Its copy counts only for the same account.
fn newer<'a>(own: &'a Value, shared: &'a Value) -> &'a Value {
    let claims = |state: &Value| claims(text(&state["access_token"]));
    let person = |state: &Value| {
        let subject = claims(state).map(|claims| text(&claims.0["sub"]).to_owned());
        subject.filter(|subject| !subject.is_empty() && !guest(state))
    };
    let Some(account) = person(own) else {
        return own;
    };
    let same = |state: &&Value| person(state).as_ref() == Some(&account);
    let renewal = Some(&shared["renewal"]).filter(same);
    let Some(other) = renewal.or(Some(shared).filter(same)) else {
        return own;
    };
    let issued = |state: &Value| claims(state)?.0["iat"].as_f64();
    let later = match issued(other).zip(issued(own)) {
        Some((other, own)) if other != own => other > own,
        _ => {
            let obtained = |state: &Value| time(&state["obtained_at"]);
            let both = obtained(other).zip(obtained(own));
            both.is_some_and(|(other, own)| other > own)
        }
    };
    if later { other } else { own }
}

fn time(value: &Value) -> Option<DateTime<Utc>> {
    let time = DateTime::parse_from_rfc3339(text(value)).ok()?;
    Some(time.to_utc())
}
