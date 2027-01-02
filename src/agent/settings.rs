//! What `setup` saves, so that the agent starts without options.

use super::texts::Text;
use super::{Options, invalid, limits, parse_clients};
use crate::hub::{DEFAULT_BIND, HubSettings, SECRET_ENV};
use crate::language::{Language, preferred_languages};
use crate::profile_json;
use crate::standalone;
use crate::this_computer;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const FILE: &str = "agent.json";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Role {
    /// Sends the usage of this computer to a Hub.
    Agent,
    /// Collects the usage of other computers.
    Hub,
    Both,
}

impl Role {
    pub(super) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "agent" => Self::Agent,
            "hub" => Self::Hub,
            "both" => Self::Both,
            _ => return None,
        })
    }

    pub(super) fn sends(self) -> bool {
        self != Self::Hub
    }

    pub(super) fn serves(self) -> bool {
        self != Self::Agent
    }
}

/// A secret as the file holds it. Windows encrypts it for the signed-in user. Elsewhere the file
/// itself is closed to other users. It has no `Debug`, so no message can show it by accident.
#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Secret(String);

impl Secret {
    #[cfg(windows)]
    pub(super) fn new(secret: &str) -> io::Result<Self> {
        use base64::Engine;
        let protected = crate::dpapi::protect(secret.as_bytes(), None)?;
        Ok(Self(
            base64::engine::general_purpose::STANDARD.encode(protected),
        ))
    }

    #[cfg(windows)]
    pub(super) fn open(&self) -> Option<String> {
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&self.0)
            .ok()?;
        String::from_utf8(crate::dpapi::unprotect(&bytes, None).ok()?).ok()
    }

    #[cfg(not(windows))]
    pub(super) fn new(secret: &str) -> io::Result<Self> {
        Ok(Self(secret.to_owned()))
    }

    #[cfg(not(windows))]
    pub(super) fn open(&self) -> Option<String> {
        Some(self.0.clone())
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Settings {
    pub(super) role: Option<Role>,
    /// The file has a role that this version doesn't know.
    #[serde(skip)]
    pub(super) newer_role: bool,
    /// The Hub that gets the usage of this computer, with its secret.
    pub(super) hub: String,
    pub(super) secret: Option<Secret>,
    /// Where the Hub on this computer listens, with its own secret.
    pub(super) bind: String,
    pub(super) own_secret: Option<Secret>,
    pub(super) session_titles: bool,
    pub(super) name: String,
    pub(super) clients: String,
    /// The tools whose limits are sent. None are until setup is told to.
    pub(super) limits: String,
    /// Whether what was spent from balances goes along. It never does until setup is told to.
    pub(super) limits_spend: bool,
    pub(super) share_lifetime_history: bool,
    pub(super) history: bool,
    pub(super) watch: bool,
    pub(super) scan_wsl: bool,
    /// Today's and this month's sessions, without titles or folders.
    pub(super) sessions: bool,
    pub(super) projects: bool,
    pub(super) session_archive: bool,
    pub(super) scanner: PathBuf,
    /// Seconds.
    pub(super) interval: u64,
    /// The language of the terminal dashboard.
    pub(super) language: Language,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            role: None,
            newer_role: false,
            hub: format!("http://{DEFAULT_BIND}"),
            secret: None,
            bind: DEFAULT_BIND.to_owned(),
            own_secret: None,
            session_titles: false,
            name: String::new(),
            clients: "codex,claude".to_owned(),
            limits: String::new(),
            limits_spend: false,
            share_lifetime_history: false,
            history: true,
            watch: false,
            scan_wsl: false,
            sessions: false,
            projects: false,
            session_archive: false,
            scanner: PathBuf::new(),
            interval: 300,
            language: Language::System,
        }
    }
}

/// The folder for the settings and the state of the roles, beside the one that the app shares.
pub(super) fn folder() -> io::Result<PathBuf> {
    let shared =
        this_computer::folder().ok_or_else(|| invalid("This user has no folder for settings."))?;
    Ok(if cfg!(windows) {
        shared.with_file_name("agent")
    } else {
        shared.join("agent")
    })
}

pub(super) fn path(folder: &Path) -> PathBuf {
    folder.join(FILE)
}

/// The secret from the environment goes before a saved one.
pub(super) fn environment_secret() -> Option<String> {
    std::env::var(SECRET_ENV)
        .ok()
        .filter(|secret| !secret.is_empty())
}

/// Removes a value that this version can't read, and returns whether it did.
fn remove_unknown<T: DeserializeOwned>(saved: &mut Map<String, Value>, name: &str) -> bool {
    let unknown = saved
        .get(name)
        .is_some_and(|value| T::deserialize(value).is_err());
    unknown && saved.remove(name).is_some()
}

