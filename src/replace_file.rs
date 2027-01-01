//! Puts a new file in place of an old one.

use std::path::Path;
use std::{fs, io};

/// Windows can refuse this for a moment, while another program reads the old file.
pub(crate) fn replace(staged: &Path, target: &Path) -> io::Result<()> {
    retried(|| fs::rename(staged, target))
}

/// Tries again a few times when a file is locked.
pub(crate) fn retried(run: impl Fn() -> io::Result<()>) -> io::Result<()> {
    if cfg!(windows) {
        for wait in [10, 25, 50] {
            match run() {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::PermissionDenied | io::ErrorKind::ResourceBusy
                    ) || error.raw_os_error() == Some(32) => {}
                done => return done,
            }
            std::thread::sleep(std::time::Duration::from_millis(wait));
        }
    }
    run()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn a_file_that_is_locked_for_a_moment_is_still_replaced() {
        let root = tempfile::tempdir().unwrap();
        let [staged, target] = ["new", "old"].map(|name| root.path().join(name));
        fs::write(&staged, "new").unwrap();
        fs::write(&target, "old").unwrap();
        // Without a share mode nobody may touch it.
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&target)
            .unwrap();
        assert!(replace(&staged, &target).is_err());
        assert!(staged.exists(), "a failed one leaves the new file");
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(15));
                drop(lock);
            });
            replace(&staged, &target).unwrap();
        });
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
    }
}
