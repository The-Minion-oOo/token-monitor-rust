//! Encrypts what the user saves with a key that only the keyring of the system has: the Keychain
//! on macOS and the Secret Service on Linux. Without a keyring nothing can be encrypted.

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::digest::{SHA256, digest};
use std::io;
use std::sync::{Mutex, PoisonError};
use zeroize::Zeroizing;

const VERSION: u8 = 1;
/// The version, the start of the key's hash and the nonce.
const HEAD: usize = 1 + 8 + 12;
/// What the keyring lists the key as.
const NAME: &str = "Token Monitor Rust";
const PURPOSE: &str = "credential-key";

type Key = Zeroizing<Vec<u8>>;

static KEYS: Mutex<Keys> = Mutex::new(Keys {
    read: Vec::new(),
    refused: false,
});

pub fn protect(bytes: &[u8], scope: Option<&[u8]>) -> io::Result<Vec<u8>> {
    encrypt(&keys(true)?[0], bytes, scope)
}

pub fn unprotect(bytes: &[u8], scope: Option<&[u8]>) -> io::Result<Vec<u8>> {
    decrypt(&keys(false)?, bytes, scope)
}

/// Lets the keyring ask the user again after a refusal.
pub fn ask_again() {
    KEYS.lock().unwrap_or_else(PoisonError::into_inner).refused = false;
}

/// Whether nobody can open this again. After any other error it may open later.
pub fn is_damage(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::InvalidData
}

pub fn random(bytes: &mut [u8]) -> io::Result<()> {
    aws_lc_rs::rand::fill(bytes).map_err(|_| io::Error::other("no random bytes"))
}

fn keys(create: bool) -> io::Result<Vec<Key>> {
    let mut keys = KEYS.lock().unwrap_or_else(PoisonError::into_inner);
    keys.get(create, system::ASKS, system::read, system::add)
}

#[derive(Default)]
struct Keys {
    /// What the keyring had, the oldest first. It can ask the user each time it is read.
    read: Vec<Key>,
    /// The user said no. Only `ask_again` lets the keyring ask once more.
    refused: bool,
}

impl Keys {
    /// The keys of the keyring. `asks` says whether reading them can open a prompt. `read` gives
    /// each key with its age, and `add` never replaces one.
    fn get(
        &mut self,
        create: bool,
        asks: bool,
        read: impl Fn() -> io::Result<Vec<(u64, Key)>>,
        add: impl Fn(&[u8]) -> io::Result<()>,
    ) -> io::Result<Vec<Key>> {
        if self.refused {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if self.read.is_empty() {
            let found = (|| {
                let mut found = read()?;
                if found.is_empty() && create {
                    let mut key = Zeroizing::new(vec![0; 32]);
                    random(&mut key)?;
                    add(&key)?;
                    // Another copy of the app can have added one at the same moment. Both take
                    // the same one from here on.
                    found = read()?;
                    if found.is_empty() {
                        return Err(io::ErrorKind::Unsupported.into());
                    }
                }
                // The key itself decides between two of the same second.
                found.sort_by(|a, b| (a.0, &a.1[..]).cmp(&(b.0, &b.1[..])));
                Ok(found)
            })();
            let denied = |error: &io::Error| error.kind() == io::ErrorKind::PermissionDenied;
            self.refused = asks && found.as_ref().is_err_and(denied);
            self.read = found?.into_iter().map(|(_, key)| key).collect();
        }
        if self.read.is_empty() {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(self.read.clone())
    }
}

fn cipher(key: &[u8]) -> io::Result<LessSafeKey> {
    let key = UnboundKey::new(&AES_256_GCM, key).map_err(|_| io::ErrorKind::Unsupported)?;
    Ok(LessSafeKey::new(key))
}

fn encrypt(key: &[u8], bytes: &[u8], scope: Option<&[u8]>) -> io::Result<Vec<u8>> {
    let mut nonce = [0; 12];
    random(&mut nonce)?;
    let mut text = Zeroizing::new(Vec::with_capacity(bytes.len() + AES_256_GCM.tag_len()));
    text.extend(bytes);
    let scope = Aad::from(scope.unwrap_or_default());
    cipher(key)?
        .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), scope, &mut *text)
        .map_err(|_| io::Error::other("encryption failed"))?;
    let hash = digest(&SHA256, key);
    Ok([&[VERSION], &hash.as_ref()[..8], &nonce, &text].concat())
}

