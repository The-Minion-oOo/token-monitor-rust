//! Lets a Hub count this computer once, although the app and the agent can both send its usage.
//!
//! They read the same logs. So they share one device ID, which makes one's usage replace the
//! other's, and only one of them sends to a Hub at a time. Another Hub can have another sender.

use crate::profile_json::{self, DirectoryLock};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{File, TryLockError};
use std::io;
use std::net::{IpAddr, UdpSocket};
use std::path::{Path, PathBuf};
#[cfg(desktop)]
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use uuid::Uuid;

const FILE: &str = "hub-device.json";
const LOCK: &str = "hub-usage-";
#[cfg(desktop)]
const CLAUDE_PROBE: &str = "claude-probe";

#[derive(Default, Deserialize, Serialize)]
struct Device {
    /// The random one. Versions before `chosen` know only this.
    id: Option<Uuid>,
    /// The one from Settings, which comes first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chosen: Option<String>,
}

/// Whether a Hub can name a device like this.
pub(crate) fn valid_id(id: &str) -> bool {
    // A path drops the dots, and the app's own Hub has a name of its own for this computer.
    !["", ".", "..", crate::hub::LOCAL_DEVICE_ID].contains(&id)
        && id == id.trim()
        && id.len() <= 128
        && !id.chars().any(char::is_control)
}

/// Whether nobody chose this ID.
pub(crate) fn random_id(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|random| random.to_string() == id)
}

/// The app's folder for this user. The agent uses it too, whatever its own state directory is.
pub(crate) fn folder() -> Option<PathBuf> {
    let absolute = |name: &str| {
        let path = PathBuf::from(std::env::var_os(name)?);
        path.is_absolute().then_some(path)
    };
    if cfg!(windows) {
        let local = absolute("LOCALAPPDATA")
            .or_else(|| Some(absolute("USERPROFILE")?.join(r"AppData\Local")))?;
        Some(local.join(r"TokenMonitorRust\usage"))
    } else if cfg!(target_os = "macos") {
        Some(absolute("HOME")?.join("Library/Application Support/Token Monitor Rust"))
    } else {
        let state =
            absolute("XDG_STATE_HOME").or_else(|| Some(absolute("HOME")?.join(".local/state")))?;
        Some(state.join("token-monitor-rust"))
    }
}

/// The folder that an app with these settings shares with an agent. On Windows it is the same one,
/// and elsewhere the app keeps its own files in the folder `usage` inside.
#[cfg(desktop)]
pub(crate) fn shared(settings: &Path) -> PathBuf {
    let inner = cfg!(not(windows)) && settings.ends_with("usage");
    let outer = settings.parent().filter(|_| inner);
    outer.unwrap_or(settings).to_owned()
}

/// Where the app and the agent run Claude Code when they ask it for its limits.
#[cfg(desktop)]
pub(crate) fn claude_probe() -> Option<PathBuf> {
    Some(folder()?.join(CLAUDE_PROBE))
}

/// Whether the agent can have made this file in the app's folder.
#[cfg(desktop)]
pub(crate) fn is_shared_file(name: &str) -> bool {
    [FILE, CLAUDE_PROBE].contains(&name) || name.starts_with(LOCK)
}

/// The Hub at a port of this computer, whichever of its addresses is used.
pub(crate) fn hub_here(port: u16) -> String {
    format!("here:{port}/")
}

/// A Hub in the same words for every program on this computer. `address` is where its API is.
pub(crate) fn hub_name(address: &Url) -> String {
    let host = address.host_str().unwrap_or_default();
    let ip: Option<IpAddr> = host.trim_matches(['[', ']']).parse().ok();
    // Only an address of this computer can be bound.
    let here = |ip: IpAddr| ip.is_loopback() || UdpSocket::bind((ip, 0)).is_ok();
    let port = address.port_or_known_default().unwrap_or_default();
    let path = address.path().trim_end_matches("/api").trim_matches('/');
    if host == "localhost" || ip.is_some_and(here) {
        hub_here(port) + path
    } else {
        format!("{host}:{port}/{path}")
    }
}

/// The file whose lock is the right to send to this Hub.
fn lock_name(hub: &str) -> String {
    let hash = format!("{:x}", Sha256::digest(hub));
    format!("{LOCK}{}.lock", &hash[..16])
}

