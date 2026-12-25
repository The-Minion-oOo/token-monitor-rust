use crate::hub::{DEFAULT_BIND, HubSettings, SECRET_ENV, Server};
use crate::profile_json;
use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::path::PathBuf;

const HELP: &str =
    "Usage: token-monitor-hub [--bind <IPv4:port>] [--state-dir <directory>] [--session-titles]";

struct Options {
    bind: String,
    state: PathBuf,
    session_titles: bool,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = OsString>) -> io::Result<Option<Self>> {
        let mut options = Self {
            bind: DEFAULT_BIND.to_owned(),
            state: PathBuf::from("hub-data"),
            session_titles: false,
        };
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--help" | "-h") => return Ok(None),
                Some("--bind") => {
                    options.bind = args
                        .next()
                        .and_then(|value| value.into_string().ok())
                        .ok_or_else(|| {
                            usage_error("Enter an IPv4 address and port after --bind.")
                        })?;
                }
                Some("--state-dir") => {
                    options.state = args
                        .next()
                        .filter(|path| !path.is_empty())
                        .map(PathBuf::from)
                        .ok_or_else(|| usage_error("Enter a directory after --state-dir."))?;
                }
                Some("--session-titles") => options.session_titles = true,
                _ => return Err(usage_error("Unknown Hub option.")),
            }
        }
        Ok(Some(options))
    }
}

/// A Hub that is ready to open.
pub(crate) struct Start {
    pub(crate) settings: HubSettings,
    pub(crate) state: PathBuf,
}

impl Start {
    /// Keep this while the runtime finishes pending state writes.
    pub(crate) fn lock(&self) -> io::Result<File> {
        profile_json::lock_directory(&self.state, ".hub.lock")
    }

    pub(crate) fn open(self) -> io::Result<Server> {
        Server::open(self.settings, true)
    }
}

fn usage_error(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("{message}\n{HELP}"))
}

pub(crate) fn run() -> io::Result<()> {
    let Some(options) = Options::parse(std::env::args_os().skip(1))? else {
        println!("{HELP}\nDefault bind {DEFAULT_BIND}. Set {SECRET_ENV} before starting.");
        return Ok(());
    };
    let secret = std::env::var(SECRET_ENV).unwrap_or_default();
    let settings = HubSettings::new(&options.bind, secret)?
        .with_session_titles(options.session_titles)
        .in_profile(&options.state);
    let start = Start {
        settings,
        state: options.state,
    };
    let _lock = start.lock()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let server = start.open()?;
        println!("Token Monitor Hub listening on {}", server.address()?);
        server.serve(shutdown()).await
    })
}

#[cfg(windows)]
pub(crate) async fn shutdown() -> io::Result<()> {
    let mut breaking = tokio::signal::windows::ctrl_break()?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        _ = breaking.recv() => Ok(()),
    }
}

#[cfg(unix)]
pub(crate) async fn shutdown() -> io::Result<()> {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        _ = terminate.recv() => Ok(()),
    }
}