impl Settings {
    pub(super) fn open(folder: &Path) -> io::Result<Self> {
        Self::read(folder).map(|(settings, _)| settings)
    }

    /// What setup starts from, and whether the file has more than that.
    pub(super) fn open_to_change(folder: &Path) -> io::Result<(Self, bool)> {
        match Self::read(folder) {
            Err(error) if error.kind() == io::ErrorKind::InvalidData => Ok((Self::default(), true)),
            result => result,
        }
    }

    /// A role or a language from a newer version doesn't make the rest unreadable. Also returns
    /// whether the file has anything that this version can't use.
    fn read(folder: &Path) -> io::Result<(Self, bool)> {
        let file = path(folder);
        let failed = |error: io::Error| {
            let name = file.display().to_string();
            let message = if error.kind() == io::ErrorKind::InvalidData {
                Text::Unreadable.with(Self::default().shown_in(), &name)
            } else {
                format!("Could not read {name}. {error}")
            };
            io::Error::new(error.kind(), message)
        };
        let mut saved: Map<String, Value> = profile_json::read(&file).map_err(failed)?;
        let newer_role = remove_unknown::<Option<Role>>(&mut saved, "role");
        let newer_language = remove_unknown::<Language>(&mut saved, "language");
        let names: Vec<_> = saved.keys().cloned().collect();
        let mut settings: Self = serde_json::from_value(Value::Object(saved))
            .map_err(|_| failed(io::ErrorKind::InvalidData.into()))?;
        settings.newer_role = newer_role;
        let known = serde_json::to_value(&settings)?;
        let more =
            newer_role || newer_language || names.iter().any(|name| known.get(name).is_none());
        Ok((settings, more))
    }

    /// The saved role. Nothing starts in place of one that this version doesn't know.
    pub(super) fn chosen(&self) -> io::Result<Role> {
        self.role.ok_or_else(|| {
            self.problem(if self.newer_role {
                Text::NewerRole
            } else {
                Text::NoRole
            })
        })
    }

    /// Keeps the file beside the one that replaces it, with the same access.
    pub(super) fn keep_copy(folder: &Path) -> io::Result<PathBuf> {
        let file = path(folder);
        let copy = profile_json::unreadable(&file)?;
        std::fs::copy(file, &copy)?;
        Ok(copy)
    }

    pub(super) fn save(&self, folder: &Path) -> io::Result<()> {
        // The file that is replaced in one step belongs to this user alone.
        profile_json::write(&path(folder), self)
    }

    /// The language for the user, when the choice is the one of the system.
    pub(super) fn shown_in(&self) -> Language {
        match self.language {
            Language::System => Language::from_preferences(preferred_languages()),
            language => language,
        }
    }

    pub(super) fn problem(&self, text: Text) -> io::Error {
        invalid(text.of(self.shown_in()))
    }

    fn secret_of(&self, saved: Option<&Secret>, environment: Option<&str>) -> io::Result<String> {
        match (environment, saved) {
            (Some(secret), _) => Ok(secret.to_owned()),
            (None, Some(saved)) => saved.open().ok_or_else(|| self.problem(Text::ClosedSecret)),
            (None, None) => Err(self.problem(Text::NoSecret)),
        }
    }

    pub(super) fn hub_secret(&self, environment: Option<&str>) -> io::Result<String> {
        self.secret_of(self.secret.as_ref(), environment)
    }

    pub(super) fn own_secret(&self, environment: Option<&str>) -> io::Result<String> {
        self.secret_of(self.own_secret.as_ref(), environment)
    }

    /// The Hub on this computer.
    pub(super) fn server(
        &self,
        folder: &Path,
        environment: Option<&str>,
    ) -> io::Result<standalone::Start> {
        let secret = self.own_secret(environment)?;
        let state = folder.join("hub");
        Ok(standalone::Start {
            settings: HubSettings::new(&self.bind, secret)?
                .with_session_titles(self.session_titles)
                .in_profile(&state),
            state,
        })
    }

    /// What sends the usage of this computer, to the given Hub or to the one on this computer.
    pub(super) fn sender(
        &self,
        folder: &Path,
        role: Role,
        environment: Option<&str>,
    ) -> io::Result<Options> {
        let (hub, secret) = if role.serves() {
            (
                format!("http://{}", self.bind),
                self.own_secret(environment)?,
            )
        } else {
            (self.hub.clone(), self.hub_secret(environment)?)
        };
        Ok(Options {
            hub,
            secret,
            ..self.collector(folder)?
        })
    }

