//! What `setup` saves, so that the agent starts without options.

use super::texts::Text;
use super::{Options, invalid, parse_clients};
use crate::hub::{DEFAULT_BIND, HubSettings, SECRET_ENV};
use crate::language::{Language, preferred_languages};
use crate::profile_json;
use crate::standalone;
use crate::this_computer;
use serde::{Deserialize, Serialize};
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
    /// The Hub that gets the usage of this computer, with its secret.
    pub(super) hub: String,
    pub(super) secret: Option<Secret>,
    /// Where the Hub on this computer listens, with its own secret.
    pub(super) bind: String,
    pub(super) own_secret: Option<Secret>,
    pub(super) session_titles: bool,
    pub(super) name: String,
    pub(super) clients: String,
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
            hub: format!("http://{DEFAULT_BIND}"),
            secret: None,
            bind: DEFAULT_BIND.to_owned(),
            own_secret: None,
            session_titles: false,
            name: String::new(),
            clients: "codex,claude".to_owned(),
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

impl Settings {
    pub(super) fn open(folder: &Path) -> io::Result<Self> {
        profile_json::read(&path(folder)).map_err(|error| {
            let file = path(folder);
            io::Error::new(
                error.kind(),
                format!("Could not read {}. {error}", file.display()),
            )
        })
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
