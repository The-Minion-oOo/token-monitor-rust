use super::atomic_file;
use serde::{Serialize, de::DeserializeOwned};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

const FILE_LIMIT: u64 = 16 * 1024 * 1024;

pub(super) fn read<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match read_limited(path, FILE_LIMIT) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        result => result,
    }
}

pub(super) fn read_limited<T: DeserializeOwned>(path: &Path, limit: u64) -> io::Result<T> {
    let mut data = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&data).map_err(io::Error::other)
}

pub(super) fn write(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    atomic_file::write(path, &bytes)
}
