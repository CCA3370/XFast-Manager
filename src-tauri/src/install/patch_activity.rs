//! Coordinate patch transactions with SkunkCrafts operations on the same aircraft.

use anyhow::{bail, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

static BUSY: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

pub(crate) const RECORDS_DIR: &str = "_xfast_patch_backups";

pub(crate) fn is_internal_component(name: &str) -> bool {
    let name = name.trim_end_matches(['.', ' ']);
    name.eq_ignore_ascii_case(RECORDS_DIR)
        || name
            .to_ascii_lowercase()
            .starts_with(".xfast-patch-rollback-")
}

pub(crate) struct Guard(PathBuf);

/// A pack and a separately registered member can share files even when their roots differ.
/// Own the path rather than a mutex guard so the reservation can cross an async download.
pub(crate) fn begin(root: &Path) -> Result<Guard> {
    let path = root.canonicalize()?;
    let mut busy = BUSY.lock().unwrap_or_else(|err| err.into_inner());
    if busy
        .iter()
        .any(|other| other.starts_with(&path) || path.starts_with(other))
    {
        bail!("This aircraft folder is busy with a patch or SkunkCrafts operation. Try again when it finishes.");
    }
    busy.insert(path.clone());
    Ok(Guard(path))
}

impl Drop for Guard {
    fn drop(&mut self) {
        BUSY.lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_roots_are_exclusive_and_released_on_drop() {
        let library = tempfile::tempdir().unwrap();
        let one = library.path().join("Jet");
        let two = library.path().join("Jet II");
        std::fs::create_dir(&one).unwrap();
        std::fs::create_dir(&two).unwrap();
        let first = begin(&one).unwrap();
        let second = begin(&two).unwrap();
        assert!(begin(&one).is_err());
        assert!(begin(library.path()).is_err());
        drop((first, second));
        let _pack = begin(library.path()).unwrap();
        assert!(begin(&one).is_err());
    }
}
