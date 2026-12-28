//! A folder that only the current Windows user can open. It goes when its owner drops it.

use super::windows_user::User;
use crate::dpapi;
use std::ffi::c_void;
use std::fs;
use std::io::{self, Read, Write};
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, AddAccessAllowedAceEx, CONTAINER_INHERIT_ACE,
    GetLengthSid, InitializeAcl, InitializeSecurityDescriptor, OBJECT_INHERIT_ACE,
    SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SetSecurityDescriptorControl,
    SetSecurityDescriptorDacl,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, DELETE, FILE_ALL_ACCESS,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FileDispositionInfo, GetFileInformationByHandle, SetFileInformationByHandle,
};

const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
const DIGITS: usize = 16;
const ACCOUNT_MARKER: &str = ".token-monitor-account";
const ACCOUNT_MARK: &[u8] = b"token-monitor-codex-account-v1";

pub(super) struct PrivateFolder(PathBuf);

impl PrivateFolder {
    /// `prefix` tells [`clean_up`] later which folders these were.
    pub(super) fn create(parent: &Path, prefix: &str) -> io::Result<Self> {
        let _parent = hold(parent)?;
        let mut number = [0; 8];
        dpapi::random(&mut number)?;
        let number = u64::from_le_bytes(number);
        let path = parent.join(format!("{prefix}{number:0DIGITS$x}"));
        create_for_user(&path)?;
        Ok(Self(path))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }

    /// Keeps it for good, under a name that [`clean_up`] doesn't look for.
    pub(super) fn keep(mut self, prefix: &str) -> Result<PathBuf, Self> {
        let rename = || -> io::Result<PathBuf> {
            let parent = self.0.parent().ok_or(io::ErrorKind::InvalidInput)?;
            let _parent = hold(parent)?;
            directory(&fs::symlink_metadata(&self.0)?)?;
            let name = self.0.file_name().and_then(|name| name.to_str());
            let number = name.map_or("", |name| &name[name.len().saturating_sub(DIGITS)..]);
            let kept = self.0.with_file_name(format!("{prefix}{number}"));
            retry(|| fs::rename(&self.0, &kept))?;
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
        let _root = hold(parent)?;
        let _direct = hold(direct)?;
        if direct.canonicalize()? != parent.canonicalize()? {
            return Ok(Place::Foreign);
        }
        let _folder = hold(path)?;
        Ok(Place::Ours)
    };
    match check() {
        Ok(place) => place,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Place::Gone,
        Err(_) => Place::Foreign,
    }
}

fn directory(metadata: &fs::Metadata) -> io::Result<()> {
    if metadata.is_dir() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

/// Opens each directory without following links. The handles deny renames while in use.
pub(super) fn hold(path: &Path) -> io::Result<Vec<fs::File>> {
    if !path.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let ancestors: Vec<_> = path.ancestors().collect();
    ancestors
        .into_iter()
        .rev()
        .map(|part| {
            let handle = fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(part)?;
            directory(&handle.metadata()?)?;
            Ok(handle)
        })
        .collect()
}

pub(super) fn mark_owned(path: &Path) -> io::Result<()> {
    let _folder = hold(path)?;
    write_marker(path)
}

fn write_marker(path: &Path) -> io::Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path.join(ACCOUNT_MARKER))?
        .write_all(ACCOUNT_MARK)
}

pub(super) fn marked(path: &Path) -> bool {
    let read = || -> io::Result<bool> {
        let marker = fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path.join(ACCOUNT_MARKER))?;
        let metadata = marker.metadata()?;
        if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(false);
        }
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
        let _folder = hold(&folder)?;
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            if metadata.is_dir() {
                folders.push(path);
            }
        }
    }
    for name in ["auth.json", "config.toml"] {
        let file = fs::OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(home.join(name));
        let file = match file {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            result => result?,
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // The file handle and output buffer are valid for this call.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if !file.metadata()?.is_file()
            || info.nNumberOfLinks != 1
            || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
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
    let Ok(_parent) = hold(parent) else {
        return;
    };
    for folder in fs::read_dir(parent).into_iter().flatten().flatten() {
        let path = folder.path();
        if is_named(&path, prefix) {
            let _ = remove(&path);
        }
    }
}

fn retry(mut attempt: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    // A virus scanner can hold a new file for a moment.
    for _ in 0..5 {
        match attempt() {
            Err(error)
                if !matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
                ) => {}
            result => return result,
        }
        thread::sleep(Duration::from_millis(50));
    }
    attempt()
}

pub(super) fn remove(path: &Path) -> io::Result<()> {
    remove_folder(path, |path| fs::remove_dir_all(path))
}

fn remove_folder(path: &Path, delete: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    retry(|| {
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let _parent = match hold(parent) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            result => result?,
        };
        match fs::symlink_metadata(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            result => directory(&result?)?,
        }
        delete(path)
    })
}

