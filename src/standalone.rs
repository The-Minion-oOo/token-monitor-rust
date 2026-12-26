use crate::hub::{DEFAULT_BIND, HubSettings, SECRET_ENV, Server};
use crate::hub_endpoint::is_short_secret;
use crate::output::{log, say, warn};
use crate::profile_json;
use std::ffi::OsString;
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
    pub(crate) fn lock(&self) -> io::Result<profile_json::DirectoryLock> {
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
        return say(format_args!(
            "{HELP}\nDefault bind {DEFAULT_BIND}. Set {SECRET_ENV} before starting."
        ));
    };
    let secret = std::env::var(SECRET_ENV).unwrap_or_default();
    let short = is_short_secret(&secret);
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
        let shutdown = Shutdown::new(false)?;
        let server = start.open()?;
        log(format_args!(
            "Token Monitor Hub listening on {}",
            server.address()?
        ));
        if short {
            warn(format_args!(
                "{SECRET_ENV} is short, so it can be guessed. Use at least 16 characters."
            ));
        }
        server.serve(shutdown.requested()).await
    })
}

/// Every way the system asks a console program to end. It listens from the moment it is made.
#[cfg(windows)]
pub(crate) struct Shutdown {
    interrupt: windows::CtrlC,
    breaking: windows::CtrlBreak,
    closing: windows::CtrlClose,
    off: windows::CtrlShutdown,
}

#[cfg(windows)]
use tokio::signal::windows;

#[cfg(windows)]
impl Shutdown {
    /// Windows ends the program by itself after a sign-out, as every program of that user.
    pub(crate) fn new(_terminal: bool) -> io::Result<Self> {
        Ok(Self {
            interrupt: windows::ctrl_c()?,
            breaking: windows::ctrl_break()?,
            closing: windows::ctrl_close()?,
            off: windows::ctrl_shutdown()?,
        })
    }

    pub(crate) async fn requested(mut self) -> io::Result<()> {
        tokio::select! {
            _ = self.interrupt.recv() => (),
            _ = self.breaking.recv() => (),
            _ = self.closing.recv() => (),
            _ = self.off.recv() => (),
        }
        Ok(())
    }
}

#[cfg(unix)]
pub(crate) struct Shutdown {
    interrupt: unix::Signal,
    terminate: unix::Signal,
    hangup: Option<unix::Signal>,
}

#[cfg(unix)]
use tokio::signal::unix;

#[cfg(unix)]
impl Shutdown {
    /// Only what holds a terminal ends with it. Otherwise `nohup` would do nothing.
    pub(crate) fn new(terminal: bool) -> io::Result<Self> {
        use unix::{SignalKind, signal};
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
            hangup: terminal.then(|| signal(SignalKind::hangup())).transpose()?,
        })
    }

    pub(crate) async fn requested(mut self) -> io::Result<()> {
        let hangup = async {
            match &mut self.hangup {
                Some(hangup) => hangup.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = self.interrupt.recv() => (),
            _ = self.terminate.recv() => (),
            _ = hangup => (),
        }
        Ok(())
    }
}
