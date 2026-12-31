//! Where the Antigravity CLI keeps the login it uses: the password store of the system, or a file
//! where there is none. It is only opened once an account was saved here, and what is in it never
//! leaves this computer.

use crate::atomic_file;
use crate::platform::HOME_VARIABLE;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::Value;
use std::env;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

const LIMIT: usize = 64 * 1024;
/// How long the CLI uses the file after the password store failed.
const FILE_INSTEAD: Duration = Duration::from_secs(60 * 60);
/// A virus scanner or the CLI itself can hold the file for a moment.
const TRIES: usize = 20;

/// A login that the CLI can use and renew.
#[derive(Clone, PartialEq)]
pub(super) struct Login {
    pub(super) email: String,
    pub(super) contents: Vec<u8>,
    renewal: String,
}

impl Login {
    /// Only the logins of a Google account of a person, and only with an address that Google
    /// confirmed.
    pub(super) fn parse(contents: &[u8]) -> Option<Self> {
        if contents.len() > LIMIT {
            return None;
        }
        let login: Value = serde_json::from_slice(contents).ok()?;
        let text = |value: &Value| {
            let text = value.as_str().filter(|text| !text.is_empty());
            text.map(str::to_owned)
        };
        let token = match &login["token"] {
            Value::Null => &login,
            token => token,
        };
        let kind = &login["auth_method"];
        if !(kind.is_null() || kind == "" || kind == "consumer") {
            return None;
        }
        text(&token["access_token"])?;
        let renewal = text(&token["refresh_token"])?;
        let email = text(&login["id_token_email"]).or_else(|| {
            let signed = text(&login["id_token"]).or_else(|| text(&token["id_token"]))?;
            let claims = URL_SAFE_NO_PAD.decode(signed.split('.').nth(1)?).ok()?;
            let claims: Value = serde_json::from_slice(&claims).ok()?;
            text(&claims["email"]).filter(|_| claims["email_verified"] == true)
        });
        let email = email?.trim().to_lowercase();
        valid_email(&email).then(|| Self {
            email,
            contents: contents.to_vec(),
            renewal,
        })
    }

    /// Without the line breaks and spaces of a file, because the password stores take only so much.
    fn compact(&self) -> io::Result<Vec<u8>> {
        let login: Value = serde_json::from_slice(&self.contents)?;
        Ok(serde_json::to_vec(&login)?)
    }
}

pub(in crate::windows) fn valid_email(email: &str) -> bool {
    let whole = |(name, domain): (&str, &str)| {
        !name.is_empty() && !domain.is_empty() && !domain.contains('@')
    };
    email.len() <= 254
        && !email.contains(char::is_whitespace)
        && email.split_once('@').is_some_and(whole)
}

/// One of the places the CLI can have its login in.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Place {
    File(PathBuf),
    /// The name in the password store, and on Linux which of its collections has it.
    Keyring(&'static str, String),
}

/// What was found, so a replacement can tell whether it is still there.
#[derive(Clone, PartialEq)]
pub(super) struct Held {
    pub(super) place: Place,
    pub(super) contents: Option<Vec<u8>>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Error {
    Unavailable,
    Changed,
}

impl From<io::Error> for Error {
    fn from(_: io::Error) -> Self {
        Self::Unavailable
    }
}

/// The login the CLI uses now. Tests have one of their own.
pub(super) trait Live: Send + Sync {
    fn read(&self) -> io::Result<Held>;
    fn write(&self, place: &Place, contents: &[u8]) -> io::Result<()>;
}

/// Puts `login` in the place of `before`, if the CLI didn't change it in the meantime.
pub(super) fn replace(live: &dyn Live, before: &Held, login: &Login) -> Result<(), Error> {
    let compact = login.compact()?;
    if live.read()? != *before {
        return Err(Error::Changed);
    }
    live.write(&before.place, &compact)?;
    // The CLI may read another place now, so what it finds next is what counts.
    let stored = live.read()?.contents;
    let stored = stored.and_then(|contents| Login::parse(&contents));
    match stored {
        Some(stored) if stored.email == login.email && stored.renewal == login.renewal => Ok(()),
        _ => Err(Error::Changed),
    }
}

/// The file of a home folder that the CLI has its login in.
pub(super) fn token_file(home: &Path) -> PathBuf {
    let folder = home.join(".gemini").join("antigravity-cli");
    // The CLI moves to another file as soon as this one exists, even without anything in it.
    let unified = folder.join("antigravity-oauth-token-unified-session");
    folder.join(if unified.exists() {
        "antigravity-oauth-token-unified"
    } else {
        "antigravity-oauth-token"
    })
}

pub(super) fn read_file(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        // Replacing a link would leave the file behind it as it is.
        Ok(file) if !file.is_file() || file.len() > LIMIT as u64 => {
            return Err(io::ErrorKind::InvalidData.into());
        }
        file => _ = file?,
    }
    let mut contents = Vec::new();
    fs::File::open(path)?
        .take(LIMIT as u64)
        .read_to_end(&mut contents)?;
    Ok(Some(contents))
}

