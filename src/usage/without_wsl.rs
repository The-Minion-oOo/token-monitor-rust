//! What the collector asks about WSL, for the systems that don't have it. Every path can be read
//! and there is nothing to copy.

use super::{Config, ScanMode, Tool};
use crate::history::Claim;
use crate::platform::local_directory;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(crate) struct Sources {}

impl Sources {
    pub(super) fn read(&self, _cache: &Path, _cancelled: &impl Fn() -> bool) -> Roots {
        Roots {}
    }

    #[cfg(app)]
    pub(crate) fn with_title_databases(
        &self,
        _wanted: impl Fn(Tool) -> bool,
        _cancelled: &impl Fn() -> bool,
        _read: impl FnMut(Tool, &Path),
    ) {
    }

    pub(super) fn separate(&self, _roots: &mut Roots) {}

    pub(super) fn invalidate(&self) {}

    pub(super) fn mounted(&self) -> BTreeSet<String> {
        BTreeSet::new()
    }

    pub(super) fn claims(&self) -> Vec<Claim> {
        Vec::new()
    }

    pub(super) fn notice(&self) -> Option<String> {
        None
    }
}

#[derive(Clone, Default)]
pub(super) struct Roots {}

impl Roots {
    pub(super) fn has_homes(&self) -> bool {
        false
    }

    pub(super) fn joined(&self) -> bool {
        false
    }

    pub(super) fn scan_paths(&self) -> impl Iterator<Item = (Tool, PathBuf)> + use<> {
        std::iter::empty()
    }

    pub(super) fn title_roots(self) -> impl Iterator<Item = (Tool, PathBuf)> + use<> {
        std::iter::empty()
    }
}

#[derive(Default)]
pub(crate) struct RunningDistributions {}

impl RunningDistributions {
    pub(crate) fn reaches(&self, _path: &Path) -> bool {
        true
    }

    pub(super) fn must_list(&self, _path: &Path) -> bool {
        false
    }

    pub(super) fn holds(&self, folder: &Path) -> bool {
        local_directory(folder) == Some(true)
    }
}

pub(crate) fn path_is_available(_path: &Path) -> bool {
    true
}

pub(super) fn distribution_name(_path: &Path) -> Option<&str> {
    None
}

pub(super) fn folder_client(tool: Tool) -> &'static str {
    tool.scanner_id()
}

pub(super) fn clean_leftovers(_cache: &Path) {}

pub(super) fn add_homes(
    _config: &Config,
    _arguments: &[OsString],
    _wsl: &Roots,
    report: Vec<u8>,
    _limit: u64,
    _cancelled: &impl Fn() -> bool,
    _mode: ScanMode,
) -> Result<Vec<u8>, &'static str> {
    Ok(report)
}
