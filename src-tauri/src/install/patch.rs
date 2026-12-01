//! Aircraft patch planning, validated overlays, snapshots and restoration.
//! Matching compares every archive path against every installed aircraft tree.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::models::{AddonType, InstallTask, PatchFileWrite};
use crate::scanner::Scanner;

#[path = "patch_matching.rs"]
mod matching;
#[path = "patch_records.rs"]
mod records;
#[cfg(test)]
use matching::ProbeTarget;
use matching::{discover, rank_candidates};
use records::InstallRecord;
pub use records::{
    forget_aircraft_patch, list_aircraft_backups, restore_aircraft_backup, set_patch_preservation,
    PatchBackupSession, PatchRestoreResult,
};
pub(crate) use records::{
    has_aircraft_records, patch_asset_key, patch_path_key, protected_patch_paths,
};

const MIN_RECOMMEND_MATCH: usize = 3;
const MIN_RECOMMEND_RATIO: f64 = 0.25;

// --------------------------------------------------------------------------
// Serializable results (camelCase for the frontend)
// --------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AircraftCandidate {
    pub folder_name: String,
    pub display_name: String,
    /// Number of complete patch-tree paths that already exist in this aircraft.
    pub matched_count: usize,
    /// Rarity-weighted identity evidence across the entire aircraft library.
    pub match_score: f64,
    pub file_count: usize,
    pub best_destination: String,
    pub ambiguous_mapping: bool,
    /// Archive prefix that aligned best ("" = archive root).
    pub best_offset: String,
    pub confidence: Confidence,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetDetection {
    pub candidates: Vec<AircraftCandidate>,
    pub recommended_folder: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchMapping {
    /// Subfolder inside the archive to take content from ("" = archive root).
    pub archive_subpath: String,
    /// Destination subpath inside the aircraft folder ("" = aircraft root).
    pub dest_subpath: String,
    pub file_count: usize,
    pub confidence: Confidence,
    /// Human-readable justification shown in the UI.
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchPlan {
    /// Directory paths inside the archive (for manual mapping edits).
    pub archive_tree: Vec<String>,
    pub suggested_mappings: Vec<PatchMapping>,
    /// Archive top-level entries not covered by any suggested mapping.
    pub unmapped: Vec<String>,
    /// Existing destination directories, relative to the aircraft root.
    pub aircraft_directories: Vec<String>,
    /// Local memory key for this aircraft and archive layout.
    pub mapping_key: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchMappingPreview {
    pub file_count: usize,
    pub overwrite_count: usize,
    pub destination_exists: bool,
}

/// Plain-language preview of what an install will do, for the confirmation UI.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchInstallSummary {
    /// Distinct files that will be written across all mappings.
    pub total_files: usize,
    /// How many of those already exist at their destination (and so are
    /// overwritten — the rest are newly added).
    pub overwrite_count: usize,
    pub plan_id: String,
    pub mapping_previews: Vec<PatchMappingPreview>,
    pub unmapped: Vec<String>,
}

// --------------------------------------------------------------------------
// Level 1 — detect the target aircraft
// --------------------------------------------------------------------------

/// Compare the complete patch file tree to every installed aircraft.
pub fn detect_target_aircraft(archive_path: &Path, xplane_path: &str) -> Result<TargetDetection> {
    let files = list_archive_files(archive_path)?;
    rank_candidates(&files, &discover(xplane_path)?)
}

// --------------------------------------------------------------------------
// Level 2 — infer the archive → aircraft subpath mappings
// --------------------------------------------------------------------------

/// For a chosen aircraft, infer how the archive maps into it: a root overlay
/// mapping (the subtree whose paths align with the aircraft) plus any liveries
/// mapping, with leftovers reported as `unmapped` for the user to resolve.
pub fn infer_mappings(
    archive_path: &Path,
    xplane_path: &str,
    aircraft_folder: &str,
) -> Result<PatchPlan> {
    let aircraft_dir = resolve_aircraft_dir_by_name(xplane_path, aircraft_folder)
        .ok_or_else(|| anyhow!("Aircraft folder not found: {}", aircraft_folder))?;

    let files = list_archive_files(archive_path)?;
    let dirs = derive_dirs(&files);
    let archive_tree: Vec<String> = dirs.iter().chain(&files).cloned().collect();
    let aircraft_subdirs = immediate_subdirs(&aircraft_dir);

    // Use exactly the same library-wide evidence as target detection, so the
    // recommended wrapper cannot change when the user opens the preview.
    let detection = rank_candidates(&files, &discover(xplane_path)?)?;
    let candidate = detection
        .candidates
        .iter()
        .find(|candidate| candidate.folder_name == aircraft_folder.replace('\\', "/"))
        .ok_or_else(|| anyhow!("Aircraft folder not found: {}", aircraft_folder))?;
    let (suggested_mappings, unmapped) =
        build_mapping_plan(&files, &dirs, candidate, &aircraft_subdirs);
    let aircraft_root = fs::canonicalize(aircraft_dir)?;
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&(
        fs::canonicalize(xplane_path)?,
        &aircraft_root,
        &candidate.folder_name,
        &files,
    ))?);

    Ok(PatchPlan {
        archive_tree,
        suggested_mappings,
        unmapped,
        aircraft_directories: matching::directory_tree(&aircraft_root)?,
        mapping_key: format!("{:x}", hash.finalize()),
    })
}

#[cfg(test)]
fn plan_mappings(
    files: &[String],
    dirs: &BTreeSet<String>,
    aircraft_dir: &Path,
) -> (Vec<PatchMapping>, Vec<String>) {
    let detection = rank_candidates(
        files,
        &[ProbeTarget {
            folder_name: "test".into(),
            display_name: "test".into(),
            dir: aircraft_dir.to_path_buf(),
        }],
    )
    .unwrap();
    build_mapping_plan(
        files,
        dirs,
        &detection.candidates[0],
        &immediate_subdirs(aircraft_dir),
    )
}

fn build_mapping_plan(
    files: &[String],
    dirs: &BTreeSet<String>,
    candidate: &AircraftCandidate,
    aircraft_subdirs: &[String],
) -> (Vec<PatchMapping>, Vec<String>) {
    let mut mappings = if candidate.ambiguous_mapping || candidate.matched_count == 0 {
        Vec::new()
    } else {
        plan_at_offset(
            files,
            dirs,
            &candidate.best_offset,
            &candidate.best_destination,
            candidate.matched_count,
        )
        .0
    };
    for (source, destination) in matching::layout_mappings(files, dirs, aircraft_subdirs) {
        let livery = matching::is_livery_wrapper(&source, files);
        if mappings.iter().any(|mapping| {
            // A broader existing alignment that already places the anchor
            // correctly can include other siblings too. Keep that alignment.
            projected_dir(&source, &mapping.archive_subpath, &mapping.dest_subpath)
                .is_some_and(|dir| matching::path_key(&dir) == matching::path_key(&destination))
                // A narrower exact match into a different aircraft subtree
                // is stronger than a base directory name alone.
                || (!livery && projected_dir(&mapping.archive_subpath, &source, &destination)
                    .is_some_and(|dir| matching::path_key(&dir) != matching::path_key(&mapping.dest_subpath)))
        }) { continue; }
        // A conflicting broad alignment would preserve an extra wrapper, or
        // put a paint's files in the aircraft's shared objects directory.
        mappings.retain(|mapping| {
            projected_dir(&source, &mapping.archive_subpath, &mapping.dest_subpath).is_none()
                && projected_dir(&mapping.archive_subpath, &source, &destination).is_none()
        });
        mappings.push(PatchMapping {
            file_count: count_under(files, &source),
            archive_subpath: source,
            dest_subpath: destination,
            confidence: Confidence::Medium,
            reason: if livery {
                "liveryFolder"
            } else {
                "matchedLayout"
            }
            .to_string(),
        });
    }
    let prefixes = mappings
        .iter()
        .map(|mapping| mapping.archive_subpath.clone())
        .collect::<Vec<_>>();
    let unmapped = matching::uncovered(files, &prefixes);
    (mappings, unmapped)
}

/// Where an archive directory lands under a mapping, if that mapping owns it.
fn projected_dir(dir: &str, source: &str, destination: &str) -> Option<String> {
    if dir == source {
        return Some(destination.to_string());
    }
    let relative = strip_offset(dir, source)?;
    Some(if destination.is_empty() {
        relative.to_string()
    } else {
        format!("{destination}/{relative}")
    })
}

fn plan_at_offset(
    files: &[String],
    dirs: &BTreeSet<String>,
    offset: &str,
    destination: &str,
    matched: usize,
) -> (Vec<PatchMapping>, Vec<String>) {
    let count = count_under(files, offset);
    let mut mappings = vec![PatchMapping {
        archive_subpath: offset.to_string(),
        dest_subpath: destination.to_string(),
        file_count: count,
        confidence: confidence_for(matched, count),
        reason: if matched > 0 {
            format!("matchedExisting:{}", matched)
        } else {
            "noAnchorDefaultRoot".to_string()
        },
    }];
    // Recognize separate liveries at any wrapper depth. Never map an ancestor
    // of the selected root (that would duplicate already mapped files).
    for dir in dirs {
        if matching::is_livery_wrapper(dir, files)
            && !mappings.iter().any(|mapping| {
                strip_offset(dir, &mapping.archive_subpath).is_some()
                    || dir == &mapping.archive_subpath
                    || strip_offset(&mapping.archive_subpath, dir).is_some()
            })
        {
            mappings.push(PatchMapping {
                archive_subpath: dir.clone(),
                dest_subpath: "liveries".to_string(),
                file_count: count_under(files, dir),
                confidence: Confidence::Medium,
                reason: "liveryFolder".to_string(),
            });
        }
    }
    let livery_roots: BTreeSet<String> = files
        .iter()
        .filter_map(|file| {
            let (_, root) = crate::livery_patterns::check_livery_pattern(file)?;
            (!root.is_empty() && dirs.contains(&root)).then_some(root)
        })
        .collect();
    for root in livery_roots {
        if mappings.iter().any(|mapping| {
            root == mapping.archive_subpath
                || strip_offset(&root, &mapping.archive_subpath).is_some()
                || strip_offset(&mapping.archive_subpath, &root).is_some()
        }) {
            continue;
        }
        let Some(name) = root.rsplit('/').next() else {
            continue;
        };
        mappings.push(PatchMapping {
            archive_subpath: root.clone(),
            dest_subpath: format!("liveries/{name}"),
            file_count: count_under(files, &root),
            confidence: Confidence::Medium,
            reason: "liveryFolder".to_string(),
        });
    }
    let prefixes = mappings
        .iter()
        .map(|mapping| mapping.archive_subpath.clone())
        .collect::<Vec<_>>();
    let unmapped = matching::uncovered(files, &prefixes);
    (mappings, unmapped)
}

/// Preview exactly the same validated write set used by the installer.
pub fn summarize_install(
    archive_path: &Path,
    xplane_path: &str,
    aircraft_folder: &str,
    mappings: &[PatchMappingInput],
) -> Result<PatchInstallSummary> {
    let aircraft_dir = resolve_aircraft_dir_by_name(xplane_path, aircraft_folder)
        .ok_or_else(|| anyhow!("Aircraft folder not found: {}", aircraft_folder))?;
    let aircraft_dir = fs::canonicalize(aircraft_dir)?;
    let files = list_archive_files(archive_path)?;
    let planned = plan_patch(&files, &aircraft_dir, mappings)?;
    let mut summary = install_summary(archive_path, &aircraft_dir, &planned.writes)?;
    summary.mapping_previews = planned.previews;
    summary.unmapped = matching::uncovered(&files, &planned.archive_prefixes);
    Ok(summary)
}

fn install_summary(
    archive: &Path,
    aircraft_dir: &Path,
    writes: &[PatchFileWrite],
) -> Result<PatchInstallSummary> {
    let metadata = fs::metadata(archive)?;
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&(
        archive,
        aircraft_dir,
        metadata.len(),
        metadata.modified()?,
        writes,
    ))?);
    Ok(PatchInstallSummary {
        total_files: writes.len(),
        overwrite_count: writes.iter().filter(|file| file.overwrite).count(),
        plan_id: format!("{:x}", hash.finalize()),
        mapping_previews: Vec::new(),
        unmapped: Vec::new(),
    })
}

fn plan_install_files(
    files: &[String],
    root: &Path,
    mappings: &[PatchMappingInput],
) -> Result<Vec<PatchFileWrite>> {
    Ok(plan_patch(files, root, mappings)?.writes)
}

struct PlannedPatch {
    writes: Vec<PatchFileWrite>,
    previews: Vec<PatchMappingPreview>,
    archive_prefixes: Vec<String>,
}

fn plan_patch(
    files: &[String],
    root: &Path,
    mappings: &[PatchMappingInput],
) -> Result<PlannedPatch> {
    if mappings.is_empty() {
        return Err(anyhow!("No patch mappings provided"));
    }
    let mut writes = Vec::new();
    let mut previews = Vec::with_capacity(mappings.len());
    let mut archive_prefixes = Vec::with_capacity(mappings.len());
    for mapping in mappings {
        let archive_sub = mapping_subpath(&mapping.archive_subpath)?;
        let dest_sub = mapping_subpath(&mapping.dest_subpath)?;
        let start = writes.len();
        for file in files {
            let Some(relative) = mapping_relative_file(file, &archive_sub) else {
                continue;
            };
            let relative = if dest_sub.is_empty() {
                relative.to_string()
            } else {
                format!("{dest_sub}/{relative}")
            };
            let path = resolve_target(root, &safe_relative_subpath(&relative)?)?;
            writes.push(PatchFileWrite {
                archive_path: file.clone(),
                destination: path
                    .strip_prefix(root)?
                    .to_string_lossy()
                    .replace('\\', "/"),
                overwrite: target_is_file(&path)?,
            });
        }
        if writes.len() == start {
            return Err(anyhow!("Patch mapping contains no files: {}", archive_sub));
        }
        previews.push(PatchMappingPreview {
            file_count: writes.len() - start,
            overwrite_count: writes[start..]
                .iter()
                .filter(|write| write.overwrite)
                .count(),
            destination_exists: root.join(dest_sub).is_dir(),
        });
        archive_prefixes.push(archive_sub);
    }
    writes.sort_by(|a, b| a.destination.cmp(&b.destination));
    validate_write_set(root, &writes)?;
    Ok(PlannedPatch {
        writes,
        previews,
        archive_prefixes,
    })
}