fn decrypt(keys: &[Key], bytes: &[u8], scope: Option<&[u8]>) -> io::Result<Vec<u8>> {
    let damaged = || io::Error::from(io::ErrorKind::InvalidData);
    let (head, text) = bytes.split_at_checked(HEAD).ok_or_else(damaged)?;
    if head[0] != VERSION {
        return Err(damaged());
    }
    let mut keys = keys.iter();
    let key = keys.find(|key| head[1..9] == digest(&SHA256, key).as_ref()[..8]);
    // Without one, it was saved with the key of another keyring.
    let key = key.ok_or(io::ErrorKind::NotFound)?;
    let nonce = Nonce::try_assume_unique_for_key(&head[9..]).map_err(|_| damaged())?;
    let mut text = Zeroizing::new(text.to_vec());
    let scope = Aad::from(scope.unwrap_or_default());
    let plain = cipher(key)?.open_in_place(nonce, scope, &mut text);
    Ok(plain.map_err(|_| damaged())?.to_vec())
}

/// Tests never ask the keyring of the person who runs them.
#[cfg(test)]
mod system {
    use super::Key;
    use std::io;

    pub(super) const ASKS: bool = false;

    pub(super) fn read() -> io::Result<Vec<(u64, Key)>> {
        Ok(vec![(0, Key::new(vec![7; 32]))])
    }

    pub(super) fn add(_: &[u8]) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(all(target_os = "macos", not(test)))]
mod system {
    use super::{Key, NAME, PURPOSE};
    use security_framework::base::Error;
    use security_framework::os::macos::keychain::SecKeychain;
    use security_framework::passwords::get_generic_password;
    use std::io;

    /// It asks when the app was updated, because the app isn't signed with a developer ID.
    pub(super) const ASKS: bool = true;
    const NOT_FOUND: i32 = -25300;
    const DUPLICATE: i32 = -25299;
    /// The user said no, or nobody is there to ask.
    const REFUSED: [i32; 3] = [-128, -25293, -25308];

    fn failed(error: Error) -> io::Error {
        if REFUSED.contains(&error.code()) {
            io::ErrorKind::PermissionDenied.into()
        } else {
            io::ErrorKind::Unsupported.into()
        }
    }

    /// The Keychain keeps one item of a name.
    pub(super) fn read() -> io::Result<Vec<(u64, Key)>> {
        match get_generic_password(NAME, PURPOSE) {
            Ok(key) => Ok(vec![(0, Key::new(key))]),
            Err(error) if error.code() == NOT_FOUND => Ok(Vec::new()),
            Err(error) => Err(failed(error)),
        }
    }

    pub(super) fn add(key: &[u8]) -> io::Result<()> {
        let keychain = SecKeychain::default().map_err(failed)?;
        match keychain.add_generic_password(NAME, PURPOSE, key) {
            Err(error) if error.code() != DUPLICATE => Err(failed(error)),
            _ => Ok(()),
        }
    }
}

#[cfg(all(target_os = "linux", not(test)))]
mod system {
    use super::{Key, NAME, PURPOSE};
    use secret_service::{Collection, EncryptionType, Error, SecretService};
    use std::collections::HashMap;
    use std::io;
    use std::time::Duration;

    /// A locked keyring is an error here, not a prompt.
    pub(super) const ASKS: bool = false;
    const TIMEOUT: Duration = Duration::from_secs(5);

    fn attributes() -> HashMap<&'static str, &'static str> {
        HashMap::from([("application", "token-monitor-rust"), ("purpose", PURPOSE)])
    }

