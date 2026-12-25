//! The sign-in that MiniMax Code keeps in a plain file. Only its access token is taken, because
//! MiniMax Code renews it.

use super::{document, file, text};
use crate::windows::tool_limits::{Error, minimax_code::Region, readings::number};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub(super) fn token(
    region: Region,
    set: &dyn Fn(&str) -> Option<String>,
    user: &Path,
) -> Result<String, Error> {
    let other = [
        "MCODE_OAUTH_DEVICE_AUTHORIZATION_ENDPOINT",
        "MCODE_OAUTH_TOKEN_ENDPOINT",
        "MCODE_OAUTH_REVOCATION_ENDPOINT",
    ];
    // Then its sign-in isn't for MiniMax's own servers.
    if other.into_iter().any(|name| set(name).is_some()) {
        return Err(Error::NoSignIn);
    }
    let own = ["MINIMAX_DATA_DIR", "MAVIS_DATA_DIR"];
    let own = own.into_iter().find_map(set);
    let folders = own.map_or_else(|| folders(user), |own| vec![own.into()]);
    let mut result = Err(Error::NoSignIn);
    for folder in folders {
        match sign_in(&folder, region) {
            Ok(token) => return Ok(token),
            Err(Error::NoSignIn) => (),
            error => result = error,
        }
    }
    result
}

/// The folder of MiniMax Code, its earlier one and those of its profiles.
fn folders(user: &Path) -> Vec<PathBuf> {
    let names = std::fs::read_dir(user).into_iter().flatten().flatten();
    let names = names.filter_map(|entry| entry.file_name().into_string().ok());
    let profile = |name: &String| name.starts_with(".minimax-") || name.starts_with(".mavis-");
    let mut profiles: Vec<_> = names.filter(profile).collect();
    profiles.sort();
    let names = [".minimax", ".mavis"].map(String::from).into_iter();
    names.chain(profiles).map(|name| user.join(name)).collect()
}

fn sign_in(folder: &Path, region: Region) -> Result<String, Error> {
    let auth = std::path::absolute(folder).map_err(|_| Error::NoSignIn)?;
    let auth = auth.join("auth");
    let region = region.name();
    let place = auth.join("prod").join(region).join("mcode-public");
    let saved = document(&file(&place.join("auth.json"))?)?;
    // The entry is named after the folder it was saved in.
    let owner = Sha256::digest(format!("{}\0mcode-public", auth.display()));
    let owner = URL_SAFE_NO_PAD.encode(owner);
    let own = &saved.0["records"][format!("com.minimax.mcode.oauth.prod.{region}\0{owner}")];
    let token = text(&own["accessToken"]);
    let scopes = own["scopes"].as_array();
    let allowed = scopes.is_some_and(|scopes| scopes.iter().any(|scope| scope == "agent.default"));
    if token.is_empty() || own["tokenType"] != "Bearer" || !allowed {
        return Err(Error::NoSignIn);
    }
    let state = document(&file(&place.join("auth-state.json"))?)?;
    let state = &state.0;
    let expires = number(&own["expiresAtMs"]).unwrap_or_default();
    match text(&state["status"]) {
        // It is changing the sign-in at this moment.
        "authenticated" if state["generation"] != own["generation"] => Err(Error::Unavailable),
        "authenticated" if expires > Utc::now().timestamp_millis() as f64 => Ok(token.into()),
        _ => Err(Error::Unauthorized),
    }
}
