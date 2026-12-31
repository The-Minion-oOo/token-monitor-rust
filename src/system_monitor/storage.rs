//! How large the disk with the user's files is, and how much of it is free.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) const EACH: Duration = Duration::from_secs(30);

/// All bytes and the free ones.
pub(crate) type Room = [f64; 2];

#[derive(Default)]
struct State {
    room: Option<Room>,
    read: Option<Instant>,
    reading: bool,
}

/// Asks now and then on a thread of its own, because a home folder on a network can take long.
#[derive(Default)]
pub(super) struct Volume(Arc<Mutex<State>>);

impl Volume {
    /// What the last look said.
    pub(super) fn room(&self) -> Option<Room> {
        let mut state = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if !state.reading && state.read.is_none_or(|read| read.elapsed() >= EACH) {
            let shared = Arc::clone(&self.0);
            let thread = std::thread::Builder::new().name("storage".into());
            let started = thread.spawn(move || {
                let room = measure().filter(|room| holds(*room));
                let mut state = shared.lock().unwrap_or_else(|error| error.into_inner());
                (state.room, state.read, state.reading) = (room, Some(Instant::now()), false);
            });
            state.reading = started.is_ok();
        }
        state.room
    }

    /// Whether it was asked at least once.
    pub(super) fn known(&self) -> bool {
        let state = self.0.lock().unwrap_or_else(|error| error.into_inner());
        state.read.is_some()
    }
}

/// Whether both can be true.
pub(super) fn holds([total, free]: Room) -> bool {
    total > 0.0 && total <= super::MOST && (0.0..=total).contains(&free)
}

#[cfg(windows)]
fn measure() -> Option<Room> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let home = std::env::home_dir()?;
    let home: Vec<u16> = home.as_os_str().encode_wide().chain([0]).collect();
    let (mut free, mut total) = (0, 0);
    let none = std::ptr::null_mut();
    // SAFETY: The path ends with a zero.
    let known = unsafe { GetDiskFreeSpaceExW(home.as_ptr(), &mut free, &mut total, none) };
    (known != 0).then_some([total as f64, free as f64])
}

#[cfg(unix)]
fn measure() -> Option<Room> {
    let disk = rustix::fs::statvfs(&std::env::home_dir()?).ok()?;
    let block = disk.f_frsize as f64;
    Some([disk.f_blocks as f64 * block, disk.f_bavail as f64 * block])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_disk_of_the_home_folder_is_read_beside_the_other_readings() {
        let volume = Volume::default();
        let start = Instant::now();
        let room = loop {
            if let Some(room) = volume.room() {
                break room;
            }
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(holds(room) && volume.known());
        assert!(!holds([0.0, 0.0]) && !holds([5.0, 6.0]) && !holds([5.0, -1.0]));
    }
}
