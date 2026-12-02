//! Shared path validation utilities
//!
//! Provides helpers for preventing path traversal attacks by canonicalizing
//! paths and verifying they remain within an expected base directory.

use std::io;
use std::path::{Path, PathBuf};

use anyhow::Context;

/// Prepare a root for staged files. On Windows `tempfile` calls Win32 directly
/// when persisting a file, so both sides of its rename need extended-length paths.
pub(crate) fn prepare_install_directory(directory: &Path) -> io::Result<PathBuf> {
    std::fs::create_dir_all(directory)?;
    #[cfg(windows)]
    {
        directory.canonicalize()
    }
    #[cfg(not(windows))]
    {
        Ok(directory.to_path_buf())
    }
}

pub(crate) fn persist_install_file(
    file: tempfile::NamedTempFile,
    destination: &Path,
) -> anyhow::Result<()> {
    file.persist(destination)
        .map(|_| ())
        .map_err(|error| error.error)
        .with_context(|| format!("Failed to save file: {}", destination.display()))
}

/// Canonicalize `candidate` and verify it is contained within `base`.
///
/// Returns the canonical form of `candidate` on success.
/// Returns an `io::Error` with `PermissionDenied` if the resolved path
/// escapes `base`, or any OS-level canonicalization error.
pub fn validate_child_path(base: &Path, candidate: &Path) -> io::Result<PathBuf> {
    let canonical_base = base.canonicalize()?;
    let canonical_candidate = candidate.canonicalize()?;
    if !canonical_candidate.starts_with(&canonical_base) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "path traversal attempt detected",
        ));
    }
    Ok(canonical_candidate)
}