    /// Runs on a thread of its own, because the caller can be inside another runtime.
    fn ask<T: Send>(
        work: impl AsyncFnOnce(&Collection<'_>) -> Result<T, Error> + Send,
    ) -> io::Result<T> {
        let unavailable = || io::Error::from(io::ErrorKind::Unsupported);
        let answer = std::thread::scope(|scope| {
            let thread = scope.spawn(|| {
                let asked = async {
                    let keyring = SecretService::connect(EncryptionType::Dh).await?;
                    let collection = keyring.get_default_collection().await?;
                    if collection.is_locked().await? {
                        return Err(Error::Locked);
                    }
                    work(&collection).await
                };
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .ok()?;
                runtime
                    .block_on(async { tokio::time::timeout(TIMEOUT, asked).await })
                    .ok()
            });
            thread.join().ok().flatten()
        });
        answer
            .ok_or_else(unavailable)?
            .map_err(|error| match error {
                Error::Locked => io::ErrorKind::PermissionDenied.into(),
                _ => unavailable(),
            })
    }

    pub(super) fn read() -> io::Result<Vec<(u64, Key)>> {
        ask(async |keyring| {
            let mut keys = Vec::new();
            for item in keyring.search_items(attributes()).await? {
                if item.is_locked().await? {
                    return Err(Error::Locked);
                }
                let created = item.get_created().await.unwrap_or_default();
                keys.push((created, Key::new(item.get_secret().await?)));
            }
            Ok(keys)
        })
    }

    pub(super) fn add(key: &[u8]) -> io::Result<()> {
        ask(async |keyring| {
            let kind = "application/octet-stream";
            let item = keyring.create_item(NAME, attributes(), key, false, kind);
            item.await.map(|_| ())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[test]
    fn a_secret_opens_only_with_its_key_and_scope() {
        let sealed = protect(b"generated secret", Some(b"check")).unwrap();
        assert!(!sealed.windows(9).any(|part| part == b"generated"));
        assert_eq!(
            unprotect(&sealed, Some(b"check")).unwrap(),
            b"generated secret"
        );
        assert_ne!(
            sealed,
            protect(b"generated secret", Some(b"check")).unwrap()
        );

        let mut changed = sealed.clone();
        *changed.last_mut().unwrap() ^= 1;
        for (bytes, scope) in [
            (&changed[..], "check"),
            (&sealed, "other"),
            (b"short", "check"),
        ] {
            let error = unprotect(bytes, Some(scope.as_bytes())).unwrap_err();
            assert!(is_damage(&error));
        }
        // The keyring of another user may still have the right one.
        let key = |byte| Key::new(vec![byte; 32]);
        let error = decrypt(&[key(8)], &sealed, Some(b"check")).unwrap_err();
        assert!(!is_damage(&error));
        assert!(decrypt(&[key(8), key(7)], &sealed, Some(b"check")).is_ok());
    }

    #[test]
    fn two_copies_that_make_a_key_at_once_take_the_same_one() {
        let stored = RefCell::new(Vec::<(u64, Key)>::new());
        let read = || Ok(stored.borrow().clone());
        // The other copy adds its key first, in the same second or in an earlier one.
        for (other, age) in [(255, 9), (255, 10), (0, 10)] {
            stored.borrow_mut().clear();
            let add = |key: &[u8]| {
                let other = Key::new(vec![other; 32]);
                stored.borrow_mut().push((10, Key::new(key.to_vec())));
                stored.borrow_mut().push((age, other));
                Ok(())
            };
            let first = Keys::default().get(true, true, read, add).unwrap();
            assert_eq!(first.len(), 2);
            assert_eq!(first[0][..] == [other; 32], (other, age) != (255, 10));
            // A later start, and the keyring giving them in another order, change nothing.
            stored.borrow_mut().reverse();
            let none = |_: &[u8]| panic!("There is a key already");
            assert_eq!(Keys::default().get(true, true, read, none).unwrap(), first);
        }
    }

    #[test]
    fn a_refused_prompt_comes_back_only_when_the_user_asks() {
        let asked = Cell::new(0);
        let answer = Cell::new(io::ErrorKind::PermissionDenied);
        let read = || {
            asked.set(asked.get() + 1);
            Err(answer.get().into())
        };
        let add = |_: &[u8]| panic!("A key that can't be read isn't replaced");
        let mut keys = Keys::default();
        for create in [false, true, false] {
            let error = keys.get(create, true, read, add).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        }
        assert_eq!(asked.get(), 1);
        keys.refused = false;
        assert!(keys.get(false, true, read, add).is_err());
        assert_eq!(asked.get(), 2);
        // A keyring that never asks is read again, and so is one that wasn't there.
        keys.refused = false;
        for (kind, asks) in [
            (io::ErrorKind::PermissionDenied, false),
            (io::ErrorKind::Unsupported, true),
        ] {
            answer.set(kind);
            asked.set(0);
            for _ in 0..2 {
                assert!(keys.get(false, asks, read, add).is_err());
            }
            assert_eq!(asked.get(), 2);
        }
    }
}