pub(super) fn write_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let mut left = TRIES;
    loop {
        match atomic_file::write(path, contents) {
            Err(_) if left > 0 => left -= 1,
            result => return result,
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// The login of the CLI as the user has it.
pub(super) struct System {
    home: PathBuf,
    /// The CLI uses the file whatever the system offers.
    file_only: bool,
}

impl System {
    pub(super) fn open() -> Self {
        let set = |name: &str| env::var_os(name).is_some_and(|value| !value.is_empty());
        let forced = env::var("AGY_CLI_FORCE_FILE_TOKEN_STORAGE").unwrap_or_default();
        let remote = super::REMOTE.iter().any(|name| set(name));
        Self {
            home: env::var_os(HOME_VARIABLE).unwrap_or_default().into(),
            file_only: forced == "1"
                || forced.eq_ignore_ascii_case("true")
                || remote
                || !keyring::offered(),
        }
    }

    /// For an hour after the password store failed, the CLI doesn't look at it.
    fn keyring_rests(&self) -> bool {
        let folder = self.home.join(".gemini").join("antigravity-cli");
        let failed = fs::metadata(folder.join("cache").join("antigravity-keyring-unavailable"));
        let failed = failed.and_then(|file| file.modified());
        failed.is_ok_and(|at| at.elapsed().map_or(true, |since| since < FILE_INSTEAD))
    }
}

impl Live for System {
    fn read(&self) -> io::Result<Held> {
        if !self.home.is_absolute() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let file = token_file(&self.home);
        let in_file = |contents| Held {
            place: Place::File(file.clone()),
            contents,
        };
        if self.file_only {
            return read_file(&file).map(in_file);
        }
        let unified = self
            .home
            .join(".gemini")
            .join("antigravity-unified-session");
        let user = if unified.exists() {
            "antigravity-unified"
        } else {
            "antigravity"
        };
        let resting = || io::Error::from(io::ErrorKind::Unsupported);
        if self.keyring_rests() {
            return Err(resting());
        }
        let (contents, collection) = keyring::read(user)?;
        if self.keyring_rests() {
            return Err(resting());
        }
        if contents.is_none()
            && let Some(contents) = read_file(&file)?
        {
            return Ok(in_file(Some(contents)));
        }
        Ok(Held {
            place: Place::Keyring(user, collection),
            contents,
        })
    }

    fn write(&self, place: &Place, contents: &[u8]) -> io::Result<()> {
        match place {
            Place::File(path) => write_file(path, contents),
            Place::Keyring(user, collection) => keyring::write(user, collection, contents),
        }
    }
}

/// Tests never open the password store of the person who runs them.
#[cfg(test)]
mod keyring {
    use std::io;

    pub(super) fn offered() -> bool {
        false
    }

    pub(super) fn read(_: &str) -> io::Result<(Option<Vec<u8>>, String)> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(super) fn write(_: &str, _: &str, _: &[u8]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(all(windows, not(test)))]
mod keyring {
    use std::io;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::ERROR_NOT_FOUND;
    use windows_sys::Win32::Security::Credentials::{
        CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW,
        CredFree, CredReadW, CredWriteW,
    };

    pub(super) fn offered() -> bool {
        true
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    pub(super) fn read(user: &str) -> io::Result<(Option<Vec<u8>>, String)> {
        let target = wide(&format!("gemini:{user}"));
        let mut found: *mut CREDENTIALW = null_mut();
        // The name ends with a zero, and the output is a valid place for a pointer.
        if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) } == 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                Ok((None, String::new()))
            } else {
                Err(error)
            };
        }
        // Windows gave a whole credential, which stays until it is freed below.
        let contents = unsafe {
            let size = (*found).CredentialBlobSize as usize;
            let blob = (*found).CredentialBlob;
            let fits = size > 0 && size <= CRED_MAX_CREDENTIAL_BLOB_SIZE as usize;
            let contents =
                (!blob.is_null() && fits).then(|| std::slice::from_raw_parts(blob, size).to_vec());
            CredFree(found.cast());
            contents
        };
        let contents = contents.ok_or(io::ErrorKind::InvalidData)?;
        Ok((Some(contents), String::new()))
    }

    pub(super) fn write(user: &str, _: &str, contents: &[u8]) -> io::Result<()> {
        if contents.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (mut target, mut user) = (wide(&format!("gemini:{user}")), wide(user));
        let mut contents = contents.to_vec();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            CredentialBlobSize: contents.len() as u32,
            CredentialBlob: contents.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: user.as_mut_ptr(),
            ..Default::default()
        };
        // Everything it points to lives until after the call.
        if unsafe { CredWriteW(&credential, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// The CLI uses this program too, so the Keychain already lets it in without a question.
#[cfg(all(target_os = "macos", not(test)))]
mod keyring {
    use super::LIMIT;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::io::{self, Read, Write};
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    const PREFIX: &str = "go-keyring-base64:";
    const NOT_FOUND: i32 = 44;
    const TIME_LIMIT: Duration = Duration::from_secs(4);
    /// It reads lines no longer than this and would cut off the rest of the login.
    const LINE: usize = 4096;

    pub(super) fn offered() -> bool {
        true
    }

    fn security(args: &[&str], input: &str) -> io::Result<(Option<i32>, String)> {
        let mut child = Command::new("/usr/bin/security")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        // Dropping it ends the input.
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(input.as_bytes());
        }
        let output = child.stdout.take().map(|pipe| {
            thread::spawn(move || {
                let mut text = String::new();
                let read = pipe.take(LIMIT as u64).read_to_string(&mut text);
                read.map(|_| text)
            })
        });
        let started = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if started.elapsed() > TIME_LIMIT {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::ErrorKind::TimedOut.into());
            }
            thread::sleep(Duration::from_millis(5));
        };
        let text = output.and_then(|reader| reader.join().ok());
        Ok((status.code(), text.unwrap_or_else(|| Ok(String::new()))?))
    }

    pub(super) fn read(user: &str) -> io::Result<(Option<Vec<u8>>, String)> {
        let args = ["find-generic-password", "-s", "gemini", "-a", user, "-w"];
        let (code, text) = security(&args, "")?;
        let text = text.trim_end();
        let damaged = |_| io::Error::from(io::ErrorKind::InvalidData);
        let contents = match code {
            Some(NOT_FOUND) => return Ok((None, String::new())),
            Some(0) => {
                if let Some(coded) = text.strip_prefix(PREFIX) {
                    STANDARD.decode(coded).map_err(damaged)?
                } else if let Some(coded) = text.strip_prefix("go-keyring-encoded:") {
                    let digits = |pair: &[u8]| {
                        let pair = std::str::from_utf8(pair).ok()?;
                        u8::from_str_radix(pair, 16).ok()
                    };
                    let bytes: Option<_> = coded.as_bytes().chunks(2).map(digits).collect();
                    bytes.ok_or(io::ErrorKind::InvalidData)?
                } else {
                    text.as_bytes().to_vec()
                }
            }
            _ => return Err(io::ErrorKind::PermissionDenied.into()),
        };
        Ok((Some(contents), String::new()))
    }

    pub(super) fn write(user: &str, _: &str, contents: &[u8]) -> io::Result<()> {
        let coded = STANDARD.encode(contents);
        // As input and not as an argument, which other programs could see.
        let line = format!("add-generic-password -U -s gemini -a {user} -w {PREFIX}{coded}\n");
        if line.len() >= LINE {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        match security(&["-i"], &line)?.0 {
            Some(0) => Ok(()),
            _ => Err(io::ErrorKind::PermissionDenied.into()),
        }
    }
}

#[cfg(all(target_os = "linux", not(test)))]
mod keyring {
    use secret_service::{Collection, EncryptionType, Error, SecretService};
    use std::collections::HashMap;
    use std::io;
    use std::time::Duration;

    const TIME_LIMIT: Duration = Duration::from_secs(4);

    /// Without a session bus there is none to ask.
    pub(super) fn offered() -> bool {
        let bus = std::env::var_os("DBUS_SESSION_BUS_ADDRESS");
        let user = rustix::process::getuid().as_raw();
        bus.is_some_and(|address| !address.is_empty())
            || std::path::Path::new(&format!("/run/user/{user}/bus")).exists()
    }

    fn attributes(user: &str) -> HashMap<&str, &str> {
        HashMap::from([("service", "gemini"), ("username", user)])
    }

    /// Asks the collection that the CLI uses: the one of the login, or else the usual one. A locked
    /// one is an error and not a prompt.
    fn ask<T: Send>(
        work: impl AsyncFnOnce(&Collection<'_>) -> Result<T, Error> + Send,
    ) -> io::Result<T> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let asked = async {
            let service = SecretService::connect(EncryptionType::Dh).await?;
            let own = "/org/freedesktop/secrets/collection/login";
            let mut all = service.get_all_collections().await?.into_iter();
            let collection = match all.find(|one| one.collection_path.as_str() == own) {
                Some(collection) => collection,
                None => service.get_default_collection().await?,
            };
            if collection.is_locked().await? {
                return Err(Error::Locked);
            }
            work(&collection).await
        };
        let answer = runtime.block_on(async { tokio::time::timeout(TIME_LIMIT, asked).await });
        answer
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
            .map_err(|_| io::ErrorKind::Unsupported.into())
    }

    pub(super) fn read(user: &str) -> io::Result<(Option<Vec<u8>>, String)> {
        ask(async |collection| {
            let found = collection.search_items(attributes(user)).await?;
            let contents = match found.first() {
                Some(item) if item.is_locked().await? => return Err(Error::Locked),
                Some(item) => Some(item.get_secret().await?),
                None => None,
            };
            Ok((contents, collection.collection_path.to_string()))
        })
    }

    pub(super) fn write(user: &str, checked: &str, contents: &[u8]) -> io::Result<()> {
        let label = format!("Password for {user} on gemini");
        ask(async |collection| {
            if collection.collection_path.as_str() != checked {
                return Err(Error::NoResult);
            }
            let kind = "text/plain; charset=utf8";
            let item = collection.create_item(&label, attributes(user), contents, true, kind);
            item.await.map(|_| ())
        })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A login as the CLI writes it, with nothing real in it.
    pub(in crate::windows::agy_accounts) fn login(email: &str, renewal: &str) -> Vec<u8> {
        let login = serde_json::json!({
            "auth_method": "consumer",
            "id_token_email": email,
            "token": {"access_token": "generated", "refresh_token": renewal, "expiry": 1},
        });
        serde_json::to_vec_pretty(&login).unwrap()
    }

    /// A password store that only the test has.
    #[derive(Default)]
    pub(in crate::windows::agy_accounts) struct Fake {
        pub(in crate::windows::agy_accounts) contents: Mutex<Option<Vec<u8>>>,
        /// It says that it can't be opened, or keeps what it has.
        pub(in crate::windows::agy_accounts) closed: Mutex<bool>,
        pub(in crate::windows::agy_accounts) stuck: Mutex<bool>,
        pub(in crate::windows::agy_accounts) reads: Mutex<usize>,
    }

    impl Live for Fake {
        fn read(&self) -> io::Result<Held> {
            *self.reads.lock().unwrap() += 1;
            if *self.closed.lock().unwrap() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(Held {
                place: Place::Keyring("antigravity", String::new()),
                contents: self.contents.lock().unwrap().clone(),
            })
        }

        fn write(&self, _: &Place, contents: &[u8]) -> io::Result<()> {
            if !*self.stuck.lock().unwrap() {
                *self.contents.lock().unwrap() = Some(contents.to_vec());
            }
            Ok(())
        }
    }

    #[test]
    fn only_a_login_that_can_be_renewed_and_has_a_confirmed_address_counts() {
        let email = |login: Value| Some(Login::parse(login.to_string().as_bytes())?.email);
        let signed = |confirmed: bool| {
            let claims = serde_json::json!({
                "email": " First@Example.com ", "email_verified": confirmed,
            });
            format!("e30.{}.c2ln", URL_SAFE_NO_PAD.encode(claims.to_string()))
        };
        let token = serde_json::json!({"access_token": "a", "refresh_token": "r"});
        let named = |kind: &str| serde_json::json!({"token": token, "auth_method": kind, "id_token_email": "a@b.c"});
        assert_eq!(email(named("consumer")).as_deref(), Some("a@b.c"));
        assert_eq!(email(named("")).as_deref(), Some("a@b.c"));
        assert_eq!(email(named("enterprise")), None);
        let with = |confirmed| serde_json::json!({"token": token, "id_token": signed(confirmed)});
        assert_eq!(email(with(true)).as_deref(), Some("first@example.com"));
        assert_eq!(email(with(false)), None);
        // An older one has everything at the top.
        let flat = serde_json::json!({
            "access_token": "a", "refresh_token": "r", "id_token": signed(true),
        });
        assert!(email(flat).is_some());
        for missing in ["access_token", "refresh_token"] {
            let mut login = named("consumer");
            login["token"][missing] = "".into();
            assert_eq!(email(login), None);
        }
        for address in ["", "a", "a@", "@b", "a@b@c", "a b@c"] {
            let mut login = named("consumer");
            login["id_token_email"] = address.into();
            assert_eq!(email(login), None, "{address}");
        }
        assert!(Login::parse(b"no login").is_none());
        assert!(Login::parse(&vec![b' '; LIMIT + 1]).is_none());
    }

    #[test]
    fn the_file_moves_with_the_marker_of_the_cli_and_a_link_is_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let system = System {
            home: root.path().into(),
            file_only: true,
        };
        let before = system.read().unwrap();
        assert!(before.contents.is_none());
        let next = Login::parse(&login("a@example.com", "one")).unwrap();
        replace(&system, &before, &next).unwrap();
        let after = system.read().unwrap();
        // What the CLI has now is one line.
        assert!(!after.contents.as_ref().unwrap().contains(&b'\n'));
        assert_eq!(replace(&system, &before, &next), Err(Error::Changed));

        let folder = root.path().join(".gemini/antigravity-cli");
        fs::write(folder.join("antigravity-oauth-token-unified-session"), "").unwrap();
        assert_eq!(replace(&system, &after, &next), Err(Error::Changed));
        assert!(system.read().unwrap().contents.is_none());
        fs::create_dir(folder.join("antigravity-oauth-token-unified")).unwrap();
        assert!(system.read().is_err());
    }

    #[test]
    fn the_password_store_rests_for_an_hour_after_it_failed() {
        let root = tempfile::tempdir().unwrap();
        let system = System {
            home: root.path().into(),
            file_only: false,
        };
        assert!(!system.keyring_rests());
        let folder = root.path().join(".gemini/antigravity-cli/cache");
        fs::create_dir_all(&folder).unwrap();
        let marker = fs::File::create(folder.join("antigravity-keyring-unavailable")).unwrap();
        assert!(system.keyring_rests() && system.read().is_err());
        let earlier = std::time::SystemTime::now() - FILE_INSTEAD;
        marker.set_modified(earlier).unwrap();
        assert!(!system.keyring_rests());
    }
}