/// Takes the right to send this computer's usage to a Hub. The error is `WouldBlock` while another
/// program has it. It is free again when that program ends, also after a crash.
pub(crate) fn claim(folder: &Path, hub: &str) -> io::Result<DirectoryLock> {
    profile_json::lock_directory(folder, &lock_name(hub))
}

/// Waits in a thread until that right is free, without asking for it again and again. `got` takes
/// it. It is given back at once when nobody wants it any more.
pub(crate) fn wait(
    folder: &Path,
    hub: &str,
    got: impl FnOnce(io::Result<DirectoryLock>) + Send + 'static,
) {
    let path = folder.join(lock_name(hub));
    std::thread::spawn(move || {
        let file = File::options().read(true).write(true).open(path);
        got(file.and_then(|file| file.lock().map(|()| DirectoryLock(file))));
    });
}

/// Whether a program has that right now. Looking makes no file, and several can look at once.
pub(crate) fn taken(folder: &Path, hub: &str) -> bool {
    let file = File::open(folder.join(lock_name(hub)));
    file.is_ok_and(|file| matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

/// The device ID of this computer, if a program has chosen it already.
pub(crate) fn device(folder: &Path) -> Option<String> {
    let saved = profile_json::read::<Device>(&folder.join(FILE)).ok()?;
    let chosen = saved.chosen.filter(|id| valid_id(id));
    chosen.or_else(|| Some(saved.id?.to_string()))
}

/// The ID from Settings that this computer has instead of this `random` one.
#[cfg(desktop)]
pub(crate) fn chosen(folder: &Path, random: &str) -> Option<String> {
    let saved = profile_json::read::<Device>(&folder.join(FILE)).ok()?;
    let same = saved.id.is_some_and(|id| id.to_string() == random);
    saved.chosen.filter(|id| same && valid_id(id))
}

/// The random ID of this computer, which versions without a chosen one use.
pub(crate) fn random(folder: &Path) -> Option<String> {
    let saved = profile_json::read::<Device>(&folder.join(FILE)).ok()?;
    Some(saved.id?.to_string())
}

pub(crate) fn set_device(folder: &Path, id: &str) -> io::Result<()> {
    if device(folder).as_deref() == Some(id) {
        return Ok(());
    }
    std::fs::create_dir_all(folder)?;
    let path = folder.join(FILE);
    let mut saved: Device = profile_json::read(&path).unwrap_or_default();
    saved.chosen = (!random_id(id)).then(|| id.to_owned());
    if saved.chosen.is_none() {
        saved.id = Uuid::parse_str(id).ok();
    }
    profile_json::write(&path, &saved)
}

/// Saves the ID from Settings together with the random one that earlier versions use.
#[cfg(desktop)]
pub(crate) fn set_chosen(folder: &Path, chosen: &str, random: &str) -> io::Result<()> {
    if self::chosen(folder, random).as_deref() == Some(chosen) {
        return Ok(());
    }
    std::fs::create_dir_all(folder)?;
    let saved = Device {
        id: Uuid::parse_str(random).ok(),
        chosen: Some(chosen.to_owned()),
    };
    profile_json::write(&folder.join(FILE), &saved)
}

/// The app's side for one Hub. The app opens either way, and only leaves its usage out while an
/// agent sends it.
#[cfg(desktop)]
pub(crate) struct Sender {
    folder: PathBuf,
    /// The Hub it asked for.
    hub: Option<String>,
    right: Right,
}

#[cfg(desktop)]
enum Right {
    None,
    /// Another program has it. Its lock comes from here once that program ends.
    Waits(Receiver<DirectoryLock>),
    /// Without the folder there is no lock, and the app sends all the same.
    Has {
        _lock: Option<DirectoryLock>,
    },
}

#[cfg(desktop)]
impl Sender {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            hub: None,
            right: Right::None,
        }
    }

    /// Whether the app sends this computer's usage.
    pub fn sends(&self) -> bool {
        matches!(self.right, Right::Has { .. })
    }

    /// Whether another program sends it instead.
    pub fn elsewhere(&self) -> bool {
        matches!(self.right, Right::Waits(_))
    }

    /// Asks for the right to send to this Hub, or gives it back. Returns whether the app has just
    /// got it. `wake` is called when it is free later.
    pub fn follow(&mut self, hub: Option<&str>, wake: impl FnOnce() + Send + 'static) -> bool {
        if self.hub.as_deref() != hub {
            self.right = Right::None;
            self.hub = hub.map(str::to_owned);
        }
        let lock = match (&self.right, hub) {
            (Right::Waits(lock), _) => match lock.try_recv() {
                Ok(lock) => Some(lock),
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => None,
            },
            (Right::None, Some(hub)) => match claim(&self.folder, hub) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    let (send, lock) = channel();
                    wait(&self.folder, hub, move |claim| {
                        if let Ok(claim) = claim {
                            let _ = send.send(claim);
                        }
                        drop(send);
                        wake();
                    });
                    self.right = Right::Waits(lock);
                    return false;
                }
                // Without the folder nothing can be agreed, and the app sends as it always did.
                claimed => claimed.ok(),
            },
            _ => return false,
        };
        self.right = Right::Has { _lock: lock };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_program_at_a_time_sends_to_a_hub_under_one_id() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("usage");
        assert_eq!(device(&folder), None);
        let id = Uuid::new_v4().to_string();
        for id in [&id, "Desk PC", &id] {
            set_device(&folder, id).unwrap();
            assert_eq!(device(&folder).as_deref(), Some(id));
            let saved = std::fs::read_to_string(folder.join(FILE)).unwrap();
            assert_eq!(saved.contains("chosen"), !random_id(id));
        }
        // An earlier version still finds the random one.
        set_device(&folder, "Desk PC").unwrap();
        let saved: Device = profile_json::read(&folder.join(FILE)).unwrap();
        assert_eq!(saved.id.unwrap().to_string(), id);
        for no in [
            "",
            " ",
            "a ",
            "..",
            "rust-desktop",
            "a\nb",
            &"x".repeat(129),
        ] {
            assert!(!valid_id(no), "{no:?}");
        }

        let agent = claim(&folder, "one").unwrap();
        let second = claim(&folder, "one").unwrap_err();
        assert_eq!(second.kind(), io::ErrorKind::WouldBlock);
        assert!(taken(&folder, "one"));
        // Looking changes nothing, and never takes the right from a program that starts.
        assert!(!taken(&folder, "two") && !folder.join(lock_name("two")).exists());
        // The other Hub knows nothing of this one.
        drop(claim(&folder, "two").unwrap());
        #[cfg(desktop)]
        {
            let (woken, wakes) = channel();
            let wake = || {
                let woken = woken.clone();
                move || woken.send(()).unwrap()
            };
            let mut app = Sender::new(folder.clone());
            assert!(!app.follow(None, wake()) && !app.elsewhere() && !app.sends());
            assert!(!app.follow(Some("one"), wake()) && app.elsewhere() && !app.sends());
            let mut other = Sender::new(folder.clone());
            assert!(other.follow(Some("two"), wake()) && other.sends());
            assert!(wakes.try_recv().is_err());
            drop(agent);
            wakes.recv().unwrap();
            assert!(app.follow(Some("one"), wake()) && !app.elsewhere() && app.sends());
            assert!(!app.follow(Some("one"), wake()) && app.sends());
            assert!(claim(&folder, "one").is_err());
            // An app that no longer sends usage makes room for an agent.
            assert!(!app.follow(None, wake()) && !app.sends());
            let agent = claim(&folder, "one").unwrap();
            // It also does when it stopped asking before the agent ended.
            assert!(!app.follow(Some("one"), wake()) && !app.follow(None, wake()));
            drop(agent);
            wakes.recv().unwrap();
            claim(&folder, "one").unwrap();
            assert!(is_shared_file(&lock_name("one")) && is_shared_file(FILE));
        }
        #[cfg(not(desktop))]
        drop(agent);
    }

    #[test]
    fn a_hub_has_one_name_for_the_app_and_the_agent() {
        let name = |address: &str| {
            let endpoint = crate::hub_endpoint::Endpoint::new(address, "generated-secret");
            endpoint.unwrap().hub_name()
        };
        for own in [
            "http://127.0.0.1:17321",
            "http://localhost:17321/",
            "http://[::1]:17321",
        ] {
            assert_eq!(name(own), hub_here(17321), "{own}");
        }
        assert_ne!(name("http://127.0.0.1:17322"), hub_here(17321));
        let far = name("https://Hub.Example.com/");
        assert_eq!(far, name("https://hub.example.com:443"));
        for other in [
            "https://hub.example.com:8443",
            "https://hub.example.com/second",
            "https://192.0.2.1:443",
        ] {
            assert!(
                name(other) != far && !name(other).starts_with("here"),
                "{other}"
            );
        }
        assert!(!lock_name(&far).contains("example"));
    }
}