    /// What reads the usage of this computer. It has no secret.
    pub(super) fn collector(&self, folder: &Path) -> io::Result<Options> {
        if !(1..=1800).contains(&self.interval) {
            return Err(self.problem(Text::BadSeconds));
        }
        if self.scanner.as_os_str().is_empty() {
            return Err(self.problem(Text::NotSetUp));
        }
        Ok(Options {
            hub: String::new(),
            secret: String::new(),
            scanner: self.scanner.clone(),
            state: folder.join("state"),
            clients: parse_clients(&self.clients)?,
            limits: limits::parse(&self.limits).ok_or_else(|| self.problem(Text::BadLimits))?,
            limits_spend: self.limits_spend,
            system: super::environment_system(),
            share_lifetime_history: self.history && self.share_lifetime_history,
            history: self.history,
            watch: self.watch && cfg!(desktop),
            #[cfg(windows)]
            scan_wsl: self.scan_wsl,
            sessions: self.sessions,
            projects: self.projects,
            #[cfg(windows)]
            session_archive: self.session_archive,
            name: self.name.clone(),
            interval: Duration::from_secs(self.interval),
            once: false,
            dry_run: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_from_a_newer_version_keeps_what_is_known_and_starts_nothing_else() {
        let root = tempfile::tempdir().unwrap();
        let saved = |text: &str| {
            std::fs::write(path(root.path()), text).unwrap();
            Settings::open(root.path())
        };
        let settings = saved(r#"{"role":"hub","language":"fr","bind":"127.0.0.1:1"}"#).unwrap();
        assert_eq!(settings.chosen().unwrap(), Role::Hub);
        assert_eq!(settings.language, Language::System);
        assert_eq!(settings.bind, "127.0.0.1:1");
        assert!(Settings::open_to_change(root.path()).unwrap().1);

        let settings = saved(r#"{"role":"mirror","language":"en","name":"generated"}"#).unwrap();
        let problem = settings.chosen().unwrap_err().to_string();
        assert!(problem.contains("newer version"), "{problem}");
        assert!(settings.newer_role && settings.name == "generated");

        for text in ["{", "", "[]", r#"{"interval":"soon"}"#] {
            let problem = saved(text).err().unwrap();
            assert_eq!(problem.kind(), io::ErrorKind::InvalidData, "{text}");
            assert!(problem.to_string().contains("token-monitor-agent setup"));
            let (settings, more) = Settings::open_to_change(root.path()).unwrap();
            assert!(settings.role.is_none() && more);
        }
        // Setup leaves no copy of a file that it can read.
        Settings::default().save(root.path()).unwrap();
        assert!(!Settings::open_to_change(root.path()).unwrap().1);
        // Something else than the content is wrong, so nothing is replaced.
        std::fs::remove_file(path(root.path())).unwrap();
        std::fs::create_dir(path(root.path())).unwrap();
        assert!(Settings::open_to_change(root.path()).is_err());
    }

    #[test]
    fn a_saved_secret_is_only_readable_by_its_user_and_goes_to_its_own_hub() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("agent");
        assert!(Settings::open(&folder).unwrap().role.is_none());
        let settings = Settings {
            role: Some(Role::Both),
            hub: "https://hub.example".into(),
            secret: Some(Secret::new("generated-remote").unwrap()),
            own_secret: Some(Secret::new("generated-own").unwrap()),
            scanner: "tokscale".into(),
            ..Settings::default()
        };
        settings.save(&folder).unwrap();
        let file = std::fs::read_to_string(path(&folder)).unwrap();
        #[cfg(windows)]
        assert!(!file.contains("generated-"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path(&folder)).unwrap().permissions();
            assert_eq!(mode.mode() & 0o777, 0o600);
        }
        assert!(file.contains("\"role\": \"both\""));

        let saved = Settings::open(&folder).unwrap();
        let sender = |role, environment| {
            let options = saved.sender(&folder, role, environment).unwrap();
            (options.hub, options.secret)
        };
        assert_eq!(
            sender(Role::Agent, None),
            ("https://hub.example".into(), "generated-remote".into())
        );
        assert_eq!(
            sender(Role::Both, None),
            (format!("http://{DEFAULT_BIND}"), "generated-own".into())
        );
        assert_eq!(
            sender(Role::Agent, Some("generated-env")).1,
            "generated-env"
        );
        assert!(saved.server(&folder, None).is_ok());
        let other = Settings {
            scanner: "tokscale".into(),
            ..Settings::default()
        };
        assert!(other.server(&folder, None).is_err());
        assert!(other.sender(&folder, Role::Agent, None).is_err());
        // A dry run needs no secret.
        assert!(other.collector(&folder).is_ok());
        assert!(Settings::default().collector(&folder).is_err());
    }
}
