use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);
    let (staging, mut file) = loop {
        let id = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
        let staging =
            path.with_file_name(format!(".token-monitor-{}-{id}.tmp", std::process::id()));
        if staging == path {
            continue;
        }
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staging)
        {
            Ok(file) => break (staging, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| fs::rename(&staging, path));
    if result.is_err() {
        let _ = fs::remove_file(staging);
    }
    result
}