pub(super) fn remove_owned(path: &Path) -> io::Result<()> {
    remove_folder(path, |path| {
        // The open directory cannot be replaced during the ownership check or deletion.
        let folder = fs::OpenOptions::new()
            .access_mode(FILE_GENERIC_READ | DELETE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        directory(&folder.metadata()?)?;
        if !marked(path) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if entry.file_name().eq_ignore_ascii_case(ACCOUNT_MARKER) {
                continue;
            }
            let child = entry.path();
            let deleted = if entry.file_type()?.is_dir() {
                fs::remove_dir_all(child)
            } else {
                fs::remove_file(child)
            };
            if let Err(error) = deleted
                && error.kind() != io::ErrorKind::NotFound
            {
                return Err(error);
            }
        }
        fs::remove_file(path.join(ACCOUNT_MARKER))?;
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // The open handle and the disposition buffer remain valid throughout the call.
        let deleted = unsafe {
            SetFileInformationByHandle(
                folder.as_raw_handle(),
                FileDispositionInfo,
                (&raw const disposition).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        };
        if deleted == 0 {
            let error = io::Error::last_os_error();
            let _ = write_marker(path);
            return Err(error);
        }
        Ok(())
    })
}

/// Everything made inside later gets the same single entry, and nothing from `path`'s parent.
fn create_for_user(path: &Path) -> io::Result<()> {
    let user = User::current()?;
    let sid = unsafe { GetLengthSid(user.sid()) } as usize;
    let size = size_of::<ACL>() + size_of::<ACCESS_ALLOWED_ACE>() + sid;
    let mut acl = vec![0_u32; size.div_ceil(size_of::<u32>())];
    let size = (acl.len() * size_of::<u32>()) as u32;
    let acl = acl.as_mut_ptr().cast::<ACL>();
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let descriptor = (&raw mut descriptor).cast::<c_void>();
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // The list, the descriptor and the user outlive every call here.
    let created = unsafe {
        InitializeAcl(acl, size, ACL_REVISION) != 0
            && AddAccessAllowedAceEx(
                acl,
                ACL_REVISION,
                OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE,
                FILE_ALL_ACCESS,
                user.sid(),
            ) != 0
            && InitializeSecurityDescriptor(descriptor, SECURITY_DESCRIPTOR_REVISION) != 0
            && SetSecurityDescriptorDacl(descriptor, 1, acl, 0) != 0
            && SetSecurityDescriptorControl(descriptor, SE_DACL_PROTECTED, SE_DACL_PROTECTED) != 0
            && CreateDirectoryW(name.as_ptr(), &attributes) != 0
    };
    if created {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetFileSecurityW,
        GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
    };

    /// Whether the access list of `path` has one entry, which is full access for this user,
    /// and whether it takes entries from the folder above.
    fn access(path: &Path) -> (bool, bool) {
        let user = User::current().unwrap();
        let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut buffer = vec![0_usize; 1024];
        let bytes = (buffer.len() * size_of::<usize>()) as u32;
        let descriptor = buffer.as_mut_ptr().cast::<c_void>();
        unsafe {
            let mut needed = 0;
            let kind = DACL_SECURITY_INFORMATION;
            let name = name.as_ptr();
            assert!(GetFileSecurityW(name, kind, descriptor, bytes, &mut needed) != 0);
            let (mut present, mut defaulted, mut acl) = (0, 0, null_mut::<ACL>());
            let list =
                GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted);
            assert!(list != 0 && present != 0 && !acl.is_null());
            let (mut control, mut revision) = (0, 0);
            assert!(GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) != 0);
            let mut entry = null_mut();
            assert!(GetAce(acl, 0, &mut entry) != 0);
            let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
            let sid = (&raw mut (*entry).SidStart).cast::<c_void>();
            let only = (*acl).AceCount == 1
                && (*entry).Header.AceType == 0
                && (*entry).Mask == FILE_ALL_ACCESS
                && EqualSid(sid, user.sid()) != 0;
            (only, control & SE_DACL_PROTECTED == 0)
        }
    }

    #[test]
    fn review_a_a_held_file_does_not_lose_the_marker_needed_for_cleanup() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("pending-0123456789abcdef");
        fs::create_dir(&home).unwrap();
        mark_owned(&home).unwrap();
        let file = home.join("retained.txt");
        fs::write(&file, "fixture").unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(file)
            .unwrap();

        clean_up_owned(root.path(), "pending-");
        assert!(marked(&home));
        drop(held);
        clean_up_owned(root.path(), "pending-");
        assert!(!home.exists());
    }

    #[test]
    fn only_this_user_can_open_the_folder_and_what_is_made_inside() {
        let root = tempfile::tempdir().unwrap();
        let folder = PrivateFolder::create(root.path(), "private-").unwrap();
        assert_eq!(access(folder.path()), (true, false));
        let inside = folder.path().join("a/b");
        fs::create_dir_all(&inside).unwrap();
        fs::write(inside.join("file"), "fixture").unwrap();
        for path in [inside.clone(), inside.join("file")] {
            assert!(access(&path).0, "{}", path.display());
        }
        // A copy takes the access of its new folder.
        fs::write(root.path().join("shared"), "fixture").unwrap();
        fs::copy(root.path().join("shared"), inside.join("copy")).unwrap();
        assert!(access(&inside.join("copy")).0);
        let path = folder.path().to_owned();
        folder.remove().unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn a_folder_goes_with_its_owner_and_a_forgotten_one_with_the_next_start() {
        let root = tempfile::tempdir().unwrap();
        let folder = PrivateFolder::create(root.path(), "private-").unwrap();
        fs::write(folder.path().join("file"), "fixture").unwrap();
        drop(folder);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);

        let folder = PrivateFolder::create(root.path(), "private-").unwrap();
        fs::write(folder.path().join("file"), "fixture").unwrap();
        std::mem::forget(folder);
        let others = [
            "private-",
            "private-0123456789abcde",
            "private-0123456789abcdeg",
            "other-0123456789abcdef",
        ];
        for name in others {
            fs::create_dir(root.path().join(name)).unwrap();
        }
        fs::write(root.path().join("private-0123456789abcdef"), "a file").unwrap();
        clean_up(root.path(), "private-");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), others.len() + 1);
        for name in others {
            assert!(root.path().join(name).is_dir());
        }
    }
}
