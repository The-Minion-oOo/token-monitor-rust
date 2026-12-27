//! A folder that only the current Windows user can open. It goes when its owner drops it.

use super::windows_user::User;
use crate::dpapi;
use std::ffi::c_void;
use std::fs;
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, AddAccessAllowedAceEx, CONTAINER_INHERIT_ACE,
    GetLengthSid, InitializeAcl, InitializeSecurityDescriptor, OBJECT_INHERIT_ACE,
    SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SetSecurityDescriptorControl,
    SetSecurityDescriptorDacl,
};
use windows_sys::Win32::Storage::FileSystem::{CreateDirectoryW, FILE_ALL_ACCESS};

const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
const DIGITS: usize = 16;

pub(super) struct PrivateFolder(PathBuf);

impl PrivateFolder {
    /// `prefix` tells [`clean_up`] later which folders these were.
    pub(super) fn create(parent: &Path, prefix: &str) -> io::Result<Self> {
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
    pub(super) fn keep(self, prefix: &str) -> io::Result<PathBuf> {
        let name = self.0.file_name().and_then(|name| name.to_str());
        let number = name.map_or("", |name| &name[name.len().saturating_sub(DIGITS)..]);
        let kept = self.0.with_file_name(format!("{prefix}{number}"));
        // A virus scanner can hold a new file for a moment.
        let mut tries = 0;
        while let Err(error) = fs::rename(&self.0, &kept) {
            if tries == 5 {
                return Err(error);
            }
            tries += 1;
            thread::sleep(Duration::from_millis(50));
        }
        std::mem::forget(self);
        Ok(kept)
    }

    /// Like dropping it, but says whether something stayed.
    pub(super) fn remove(self) -> io::Result<()> {
        remove(&self.0)
    }
}

impl Drop for PrivateFolder {
    fn drop(&mut self) {
        let _ = remove(&self.0);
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
    let folder = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Place::Gone,
        // A link to a folder isn't a folder here.
        found => found.is_ok_and(|found| found.is_dir()),
    };
    let inside = || {
        let resolved = path.canonicalize().ok()?;
        Some(resolved.parent()? == parent.canonicalize().ok()?)
    };
    if folder && is_named(path, prefix) && inside() == Some(true) {
        Place::Ours
    } else {
        Place::Foreign
    }
}

/// Removes the folders that stayed because the app ended before it could. Only for a time
/// when none is in use.
pub(super) fn clean_up(parent: &Path, prefix: &str) {
    for folder in fs::read_dir(parent).into_iter().flatten().flatten() {
        // A link to a folder isn't a folder here.
        if is_named(&folder.path(), prefix) && folder.file_type().is_ok_and(|kind| kind.is_dir()) {
            let _ = remove(&folder.path());
        }
    }
}

pub(super) fn remove(path: &Path) -> io::Result<()> {
    // A virus scanner can hold a new file for a moment.
    let mut tries = 0;
    loop {
        match fs::remove_dir_all(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(_) if tries < 5 => tries += 1,
            result => return result,
        }
        thread::sleep(Duration::from_millis(50));
    }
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
