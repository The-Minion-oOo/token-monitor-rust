//! A folder that only the current user can open. It goes when its owner drops it.

use crate::keyring;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const DIGITS: usize = 16;
const ACCOUNT_MARKER: &str = ".token-monitor-account";
const ACCOUNT_MARK: &[u8] = b"token-monitor-codex-account-v1";

pub(super) struct PrivateFolder(PathBuf);

impl PrivateFolder {
    /// `prefix` tells [`clean_up`] later which folders these were.
    pub(super) fn create(parent: &Path, prefix: &str) -> io::Result<Self> {
        let _parent = hold(parent)?;
        let mut number = [0; 8];
        keyring::random(&mut number)?;
        let number = u64::from_le_bytes(number);
        let path = parent.join(format!("{prefix}{number:0DIGITS$x}"));
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }

    /// Keeps it for good, under a name that [`clean_up`] doesn't look for.
    pub(super) fn keep(mut self, prefix: &str) -> Result<PathBuf, Self> {
        let rename = || -> io::Result<PathBuf> {
            directory(&self.0)?;
            let name = self.0.file_name().and_then(|name| name.to_str());
            let number = name.map_or("", |name| &name[name.len().saturating_sub(DIGITS)..]);
            let kept = self.0.with_file_name(format!("{prefix}{number}"));
            if kept.symlink_metadata().is_ok() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            fs::rename(&self.0, &kept)?;
            Ok(kept)
        };
        match rename() {
            Ok(kept) => {
                self.0.clear();
                Ok(kept)
            }
            Err(_) => Err(self),
        }
    }

    /// Like dropping it, but says whether something stayed.
    pub(super) fn remove(self) -> io::Result<()> {
        remove(&self.0)
    }
}

impl Drop for PrivateFolder {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = if marked(&self.0) {
                remove_owned(&self.0)
            } else {
                remove(&self.0)
            };
        }
    }
}

/// What is at a path that should be a kept folder.
#[derive(Debug, PartialEq)]
pub(super) enum Place {
    Ours,
    Gone,
    /// A link, or a folder from somewhere else.
    Foreign,
}

/// Whether [`PrivateFolder::keep`] could have given the folder this name.
pub(super) fn is_named(path: &Path, prefix: &str) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    let number = name.and_then(|name| name.strip_prefix(prefix));
    number.is_some_and(|number| {
        number.len() == DIGITS && number.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

/// Looks whether `path` is a folder that was made in `parent` and kept with `prefix`.
pub(super) fn place(parent: &Path, prefix: &str, path: &Path) -> Place {
    if !is_named(path, prefix) {
        return Place::Foreign;
    }
    let Some(direct) = path.parent() else {
        return Place::Foreign;
    };
    let check = || -> io::Result<Place> {
        if direct.canonicalize()? != parent.canonicalize()? {
            return Ok(Place::Foreign);
        }
        directory(path)?;
        Ok(Place::Ours)
    };
    match check() {
        Ok(place) => place,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Place::Gone,
        Err(_) => Place::Foreign,
    }
}

/// An ordinary folder of this user or the system, and no link to one. The folder it is in must be
/// one too, or a link there would lead somewhere else.
fn directory(path: &Path) -> io::Result<()> {
    let ours = |path: &Path| {
        let found = fs::symlink_metadata(path)?;
        let own = [0, rustix::process::geteuid().as_raw()].contains(&found.uid());
        io::Result::Ok(found.is_dir() && own)
    };
    if ours(path)?
        && path
            .parent()
            .is_none_or(|parent| ours(parent).is_ok_and(|ours| ours))
    {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

/// Opens the directory, which has to be an ordinary one.
pub(super) fn hold(path: &Path) -> io::Result<Vec<File>> {
    if !path.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    directory(path)?;
    Ok(vec![File::open(path)?])
}

pub(super) fn mark_owned(path: &Path) -> io::Result<()> {
    directory(path)?;
    write_marker(path)
}

fn write_marker(path: &Path) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path.join(ACCOUNT_MARKER))?
        .write_all(ACCOUNT_MARK)
}

pub(super) fn marked(path: &Path) -> bool {
    let read = || -> io::Result<bool> {
        let marker = crate::platform::open_ordinary(&path.join(ACCOUNT_MARKER))?;
        let mut content = Vec::new();
        marker
            .take((ACCOUNT_MARK.len() + 1) as u64)
            .read_to_end(&mut content)?;
        Ok(content == ACCOUNT_MARK)
    };
    read().unwrap_or(false)
}

/// A managed home must have ordinary entries before Codex can change its sign-in.
pub(super) fn verify_account_files(home: &Path) -> io::Result<()> {
    let mut folders = vec![home.to_owned()];
    while let Some(folder) = folders.pop() {
        directory(&folder)?;
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            let found = fs::symlink_metadata(&path)?;
            if found.is_symlink() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            if found.is_dir() {
                folders.push(path);
            }
        }
    }
    for name in ["auth.json", "config.toml"] {
        let found = match fs::symlink_metadata(home.join(name)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            result => result?,
        };
        if !found.is_file() || found.nlink() != 1 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(())
}

/// Removes the folders that stayed because the app ended before it could. Only for a time
/// when none is in use.
pub(super) fn clean_up(parent: &Path, prefix: &str) {
    clean_matching(parent, prefix, remove);
}

pub(super) fn clean_up_owned(parent: &Path, prefix: &str) {
    clean_matching(parent, prefix, remove_owned);
}

fn clean_matching(parent: &Path, prefix: &str, remove: impl Fn(&Path) -> io::Result<()>) {
    for folder in fs::read_dir(parent).into_iter().flatten().flatten() {
        let path = folder.path();
        if is_named(&path, prefix) {
            let _ = remove(&path);
        }
    }
}

pub(super) fn remove(path: &Path) -> io::Result<()> {
    match directory(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => {
            result?;
            // This follows no links.
            fs::remove_dir_all(path)
        }
    }
}

pub(super) fn remove_owned(path: &Path) -> io::Result<()> {
    match directory(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    }
    if !marked(path) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // The marker goes last, so that a folder which can't be emptied is still known as ours.
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_name() == ACCOUNT_MARKER {
            continue;
        }
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    fs::remove_file(path.join(ACCOUNT_MARKER))?;
    fs::remove_dir(path)
}