/// An aircraft-root model has one enabled/disabled identity. Inspect the actual
/// directory entry to preserve its spelling and state, including on Linux.
fn resolve_target(root: &Path, relative: &str) -> Result<PathBuf> {
    let target = root.join(relative);
    validate_destination(root, &target)?;
    if matching::root_model_stem(relative).is_none() {
        return Ok(target);
    }
    let key = patch_path_key(relative);
    let mut found = None;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        if !name.to_str().is_some_and(|s| patch_path_key(s) == key) {
            continue;
        }
        let path = entry.path();
        validate_destination(root, &path)?;
        if found.replace(path).is_some() {
            return Err(anyhow!(
                "Multiple files match aircraft variant {relative}. Resolve the duplicate aircraft models before applying the patch."
            ));
        }
    }
    Ok(found.unwrap_or(target))
}

fn target_is_file(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !is_filesystem_link(&metadata) => Ok(true),
        Ok(_) => Err(anyhow!(
            "Patch destination is not a regular file: {}",
            path.display()
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn validate_write_set(root: &Path, writes: &[PatchFileWrite]) -> Result<()> {
    if writes.is_empty() {
        return Err(anyhow!("No patch files selected"));
    }
    let mut destinations = BTreeSet::new();
    for write in writes {
        let relative = safe_relative_subpath(&write.destination)?;
        if relative.is_empty() || !destinations.insert(patch_path_key(&relative)) {
            return Err(anyhow!(
                "Patch mappings write the same or an invalid destination: {}",
                write.destination
            ));
        }
    }
    for write in writes {
        let dest = root.join(&write.destination);
        validate_destination(root, &dest)?;
        target_is_file(&dest)?;
        for parent in Path::new(&write.destination)
            .ancestors()
            .skip(1)
            .filter(|path| !path.as_os_str().is_empty())
        {
            if destinations.contains(&patch_path_key(&parent.to_string_lossy()))
                || root.join(parent).is_file()
            {
                return Err(anyhow!(
                    "Patch file conflicts with a parent file: {}",
                    dest.display()
                ));
            }
        }
    }
    Ok(())
}

/// Interpret an archive prefix as either a directory or one exact file. File
/// mappings preserve the basename, exactly as a directory overlay would.
fn mapping_relative_file<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    if !prefix.is_empty() && path == prefix {
        path.rsplit('/').next()
    } else {
        strip_offset(path, prefix)
    }
}

/// A single leading slash in a mapping starts at its archive or aircraft root.
fn mapping_subpath(value: &str) -> Result<String> {
    safe_relative_subpath(value.strip_prefix('/').unwrap_or(value))
}

/// Validate paths with Windows semantics too, even on Unix. This prevents a
/// mapping validated on one platform from acquiring a drive/root on another.
fn safe_relative_subpath(value: &str) -> Result<String> {
    let normalized = value.replace('\\', "/");
    if normalized.starts_with('/')
        || normalized.contains(':')
        || normalized
            .chars()
            .any(|c| c.is_control() || "<>\"|?*".contains(c))
        || normalized
            .split('/')
            .any(|s| s == ".." || s == "." || s.ends_with('.') || s.ends_with(' '))
    {
        return Err(anyhow!(
            "Patch path must stay inside the selected aircraft: {}",
            value
        ));
    }
    let normalized = normalized.trim_end_matches('/').to_string();
    if !normalized.is_empty()
        && normalized.split('/').any(|segment| {
            let stem = segment.split('.').next().unwrap_or("").to_ascii_uppercase();
            segment.is_empty()
                || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || (stem.len() == 4
                    && (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && matches!(stem.as_bytes()[3], b'1'..=b'9'))
        })
    {
        return Err(anyhow!("Invalid patch path: {}", value));
    }
    if normalized
        .split('/')
        .any(crate::patch_activity::is_internal_component)
    {
        return Err(anyhow!("Patch mappings cannot modify patch backups"));
    }
    Ok(normalized)
}

/// Check every existing path component, including file symlinks and dangling
/// links. Canonicalizing only the final target would miss a missing leaf below
/// a directory link that points outside the selected aircraft.
pub(crate) fn validate_destination(aircraft_root: &Path, target: &Path) -> Result<()> {
    validate_destination_inner(aircraft_root, target, false)
}

fn validate_destination_inner(
    aircraft_root: &Path,
    target: &Path,
    allow_backup: bool,
) -> Result<()> {
    let root = fs::canonicalize(aircraft_root)?;
    let relative = target
        .strip_prefix(aircraft_root)
        .map_err(|_| anyhow!("Patch destination is outside the selected aircraft"))?;
    let rel_string = relative.to_string_lossy();
    if allow_backup {
        // Backup paths are generated internally; still reject traversal/rooted
        // components and use the same symlink containment checks below.
        if relative
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return Err(anyhow!("Invalid patch backup path"));
        }
    } else {
        safe_relative_subpath(&rel_string)?;
    }
    let mut probe = root.clone();
    for component in relative.components() {
        probe.push(component.as_os_str());
        match fs::symlink_metadata(&probe) {
            Ok(metadata) => {
                if is_filesystem_link(&metadata) {
                    return Err(anyhow!(
                        "Patch path contains a filesystem link: {}",
                        probe.display()
                    ));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn is_filesystem_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

// --------------------------------------------------------------------------
// Task building, overwrite-backup and revert
// --------------------------------------------------------------------------

/// A single user-confirmed mapping (archive subfolder -> aircraft subpath).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchMappingInput {
    /// Subfolder inside the archive ("" = archive root).
    #[serde(default)]
    pub archive_subpath: String,
    /// Destination subpath inside the aircraft folder ("" = aircraft root).
    #[serde(default)]
    pub dest_subpath: String,
}

/// Build one task for the whole patch. Every mapping is staged before any
/// aircraft file is written, so one bad mapping cannot leave a half-applied patch.
pub fn build_install_tasks(
    archive_path: &str,
    password: Option<String>,
    xplane_path: &str,
    aircraft_folder: &str,
    mappings: Vec<PatchMappingInput>,
    backup_overwritten: bool,
    expected_plan_id: Option<&str>,
) -> Result<Vec<InstallTask>> {
    let aircraft_dir = resolve_aircraft_dir_by_name(xplane_path, aircraft_folder)
        .ok_or_else(|| anyhow!("Aircraft folder not found: {}", aircraft_folder))?;
    let aircraft_dir = fs::canonicalize(aircraft_dir)?;
    let archive = Path::new(archive_path);
    let files = plan_install_files(&list_archive_files(archive)?, &aircraft_dir, &mappings)?;
    let plan_id = install_summary(archive, &aircraft_dir, &files)?.plan_id;
    if expected_plan_id.is_some_and(|expected| expected != plan_id) {
        return Err(anyhow!("The patch or aircraft changed since preview. Review the updated preview before installing."));
    }
    let name = archive
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Patch");
    let id = Uuid::new_v4().to_string();
    let backup_dir = aircraft_dir
        .join(records::RECORDS_DIR)
        .join(&id)
        .to_string_lossy()
        .into_owned();
    let aircraft_root = aircraft_dir.to_string_lossy().into_owned();
    Ok(vec![InstallTask {
        id,
        addon_type: AddonType::Patch,
        source_path: archive_path.to_string(),
        resolved_source_path: None,
        original_input_path: Some(archive_path.to_string()),
        target_path: aircraft_root.clone(),
        display_name: format!("{name} → {aircraft_folder}"),
        conflict_exists: Some(true),
        archive_internal_root: None,
        extraction_chain: None,
        should_overwrite: true,
        password,
        estimated_size: None,
        zip_source: None,
        sevenz_source: None,
        size_warning: None,
        size_confirmed: true,
        existing_navdata_info: None,
        new_navdata_info: None,
        existing_version_info: None,
        new_version_info: None,
        backup_liveries: false,
        backup_config_files: false,
        config_file_patterns: Vec::new(),
        backup_navdata: false,
        file_hashes: None,
        enable_verification: false,
        livery_aircraft_type: None,
        livery_aircraft_found: true,
        flywithlua_installed: true,
        is_xlua_runtime: false,
        companion_paths: Vec::new(),
        scenery_options: Vec::new(),
        selected_scenery_option: None,
        patch_files: files,
        patch_plan_id: Some(plan_id),
        patch_backup: backup_overwritten,
        patch_backup_dir: Some(backup_dir),
        patch_aircraft_root: Some(aircraft_root),
    }])
}

/// Validate every extracted source and destination before committing the overlay.
pub(crate) fn apply_staged_patch(
    staged: &Path,
    root: &Path,
    task: &InstallTask,
    control: &crate::task_control::TaskControl,
) -> Result<()> {
    let _operation = crate::patch_activity::begin(root)?;
    let check_cancelled = || {
        if control.is_cancelled() || control.is_skip_requested() {
            Err(anyhow!("Patch installation cancelled"))
        } else {
            Ok(())
        }
    };
    check_cancelled()?;
    let summary = install_summary(Path::new(&task.source_path), root, &task.patch_files)?;
    if task.patch_plan_id.as_deref() != Some(&summary.plan_id) {
        return Err(anyhow!("The patch archive changed since it was previewed"));
    }
    validate_write_set(root, &task.patch_files)?;
    let mut writes = Vec::with_capacity(task.patch_files.len());
    for file in &task.patch_files {
        let source = staged.join(safe_relative_subpath(&file.archive_path)?);
        validate_destination(staged, &source)?;
        if !source.is_file() {
            return Err(anyhow!(
                "Patch did not extract its selected file: {}",
                file.archive_path
            ));
        }
        let destination = resolve_target(root, &file.destination)?;
        if destination != root.join(&file.destination)
            || target_is_file(&destination)? != file.overwrite
        {
            return Err(anyhow!(
                "Aircraft files changed since the patch preview: {}",
                destination.display()
            ));
        }
        writes.push((source, destination));
    }
    let name = Path::new(&task.source_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Patch");
    let session = root
        .join(records::RECORDS_DIR)
        .join(Uuid::parse_str(&task.id)?.to_string());
    let planned_overwrites: Vec<_> = task.patch_files.iter().map(|file| file.overwrite).collect();
    let record = InstallRecord {
        dir: &session,
        name,
        keep_originals: task.patch_backup,
        planned_overwrites: &planned_overwrites,
    };
    transact_patch_files(
        root,
        &writes,
        &[],
        Some(record),
        |source, dest, expected| {
            check_cancelled()?;
            replace_if_unchanged(source, dest, expected)
        },
        || {
            check_cancelled()?;
            for file in &task.patch_files {
                if matching::root_model_stem(&file.destination).is_some()
                    && resolve_target(root, &file.destination)? != root.join(&file.destination)
                {
                    return Err(anyhow!(
                        "Aircraft variant changed during patch installation: {}",
                        file.destination
                    ));
                }
            }
            Ok(())
        },
    )
}

/// Replace one file without unlinking the old file first. The temporary file
/// lives alongside the destination so the rename works across staging volumes.
fn replace_if_unchanged(
    source: &Path,
    destination: &Path,
    expected: Option<&str>,
) -> Result<String> {
    let temp = copy_next_to(source, destination)?;
    // Identify our own bytes before publishing them. Another program may edit
    // the destination as soon as the rename completes.
    let checksum = file_checksum(temp.path())?;
    if current_checksum(destination)?.as_deref() != expected {
        return Err(anyhow!(
            "File changed during the patch operation: {}",
            destination.display()
        ));
    }
    if expected.is_some() {
        temp.persist(destination)?;
    } else {
        temp.persist_noclobber(destination)?;
    }
    Ok(checksum)
}

fn copy_next_to(source: &Path, destination: &Path) -> Result<tempfile::NamedTempFile> {
    let parent = destination
        .parent()
        .ok_or_else(|| anyhow!("Invalid patch destination"))?;
    let temp = tempfile::NamedTempFile::new_in(parent)?;
    fs::copy(source, temp.path())?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

#[cfg(test)]
fn replace_file(source: &Path, destination: &Path) -> Result<()> {
    copy_next_to(source, destination)?.persist(destination)?;
    Ok(())
}

#[cfg(test)]
fn revert_patch(
    dir: &Path,
    remove: bool,
    replace: impl Fn(&Path, &Path) -> Result<()>,
) -> Result<PatchRestoreResult> {
    records::revert_patch(dir, remove, |source, target, _| {
        replace(source, target)?;
        file_checksum(target)
    })
}

#[cfg(test)]
fn write_patch_files(
    root: &Path,
    writes: &[(PathBuf, PathBuf)],
    backup: Option<&Path>,
    replace: impl Fn(&Path, &Path) -> Result<()>,
) -> Result<usize> {
    let planned_overwrites: Vec<_> = writes.iter().map(|(_, dest)| dest.is_file()).collect();
    let record = backup.map(|dir| InstallRecord {
        dir,
        name: records::backup_name(dir.file_name().unwrap().to_str().unwrap()),
        keep_originals: true,
        planned_overwrites: &planned_overwrites,
    });
    transact_patch_files(
        root,
        writes,
        &[],
        record,
        |source, target, _| {
            replace(source, target)?;
            file_checksum(target)
        },
        || Ok(()),
    )?;
    Ok(writes.len())
}

enum PatchFileAction<'a> {
    Replace(&'a Path),
    Remove(&'a str),
}

struct Snapshot {
    path: PathBuf,
    checksum: String,
}

fn current_checksum(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(Some(file_checksum(path)?)),
        Ok(_) => Err(anyhow!(
            "Patch destination is not a file: {}",
            path.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn transact_patch_files(
    root: &Path,
    writes: &[(PathBuf, PathBuf)],
    removals: &[(PathBuf, String)],
    record: Option<InstallRecord<'_>>,
    replace: impl Fn(&Path, &Path, Option<&str>) -> Result<String>,
    verify: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let edits: Vec<_> = writes
        .iter()
        .map(|(source, destination)| (PatchFileAction::Replace(source), destination))
        .chain(
            removals
                .iter()
                .map(|(destination, checksum)| (PatchFileAction::Remove(checksum), destination)),
        )
        .collect();
    if edits.is_empty() {
        return verify();
    }
    // A temporary snapshot is required for rollback even when the user opts
    // out of a retained backup. Do not write anything before every copy exists.
    let journal = match &record {
        Some(record) => record.create_journal(root)?,
        None => records::Journal::for_restore(root)?,
    };
    let snapshots = if record.as_ref().is_some_and(|r| r.keep_originals) {
        journal.path().join("record/files")
    } else {
        journal.path().join("files")
    };
    let mut originals = Vec::with_capacity(edits.len());
    for (_, destination) in &edits {
        validate_destination(root, destination)?;
        let snapshot = if target_is_file(destination)? {
            let path = snapshots.join(destination.strip_prefix(root)?);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::copy(destination, &path)?;
            Some(Snapshot {
                checksum: file_checksum(&path)?,
                path,
            })
        } else {
            None
        };
        originals.push(snapshot);
    }
    if let Some(record) = &record {
        record.prepare(root, journal.path(), writes, &originals)?;
    }
    let mut created_dirs = Vec::new();
    let mut applied = Vec::with_capacity(edits.len());
    let mut rollback_errors = Vec::new();
    let mut failure = None;
    for ((action, destination), original) in edits.iter().zip(&originals) {
        let result = (|| {
            validate_destination(root, destination)?;
            let expected = original.as_ref().map(|snapshot| snapshot.checksum.as_str());
            match action {
                PatchFileAction::Remove(checksum) => {
                    let current = current_checksum(destination)?;
                    if current.as_deref() != expected
                        || !current.is_some_and(|hash| hash.eq_ignore_ascii_case(checksum))
                    {
                        return Err(anyhow!(
                            "Patch file changed during restore: {}",
                            destination.display()
                        ));
                    }
                    fs::remove_file(destination)?;
                    Ok(None)
                }
                PatchFileAction::Replace(source) => {
                    let parent = destination
                        .parent()
                        .ok_or_else(|| anyhow!("Invalid patch destination"))?;
                    let missing: Vec<_> = parent.ancestors().take_while(|p| !p.exists()).collect();
                    for dir in missing.into_iter().rev() {
                        fs::create_dir(dir)?;
                        created_dirs.push(dir.to_path_buf());
                    }
                    replace(source, destination, expected).map(Some)
                }
            }
        })();
        match result {
            Ok(after) => applied.push(after),
            Err(error) => {
                failure =
                    Some(error.context(format!("Patch write failed at {}", destination.display())));
                break;
            }
        }
    }
    // Verification runs while the rollback journal is still intact.
    let commit = || {
        verify()?;
        if let Some(record) = &record {
            record.publish(journal.path())?;
        }
        Ok(())
    };
    if let Some(error) = failure.or_else(|| commit().err()) {
        for (((_, dest), original), after) in edits.iter().zip(&originals).zip(&applied).rev() {
            let restored = (|| -> Result<()> {
                validate_destination(root, dest)?;
                if let Some(original) = original {
                    replace_if_unchanged(&original.path, dest, after.as_deref())?;
                    return Ok(());
                }
                if current_checksum(dest)? != *after {
                    return Err(anyhow!(
                        "the file changed outside this transaction and was kept"
                    ));
                }
                if after.is_some() {
                    fs::remove_file(dest)?;
                }
                Ok(())
            })();
            if let Err(error) = restored {
                rollback_errors.push(format!("{}: {}", dest.display(), error));
            }
        }
        for dir in created_dirs.iter().rev() {
            let _ = fs::remove_dir(dir);
        }
        if !rollback_errors.is_empty() {
            let recovery = journal.keep();
            return Err(anyhow!(
                "{error:#}; rollback failed: {}. Recovery files: {}",
                rollback_errors.join("; "),
                recovery.display()
            ));
        }
        return Err(error.context("Patch changes were rolled back"));
    }
    Ok(())
}

fn file_checksum(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

// --------------------------------------------------------------------------
// Archive listing / structure helpers
// --------------------------------------------------------------------------

/// List the archive's file entries, normalized to forward slashes (no dirs).
pub(crate) fn list_archive_files(archive_path: &Path) -> Result<Vec<String>> {
    let scanner = Scanner::new();
    let entries = scanner.list_archive_entries(archive_path)?;
    let mut files = Vec::new();
    let mut seen = BTreeSet::new();
    for entry in entries {
        let entry = entry.replace('\\', "/");
        let entry = entry.strip_prefix("./").unwrap_or(&entry);
        if entry.is_empty()
            || entry.ends_with('/')
            || crate::package_artifacts::is_ignored_package_artifact_archive_path(entry)
        {
            continue;
        }
        let normalized = safe_relative_subpath(entry)?;
        if normalized != entry || normalized.split('/').any(str::is_empty) {
            return Err(anyhow!("Ambiguous archive path: {}", entry));
        }
        if !seen.insert(matching::path_key(&normalized)) {
            return Err(anyhow!("Duplicate archive file: {}", entry));
        }
        files.push(normalized);
    }
    if files.is_empty() {
        return Err(anyhow!("Patch archive contains no files"));
    }
    files.sort();
    Ok(files)
}

/// Every directory path implied by the file list.
fn derive_dirs(files: &[String]) -> BTreeSet<String> {
    let mut dirs = BTreeSet::new();
    for f in files {
        let mut acc = String::new();
        let segments: Vec<&str> = f.split('/').collect();
        // all but the last segment (the file name) are directories
        for seg in &segments[..segments.len().saturating_sub(1)] {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(seg);
            dirs.insert(acc.clone());
        }
    }
    dirs
}

fn strip_offset<'a>(path: &'a str, offset: &str) -> Option<&'a str> {
    if offset.is_empty() {
        Some(path)
    } else {
        path.strip_prefix(&format!("{}/", offset))
    }
}

fn count_under(files: &[String], prefix: &str) -> usize {
    files
        .iter()
        .filter(|f| strip_offset(f, prefix).is_some())
        .count()
}

fn confidence_for(matched: usize, sample: usize) -> Confidence {
    if sample == 0 {
        return Confidence::Low;
    }
    let ratio = matched as f64 / sample as f64;
    if matched >= 5 && ratio >= 0.6 {
        Confidence::High
    } else if matched >= MIN_RECOMMEND_MATCH && ratio >= MIN_RECOMMEND_RATIO {
        Confidence::Medium
    } else {
        Confidence::Low
    }
}

// --------------------------------------------------------------------------
// Aircraft path resolution
// --------------------------------------------------------------------------

/// Immediate sub-directory names used to infer the automatic mappings.
fn immediate_subdirs(dir: &Path) -> Vec<String> {
    let mut subs = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.flatten() {
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                if let Ok(name) = entry.file_name().into_string() {
                    if !name.starts_with('.') {
                        subs.push(name);
                    }
                }
            }
        }
    }
    subs.sort_by_key(|s| s.to_lowercase());
    subs
}

/// Targets are exact library-relative identifiers, never a first basename match.
fn resolve_aircraft_dir_by_name(xplane_path: &str, folder_name: &str) -> Option<PathBuf> {
    let relative = safe_relative_subpath(folder_name).ok()?;
    if relative.is_empty() {
        return None;
    }
    let direct = Path::new(xplane_path).join("Aircraft").join(relative);
    if !direct.is_dir() {
        return None;
    }
    let has_aircraft = fs::read_dir(&direct).ok()?.any(|entry| {
        entry.ok().is_some_and(|entry| {
            entry.path().extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("acf") || ext.eq_ignore_ascii_case("xfma")
            }) && entry.path().is_file()
        })
    });
    has_aircraft.then_some(direct)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn dirs_of(files: &[&str]) -> (Vec<String>, BTreeSet<String>) {
        let files: Vec<String> = files.iter().map(|s| s.to_string()).collect();
        let dirs = derive_dirs(&files);
        (files, dirs)
    }

    #[test]
    fn derive_dirs_builds_full_chain() {
        let (_f, dirs) = dirs_of(&["A/B/c.txt", "A/d.txt"]);
        assert!(dirs.contains("A"));
        assert!(dirs.contains("A/B"));
        assert_eq!(dirs.len(), 2);
    }

    /// Build a minimal on-disk aircraft folder with the given relative files.
    fn make_aircraft(rels: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        for rel in rels {
            let p = dir.path().join(rel);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&p, b"x").unwrap();
        }
        dir
    }

    fn to_owned(files: &[&str]) -> Vec<String> {
        files.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn plan_pw_mod_yields_base_and_liveries() {
        // Installed aircraft already has these files.
        let ac = make_aircraft(&["A321.acf", "objects/fuselage.obj", "systems/hydraulics.txt"]);
        // PW-MOD archive: base content under a two-level wrapper + separate liveries.
        let files = to_owned(&[
            "Toliss321 Base Folder/Base Folder/A321.acf",
            "Toliss321 Base Folder/Base Folder/objects/fuselage.obj",
            "Toliss321 Base Folder/Base Folder/systems/hydraulics.txt",
            "Liveries/PW Repaint/objects/livery.obj",
        ]);
        let dirs = derive_dirs(&files);

        let (mappings, unmapped) = plan_mappings(&files, &dirs, ac.path());

        // Root overlay maps the aligned base folder to the aircraft root.
        let root = mappings.iter().find(|m| m.dest_subpath.is_empty()).unwrap();
        assert_eq!(root.archive_subpath, "Toliss321 Base Folder/Base Folder");
        // Liveries map into <aircraft>/liveries.
        let liveries = mappings
            .iter()
            .find(|m| m.dest_subpath == "liveries")
            .unwrap();
        assert_eq!(liveries.archive_subpath, "Liveries");
        // The wrapper folder is fully covered by the root overlay, not "unmapped".
        assert!(unmapped.is_empty(), "unexpected unmapped: {:?}", unmapped);
        assert_eq!(mappings.len(), 2);
    }

    #[test]
    fn plan_fmod_yields_single_root_overlay() {
        let ac = make_aircraft(&["sounds/engine.wav", "fmod/a319.bank", "A319.acf"]);
        // FMOD sound mod: content at archive root, no wrapper.
        let files = to_owned(&["sounds/engine.wav", "fmod/a319.bank"]);
        let dirs = derive_dirs(&files);

        let (mappings, unmapped) = plan_mappings(&files, &dirs, ac.path());

        assert_eq!(mappings.len(), 1);
        assert_eq!(mappings[0].archive_subpath, "");
        assert_eq!(mappings[0].dest_subpath, "");
        assert!(unmapped.is_empty());
    }

    /// Regression: an FMOD sound patch must align to the aircraft that owns its
    /// *model-specific* sound files, not to one that merely shares the universal
    /// `plugins/xlua` runtime and generic FMOD boilerplate. (Real case: the
    /// SBStudio A321 pack was matched to a LevelUp 737 because the 737 had 7
    /// xlua hits vs the A321's 5 real fmod hits.)
    #[test]
    fn rank_prefers_model_match_over_shared_runtime() {
        // Correct target: ToLiss A321 — owns the model-specific sound files.
        let a321 = make_aircraft(&[
            "fmod/a321.snd",
            "fmod/a321_StdDef.snd",
            "fmod/GUIDs.txt",
            "fmod/Master Bank.bank",
            "fmod/Master Bank.strings.bank",
        ]);
        // Wrong target: LevelUp 737 — only the universal xlua runtime + generic
        // FMOD names overlap (including a legacy xlua/64 copy unique to it).
        let b737 = make_aircraft(&[
            "fmod/GUIDs.txt",
            "fmod/Master Bank.bank",
            "plugins/xlua/64/win.xpl",
            "plugins/xlua/64/lin.xpl",
            "plugins/xlua/64/mac.xpl",
            "plugins/xlua/init.lua",
            "plugins/xlua/win_x64/xlua.xpl",
        ]);
        // A couple more aircraft so the universal FMOD names have realistic df.
        let g1 = make_aircraft(&[
            "fmod/GUIDs.txt",
            "fmod/Master Bank.bank",
            "plugins/xlua/init.lua",
        ]);
        let g2 = make_aircraft(&["fmod/GUIDs.txt", "fmod/Master Bank.bank"]);

        // The SBStudio A321 FMOD patch, wrapped in a versioned top folder.
        let files = to_owned(&[
            "A321_FMOD_SBStudio_v1.4.1/fmod/a321.snd",
            "A321_FMOD_SBStudio_v1.4.1/fmod/a321_StdDef.snd",
            "A321_FMOD_SBStudio_v1.4.1/fmod/CFM.bank",
            "A321_FMOD_SBStudio_v1.4.1/fmod/GUIDs.txt",
            "A321_FMOD_SBStudio_v1.4.1/fmod/Master Bank.bank",
            "A321_FMOD_SBStudio_v1.4.1/fmod/Master Bank.strings.bank",
            "A321_FMOD_SBStudio_v1.4.1/plugins/xlua/64/win.xpl",
            "A321_FMOD_SBStudio_v1.4.1/plugins/xlua/64/lin.xpl",
            "A321_FMOD_SBStudio_v1.4.1/plugins/xlua/64/mac.xpl",
            "A321_FMOD_SBStudio_v1.4.1/plugins/xlua/init.lua",
            "A321_FMOD_SBStudio_v1.4.1/plugins/xlua/win_x64/xlua.xpl",
            "A321_FMOD_SBStudio_v1.4.1/README!!!.txt",
        ]);

        let mk = |folder: &str, dir: &Path| ProbeTarget {
            folder_name: folder.to_string(),
            display_name: folder.to_string(),
            dir: dir.to_path_buf(),
        };
        let targets = vec![
            // 737 listed first so an unstable sort can't accidentally favour the A321.
            mk("737NG_Series_V2", b737.path()),
            mk("ToLissA321_V1p8", a321.path()),
            mk("GenericA", g1.path()),
            mk("GenericB", g2.path()),
        ];

        let det = rank_candidates(&files, &targets).unwrap();

        // The A321 — fewer raw matches (5) but the only *discriminative* ones —
        // must win and be recommended; the 737 (9 raw matches, all noise) must not.
        assert_eq!(
            det.candidates.first().map(|c| c.folder_name.as_str()),
            Some("ToLissA321_V1p8"),
            "expected the A321 to rank first, got: {:?}",
            det.candidates
                .iter()
                .map(|c| &c.folder_name)
                .collect::<Vec<_>>()
        );
        assert_eq!(det.recommended_folder.as_deref(), Some("ToLissA321_V1p8"));
    }

    #[test]
    fn rank_no_recommendation_when_only_universal_files_match() {
        // Two aircraft, both with the same universal FMOD boilerplate only.
        let a = make_aircraft(&["fmod/GUIDs.txt", "fmod/Master Bank.bank"]);
        let b = make_aircraft(&["fmod/GUIDs.txt", "fmod/Master Bank.bank"]);
        // Patch whose only on-disk overlap is those universal names.
        let files = to_owned(&["pack/fmod/GUIDs.txt", "pack/fmod/Master Bank.bank"]);
        let mk = |folder: &str, dir: &Path| ProbeTarget {
            folder_name: folder.to_string(),
            display_name: folder.to_string(),
            dir: dir.to_path_buf(),
        };
        let det = rank_candidates(&files, &[mk("A", a.path()), mk("B", b.path())]).unwrap();
        // Universal files (df == n) score zero, so we must decline to guess.
        assert_eq!(det.recommended_folder, None);
    }

    fn target(name: &str, dir: &Path) -> ProbeTarget {
        ProbeTarget {
            folder_name: name.into(),
            display_name: name.into(),
            dir: dir.to_path_buf(),
        }
    }

    #[test]
    fn full_tree_uses_evidence_beyond_first_200_files() {
        let names: Vec<String> = (0..350)
            .map(|index| format!("objects/{index:03}.obj"))
            .collect();
        let mut patch = names.clone();
        patch.push("systems/z-identity.lua".into());
        let generic = make_aircraft(&names.iter().map(String::as_str).collect::<Vec<_>>());
        let correct = make_aircraft(&patch.iter().map(String::as_str).collect::<Vec<_>>());
        let detected = rank_candidates(
            &patch,
            &[target("A", generic.path()), target("B", correct.path())],
        )
        .unwrap();
        assert_eq!(detected.recommended_folder.as_deref(), Some("B"));
        assert_eq!(detected.candidates[0].matched_count, 351);
        assert_eq!(detected.candidates[0].file_count, 351);
    }

    #[test]
    fn deep_non_landmark_wrappers_and_plugin_scripts_match() {
        let a = make_aircraft(&["plugins/custom/data/model321.lua"]);
        let b = make_aircraft(&["plugins/custom/data/model737.lua"]);
        let files = to_owned(&["one/two/three/four/five/plugins/custom/data/model321.lua"]);
        let detected =
            rank_candidates(&files, &[target("A", a.path()), target("B", b.path())]).unwrap();
        assert_eq!(detected.recommended_folder.as_deref(), Some("A"));
        assert_eq!(
            detected.candidates[0].best_offset,
            "one/two/three/four/five"
        );
    }

    #[test]
    fn single_aircraft_is_recommended_but_zero_overlap_and_ties_are_not() {
        let a = make_aircraft(&["custom/identity.dat"]);
        let files = to_owned(&["wrapper/custom/identity.dat"]);
        assert_eq!(
            rank_candidates(&files, &[target("A", a.path())])
                .unwrap()
                .recommended_folder
                .as_deref(),
            Some("A")
        );
        assert!(
            rank_candidates(&files, &[target("A", a.path()), target("B", a.path())])
                .unwrap()
                .recommended_folder
                .is_none()
        );
        assert!(
            rank_candidates(&to_owned(&["unrelated.dat"]), &[target("A", a.path())])
                .unwrap()
                .recommended_folder
                .is_none()
        );
    }

    #[test]
    fn directories_are_not_file_matches_and_backups_supply_no_evidence() {
        let a = make_aircraft(&["_xfast_patch_backups/session/files/only.dat"]);
        fs::create_dir(a.path().join("fake.acf")).unwrap();
        let files = to_owned(&["fake.acf", "only.dat"]);
        let detected = rank_candidates(&files, &[target("A", a.path())]).unwrap();
        assert_eq!(detected.candidates[0].matched_count, 0);
    }

    #[test]
    fn a_flat_sound_pack_maps_into_the_existing_sound_directory() {
        let correct = make_aircraft(&["fmod/A321.snd", "fmod/A321_HD.snd"]);
        let other = make_aircraft(&["other/A321.snd"]);
        let files = to_owned(&["A321.snd", "A321_HD.snd", "new.bank"]);
        let detected = rank_candidates(
            &files,
            &[target("B", other.path()), target("A", correct.path())],
        )
        .unwrap();
        assert_eq!(detected.recommended_folder.as_deref(), Some("A"));
        assert_eq!(detected.candidates[0].best_destination, "fmod");
        assert_eq!(detected.candidates[0].matched_count, 2);
        let (mappings, _) = plan_mappings(&files, &derive_dirs(&files), correct.path());
        assert_eq!(mappings[0].dest_subpath, "fmod");
        assert_eq!(mappings[0].file_count, 3);
    }

    #[test]
    fn discovery_preserves_nested_identity_and_has_no_depth_limit() {
        let sim = tempfile::tempdir().unwrap();
        for relative in ["VendorA/Demo", "one/two/three/four/VendorB/Demo"] {
            let dir = sim.path().join("Aircraft").join(relative);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("disabled.xfma"), b"x").unwrap();
        }
        let targets = discover(sim.path().to_str().unwrap()).unwrap();
        assert_eq!(targets.len(), 2);
        assert_ne!(targets[0].folder_name, targets[1].folder_name);
        assert!(resolve_aircraft_dir_by_name(sim.path().to_str().unwrap(), "Demo").is_none());
        assert!(resolve_aircraft_dir_by_name(sim.path().to_str().unwrap(), "VendorA").is_none());
    }

    #[test]
    fn nested_liveries_and_uncovered_siblings_remain_visible() {
        let files = to_owned(&[
            "wrapper/base/plane.acf",
            "wrapper/Liveries/Paint/objects/body.obj",
            "wrapper/manual.pdf",
            "readme.txt",
        ]);
        let (mappings, unmapped) =
            plan_at_offset(&files, &derive_dirs(&files), "wrapper/base", "", 1);
        assert_eq!(mappings.len(), 2);
        assert_eq!(mappings[1].archive_subpath, "wrapper/Liveries");
        assert_eq!(unmapped, to_owned(&["readme.txt", "wrapper/manual.pdf"]));
    }

    #[test]
    fn summarize_counts_total_and_overwrites() {
        // Aircraft already has two of the patch's files.
        let ac = make_aircraft(&["fmod/a321.snd", "fmod/Master Bank.bank"]);
        let files = to_owned(&[
            "pack/fmod/a321.snd",         // exists -> overwrite
            "pack/fmod/Master Bank.bank", // exists -> overwrite
            "pack/fmod/CFM.bank",         // new
            "pack/README.txt",            // new
        ]);
        let mappings = vec![PatchMappingInput {
            archive_subpath: "pack".to_string(),
            dest_subpath: String::new(),
        }];
        let s = plan_install_files(&files, ac.path(), &mappings).unwrap();
        assert_eq!(s.len(), 4);
        assert_eq!(s.iter().filter(|file| file.overwrite).count(), 2);
    }

    #[test]
    fn destinations_reject_traversal_and_windows_roots() {
        let ac = make_aircraft(&["plane.acf"]);
        for invalid in [
            "../OtherPlane",
            "objects/../../OtherPlane",
            "//tmp/plane",
            "/../OtherPlane",
            "/C:/Aircraft",
            "/\\server\\share",
            "C:\\Aircraft",
            "C:plane",
            "\\\\server\\share",
            "objects/../plane",
            ".. /OtherPlane",
            "_XFAST_PATCH_BACKUPS/session",
            "_xfast_patch_backups/session",
        ] {
            let mappings = vec![PatchMappingInput {
                archive_subpath: String::new(),
                dest_subpath: invalid.to_string(),
            }];
            assert!(
                plan_install_files(&to_owned(&["plane.acf"]), ac.path(), &mappings).is_err(),
                "accepted {}",
                invalid
            );
        }
    }

    #[test]
    fn mapping_slash_refers_to_the_archive_or_aircraft_root() {
        let ac = make_aircraft(&["fmod/panel.obj"]);
        let files = to_owned(&["pack/panel.obj"]);
        let plan = |source: &str, destination: &str| {
            plan_install_files(
                &files,
                ac.path(),
                &[PatchMappingInput {
                    archive_subpath: source.into(),
                    dest_subpath: destination.into(),
                }],
            )
            .unwrap()
        };
        let rooted = plan("/pack", "/fmod");
        assert_eq!(rooted[0].destination, "fmod/panel.obj");
        assert!(rooted[0].overwrite);
        assert_eq!(plan("/pack", "/")[0].destination, "panel.obj");
        assert_eq!(plan("/", "/")[0].destination, "pack/panel.obj");
        assert!(safe_relative_subpath("/fmod").is_err());
    }

    #[test]
    fn exact_file_mapping_counts_only_selected_file_and_rejects_empty_mapping() {
        let ac = make_aircraft(&["plane.acf"]);
        let files = to_owned(&["plane.acf", "objects/body.obj"]);
        let mapping = PatchMappingInput {
            archive_subpath: "plane.acf".to_string(),
            dest_subpath: String::new(),
        };
        let summary = plan_install_files(&files, ac.path(), &[mapping]).unwrap();
        assert_eq!(summary.len(), 1);
        assert!(summary[0].overwrite);
        let missing = PatchMappingInput {
            archive_subpath: "missing".to_string(),
            dest_subpath: String::new(),
        };
        assert!(plan_install_files(&files, ac.path(), &[missing]).is_err());
    }

    #[test]
    fn late_write_failure_restores_overwrites_and_removes_added_files() {
        let aircraft = make_aircraft(&["original.acf"]);
        let staged = make_aircraft(&["new.acf", "extra.obj", "locked.obj"]);
        let root = aircraft.path();
        let writes = [
            ("new.acf", "original.acf"),
            ("extra.obj", "new/extra.obj"),
            ("locked.obj", "locked.obj"),
        ]
        .map(|(source, destination)| (staged.path().join(source), root.join(destination)));
        fs::write(&writes[0].0, b"changed").unwrap();
        let error = write_patch_files(root, &writes, None, |source, dest| {
            if dest.ends_with("locked.obj") {
                return Err(anyhow!("simulated sharing violation"));
            }
            replace_file(source, dest)
        })
        .unwrap_err();
        assert!(error.to_string().contains("changes were rolled back"));
        assert_eq!(fs::read(root.join("original.acf")).unwrap(), b"x");
        assert!(!root.join("new").exists());
        assert!(!root.join("locked.obj").exists());
    }

    #[test]
    fn backup_restore_preflights_the_entire_session_and_checks_integrity() {
        let ac = make_aircraft(&["one.acf", "two.acf"]);
        let stage = make_aircraft(&["one.acf", "two.acf", "new.obj"]);
        let root = fs::canonicalize(ac.path()).unwrap();
        let writes = ["one.acf", "two.acf", "new.obj"].map(|name| {
            let source = stage.path().join(name);
            fs::write(&source, b"patched").unwrap();
            (source, root.join(name))
        });
        let backup = root.join("_xfast_patch_backups/session");
        assert_eq!(
            write_patch_files(&root, &writes, Some(&backup), replace_file).unwrap(),
            3
        );
        assert_eq!(fs::read(root.join("one.acf")).unwrap(), b"patched");
        fs::write(backup.join("files/two.acf"), b"tampered").unwrap();
        assert!(revert_patch(&backup, false, replace_file).is_err());
        assert!(backup.join("installed.json").is_file());
        assert_eq!(fs::read(root.join("one.acf")).unwrap(), b"patched");
        fs::write(backup.join("files/two.acf"), b"x").unwrap();
        let sibling = backup.with_file_name("another_session");
        fs::create_dir(&sibling).unwrap();
        fs::write(sibling.join("keep.txt"), b"other backup").unwrap();
        let restored = revert_patch(&backup, false, replace_file).unwrap();
        assert_eq!(restored.restored_count, 2);
        assert!(restored.backup_cleanup_error.is_none());
        assert!(!backup.exists());
        assert_eq!(fs::read(sibling.join("keep.txt")).unwrap(), b"other backup");
        assert_eq!(fs::read(root.join("one.acf")).unwrap(), b"x");
        assert_eq!(fs::read(root.join("two.acf")).unwrap(), b"x");
        assert_eq!(fs::read(root.join("new.obj")).unwrap(), b"patched");
    }

    #[cfg(unix)]
    #[test]
    fn destinations_reject_directory_and_file_symlink_escapes() {
        use std::os::unix::fs::symlink;
        let ac = make_aircraft(&["plane.acf"]);
        let outside = make_aircraft(&["plane.acf"]);
        symlink(outside.path(), ac.path().join("linked")).unwrap();
        symlink(
            outside.path().join("plane.acf"),
            ac.path().join("external.acf"),
        )
        .unwrap();
        assert!(validate_destination(ac.path(), &ac.path().join("linked/new.obj")).is_err());
        assert!(validate_destination(ac.path(), &ac.path().join("external.acf")).is_err());
        symlink(ac.path().join("missing"), ac.path().join("dangling")).unwrap();
        assert!(validate_destination(ac.path(), &ac.path().join("dangling/new.obj")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn backup_symlink_escape_is_rejected_before_writing() {
        use std::os::unix::fs::symlink;
        let ac = make_aircraft(&["plane.acf"]);
        let staged = make_aircraft(&["plane.acf"]);
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), ac.path().join("_xfast_patch_backups")).unwrap();
        let backup = ac.path().join("_xfast_patch_backups/session");
        assert!(write_patch_files(
            ac.path(),
            &[(staged.path().join("plane.acf"), ac.path().join("plane.acf"))],
            Some(&backup),
            replace_file
        )
        .is_err());
        assert!(!outside.path().join("session").exists());
    }

    #[test]
    fn task_builder_validates_real_archive_and_retains_aircraft_boundary() {
        use std::io::Write;
        let xplane = tempfile::tempdir().unwrap();
        let aircraft = xplane.path().join("Aircraft/Demo");
        fs::create_dir_all(&aircraft).unwrap();
        fs::write(aircraft.join("plane.acf"), b"original").unwrap();
        let archive = xplane.path().join("patch.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        zip.start_file("plane.acf", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"patch").unwrap();
        zip.finish().unwrap();
        let mapping = |dest: &str, source: &str| {
            vec![PatchMappingInput {
                archive_subpath: source.to_string(),
                dest_subpath: dest.to_string(),
            }]
        };
        let build = |dest: &str, source: &str| {
            build_install_tasks(
                archive.to_str().unwrap(),
                None,
                xplane.path().to_str().unwrap(),
                "Demo",
                mapping(dest, source),
                false,
                None,
            )
        };
        let tasks = build("", "plane.acf").unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].patch_files[0].archive_path, "plane.acf");
        let real_aircraft = fs::canonicalize(&aircraft).unwrap();
        assert_eq!(
            Path::new(tasks[0].patch_aircraft_root.as_ref().unwrap()),
            real_aircraft
        );
        assert!(build("../OtherPlane", "plane.acf").is_err());
        assert!(build("", "missing").is_err());
        assert_eq!(fs::read(aircraft.join("plane.acf")).unwrap(), b"original");

        let staged = tempfile::tempdir().unwrap();
        zip::ZipArchive::new(fs::File::open(&archive).unwrap())
            .unwrap()
            .extract(staged.path())
            .unwrap();
        let sim = xplane.path().to_str().unwrap();
        apply_staged_patch(
            staged.path(),
            &real_aircraft,
            &tasks[0],
            &crate::task_control::TaskControl::new(),
        )
        .unwrap();
        let record = list_aircraft_backups(sim, "Demo").unwrap().pop().unwrap();
        assert_eq!(
            (record.name.as_str(), record.files[0].path.as_str()),
            ("patch", "plane.acf")
        );
        assert!(!record.has_backup);
        assert!(record.preserve_enabled);
        assert!(!real_aircraft
            .join(records::RECORDS_DIR)
            .join(&record.id)
            .join("files")
            .exists());
        assert!(protected_patch_paths(&real_aircraft)
            .unwrap()
            .contains("plane.acf"));
        set_patch_preservation(sim, "Demo", &record.id, false).unwrap();
        assert!(protected_patch_paths(&real_aircraft).unwrap().is_empty());
        assert!(!list_aircraft_backups(sim, "Demo").unwrap()[0].preserve_enabled);
        assert!(restore_aircraft_backup(sim, "Demo", &record.id, true).is_err());
        forget_aircraft_patch(sim, "Demo", &record.id).unwrap();
        assert!(list_aircraft_backups(sim, "Demo").unwrap().is_empty());
        assert_eq!(fs::read(aircraft.join("plane.acf")).unwrap(), b"patch");
    }

    #[test]
    fn conflicting_mappings_are_rejected_before_writes() {
        let aircraft = make_aircraft(&["plane.acf", "occupied/file.obj"]);
        let files = to_owned(&["base/body.obj", "option/body.obj", "base/occupied"]);
        let mapping = |archive: &str, destination: &str| PatchMappingInput {
            archive_subpath: archive.into(),
            dest_subpath: destination.into(),
        };
        assert!(plan_install_files(
            &files,
            aircraft.path(),
            &[mapping("base/body.obj", ""), mapping("option", "")]
        )
        .is_err());
        assert!(plan_install_files(&files, aircraft.path(), &[mapping("base", "")]).is_err());
        assert!(plan_install_files(
            &files,
            aircraft.path(),
            &[mapping("base/body.obj", "plane.acf")]
        )
        .is_err());
    }

    #[test]
    fn acf_patch_matches_a_disabled_variant_and_preserves_its_state() {
        let aircraft = make_aircraft(&["plane.xfma"]);
        let files = to_owned(&["pack/plane.acf"]);
        let detection = rank_candidates(&files, &[target("A", aircraft.path())]).unwrap();
        assert_eq!(detection.recommended_folder.as_deref(), Some("A"));
        let writes = plan_install_files(
            &files,
            aircraft.path(),
            &[PatchMappingInput {
                archive_subpath: "pack".into(),
                dest_subpath: String::new(),
            }],
        )
        .unwrap();
        assert_eq!(writes[0].destination, "plane.xfma");
        assert!(writes[0].overwrite);
    }

    struct ClassificationFixture {
        sim: tempfile::TempDir,
        root: PathBuf,
        archive: PathBuf,
        staged: tempfile::TempDir,
    }

    impl ClassificationFixture {
        fn new(existing: &[&str], members: &[&str]) -> Self {
            use std::io::Write;
            let sim = tempfile::tempdir().unwrap();
            let root = sim.path().join("Aircraft/Demo");
            for relative in std::iter::once(&"anchor.acf").chain(existing) {
                let target = root.join(relative);
                fs::create_dir_all(target.parent().unwrap()).unwrap();
                fs::write(target, b"original").unwrap();
            }
            let root = fs::canonicalize(&root).unwrap();
            let archive = sim.path().join("Patch.zip");
            let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
            for member in members {
                zip.start_file(
                    format!("Wrapper/{member}"),
                    zip::write::SimpleFileOptions::default(),
                )
                .unwrap();
                zip.write_all(b"installed").unwrap();
            }
            zip.finish().unwrap();
            let staged = tempfile::tempdir().unwrap();
            zip::ZipArchive::new(fs::File::open(&archive).unwrap())
                .unwrap()
                .extract(staged.path())
                .unwrap();
            Self {
                sim,
                root,
                archive,
                staged,
            }
        }

        fn task(&self, backup: bool) -> Result<InstallTask> {
            let sim = self.sim.path().to_str().unwrap();
            let mappings = vec![PatchMappingInput {
                archive_subpath: "Wrapper".into(),
                dest_subpath: String::new(),
            }];
            let preview = summarize_install(&self.archive, sim, "Demo", &mappings)?;
            let mut tasks = build_install_tasks(
                self.archive.to_str().unwrap(),
                None,
                sim,
                "Demo",
                mappings,
                backup,
                Some(&preview.plan_id),
            )?;
            Ok(tasks.pop().unwrap())
        }

        fn apply(&self, task: &InstallTask) -> Result<()> {
            apply_staged_patch(
                self.staged.path(),
                &self.root,
                task,
                &crate::task_control::TaskControl::new(),
            )
        }

        fn edit_inventory(&self, id: &str, edit: impl FnOnce(&mut serde_json::Value)) {
            let path = self
                .root
                .join(records::RECORDS_DIR)
                .join(id)
                .join("installed.json");
            let mut json = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            edit(&mut json);
            fs::write(path, serde_json::to_vec(&json).unwrap()).unwrap();
        }
    }

    #[test]
    fn classification_preserves_enabled_root_variant_and_its_original() {
        let fixture = ClassificationFixture::new(&["variant.acf"], &["variant.xfma"]);
        let task = fixture.task(true).unwrap();
        fixture.apply(&task).unwrap();
        let sim = fixture.sim.path().to_str().unwrap();
        let record = list_aircraft_backups(sim, "Demo").unwrap().pop().unwrap();
        assert_eq!(
            record
                .files
                .iter()
                .map(|f| f.path.as_str())
                .collect::<Vec<_>>(),
            ["variant.acf"]
        );
        assert!(record.added_files.unwrap().is_empty());
        assert!(task.patch_files[0].overwrite);
        assert_eq!(
            fs::read(fixture.root.join("variant.acf")).unwrap(),
            b"installed"
        );
        assert!(!fixture.root.join("variant.xfma").exists());
        restore_aircraft_backup(sim, "Demo", &task.id, true).unwrap();
        assert_eq!(
            fs::read(fixture.root.join("variant.acf")).unwrap(),
            b"original"
        );
    }

    #[test]
    fn classification_rejects_both_inputs_for_one_root_variant() {
        let fixture = ClassificationFixture::new(&[], &["variant.acf", "variant.xfma"]);
        assert!(fixture.task(false).is_err());
        assert!(!fixture.root.join("variant.acf").exists());
        assert!(!fixture.root.join("variant.xfma").exists());
        let ambiguous =
            ClassificationFixture::new(&["variant.acf", "variant.xfma"], &["variant.acf"]);
        assert!(ambiguous.task(true).is_err());
    }

    #[test]
    fn classification_nested_extensions_are_distinct_and_restore_independently() {
        let fixture = ClassificationFixture::new(&["extras/variant.xfma"], &["extras/variant.acf"]);
        let task = fixture.task(true).unwrap();
        fixture.apply(&task).unwrap();
        let sim = fixture.sim.path().to_str().unwrap();
        let record = list_aircraft_backups(sim, "Demo").unwrap().pop().unwrap();
        assert_eq!(record.added_files.unwrap(), ["extras/variant.acf"]);
        assert!(record.files.is_empty());
        assert!(!task.patch_files[0].overwrite);
        assert_eq!(
            fs::read(fixture.root.join("extras/variant.xfma")).unwrap(),
            b"original"
        );
        let protected = protected_patch_paths(&fixture.root).unwrap();
        assert!(protected.contains(&patch_path_key("extras/variant.acf")));
        assert!(!protected.contains(&patch_path_key("extras/variant.xfma")));
        restore_aircraft_backup(sim, "Demo", &task.id, true).unwrap();
        assert!(!fixture.root.join("extras/variant.acf").exists());
        assert_eq!(
            fs::read(fixture.root.join("extras/variant.xfma")).unwrap(),
            b"original"
        );
    }

    #[test]
    fn classification_rechecks_variant_that_appears_during_extraction() {
        let fixture = ClassificationFixture::new(&[], &["variant.acf"]);
        let task = fixture.task(true).unwrap();
        assert!(!task.patch_files[0].overwrite);
        fs::write(fixture.root.join("variant.xfma"), b"disabled").unwrap();
        assert!(fixture.apply(&task).is_err());
        assert!(!fixture.root.join("variant.acf").exists());
        assert_eq!(
            fs::read(fixture.root.join("variant.xfma")).unwrap(),
            b"disabled"
        );
        assert!(
            list_aircraft_backups(fixture.sim.path().to_str().unwrap(), "Demo")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn classification_records_presence_for_each_install_even_without_retained_backups() {
        let fixture = ClassificationFixture::new(
            &["objects/same.obj"],
            &["objects/same.obj", "paint/same.obj"],
        );
        let sim = fixture.sim.path().to_str().unwrap();
        let first = fixture.task(false).unwrap();
        fixture.apply(&first).unwrap();
        let first_record = list_aircraft_backups(sim, "Demo").unwrap().pop().unwrap();
        assert!(!first_record.has_backup);
        assert_eq!(first_record.files[0].path, "objects/same.obj");
        assert_eq!(first_record.added_files.unwrap(), ["paint/same.obj"]);
        let second = fixture.task(true).unwrap();
        assert!(second.patch_files.iter().all(|write| write.overwrite));
        fixture.apply(&second).unwrap();
        let records = list_aircraft_backups(sim, "Demo").unwrap();
        assert_eq!(records[0].id, second.id);
        assert_eq!(records[0].files.len(), 2);
        assert!(records[0].added_files.as_ref().unwrap().is_empty());
        restore_aircraft_backup(sim, "Demo", &second.id, true).unwrap();
        let result = restore_aircraft_backup(sim, "Demo", &first.id, true).unwrap();
        assert_eq!((result.skipped_count, result.removed_count), (1, 1));
        assert!(fixture.root.join("objects/same.obj").is_file());
        assert!(!fixture.root.join("paint/same.obj").exists());
    }

    #[test]
    fn classification_incomplete_inventory_cannot_remove_an_overwritten_file() {
        let fixture = ClassificationFixture::new(&["piece.obj"], &["piece.obj"]);
        let task = fixture.task(true).unwrap();
        fixture.apply(&task).unwrap();
        let sim = fixture.sim.path().to_str().unwrap();
        let session = fixture.root.join(records::RECORDS_DIR).join(&task.id);
        fixture.edit_inventory(&task.id, |json| {
            json["files"][0]
                .as_object_mut()
                .unwrap()
                .remove("original")
                .unwrap();
        });
        let outcome = restore_aircraft_backup(sim, "Demo", &task.id, true);
        assert!(
            outcome.is_err(),
            "incomplete classification allowed deletion of an original file"
        );
        assert_eq!(
            fs::read(fixture.root.join("piece.obj")).unwrap(),
            b"installed"
        );
        assert_eq!(
            fs::read(session.join("files/piece.obj")).unwrap(),
            b"original"
        );
        assert!(list_aircraft_backups(sim, "Demo").unwrap()[0]
            .error
            .is_some());
        fixture.edit_inventory(&task.id, |json| {
            json["files"][0]["original"] = serde_json::Value::Null
        });
        assert!(restore_aircraft_backup(sim, "Demo", &task.id, true).is_err());
        assert_eq!(
            fs::read(session.join("files/piece.obj")).unwrap(),
            b"original"
        );
    }

    #[test]
    fn classification_snapshot_must_match_the_reviewed_add_or_overwrite() {
        for was_present in [false, true] {
            let existing = if was_present { &["piece.obj"][..] } else { &[] };
            let fixture = ClassificationFixture::new(existing, &["piece.obj"]);
            let task = fixture.task(false).unwrap();
            let target = fixture.root.join("piece.obj");
            let dir = fixture.root.join(records::RECORDS_DIR).join(&task.id);
            let approved = [task.patch_files[0].overwrite];
            assert_eq!(approved, [was_present]);
            // Simulate the captured snapshot differing from the just-checked preview.
            if was_present {
                fs::remove_file(&target).unwrap();
            } else {
                fs::write(&target, b"outside change").unwrap();
            }
            let writes = [(
                fixture.staged.path().join("Wrapper/piece.obj"),
                target.clone(),
            )];
            let record = InstallRecord {
                dir: &dir,
                name: "Patch",
                keep_originals: false,
                planned_overwrites: &approved,
            };
            let error = transact_patch_files(
                &fixture.root,
                &writes,
                &[],
                Some(record),
                replace_if_unchanged,
                || Ok(()),
            )
            .unwrap_err();
            assert!(error
                .to_string()
                .contains("changed since the patch preview"));
            assert!(!dir.exists());
            if was_present {
                assert!(!target.exists());
            } else {
                assert_eq!(fs::read(target).unwrap(), b"outside change");
            }
        }
    }

    #[test]
    fn classification_old_additions_never_remove_an_identical_preexisting_root_model() {
        for legacy in [false, true] {
            let fixture = ClassificationFixture::new(&[], &["variant.xfma"]);
            let task = fixture.task(true).unwrap();
            fixture.apply(&task).unwrap();
            let session = fixture.root.join(records::RECORDS_DIR).join(&task.id);
            if legacy {
                let hash = file_checksum(&fixture.root.join("variant.xfma")).unwrap();
                fs::write(
                    session.join("manifest_legacy.json"),
                    serde_json::to_vec(&serde_json::json!({
                        "entries": [], "added_files": [{"path": "variant.xfma", "checksum": hash}]
                    }))
                    .unwrap(),
                )
                .unwrap();
                fs::remove_file(session.join("installed.json")).unwrap();
            } else {
                fixture.edit_inventory(&task.id, |json| json["version"] = 1.into());
            }
            // An earlier installer could create the disabled name alongside an
            // identical active original. Only the added file has since been removed.
            fs::write(fixture.root.join("variant.acf"), b"installed").unwrap();
            fs::remove_file(fixture.root.join("variant.xfma")).unwrap();
            let result = restore_aircraft_backup(
                fixture.sim.path().to_str().unwrap(),
                "Demo",
                &task.id,
                true,
            )
            .unwrap();
            assert_eq!((result.removed_count, result.skipped_count), (0, 1));
            assert_eq!(
                fs::read(fixture.root.join("variant.acf")).unwrap(),
                b"installed"
            );
        }
    }

    #[test]
    fn classification_newly_added_root_model_can_be_removed_after_disabling_it() {
        let fixture = ClassificationFixture::new(&[], &["variant.acf"]);
        let task = fixture.task(false).unwrap();
        fixture.apply(&task).unwrap();
        fs::rename(
            fixture.root.join("variant.acf"),
            fixture.root.join("variant.xfma"),
        )
        .unwrap();
        let result =
            restore_aircraft_backup(fixture.sim.path().to_str().unwrap(), "Demo", &task.id, true)
                .unwrap();
        assert_eq!((result.removed_count, result.skipped_count), (1, 0));
        assert!(!fixture.root.join("variant.xfma").exists());
    }

    #[test]
    fn classification_historical_paired_inventory_restores_both_physical_names_separately() {
        let fixture = ClassificationFixture::new(&["variant.acf"], &["variant.acf", "other.obj"]);
        let task = fixture.task(true).unwrap();
        fixture.apply(&task).unwrap();
        // Earlier versions accepted both physical forms in the same mapping.
        fixture.edit_inventory(&task.id, |json| {
            json["version"] = 1.into();
            let files = json["files"].as_array_mut().unwrap();
            let added = files.iter_mut().find(|f| f["path"] == "other.obj").unwrap();
            added["path"] = "variant.xfma".into();
        });
        fs::remove_file(fixture.root.join("other.obj")).unwrap();
        let result =
            restore_aircraft_backup(fixture.sim.path().to_str().unwrap(), "Demo", &task.id, true)
                .unwrap();
        assert_eq!((result.restored_count, result.removed_count), (1, 0));
        assert_eq!(
            fs::read(fixture.root.join("variant.acf")).unwrap(),
            b"original"
        );
        assert!(!fixture.root.join("variant.xfma").exists());
    }

    #[test]
    fn preview_reflects_the_selected_destination_for_each_mapping() {
        let ac = make_aircraft(&["objects/deep/v2/panel.obj", "objects/deep/v2/old.obj"]);
        let files = to_owned(&["base/panel.obj", "base/new.obj", "extras/readme.txt"]);
        let planned = plan_patch(
            &files,
            ac.path(),
            &[
                PatchMappingInput {
                    archive_subpath: "base".into(),
                    dest_subpath: "objects/deep/v2".into(),
                },
                PatchMappingInput {
                    archive_subpath: "extras/readme.txt".into(),
                    dest_subpath: "custom/another/deep/folder".into(),
                },
            ],
        )
        .unwrap();
        assert_eq!(planned.writes.len(), 3);
        assert_eq!(planned.previews[0].file_count, 2);
        assert_eq!(planned.previews[0].overwrite_count, 1);
        assert!(planned.previews[0].destination_exists);
        assert_eq!(planned.previews[1].file_count, 1);
        assert_eq!(planned.previews[1].overwrite_count, 0);
        assert!(!planned.previews[1].destination_exists);
        assert!(matching::uncovered(&files, &planned.archive_prefixes).is_empty());
    }

    #[test]
    fn mapping_memory_keys_follow_archive_layout_and_aircraft() {
        use std::io::Write;

        let fixture = tempfile::tempdir().unwrap();
        let xplane = fixture.path().to_str().unwrap();
        for folder in ["A321", "A321-copy"] {
            let aircraft = fixture.path().join("Aircraft").join(folder);
            for relative in ["objects/nested/two/three", "_xfast_patch_backups/session"] {
                fs::create_dir_all(aircraft.join(relative)).unwrap();
            }
            fs::write(aircraft.join("A321.acf"), b"acf").unwrap();
        }
        let archive = |name: &str, entry: &str| {
            let path = fixture.path().join(name);
            let mut writer = zip::ZipWriter::new(fs::File::create(&path).unwrap());
            writer
                .start_file(entry, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(name.as_bytes()).unwrap();
            writer.finish().unwrap();
            path
        };
        let first = archive("first.zip", "base/patch.obj");
        let copy = archive("copy.zip", "base/patch.obj");
        let changed = archive("changed.zip", "base/other.obj");
        let plan = infer_mappings(&first, xplane, "A321").unwrap();
        assert!(plan
            .aircraft_directories
            .contains(&"objects/nested/two/three".to_string()));
        assert!(plan
            .aircraft_directories
            .iter()
            .all(|dir| !dir.starts_with("_xfast_patch_backups")));
        assert_eq!(
            plan.mapping_key,
            infer_mappings(&copy, xplane, "A321").unwrap().mapping_key
        );
        assert_ne!(
            plan.mapping_key,
            infer_mappings(&changed, xplane, "A321")
                .unwrap()
                .mapping_key
        );
        assert_ne!(
            plan.mapping_key,
            infer_mappings(&first, xplane, "A321-copy")
                .unwrap()
                .mapping_key
        );
    }

    #[test]
    fn zip_preview_and_one_task_apply_multiple_mappings_and_restore() {
        use std::io::Write;
        let sim = tempfile::tempdir().unwrap();
        let aircraft = sim.path().join("Aircraft/Vendor/Demo");
        fs::create_dir_all(&aircraft).unwrap();
        fs::write(aircraft.join("plane.acf"), b"original").unwrap();
        fs::write(aircraft.join("unrelated.obj"), b"untouched").unwrap();
        let archive = sim.path().join("patch.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        for file in [
            "bundle/base/plane.acf",
            "bundle/Liveries/New/objects/body.obj",
            "bundle/README.txt",
            "__MACOSX/._plane.acf",
        ] {
            zip.start_file(file, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"payload").unwrap();
        }
        zip.finish().unwrap();
        let sim = sim.path().to_str().unwrap();
        let folder = "Vendor/Demo";
        let detected = detect_target_aircraft(&archive, sim).unwrap();
        assert_eq!(detected.recommended_folder.as_deref(), Some(folder));
        let inferred = infer_mappings(&archive, sim, folder).unwrap();
        assert_eq!(inferred.unmapped, to_owned(&["bundle/README.txt"]));
        let mappings: Vec<_> = inferred
            .suggested_mappings
            .into_iter()
            .map(|mapping| PatchMappingInput {
                archive_subpath: mapping.archive_subpath,
                dest_subpath: mapping.dest_subpath,
            })
            .collect();
        let preview = summarize_install(&archive, sim, folder, &mappings).unwrap();
        assert_eq!((preview.total_files, preview.overwrite_count), (2, 1));
        let prepare = || {
            build_install_tasks(
                archive.to_str().unwrap(),
                None,
                sim,
                folder,
                mappings.clone(),
                true,
                Some(&preview.plan_id),
            )
        };
        let livery = aircraft.join("liveries/New/objects/body.obj");
        fs::create_dir_all(livery.parent().unwrap()).unwrap();
        fs::write(&livery, b"external change").unwrap();
        assert!(prepare().is_err());
        fs::remove_file(&livery).unwrap();
        let tasks = prepare().unwrap();
        assert_eq!(tasks.len(), 1);
        let task = &tasks[0];
        let staged = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(&aircraft).unwrap();
        let control = crate::task_control::TaskControl::new();
        assert!(apply_staged_patch(staged.path(), &root, task, &control).is_err());
        assert_eq!(fs::read(root.join("plane.acf")).unwrap(), b"original");
        zip::ZipArchive::new(fs::File::open(&archive).unwrap())
            .unwrap()
            .extract(staged.path())
            .unwrap();
        control.request_skip_current();
        assert!(apply_staged_patch(staged.path(), &root, task, &control).is_err());
        assert_eq!(fs::read(root.join("plane.acf")).unwrap(), b"original");
        control.reset_skip();
        apply_staged_patch(staged.path(), &root, task, &control).unwrap();
        assert_eq!(fs::read(&livery).unwrap(), b"payload");
        assert_eq!(fs::read(root.join("plane.acf")).unwrap(), b"payload");
        assert_eq!(fs::read(root.join("unrelated.obj")).unwrap(), b"untouched");
        assert!(!root.join("README.txt").exists());
        let backup = Path::new(task.patch_backup_dir.as_ref().unwrap());
        assert_eq!(
            restore_aircraft_backup(
                sim,
                folder,
                backup.file_name().unwrap().to_str().unwrap(),
                false
            )
            .unwrap()
            .restored_count,
            1
        );
        assert_eq!(fs::read(root.join("plane.acf")).unwrap(), b"original");
        assert_eq!(fs::read(&livery).unwrap(), b"payload");
    }

    #[test]
    fn restores_a_legacy_backup_without_a_checksum() {
        let aircraft =
            make_aircraft(&["plane.acf", "_xfast_patch_backups/session/files/plane.acf"]);
        let root = fs::canonicalize(aircraft.path()).unwrap();
        let session = root.join("_xfast_patch_backups/session");
        fs::write(root.join("plane.acf"), b"patched").unwrap();
        let manifest = serde_json::json!({
            "patch": "old",
            "entries": [{ "backup": session.join("files/plane.acf"), "original": root.join("plane.acf") }],
        });
        fs::write(
            session.join("manifest_legacy.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        assert!(revert_patch(&session, true, replace_file).is_err());
        assert_eq!(fs::read(root.join("plane.acf")).unwrap(), b"patched");
        assert_eq!(
            revert_patch(&session, false, replace_file)
                .unwrap()
                .restored_count,
            1
        );
        assert_eq!(fs::read(root.join("plane.acf")).unwrap(), b"x");
    }

    #[test]
    fn model_and_layout_align_an_engine_pack_with_no_existing_assets() {
        let a321 = make_aircraft(&["a321.acf", "objects/engines.obj"]);
        let a346 = make_aircraft(&["a346.acf", "objects/engines.obj"]);
        let other = make_aircraft(&["b777.acf", "docs/MANUAL.pdf"]);
        let files = to_owned(&[
            "MANUAL.pdf",
            "Toliss321 Base Folder/objects/CFM56/cfm56_l_engine.obj",
            "Toliss321 Base Folder/objects/CFM56/particles/CFM-Particles.pss",
            "TolissA321 Liveries/Delta/objects/CFM56/cfm_l_engine.dds",
            "TolissA321 Liveries/Lufthansa Grey/objects/CFM56/cfm_l_engine.dds",
        ]);
        let targets = [
            target("777", other.path()),
            target("A346", a346.path()),
            target("A321", a321.path()),
        ];
        let detection = rank_candidates(&files, &targets).unwrap();
        assert_eq!(detection.recommended_folder.as_deref(), Some("A321"));
        assert_eq!(detection.candidates[0].matched_count, 0);
        let (mappings, unmapped) = build_mapping_plan(
            &files,
            &derive_dirs(&files),
            &detection.candidates[0],
            &immediate_subdirs(a321.path()),
        );
        assert_eq!(unmapped, to_owned(&["MANUAL.pdf"]));
        assert_eq!(mappings.len(), 2);
        let inputs: Vec<_> = mappings
            .into_iter()
            .map(|mapping| PatchMappingInput {
                archive_subpath: mapping.archive_subpath,
                dest_subpath: mapping.dest_subpath,
            })
            .collect();
        let writes = plan_install_files(&files, a321.path(), &inputs).unwrap();
        assert_eq!(
            writes
                .iter()
                .map(|write| write.destination.as_str())
                .collect::<Vec<_>>(),
            [
                "liveries/Delta/objects/CFM56/cfm_l_engine.dds",
                "liveries/Lufthansa Grey/objects/CFM56/cfm_l_engine.dds",
                "objects/CFM56/cfm56_l_engine.obj",
                "objects/CFM56/particles/CFM-Particles.pss",
            ]
        );
        assert!(writes.iter().all(|write| !write.overwrite));
        let mut duplicate = targets.into_iter().collect::<Vec<_>>();
        duplicate.push(target("A321 copy", a321.path()));
        assert!(rank_candidates(&files, &duplicate)
            .unwrap()
            .recommended_folder
            .is_none());
    }

    #[test]
    fn aligned_overwrite_still_installs_independent_new_branches() {
        let a321 = make_aircraft(&[
            "a321.acf",
            "objects/engines.obj",
            "liveries/Delta/objects/CFM56/cfm_l_engine.dds",
        ]);
        let files = to_owned(&[
            "Release/Toliss321 Base Folder/objects/CFM56/cfm56_l_engine.obj",
            "Release/TolissA321 Liveries/Delta/objects/CFM56/cfm_l_engine.dds",
            "Release/TolissA321 Liveries/Delta/objects/CFM56/cfm_r_engine.dds",
        ]);
        let (mappings, unmapped) = plan_mappings(&files, &derive_dirs(&files), a321.path());
        assert!(unmapped.is_empty());
        let inputs: Vec<_> = mappings
            .into_iter()
            .map(|mapping| PatchMappingInput {
                archive_subpath: mapping.archive_subpath,
                dest_subpath: mapping.dest_subpath,
            })
            .collect();
        let writes = plan_install_files(&files, a321.path(), &inputs).unwrap();
        assert_eq!(writes.len(), 3);
        let overwritten: Vec<_> = writes
            .iter()
            .filter(|write| write.overwrite)
            .map(|write| write.destination.as_str())
            .collect();
        assert_eq!(
            overwritten,
            ["liveries/Delta/objects/CFM56/cfm_l_engine.dds"]
        );
        assert!(writes
            .iter()
            .any(|write| write.destination == "objects/CFM56/cfm56_l_engine.obj"));
    }

    #[test]
    fn a_manual_or_generic_layout_does_not_identify_an_aircraft() {
        let aircraft = make_aircraft(&["a321.acf", "objects/body.obj", "docs/MANUAL.pdf"]);
        let files = to_owned(&["MANUAL.pdf", "Generic Pack/objects/extra.obj"]);
        let result = rank_candidates(&files, &[target("A321", aircraft.path())]).unwrap();
        assert!(result.recommended_folder.is_none());
        assert_eq!(result.candidates[0].matched_count, 0);
    }

    #[test]
    fn lists_backup_contents_by_aircraft_and_restores_the_selected_session() {
        let sim = tempfile::tempdir().unwrap();
        let xplane = sim.path().to_str().unwrap();
        let root = sim.path().join("Aircraft/Vendor/Demo");
        let other = sim.path().join("Aircraft/Other/Demo");
        for aircraft in [&root, &other] {
            fs::create_dir_all(aircraft).unwrap();
            fs::write(aircraft.join("plane.acf"), b"aircraft").unwrap();
        }
        let root = fs::canonicalize(root).unwrap();
        assert!(list_aircraft_backups(xplane, "Vendor/Demo")
            .unwrap()
            .is_empty());
        let staged = make_aircraft(&["one.obj", "two.obj"]);
        let dest = root.join("objects/body.obj");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, b"stock").unwrap();
        fs::write(staged.path().join("one.obj"), b"first patch").unwrap();
        let backup_root = root.join("_xfast_patch_backups");
        let old_id = "old_patch_a1b2c3d4";
        let new_id = "new_patch_39d05131-85f7-4c6c-9d94-3aa25b981ad2";
        for (id, source, seconds) in [
            (old_id, "one.obj", 1_700_000_000),
            (new_id, "two.obj", 1_700_000_100),
        ] {
            let session = backup_root.join(id);
            write_patch_files(
                &root,
                &[(staged.path().join(source), dest.clone())],
                Some(&session),
                replace_file,
            )
            .unwrap();
            let manifest = session.join("installed.json");
            let mut record: serde_json::Value =
                serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
            record["timestamp"] = serde_json::json!(seconds * 1000u64);
            fs::write(manifest, serde_json::to_vec(&record).unwrap()).unwrap();
        }
        fs::create_dir(backup_root.join(".tmpunpublished")).unwrap();
        let broken = backup_root.join("broken");
        fs::create_dir(&broken).unwrap();
        fs::write(broken.join("manifest_patch.json"), b"invalid json").unwrap();
        let backups = list_aircraft_backups(xplane, "Vendor/Demo").unwrap();
        assert_eq!(backups.len(), 3);
        assert_eq!(backups[0].id, "broken");
        assert!(backups[0].error.is_some());
        assert_eq!(backups[1].id, new_id);
        assert_eq!(backups[1].timestamp, Some(1_700_000_100_000));
        assert_eq!(backups[1].name, "new_patch");
        assert_eq!(backups[1].files[0].path, "objects/body.obj");
        assert_eq!(backups[1].files[0].size_bytes, 11);
        assert_eq!(backups[2].id, old_id);
        assert_eq!(backups[2].name, "old_patch");
        assert!(list_aircraft_backups(xplane, "Other/Demo")
            .unwrap()
            .is_empty());
        assert!(restore_aircraft_backup(xplane, "Other/Demo", new_id, false).is_err());
        assert!(restore_aircraft_backup(xplane, "Vendor/Demo", "../broken", false).is_err());
        assert!(restore_aircraft_backup(xplane, "Vendor/Demo", "broken", false).is_err());
        assert!(restore_aircraft_backup(xplane, "Vendor/Demo", new_id, false).is_err());
        forget_aircraft_patch(xplane, "Vendor/Demo", "broken").unwrap();
        assert!(restore_aircraft_backup(xplane, "Vendor/Demo", old_id, false).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"x");
        assert_eq!(
            restore_aircraft_backup(xplane, "Vendor/Demo", new_id, false)
                .unwrap()
                .restored_count,
            1
        );
        assert_eq!(fs::read(&dest).unwrap(), b"first patch");
        assert_eq!(
            restore_aircraft_backup(xplane, "Vendor/Demo", old_id, false)
                .unwrap()
                .restored_count,
            1
        );
        assert_eq!(fs::read(&dest).unwrap(), b"stock");
    }

    #[test]
    fn restore_can_remove_only_unchanged_added_files() {
        let aircraft = make_aircraft(&["plane.acf", "untouched.obj"]);
        let root = fs::canonicalize(aircraft.path()).unwrap();
        let staged = make_aircraft(&[
            "plane.acf",
            "extras/added.obj",
            "extras/changed.obj",
            "extras/absent.obj",
        ]);
        fs::write(staged.path().join("plane.acf"), b"patched plane").unwrap();
        let files = [
            "plane.acf",
            "extras/added.obj",
            "extras/changed.obj",
            "extras/absent.obj",
        ];
        let writes = files.map(|file| (staged.path().join(file), root.join(file)));
        let backup = root.join("_xfast_patch_backups/session");
        write_patch_files(&root, &writes, Some(&backup), replace_file).unwrap();
        fs::write(
            root.join("extras/changed.obj"),
            b"modified outside the patch",
        )
        .unwrap();
        fs::remove_file(root.join("extras/absent.obj")).unwrap();
        let remove = revert_patch(&backup, true, replace_file).unwrap();
        assert_eq!(
            (
                remove.restored_count,
                remove.removed_count,
                remove.skipped_count
            ),
            (1, 1, 1)
        );
        assert!(remove.backup_cleanup_error.is_none());
        assert!(!backup.exists());
        assert!(!root.join("extras/added.obj").exists());
        assert_eq!(
            fs::read(root.join("extras/changed.obj")).unwrap(),
            b"modified outside the patch"
        );
        assert_eq!(fs::read(root.join("untouched.obj")).unwrap(), b"x");
    }

    #[test]
    fn an_add_only_patch_has_a_listed_backup_and_can_be_undone() {
        let sim = tempfile::tempdir().unwrap();
        let root = sim.path().join("Aircraft/Test");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("plane.acf"), b"original").unwrap();
        let root = fs::canonicalize(root).unwrap();
        let staged = make_aircraft(&["new.obj"]);
        let writes = [(staged.path().join("new.obj"), root.join("new.obj"))];
        let session = root.join("_xfast_patch_backups/session");
        write_patch_files(&root, &writes, Some(&session), replace_file).unwrap();
        let xplane = sim.path().to_str().unwrap();
        let backups = list_aircraft_backups(xplane, "Test").unwrap();
        assert_eq!(backups.len(), 1);
        assert!(backups[0].files.is_empty());
        assert_eq!(backups[0].added_files.as_deref().unwrap(), ["new.obj"]);
        assert!(backups[0].error.is_none());
        assert!(restore_aircraft_backup(xplane, "Test", "session", false).is_err());
        assert!(session.is_dir());
        let removed = restore_aircraft_backup(xplane, "Test", "session", true).unwrap();
        assert_eq!((removed.restored_count, removed.removed_count), (0, 1));
        assert!(removed.backup_cleanup_error.is_none());
        assert!(!session.exists());
        assert!(!root.join("new.obj").exists());
    }

    #[test]
    fn failed_cleanup_rolls_back_prior_removals_and_restores() {
        let aircraft = make_aircraft(&["plane.acf", "first.obj", "second.obj"]);
        let root = aircraft.path();
        let staged = make_aircraft(&["plane.acf"]);
        fs::write(staged.path().join("plane.acf"), b"restored version").unwrap();
        let writes = [(staged.path().join("plane.acf"), root.join("plane.acf"))];
        let first = root.join("first.obj");
        let removals = [
            (first.clone(), file_checksum(&first).unwrap()),
            (root.join("second.obj"), "invalidated checksum".into()),
        ];
        assert!(
            transact_patch_files(root, &writes, &removals, None, replace_if_unchanged, || Ok(
                ()
            ))
            .is_err()
        );
        for file in ["plane.acf", "first.obj", "second.obj"] {
            assert_eq!(fs::read(root.join(file)).unwrap(), b"x");
        }
    }

    #[test]
    fn failed_post_restore_verification_rolls_back_and_keeps_the_backup() {
        let aircraft = make_aircraft(&["plane.acf"]);
        let root = fs::canonicalize(aircraft.path()).unwrap();
        let staged = make_aircraft(&["plane.acf", "added.obj"]);
        fs::write(staged.path().join("plane.acf"), b"patched").unwrap();
        let backup = root.join("_xfast_patch_backups/session");
        let writes =
            ["plane.acf", "added.obj"].map(|name| (staged.path().join(name), root.join(name)));
        write_patch_files(&root, &writes, Some(&backup), replace_file).unwrap();

        let error = revert_patch(&backup, true, |_, destination| {
            // Simulate a successful write that produced different bytes.
            fs::write(destination, b"different bytes")?;
            Ok(())
        })
        .unwrap_err();
        assert!(format!("{error:#}").contains("Restored file failed verification"));
        assert_eq!(fs::read(root.join("plane.acf")).unwrap(), b"patched");
        assert_eq!(fs::read(root.join("added.obj")).unwrap(), b"x");
        assert_eq!(fs::read(backup.join("files/plane.acf")).unwrap(), b"x");
        assert!(backup.join("installed.json").is_file());

        let result = revert_patch(&backup, true, replace_file).unwrap();
        assert!(result.backup_cleanup_error.is_none());
        assert_eq!(fs::read(root.join("plane.acf")).unwrap(), b"x");
        assert!(!root.join("added.obj").exists());
        assert!(!backup.exists());
    }

    #[test]
    fn changed_overwrite_keeps_the_whole_backup_and_toggled_acf_restores_in_place() {
        let sim = tempfile::tempdir().unwrap();
        let root = sim.path().join("Aircraft/Test");
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let sim = sim.path().to_str().unwrap();
        fs::write(root.join("plane.acf"), b"stock").unwrap();
        fs::write(root.join("object.obj"), b"stock object").unwrap();
        let stage = make_aircraft(&["plane.acf", "object.obj", "new.txt"]);
        let writes =
            ["plane.acf", "object.obj", "new.txt"].map(|n| (stage.path().join(n), root.join(n)));
        let session = root.join(records::RECORDS_DIR).join("patch");
        write_patch_files(&root, &writes, Some(&session), replace_file).unwrap();
        fs::rename(root.join("plane.acf"), root.join("plane.xfma")).unwrap();
        fs::write(root.join("object.obj"), b"manual edit").unwrap();
        let error = restore_aircraft_backup(sim, "Test", "patch", true).unwrap_err();
        assert!(format!("{error:#}").contains("object.obj"));
        assert_eq!(fs::read(root.join("plane.xfma")).unwrap(), b"x");
        assert_eq!(fs::read(root.join("new.txt")).unwrap(), b"x");
        assert!(session.join("files/object.obj").is_file());
        fs::write(root.join("object.obj"), b"x").unwrap();
        let result = restore_aircraft_backup(sim, "Test", "patch", true).unwrap();
        assert_eq!((result.restored_count, result.removed_count), (2, 1));
        assert!(!root.join("plane.acf").exists());
        assert_eq!(fs::read(root.join("plane.xfma")).unwrap(), b"stock");
    }

    #[test]
    fn snapshot_restores_a_missing_last_acf_and_a_racing_new_file_is_kept() {
        let sim = tempfile::tempdir().unwrap();
        let root = sim.path().join("Aircraft/Test");
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let sim = sim.path().to_str().unwrap();
        fs::write(root.join("plane.acf"), b"stock").unwrap();
        fs::write(root.join("first.obj"), b"stock object").unwrap();
        let stage = make_aircraft(&["plane.acf", "first.obj"]);
        let writes = ["first.obj", "plane.acf"].map(|n| (stage.path().join(n), root.join(n)));
        let dir = root.join(records::RECORDS_DIR).join("patch");
        write_patch_files(&root, &writes, Some(&dir), replace_file).unwrap();
        fs::remove_file(root.join("plane.acf")).unwrap();
        assert!(has_aircraft_records(&root));
        assert_eq!(list_aircraft_backups(sim, "Test").unwrap().len(), 1);
        let error = revert_patch(&dir, false, |source, dest| {
            if dest.ends_with("first.obj") {
                fs::write(root.join("plane.acf"), b"racing pilot edit")?;
            }
            replace_file(source, dest)
        })
        .unwrap_err();
        assert!(format!("{error:#}").contains("appeared"));
        assert_eq!(
            fs::read(root.join("plane.acf")).unwrap(),
            b"racing pilot edit"
        );
        assert_eq!(fs::read(root.join("first.obj")).unwrap(), b"x");
        fs::remove_file(root.join("plane.acf")).unwrap();
        restore_aircraft_backup(sim, "Test", "patch", false).unwrap();
        assert_eq!(fs::read(root.join("plane.acf")).unwrap(), b"stock");
        assert!(!has_aircraft_records(&root));
    }

    #[test]
    fn duplicate_legacy_references_restore_the_same_snapshot_once_after_a_move() {
        let sim = tempfile::tempdir().unwrap();
        let root = sim.path().join("Aircraft/Old");
        let dir = root.join(records::RECORDS_DIR).join("legacy");
        fs::create_dir_all(dir.join("files")).unwrap();
        fs::write(root.join("plane.acf"), b"mod").unwrap();
        fs::write(dir.join("files/plane.acf"), b"stock").unwrap();
        let entry = serde_json::json!({
            "backup": dir.join("files/plane.acf"), "original": root.join("plane.acf")
        });
        let manifest = serde_json::to_vec(&serde_json::json!({"entries":[entry]})).unwrap();
        for name in ["manifest_first.json", "manifest_second.json"] {
            fs::write(dir.join(name), &manifest).unwrap();
        }
        let moved = root.with_file_name("Moved");
        fs::rename(root, &moved).unwrap();
        let sim = sim.path().to_str().unwrap();
        let records = list_aircraft_backups(sim, "Moved").unwrap();
        assert!(records[0].legacy);
        assert_eq!(records[0].files.len(), 1);
        assert_eq!(
            restore_aircraft_backup(sim, "Moved", "legacy", false)
                .unwrap()
                .restored_count,
            1
        );
        assert_eq!(fs::read(moved.join("plane.acf")).unwrap(), b"stock");
    }

    #[test]
    fn overlapping_patches_keep_either_protected_claim_and_restore_only_in_stack_order() {
        let sim = tempfile::tempdir().unwrap();
        let root = sim.path().join("Aircraft/Test");
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let sim = sim.path().to_str().unwrap();
        fs::write(root.join("jet.acf"), b"base").unwrap();
        let stage = make_aircraft(&["payload"]);
        let catalog = root.join(records::RECORDS_DIR);
        let first = catalog.join(".tmpOlder_76bf132e");
        let second = catalog.join(".xfast-install-Newer_76bf132f");
        write_patch_files(
            &root,
            &[(stage.path().join("payload"), root.join("jet.acf"))],
            Some(&first),
            replace_file,
        )
        .unwrap();
        fs::rename(root.join("jet.acf"), root.join("jet.xfma")).unwrap();
        write_patch_files(
            &root,
            &[(stage.path().join("payload"), root.join("jet.xfma"))],
            Some(&second),
            replace_file,
        )
        .unwrap();
        let latest = list_aircraft_backups(sim, "Test").unwrap();
        assert_eq!(latest.len(), 2);
        assert_eq!(
            latest[1].blocked_by.as_deref(),
            Some(".xfast-install-Newer")
        );
        assert!(revert_patch(&first, false, replace_file).is_err());
        set_patch_preservation(sim, "Test", &latest[0].id, false).unwrap();
        assert!(protected_patch_paths(&root).unwrap().contains("jet.acf"));
        set_patch_preservation(sim, "Test", &latest[1].id, false).unwrap();
        assert!(protected_patch_paths(&root).unwrap().is_empty());
        revert_patch(&second, false, replace_file).unwrap();
        revert_patch(&first, false, replace_file).unwrap();
        assert_eq!(fs::read(root.join("jet.xfma")).unwrap(), b"base");
        assert!(!root.join("jet.acf").exists());
    }

    #[test]
    fn missing_and_corrupt_manifests_fail_closed_until_explicitly_forgotten() {
        let sim = tempfile::tempdir().unwrap();
        let root = sim.path().join("Aircraft/Test");
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let sim = sim.path().to_str().unwrap();
        fs::write(root.join("jet.acf"), b"stock").unwrap();
        let dir = root.join(records::RECORDS_DIR).join("some_patch_1234abcd");
        fs::create_dir_all(&dir).unwrap();
        assert!(protected_patch_paths(&root).is_err());
        fs::write(dir.join("installed.json"), b"truncated").unwrap();
        assert!(list_aircraft_backups(sim, "Test").unwrap()[0]
            .error
            .is_some());
        assert!(protected_patch_paths(&root).is_err());
        forget_aircraft_patch(sim, "Test", "some_patch_1234abcd").unwrap();
        assert!(protected_patch_paths(&root).unwrap().is_empty());
        assert_eq!(fs::read(root.join("jet.acf")).unwrap(), b"stock");
    }

    #[test]
    fn records_follow_a_moved_aircraft_and_no_backup_restore_removes_only_unchanged_additions() {
        let sim = tempfile::tempdir().unwrap();
        let root = sim.path().join("Aircraft/Old");
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let sim_path = sim.path().to_str().unwrap();
        fs::write(root.join("jet.acf"), b"stock").unwrap();
        let stage = make_aircraft(&["jet.acf", "added", "edited"]);
        let writes = ["jet.acf", "added", "edited"].map(|n| (stage.path().join(n), root.join(n)));
        let dir = root.join(records::RECORDS_DIR).join("sound");
        let record = InstallRecord {
            dir: &dir,
            name: "Sound work v2",
            keep_originals: false,
            planned_overwrites: &[true, false, false],
        };
        transact_patch_files(
            &root,
            &writes,
            &[],
            Some(record),
            replace_if_unchanged,
            || Ok(()),
        )
        .unwrap();
        let moved = root.with_file_name("Moved");
        fs::rename(&root, &moved).unwrap();
        fs::write(moved.join("edited"), b"owner edit").unwrap();
        let sessions = list_aircraft_backups(sim_path, "Moved").unwrap();
        assert_eq!(sessions[0].name, "Sound work v2");
        assert!(!sessions[0].has_backup);
        let result = restore_aircraft_backup(sim_path, "Moved", "sound", true).unwrap();
        assert_eq!(
            (
                result.restored_count,
                result.removed_count,
                result.skipped_count
            ),
            (0, 1, 2)
        );
        assert!(list_aircraft_backups(sim_path, "Moved").unwrap().is_empty());
        assert_eq!(fs::read(moved.join("edited")).unwrap(), b"owner edit");
        assert_eq!(fs::read(moved.join("jet.acf")).unwrap(), b"x");
        assert!(!moved.join("added").exists());
    }

    #[test]
    fn failed_install_never_publishes_and_an_interrupted_install_can_recover_without_opt_in_backups(
    ) {
        let sim = tempfile::tempdir().unwrap();
        let root = sim.path().join("Aircraft/Test");
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let sim = sim.path().to_str().unwrap();
        fs::write(root.join("jet.acf"), b"stock").unwrap();
        let stage = make_aircraft(&["jet.acf", "addition.txt", "last.txt"]);
        let writes =
            ["jet.acf", "addition.txt", "last.txt"].map(|n| (stage.path().join(n), root.join(n)));
        let dir = root.join(records::RECORDS_DIR).join("custom");
        let record = || InstallRecord {
            dir: &dir,
            name: "custom pack",
            keep_originals: false,
            planned_overwrites: &[true, false, false],
        };
        let error = transact_patch_files(
            &root,
            &writes,
            &[],
            Some(record()),
            |source, dest, expected| {
                if dest.ends_with("last.txt") {
                    return Err(anyhow!("simulated write refusal"));
                }
                replace_if_unchanged(source, dest, expected)
            },
            || Ok(()),
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("rolled back"));
        assert!(list_aircraft_backups(sim, "Test").unwrap().is_empty());
        assert_eq!(fs::read(root.join("jet.acf")).unwrap(), b"stock");
        assert!(!root.join("addition.txt").exists());

        let journal = record().create_journal(&root).unwrap();
        let original = journal.path().join("files/jet.acf");
        fs::create_dir_all(original.parent().unwrap()).unwrap();
        fs::copy(root.join("jet.acf"), &original).unwrap();
        record()
            .prepare(
                &root,
                journal.path(),
                &writes,
                &[
                    Some(Snapshot {
                        checksum: file_checksum(&original).unwrap(),
                        path: original,
                    }),
                    None,
                    None,
                ],
            )
            .unwrap();
        for (source, dest) in &writes[..2] {
            fs::copy(source, dest).unwrap();
        }
        let journal = journal.keep();
        let session = list_aircraft_backups(sim, "Test").unwrap().pop().unwrap();
        assert!(session.interrupted && session.has_backup && session.preserve_enabled);
        assert_eq!(session.name, "custom pack");
        assert_eq!(protected_patch_paths(&root).unwrap().len(), 3);
        assert!(set_patch_preservation(sim, "Test", &session.id, false).is_err());
        assert!(restore_aircraft_backup(sim, "Test", &session.id, false).is_err());
        let recovered = restore_aircraft_backup(sim, "Test", &session.id, true).unwrap();
        assert_eq!((recovered.restored_count, recovered.removed_count), (1, 1));
        assert!(!journal.exists());
        assert_eq!(fs::read(root.join("jet.acf")).unwrap(), b"stock");
        assert!(!root.join("addition.txt").exists());
    }

    #[test]
    fn rollback_keeps_a_subsequent_external_edit_and_the_original_recovery_copy() {
        let sim = tempfile::tempdir().unwrap();
        let root = sim.path().join("Aircraft/Test");
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let sim = sim.path().to_str().unwrap();
        fs::write(root.join("jet.acf"), b"original").unwrap();
        let stage = make_aircraft(&["jet.acf", "later"]);
        let writes = ["jet.acf", "later"].map(|rel| (stage.path().join(rel), root.join(rel)));
        let dest = root.join(records::RECORDS_DIR).join("attempt");
        let record = InstallRecord {
            dir: &dest,
            name: "Attempt",
            keep_originals: false,
            planned_overwrites: &[true, false],
        };
        let error = transact_patch_files(
            &root,
            &writes,
            &[],
            Some(record),
            |source, target, expected| {
                if target.ends_with("later") {
                    return Err(anyhow!("cannot write the subsequent file"));
                }
                let written = replace_if_unchanged(source, target, expected)?;
                fs::write(target, b"new external edit")?;
                Ok(written)
            },
            || Ok(()),
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("Recovery files"));
        assert_eq!(
            fs::read(root.join("jet.acf")).unwrap(),
            b"new external edit"
        );
        assert!(!dest.exists());
        let session = list_aircraft_backups(sim, "Test").unwrap().pop().unwrap();
        assert!(session.interrupted && !session.cleanup_only);
        assert_eq!(
            fs::read(
                root.join(records::RECORDS_DIR)
                    .join(&session.id)
                    .join("files/jet.acf")
            )
            .unwrap(),
            b"original"
        );
        assert!(restore_aircraft_backup(sim, "Test", &session.id, true).is_err());
        fs::rename(root.join("jet.acf"), root.join("edited-copy")).unwrap();
        restore_aircraft_backup(sim, "Test", &session.id, true).unwrap();
        assert_eq!(fs::read(root.join("jet.acf")).unwrap(), b"original");
        assert_eq!(
            fs::read(root.join("edited-copy")).unwrap(),
            b"new external edit"
        );
    }

    #[test]
    fn abandoned_workspaces_are_explicitly_removable_without_blocking_protection_or_restoration() {
        let sim = tempfile::tempdir().unwrap();
        let root = sim.path().join("Aircraft/Test");
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let sim = sim.path().to_str().unwrap();
        fs::write(root.join("jet.acf"), b"stock").unwrap();
        let base = root.join(records::RECORDS_DIR);
        let dest = base.join("published");
        let record = InstallRecord {
            dir: &dest,
            name: "Patch",
            keep_originals: false,
            planned_overwrites: &[false],
        };
        let abandoned = record.create_journal(&root).unwrap();
        assert!(list_aircraft_backups(sim, "Test").unwrap().is_empty());
        fs::write(abandoned.path().join("keep-until-confirmed"), b"recovery").unwrap();
        let before_writes = abandoned.keep();
        let restore = records::Journal::for_restore(&root).unwrap().keep();
        let journal = record.create_journal(&root).unwrap();
        let stage = make_aircraft(&["addition"]);
        let source = stage.path().join("addition");
        let target = root.join("addition");
        record
            .prepare(
                &root,
                journal.path(),
                &[(source.clone(), target.clone())],
                &[None],
            )
            .unwrap();
        replace_if_unchanged(&source, &target, None).unwrap();
        record.publish(journal.path()).unwrap();
        let after_commit = journal.keep();
        let unrelated = base.join(".xfast-restore-unmanaged");
        fs::create_dir(&unrelated).unwrap();
        fs::write(unrelated.join("personal"), b"owner").unwrap();
        let sessions = list_aircraft_backups(sim, "Test").unwrap();
        assert_eq!(sessions.len(), 4);
        assert_eq!(sessions.iter().filter(|s| s.cleanup_only).count(), 3);
        assert!(sessions
            .iter()
            .find(|s| !s.cleanup_only)
            .unwrap()
            .blocked_by
            .is_none());
        assert!(protected_patch_paths(&root).unwrap().contains("addition"));
        assert!(forget_aircraft_patch(sim, "Test", ".xfast-restore-unmanaged").is_err());
        restore_aircraft_backup(sim, "Test", "published", true).unwrap();
        assert!(!target.exists());
        assert!(protected_patch_paths(&root).unwrap().is_empty());
        assert!(list_aircraft_backups(sim, "Test")
            .unwrap()
            .iter()
            .all(|s| s.cleanup_only));
        for path in [before_writes, restore, after_commit] {
            forget_aircraft_patch(sim, "Test", path.file_name().unwrap().to_str().unwrap())
                .unwrap();
            assert!(!path.exists());
        }
        assert_eq!(fs::read(unrelated.join("personal")).unwrap(), b"owner");
        assert!(list_aircraft_backups(sim, "Test").unwrap().is_empty());
    }
}
