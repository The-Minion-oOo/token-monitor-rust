use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use super::{STAGING, safe_dir};
use crate::transcripts::ordinary;
use crate::usage::Tool;

const MAX_BYTES: u64 = 128 * 1024 * 1024;
const MAX_SNAPSHOTS: usize = 8;
const SNAPSHOT_DIR: &str = ".local/share/token-monitor-rust/sqlite-export/hermes";
const NAME: &str = "state.db";
static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

pub(super) fn published(home: &Path) -> Option<PathBuf> {
    let mut root = home.to_owned();
    for part in SNAPSHOT_DIR.split('/') {
        root.push(part);
        if !safe_dir(&root) {
            return None;
        }
    }
    let path = root.join(NAME);
    metadata(&path)?;
    Some(path)
}

fn metadata(path: &Path) -> Option<Metadata> {
    let meta = fs::symlink_metadata(path).ok()?;
    (meta.is_file() && ordinary(&meta) && (100..=MAX_BYTES).contains(&meta.len())).then_some(meta)
}

#[derive(Default)]
pub(in crate::usage) struct Snapshots {
    folder: Option<PathBuf>,
    roots: Vec<PathBuf>,
    stamps: Vec<Stamp>,
}

type Stamp = (PathBuf, u64, SystemTime);

fn stamps(sources: &[PathBuf]) -> Option<Vec<Stamp>> {
    sources
        .iter()
        .take(MAX_SNAPSHOTS)
        .map(|path| {
            let meta = metadata(path).filter(|_| closed(path))?;
            Some((path.clone(), meta.len(), meta.modified().ok()?))
        })
        .collect()
}

impl Snapshots {
    /// Whether every export is unchanged since these copies were made.
    pub(super) fn current(&self, sources: &[PathBuf]) -> bool {
        !self.stamps.is_empty()
            && stamps(sources).is_some_and(|stamps| stamps == self.stamps)
            && self.roots.iter().all(|root| root.join(NAME).is_file())
    }

    pub(in crate::usage) fn stage(
        cache: &Path,
        sources: &[PathBuf],
        cancelled: impl Fn() -> bool,
    ) -> Self {
        let mut staged = Self::default();
        if sources.is_empty() || cancelled() {
            return staged;
        }
        let before = stamps(sources);
        let parent = cache.join(STAGING);
        if fs::create_dir_all(&parent).is_err() || !safe_dir(&parent) {
            return staged;
        }
        let folder = parent.join(format!(
            "{}-{}",
            std::process::id(),
            NEXT_STAGE.fetch_add(1, Ordering::Relaxed)
        ));
        if fs::create_dir(&folder).is_err() {
            return staged;
        }
        staged.folder = Some(folder.clone());
        for (index, path) in sources.iter().take(MAX_SNAPSHOTS).enumerate() {
            if cancelled() {
                break;
            }
            let directory = folder.join(index.to_string());
            if fs::create_dir(&directory).is_err() {
                continue;
            }
            if copy_closed(path, &directory.join(NAME), &cancelled).is_ok() {
                staged.roots.push(directory);
            } else {
                clean_slot(&directory);
            }
        }
        // A copy that failed is tried again on the next scan.
        if let Some(before) = before
            && staged.roots.len() == before.len()
        {
            staged.stamps = before;
        }
        staged
    }

    pub(in crate::usage) fn roots(&self) -> impl Iterator<Item = (Tool, PathBuf)> + '_ {
        self.roots.iter().map(|root| (Tool::Hermes, root.clone()))
    }
}

impl Drop for Snapshots {
    fn drop(&mut self) {
        for root in &self.roots {
            clean_slot(root);
        }
        if let Some(root) = &self.folder {
            let _ = fs::remove_dir(root);
        }
    }
}

pub(super) fn clean(folder: &Path) {
    for index in 0..MAX_SNAPSHOTS {
        let slot = folder.join(index.to_string());
        if safe_dir(&slot) {
            clean_slot(&slot);
        }
    }
    let _ = fs::remove_dir(folder);
}

