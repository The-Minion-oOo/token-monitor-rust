use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub(super) fn local(path: &Path) -> io::Result<PathBuf> {
    if !valid_local_path(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose an absolute local path.",
        ));
    }
    let resolved = path.canonicalize()?;
    if !valid_local_path(&resolved) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose an absolute local path.",
        ));
    }
    Ok(resolved)
}

fn valid_local_path(path: &Path) -> bool {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        matches!(path.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
            && !path.components().any(|part| {
                matches!(part, Component::Normal(name) if name.as_encoded_bytes().contains(&b':'))
            })
    }
    #[cfg(not(windows))]
    true
}

#[cfg(windows)]
pub(crate) fn read_local_file(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    if !valid_local_path(path) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    read(path, limit)
}

pub(super) fn read(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let file = match open_regular(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut buffer = Vec::new();
    file.take(limit + 1).read_to_end(&mut buffer)?;
    if buffer.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The Token Monitor file is too large.",
        ));
    }
    Ok(Some(buffer))
}

fn open_regular(path: &Path) -> io::Result<File> {
    let file = open_local(path)?;
    let metadata = file.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    if !metadata.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

#[cfg(windows)]
fn open_local(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

#[cfg(unix)]
fn open_local(path: &Path) -> io::Result<File> {
    use rustix::fs::{self as at, Mode, OFlags};
    let directory = at::open(
        path.parent().ok_or(io::ErrorKind::InvalidInput)?,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let file = at::openat(
        &directory,
        path.file_name().ok_or(io::ErrorKind::InvalidInput)?,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    Ok(file.into())
}

pub(super) fn publish(
    destination: &Path,
    sources: [&PathBuf; 2],
    stage: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<PathBuf> {
    if !valid_local_path(destination) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let parent = local(destination.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let destination = parent.join(destination.file_name().ok_or(io::ErrorKind::InvalidInput)?);
    if sources.iter().any(|source| destination.starts_with(source)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a destination outside the source folders.",
        ));
    }
    match fs::symlink_metadata(&destination) {
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Choose a new profile folder.",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    let pending = tempfile::Builder::new()
        .prefix(".token-monitor-import-")
        .tempdir_in(parent)?;
    stage(pending.path())?;
    publish_new(pending.path(), &destination)?;
    Ok(destination)
}

#[cfg(windows)]
fn publish_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let from = wide(from);
    let to = wide(to);
    // Both null-terminated paths are valid for the duration of the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn publish_new(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(Into::into)
}
