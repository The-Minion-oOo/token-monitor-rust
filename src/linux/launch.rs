use crate::desktop_usage::TITLE;
use crate::profile_json;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use super::{APP_ID, xdg_home};

const MAX_ENTRY: u64 = 16 * 1024;
const MARKER: &str = "\nX-TokenMonitorRust-Managed=";

#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum State {
    Off,
    On,
    EarlierEntry,
    OtherEntry,
    Unavailable,
}

pub(super) struct Entry {
    path: PathBuf,
    content: String,
    pub(super) state: State,
}

impl Entry {
    pub(super) fn open(program: &Path, scanner: Option<&Path>) -> io::Result<Self> {
        let config = xdg_home("XDG_CONFIG_HOME", ".config")
            .ok_or_else(|| io::Error::other("The Linux configuration folder is unavailable."))?;
        let path = config.join("autostart").join(format!("{APP_ID}.desktop"));
        let scanner = scanner.map(scanner_argument).transpose()?;
        Self::new(path, program, scanner.as_deref())
    }

    fn new(path: PathBuf, program: &Path, scanner: Option<&Path>) -> io::Result<Self> {
        if !program.is_absolute() || program.as_os_str().as_encoded_bytes().contains(&b'=') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The sign-in program needs an absolute path without '='.",
            ));
        }
        let mut command = argument(program)?;
        if let Some(scanner) = scanner {
            command.push_str(" --scanner ");
            command.push_str(&argument(scanner)?);
        }
        let body = format!(
            "[Desktop Entry]\nType=Application\nName={TITLE}\nExec={command}\nTerminal=false"
        );
        let content = format!("{body}{MARKER}{:x}\n", Sha256::digest(body.as_bytes()));
        if content.len() as u64 > MAX_ENTRY {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The sign-in entry is too long.",
            ));
        }
        let mut entry = Self {
            path,
            content,
            state: State::Unavailable,
        };
        entry.state = entry.read_state()?;
        Ok(entry)
    }

    fn read_state(&self) -> io::Result<State> {
        let metadata = match fs::symlink_metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(State::Off),
            Err(error) => return Err(error),
        };
        if !metadata.is_file() || metadata.len() > MAX_ENTRY {
            return Ok(State::OtherEntry);
        }
        let mut bytes = Vec::new();
        File::open(&self.path)?
            .take(MAX_ENTRY + 1)
            .read_to_end(&mut bytes)?;
        Ok(if bytes == self.content.as_bytes() {
            State::On
        } else if owned(&bytes) {
            State::EarlierEntry
        } else {
            State::OtherEntry
        })
    }

    pub(super) fn set(&mut self, enable: bool) -> io::Result<()> {
        let folder = self.path.parent().expect("autostart directory");
        let _lock = profile_json::lock_directory(folder, ".token-monitor-rust.lock")?;
        let result = match (self.read_state()?, enable) {
            (State::Off, true) => self.install(folder),
            (State::On | State::EarlierEntry, false) => fs::remove_file(&self.path),
            (State::Off, false) | (State::On, true) => Ok(()),
            _ => Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "A different sign-in entry exists.",
            )),
        };
        self.state = self.read_state().unwrap_or(State::Unavailable);
        result
    }

    fn install(&self, folder: &Path) -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        file.write_all(self.content.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist_noclobber(&self.path)?;
        Ok(())
    }
}

fn owned(bytes: &[u8]) -> bool {
    let signature = std::str::from_utf8(bytes)
        .ok()
        .and_then(|entry| entry.strip_suffix('\n')?.rsplit_once(MARKER));
    signature.is_some_and(|(body, tag)| {
        body.starts_with("[Desktop Entry]\nType=Application\n")
            && tag == format!("{:x}", Sha256::digest(body.as_bytes()))
    })
}

fn scanner_argument(path: &Path) -> io::Result<PathBuf> {
    if path.as_os_str().as_encoded_bytes().contains(&b'/') {
        std::path::absolute(path)
    } else {
        Ok(path.to_owned())
    }
}

fn argument(path: &Path) -> io::Result<String> {
    let source = path
        .to_str()
        .filter(|value| {
            (path.is_absolute() || !value.contains('/'))
                && !value.is_empty()
                && !value.chars().any(char::is_control)
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "The sign-in path cannot be encoded.",
            )
        })?;
    let mut result = String::from("\"");
    for ch in source.chars() {
        match ch {
            '\\' => result.push_str("\\\\\\\\"),
            '"' | '$' | '`' => {
                result.push_str("\\\\");
                result.push(ch);
            }
            '%' => result.push_str("%%"),
            _ => result.push(ch),
        }
    }
    result.push('"');
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_at_both_desktop_entry_escape_levels() {
        let path = Path::new(r#"/tmp/my $`"\% scanner"#);
        assert_eq!(
            argument(path).unwrap(),
            r#""/tmp/my \\$\\`\\"\\\\%% scanner""#
        );
        assert!(argument(Path::new("/tmp/line\nbreak")).is_err());
        assert!(argument(Path::new("relative/scanner")).is_err());
    }

    #[test]
    fn preserves_path_lookup_for_a_bare_scanner_name() {
        let scanner = scanner_argument(Path::new("tokscale")).unwrap();
        assert_eq!(scanner, Path::new("tokscale"));
        assert_eq!(argument(&scanner).unwrap(), "\"tokscale\"");
        assert!(
            scanner_argument(Path::new("./tokscale"))
                .unwrap()
                .is_absolute()
        );
    }

    #[test]
    fn opt_in_does_not_replace_or_remove_a_different_entry() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("autostart/token-monitor-rust.desktop");
        let mut entry =
            Entry::new(file.clone(), Path::new("/opt/token-monitor-rust"), None).unwrap();
        assert!(!file.exists());
        entry.set(true).unwrap();
        assert!(entry.state == State::On);
        entry.set(false).unwrap();
        assert!(!file.exists());
        fs::write(&file, "[Desktop Entry]\nExec=/usr/bin/other\n").unwrap();
        assert!(entry.set(true).is_err());
        assert!(entry.state == State::OtherEntry);
        assert!(entry.set(false).is_err());
        assert_eq!(
            fs::read_to_string(file).unwrap(),
            "[Desktop Entry]\nExec=/usr/bin/other\n"
        );
    }

    #[test]
    fn can_remove_older_entry_after_the_scanner_path_changes() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("token-monitor-rust.desktop");
        let program = Path::new("/opt/token-monitor-rust");
        let mut original =
            Entry::new(file.clone(), program, Some(Path::new("/opt/scanner"))).unwrap();
        original.set(true).unwrap();
        let mut updated = Entry::new(file.clone(), program, None).unwrap();
        assert!(updated.state == State::EarlierEntry);
        updated.set(false).unwrap();
        assert!(!file.exists());

        original.set(true).unwrap();
        let edited = fs::read_to_string(&file)
            .unwrap()
            .replace("/opt/scanner", "/opt/other");
        fs::write(&file, &edited).unwrap();
        assert!(updated.set(false).is_err());
        assert_eq!(fs::read_to_string(file).unwrap(), edited);
    }
}