fn clean_slot(root: &Path) {
    for name in [NAME, "state.db-journal", "state.db-wal", "state.db-shm"] {
        let _ = fs::remove_file(root.join(name));
    }
    let _ = fs::remove_dir(root);
}

fn closed(path: &Path) -> bool {
    ["-journal", "-wal", "-shm"].into_iter().all(|suffix| {
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(suffix);
        fs::symlink_metadata(sidecar).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    })
}

fn copy_closed(source: &Path, target: &Path, cancelled: &impl Fn() -> bool) -> io::Result<()> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    if !closed(source) {
        return Err(invalid());
    }
    let before = metadata(source).ok_or_else(invalid)?;
    let mut input = File::open(source)?;
    let mut header = [0_u8; 100];
    input.read_exact(&mut header)?;
    // A published export is a complete, closed SQLite database. WAL-mode
    // header bytes are rejected even if the WAL sidecar is temporarily absent.
    if &header[..16] != b"SQLite format 3\0" || header[18..20] != [1, 1] {
        return Err(invalid());
    }
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)?;
    output.write_all(&header)?;
    let mut buffer = [0; 64 * 1024];
    let mut copied = header.len() as u64;
    while !cancelled() {
        let received = input.read(&mut buffer)?;
        if received == 0 {
            let after = metadata(source).ok_or_else(invalid)?;
            if before.len() != copied
                || after.len() != copied
                || before.modified()? != after.modified()?
                || !closed(source)
            {
                return Err(invalid());
            }
            return output.flush();
        }
        copied += received as u64;
        if copied > before.len() {
            return Err(invalid());
        }
        output.write_all(&buffer[..received])?;
    }
    Err(io::ErrorKind::Interrupted.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wsl_staging_copies_only_closed_sqlite_exports_and_cleans_up_local_files() {
        let base = std::env::temp_dir().join(format!(
            "token-monitor-wsl-stage-test-{}-{}",
            std::process::id(),
            NEXT_STAGE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&base).unwrap();
        let closed = base.join("closed.db");
        let wal = base.join("wal.db");
        let journal = base.join("journal.db");
        let hot_sidecar = base.join("journal.db-journal");
        let mut header = [0_u8; 100];
        header[..16].copy_from_slice(b"SQLite format 3\0");
        header[18..20].copy_from_slice(&[1, 1]);
        fs::write(&closed, header).unwrap();
        fs::write(&journal, header).unwrap();
        fs::write(&hot_sidecar, b"hot journal").unwrap();
        header[18..20].copy_from_slice(&[2, 2]);
        fs::write(&wal, header).unwrap();
        let staged = Snapshots::stage(
            &base,
            &[closed.clone(), wal.clone(), journal.clone()],
            || false,
        );
        let output: Vec<_> = staged.roots().collect();
        assert_eq!(output.len(), 1);
        assert_eq!(
            fs::read(output[0].1.join(NAME)).unwrap(),
            fs::read(&closed).unwrap()
        );
        // Two of the three sources failed, so this stage is never reused.
        assert!(!staged.current(&[closed.clone(), wal.clone(), journal.clone()]));
        drop(staged);
        assert!(!output[0].1.exists());

        let sources = [closed.clone()];
        let staged = Snapshots::stage(&base, &sources, || false);
        assert!(staged.current(&sources));
        assert!(!staged.current(&[]));
        assert!(!staged.current(&[closed.clone(), journal.clone()]));
        let sidecar = base.join("closed.db-wal");
        fs::write(&sidecar, b"open").unwrap();
        assert!(!staged.current(&sources));
        fs::remove_file(sidecar).unwrap();
        assert!(staged.current(&sources));
        fs::write(&closed, [&header[..], b"changed"].concat()).unwrap();
        assert!(!staged.current(&sources));
        drop(staged);
        fs::remove_file(closed).unwrap();
        fs::remove_file(wal).unwrap();
        fs::remove_file(journal).unwrap();
        fs::remove_file(hot_sidecar).unwrap();
        fs::remove_dir(base.join("wsl-staging")).unwrap();
        fs::remove_dir(base).unwrap();
    }
}
