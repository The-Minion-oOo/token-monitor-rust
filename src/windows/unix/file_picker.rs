//! Asks for a file through the portal of the desktop, which shows its own dialog.

use super::native::HWND;
use std::collections::HashMap;
use std::path::PathBuf;
use zbus::zvariant::{OwnedValue, Value};

pub(crate) fn choose(
    _owner: HWND,
    title: &str,
    filter_name: &str,
    pattern: &str,
) -> Option<PathBuf> {
    open(title, filter_name, pattern)
}

pub(crate) fn open(title: &str, filter_name: &str, pattern: &str) -> Option<PathBuf> {
    ask("OpenFile", title, "", [filter_name, pattern])
}

/// Asks where to save a file. `kind` is the name, the pattern and the extension of such files.
pub(crate) fn save(
    title: &str,
    name: &str,
    [kind, pattern, extension]: [&str; 3],
) -> Option<PathBuf> {
    let mut path = ask("SaveFile", title, name, [kind, pattern])?;
    if path.extension().is_none() {
        path.set_extension(extension);
    }
    Some(path)
}

/// Asks for a folder.
pub(crate) fn folder(_owner: HWND, title: &str) -> Result<Option<PathBuf>, &'static str> {
    Ok(ask("OpenFile", title, "", ["", ""]))
}

fn ask(method: &str, title: &str, name: &str, filter: [&str; 2]) -> Option<PathBuf> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    runtime.block_on(portal(method, title, name, filter)).ok()?
}

#[zbus::proxy(
    interface = "org.freedesktop.portal.Request",
    default_service = "org.freedesktop.portal.Desktop"
)]
trait Request {
    #[zbus(signal)]
    fn response(&self, response: u32, results: HashMap<String, OwnedValue>) -> zbus::Result<()>;
}

async fn portal(
    method: &str,
    title: &str,
    name: &str,
    [kind, patterns]: [&str; 2],
) -> zbus::Result<Option<PathBuf>> {
    use tokio_stream::StreamExt;

    let connection = zbus::Connection::session().await?;
    let own = connection.unique_name().map(|name| name.to_string());
    let own = own.unwrap_or_default();
    let token = format!("token_monitor_{}", std::process::id());
    // The answer can come before the call returns, so this listens first.
    let sender = own.trim_start_matches(':').replace('.', "_");
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let request = RequestProxy::builder(&connection)
        .path(path)?
        .build()
        .await?;
    let mut answers = request.receive_response().await?;
    let mut options = HashMap::from([("handle_token", Value::from(token))]);
    let rules: Vec<(u32, &str)> = patterns
        .split(';')
        .filter(|pattern| !pattern.is_empty())
        .map(|pattern| (0, pattern))
        .collect();
    if rules.is_empty() {
        options.insert("directory", Value::from(true));
    } else {
        options.insert("filters", Value::from(vec![(kind, rules)]));
    }
    if !name.is_empty() {
        options.insert("current_name", Value::from(name));
    }
    connection
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.FileChooser"),
            method,
            &("", title, options),
        )
        .await?;
    let Some(answer) = answers.next().await else {
        return Ok(None);
    };
    let answer = answer.args()?;
    if answer.response != 0 {
        return Ok(None);
    }
    let files = answer.results.get("uris").cloned();
    let files = files.and_then(|files| Vec::<String>::try_from(files).ok());
    Ok(files
        .into_iter()
        .flatten()
        .next()
        .and_then(|file| local(&file)))
}

/// The path of a `file:` address.
fn local(address: &str) -> Option<PathBuf> {
    let path = address.strip_prefix("file://")?;
    let bytes = percent_encoding::percent_decode_str(path).collect::<Vec<u8>>();
    use std::os::unix::ffi::OsStringExt;
    let path = PathBuf::from(std::ffi::OsString::from_vec(bytes));
    path.is_absolute().then_some(path)
}
