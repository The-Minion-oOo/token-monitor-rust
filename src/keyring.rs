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

/// The key once it was read. The keyring can ask the user each time.
static KEY: Mutex<Option<Key>> = Mutex::new(None);

pub fn protect(bytes: &[u8], scope: Option<&[u8]>) -> io::Result<Vec<u8>> {
    encrypt(&key(true)?, bytes, scope)
}

pub fn unprotect(bytes: &[u8], scope: Option<&[u8]>) -> io::Result<Vec<u8>> {
    decrypt(&key(false)?, bytes, scope)
}

/// Whether nobody can open this again. After any other error it may open later.
pub fn is_damage(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::InvalidData
}

pub fn random(bytes: &mut [u8]) -> io::Result<()> {
    aws_lc_rs::rand::fill(bytes).map_err(|_| io::Error::other("no random bytes"))
}

fn key(create: bool) -> io::Result<Key> {
    let mut known = KEY.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(key) = &*known {
        return Ok(key.clone());
    }
    let key = match system::read()? {
        Some(key) => key,
        None if create => {
            let mut key = Zeroizing::new(vec![0; 32]);
            random(&mut key)?;
            system::write(&key)?;
            // Another copy of the app can have saved one at the same time.
            system::read()?.ok_or(io::ErrorKind::Unsupported)?
        }
        None => return Err(io::ErrorKind::NotFound.into()),
    };
    Ok(known.insert(key).clone())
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

fn decrypt(key: &[u8], bytes: &[u8], scope: Option<&[u8]>) -> io::Result<Vec<u8>> {
    let damaged = || io::Error::from(io::ErrorKind::InvalidData);
    let (head, text) = bytes.split_at_checked(HEAD).ok_or_else(damaged)?;
    if head[0] != VERSION {
        return Err(damaged());
    }
    if head[1..9] != digest(&SHA256, key).as_ref()[..8] {
        // It was saved with the key of another keyring.
        return Err(io::ErrorKind::PermissionDenied.into());
    }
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

    pub(super) fn read() -> io::Result<Option<Key>> {
        Ok(Some(Key::new(vec![7; 32])))
    }

    pub(super) fn write(_: &[u8]) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(all(target_os = "macos", not(test)))]
mod system {
    use super::{Key, NAME, PURPOSE};
    use security_framework::base::Error;
    use security_framework::passwords::{get_generic_password, set_generic_password};
    use std::io;

    const NOT_FOUND: i32 = -25300;
    /// The user said no, or nobody is there to ask.
    const REFUSED: [i32; 3] = [-128, -25293, -25308];

    fn failed(error: Error) -> io::Error {
        if REFUSED.contains(&error.code()) {
            io::ErrorKind::PermissionDenied.into()
        } else {
            io::ErrorKind::Unsupported.into()
        }
    }

    pub(super) fn read() -> io::Result<Option<Key>> {
        match get_generic_password(NAME, PURPOSE) {
            Ok(key) => Ok(Some(Key::new(key))),
            Err(error) if error.code() == NOT_FOUND => Ok(None),
            Err(error) => Err(failed(error)),
        }
    }

    pub(super) fn write(key: &[u8]) -> io::Result<()> {
        set_generic_password(NAME, PURPOSE, key).map_err(failed)
    }
}

#[cfg(all(target_os = "linux", not(test)))]
mod system {
    use super::{Key, NAME, PURPOSE};
    use secret_service::{Collection, EncryptionType, Error, SecretService};
    use std::collections::HashMap;
    use std::io;
    use std::time::Duration;

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn attributes() -> HashMap<&'static str, &'static str> {
        HashMap::from([("application", "token-monitor-rust"), ("purpose", PURPOSE)])
    }

    /// Runs on a thread of its own, because the caller can be inside another runtime.
    fn ask<T: Send>(
        work: impl AsyncFnOnce(&Collection<'_>) -> Result<Option<T>, Error> + Send,
    ) -> io::Result<Option<T>> {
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

    pub(super) fn read() -> io::Result<Option<Key>> {
        ask(async |keyring| {
            let items = keyring.search_items(attributes()).await?;
            let Some(item) = items.first() else {
                return Ok(None);
            };
            if item.is_locked().await? {
                return Err(Error::Locked);
            }
            Ok(Some(Key::new(item.get_secret().await?)))
        })
    }

    pub(super) fn write(key: &[u8]) -> io::Result<()> {
        ask(async |keyring| {
            let kind = "application/octet-stream";
            let item = keyring.create_item(NAME, attributes(), key, true, kind);
            item.await.map(|_| Some(()))
        })
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let error = decrypt(&[8; 32], &sealed, Some(b"check")).unwrap_err();
        assert!(!is_damage(&error));
    }
}
