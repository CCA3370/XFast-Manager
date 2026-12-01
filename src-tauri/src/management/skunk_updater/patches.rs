use super::{is_protected_path, RemoteManifest};
use crate::patch::{patch_asset_key, patch_path_key, protected_patch_paths};
use crate::patch_activity::{is_internal_component, RECORDS_DIR};
use anyhow::{anyhow, Result};
use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

#[derive(Debug, Default)]
pub(super) struct Protection {
    paths: HashSet<String>,
    aircraft_roots: HashSet<String>,
}

fn has_records_dir(root: &Path) -> Result<bool> {
    match fs::symlink_metadata(root.join(RECORDS_DIR)) {
        Ok(_) => Ok(true),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(false),
        Err(e) => Err(anyhow!(
            "Cannot read aircraft patch records in {}: {e}",
            root.display()
        )),
    }
}

fn recorded_paths(root: &Path) -> Result<HashSet<String>> {
    protected_patch_paths(root).map_err(|err| {
        anyhow!(
            "Cannot read aircraft patch records in {}: {err:#}",
            root.display()
        )
    })
}

impl Protection {
    /// The registered depot can point into a patched aircraft, including an external folder.
    pub(super) fn at_target(target: &Path, enabled: bool) -> Result<Self> {
        let mut protection = Self::default();
        if !enabled {
            return Ok(protection);
        }
        for aircraft in target.ancestors() {
            if aircraft.parent().is_none() {
                break;
            }
            if !has_records_dir(aircraft)? {
                continue;
            }
            let prefix = patch_asset_key(&target.strip_prefix(aircraft)?.to_string_lossy());
            let prefix = if prefix.is_empty() {
                protection.aircraft_roots.insert(String::new());
                prefix
            } else {
                format!("{prefix}/")
            };
            for path in recorded_paths(aircraft)? {
                if let Some(relative) = path.strip_prefix(&prefix) {
                    protection.paths.insert(relative.to_owned());
                }
            }
        }
        Ok(protection)
    }

    /// A collection depot may list files for several aircraft. Probe only directories
    /// present in the manifest, once each, without walking unrelated aircraft assets.
    pub(super) fn include_members(
        &mut self,
        target: &Path,
        manifest: &RemoteManifest,
    ) -> Result<()> {
        let mut folders = HashSet::new();
        for rel in manifest
            .whitelist
            .iter()
            .map(|entry| &entry.path)
            .chain(&manifest.blacklist)
        {
            for (slash, _) in rel.match_indices('/') {
                let prefix = &rel[..slash];
                if is_internal_component(prefix.rsplit('/').next().unwrap_or(prefix)) {
                    break;
                }
                if !folders.insert(prefix) {
                    continue;
                }
                let folder = target.join(prefix);
                if !has_records_dir(&folder)? {
                    continue;
                }
                let folder = crate::path_utils::validate_child_path(target, &folder)?;
                let prefix = patch_asset_key(prefix);
                for path in recorded_paths(&folder)? {
                    self.paths.insert(format!("{prefix}/{path}"));
                }
                self.aircraft_roots.insert(prefix);
            }
        }
        Ok(())
    }

    pub(super) fn contains(&self, rel: &str) -> bool {
        if self.paths.is_empty() {
            return false;
        }
        let path = patch_asset_key(rel);
        if self.paths.contains(&path) {
            return true;
        }
        // A depot can own a collection or just a subfolder of an aircraft.
        // Only filenames directly under a recorded aircraft have a disabled alias.
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path.as_str()));
        if !self.aircraft_roots.contains(parent) {
            return false;
        }
        let model = patch_path_key(name);
        if model == name {
            return false;
        }
        if parent.is_empty() {
            self.paths.contains(&model)
        } else {
            self.paths.contains(&format!("{parent}/{model}"))
        }
    }

    pub(super) fn protects_channel_state(&self) -> bool {
        self.paths.iter().any(|path| {
            is_protected_path(path)
                && !path.eq_ignore_ascii_case(super::LOCAL_IGNORE_FILE)
                && !path.eq_ignore_ascii_case("skunkcrafts/crc_cache.txt")
        })
    }
}

pub(super) fn reserve(kind: &str, target: &Path) -> Result<Option<crate::patch_activity::Guard>> {
    match kind {
        "aircraft" | "custom" | "livery" => crate::patch_activity::begin(target).map(Some),
        _ => Ok(None),
    }
}
