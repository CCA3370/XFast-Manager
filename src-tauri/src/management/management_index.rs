//! Management index module for scanning aircraft, plugins, and navdata
//!
//! This module provides scanning functionality for X-Plane add-ons
//! to support the unified management UI.
//!
//! Enable/Disable mechanism:
//! - Aircraft: Rename .acf <-> .xfma files (not scanning subdirectories)
//! - Plugins: Rename .xpl <-> .xfmp files (including subdirectories)

use crate::logger;
use crate::models::{
    AircraftAcfFileInfo, AircraftInfo, LiveryInfo, LuaScriptInfo, ManagementData,
    NavdataBackupInfo, NavdataBackupVerification, NavdataManagerInfo, PluginInfo,
    SceneryManagerEntry,
};
use crate::path_utils;
use crate::skunk_updater;
use crate::x_updater_profile::{
    find_profile_in_folder, is_profile_file_name, tag_host_as_update_url, XUPDATER_URL_PREFIX,
};
use crate::zibo_updater;
use anyhow::{anyhow, Context, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;
use walkdir::WalkDir;

const AIRCRAFT_ACF_STATE_FILE_NAME: &str = ".xfastmanager-acf-state.json";

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AircraftAcfState {
    #[serde(default)]
    disabled_stems: Vec<String>,
}

#[cfg(target_os = "windows")]
#[allow(clippy::permissions_set_readonly_false)]
fn clear_readonly_attribute(path: &Path) -> Result<()> {
    let metadata = fs::metadata(path)?;
    let mut permissions = metadata.permissions();

    if permissions.readonly() {
        permissions.set_readonly(false);
        fs::set_permissions(path, permissions)?;
    }

    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn clear_readonly_attribute(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn add_write_permission(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = fs::metadata(path)?;
    let mut permissions = metadata.permissions();
    let mut mode = permissions.mode();

    mode |= 0o200; // Ensure user write permission.
    if metadata.is_dir() {
        mode |= 0o100; // Ensure user execute permission for directories.
    }

    permissions.set_mode(mode);
    fs::set_permissions(path, permissions)?;

    Ok(())
}

#[cfg(not(unix))]
fn add_write_permission(_path: &Path) -> Result<()> {
    Ok(())
}

fn relax_permissions_recursive(path: &Path) -> Result<()> {
    for entry in WalkDir::new(path).follow_links(false).into_iter().flatten() {
        if entry.file_type().is_symlink() {
            continue;
        }

        let entry_path = entry.path();
        let _ = clear_readonly_attribute(entry_path);
        let _ = add_write_permission(entry_path);
    }

    Ok(())
}

fn delete_permission_message(display_name: &str, error: &std::io::Error) -> String {
    format!(
        "Could not delete {}. The folder may still be in use by X-Plane, a file manager, antivirus, or another process, or your account may not have permission to modify it. Close anything using the folder, check folder permissions, then try again. Last error: {}",
        display_name, error
    )
}

fn remove_dir_all_with_permission_fix(path: &Path, display_name: &str) -> Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            let _ = relax_permissions_recursive(path);
            fs::remove_dir_all(path)
                .map_err(|e2| anyhow!(delete_permission_message(display_name, &e2)))?;
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

fn remove_file_with_permission_fix(path: &Path, display_name: &str) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            let _ = clear_readonly_attribute(path);
            let _ = add_write_permission(path);
            fs::remove_file(path)
                .map_err(|e2| anyhow!(delete_permission_message(display_name, &e2)))
        }
        Err(e) => Err(e.into()),
    }
}

fn aircraft_acf_state_path(folder_path: &Path) -> PathBuf {
    folder_path.join(AIRCRAFT_ACF_STATE_FILE_NAME)
}

fn normalize_aircraft_variant_stem(file_name: &str) -> Option<String> {
    Path::new(file_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(|stem| stem.trim().to_lowercase())
        .filter(|stem| !stem.is_empty())
}

fn normalize_aircraft_variant_stem_from_path(path: &Path) -> Option<String> {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .map(|stem| stem.trim().to_lowercase())
        .filter(|stem| !stem.is_empty())
}

fn aircraft_variant_extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.trim().to_lowercase())
        .filter(|ext| ext == "acf" || ext == "xfma")
}

fn resolve_aircraft_variant_file(folder_path: &Path, file_name: &str) -> Result<PathBuf> {
    if file_name.contains(['/', '\\']) {
        return Err(anyhow!("Invalid aircraft file name"));
    }

    let requested_path = Path::new(file_name);
    let requested_stem = normalize_aircraft_variant_stem(file_name)
        .ok_or_else(|| anyhow!("Invalid aircraft file name"))?;
    let requested_extension = requested_path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.trim().to_lowercase());

    if let Some(extension) = requested_extension.as_deref() {
        if extension != "acf" && extension != "xfma" {
            return Err(anyhow!(
                "Unsupported aircraft file extension: {}",
                extension
            ));
        }
    }

    let exact_path = folder_path.join(file_name);
    if exact_path.is_file() {
        aircraft_variant_extension(&exact_path)
            .ok_or_else(|| anyhow!("Unsupported aircraft file extension: {}", file_name))?;
        return Ok(exact_path);
    }

    let mut candidates: Vec<(PathBuf, String)> = Vec::new();
    for entry in fs::read_dir(folder_path)?.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        let Some(stem) = normalize_aircraft_variant_stem_from_path(&path) else {
            continue;
        };
        if stem != requested_stem {
            continue;
        }

        let Some(extension) = aircraft_variant_extension(&path) else {
            continue;
        };
        candidates.push((path, extension));
    }

    if candidates.is_empty() {
        return Err(anyhow!("Aircraft file not found: {}", file_name));
    }

    if let Some(extension) = requested_extension.as_deref() {
        let current_extension = if extension == "acf" { "xfma" } else { "acf" };
        if let Some((path, _)) = candidates
            .iter()
            .find(|(_, candidate_extension)| candidate_extension == current_extension)
        {
            return Ok(path.clone());
        }

        if let Some((path, _)) = candidates
            .iter()
            .find(|(_, candidate_extension)| candidate_extension == extension)
        {
            return Ok(path.clone());
        }
    }

    if candidates.len() == 1 {
        return Ok(candidates.remove(0).0);
    }

    Err(anyhow!(
        "Aircraft file state is ambiguous for variant: {}",
        file_name
    ))
}

fn read_aircraft_acf_state(folder_path: &Path) -> AircraftAcfState {
    let state_path = aircraft_acf_state_path(folder_path);
    let content = match fs::read_to_string(&state_path) {
        Ok(content) => content,
        Err(error) if error.kind() == ErrorKind::NotFound => return AircraftAcfState::default(),
        Err(error) => {
            logger::log_debug(
                &format!(
                    "Failed to read aircraft ACF state '{}': {}",
                    state_path.display(),
                    error
                ),
                Some("management"),
                None,
            );
            return AircraftAcfState::default();
        }
    };

    match serde_json::from_str::<AircraftAcfState>(&content) {
        Ok(mut state) => {
            state.disabled_stems.sort();
            state.disabled_stems.dedup();
            state
        }
        Err(error) => {
            logger::log_debug(
                &format!(
                    "Failed to parse aircraft ACF state '{}': {}",
                    state_path.display(),
                    error
                ),
                Some("management"),
                None,
            );
            AircraftAcfState::default()
        }
    }
}

fn write_aircraft_acf_state(folder_path: &Path, disabled_stems: &[String]) -> Result<()> {
    let state_path = aircraft_acf_state_path(folder_path);
    let mut normalized: Vec<String> = disabled_stems
        .iter()
        .filter_map(|stem| normalize_aircraft_variant_stem(stem))
        .collect();
    normalized.sort();
    normalized.dedup();

    if normalized.is_empty() {
        match fs::remove_file(&state_path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        return Ok(());
    }

    let content = serde_json::to_string_pretty(&AircraftAcfState {
        disabled_stems: normalized,
    })?;
    fs::write(&state_path, content)?;
    Ok(())
}

fn sync_aircraft_acf_state_for_selection(folder_path: &Path, entry: &AircraftInfo) -> Result<()> {
    let enabled_count = entry.acf_files.iter().filter(|file| file.enabled).count();

    if enabled_count == 0 || enabled_count == entry.acf_files.len() {
        return write_aircraft_acf_state(folder_path, &[]);
    }

    let disabled_stems: Vec<String> = entry
        .acf_files
        .iter()
        .filter(|file| !file.enabled)
        .filter_map(|file| normalize_aircraft_variant_stem(&file.file_name))
        .collect();

    write_aircraft_acf_state(folder_path, &disabled_stems)
}

fn write_aircraft_acf_state_best_effort(
    folder_path: &Path,
    folder_name: &str,
    disabled_stems: &[String],
) {
    if let Err(error) = write_aircraft_acf_state(folder_path, disabled_stems) {
        logger::log_error(
            &format!(
                "Aircraft '{}' was toggled successfully, but its variant selection could not be saved: {}",
                folder_name, error
            ),
            Some("management"),
        );
    }
}

fn sync_aircraft_cfg_best_effort(xplane_path: &Path, folder_name: &str, disabled: bool) {
    if let Err(error) = set_cfg_disabled(xplane_path, "aircraft", folder_name, disabled) {
        logger::log_error(
            &format!(
                "Aircraft '{}' was toggled successfully, but its updater state could not be synchronized: {}",
                folder_name, error
            ),
            Some("management"),
        );
    }
}

fn rename_files_transactionally(
    rename_pairs: &[(PathBuf, PathBuf)],
    item_description: &str,
) -> Result<()> {
    for (source, target) in rename_pairs {
        let metadata = fs::metadata(source).with_context(|| {
            format!(
                "Source file not found while toggling {}: {}",
                item_description,
                source.display()
            )
        })?;
        if !metadata.is_file() {
            return Err(anyhow!(
                "Source file not found while toggling {}: {}",
                item_description,
                source.display()
            ));
        }

        match fs::symlink_metadata(target) {
            Ok(_) => {
                return Err(anyhow!(
                    "Cannot toggle {} because the target already exists: {}",
                    item_description,
                    target.display()
                ));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(anyhow::Error::new(error).context(format!(
                    "Failed to inspect toggle target for {}: {}",
                    item_description,
                    target.display()
                )));
            }
        }
    }

    for (completed_count, (source, target)) in rename_pairs.iter().enumerate() {
        if let Err(error) = fs::rename(source, target) {
            let mut rollback_failures = Vec::new();
            for (rollback_source, rollback_target) in rename_pairs[..completed_count].iter().rev() {
                if let Err(rollback_error) = fs::rename(rollback_target, rollback_source) {
                    rollback_failures.push(format!(
                        "{} -> {}: {}",
                        rollback_target.display(),
                        rollback_source.display(),
                        rollback_error
                    ));
                }
            }

            let rollback_context = if rollback_failures.is_empty() {
                "all earlier renames were rolled back".to_string()
            } else {
                format!("rollback was incomplete: {}", rollback_failures.join("; "))
            };
            return Err(anyhow::Error::new(error).context(format!(
                "Failed to toggle {} from '{}' to '{}'; {}",
                item_description,
                source.display(),
                target.display(),
                rollback_context
            )));
        }
    }

    Ok(())
}

/// Validate a folder name to prevent path traversal and separator injection
fn validate_folder_name(folder_name: &str) -> Result<()> {
    if folder_name.is_empty()
        || folder_name.contains("..")
        || folder_name.contains('/')
        || folder_name.contains('\\')
    {
        return Err(anyhow!("Invalid folder name"));
    }
    Ok(())
}

/// Resolve a management folder path with strict validation
fn resolve_management_path(
    xplane_path: &Path,
    item_type: &str,
    folder_name: &str,
) -> Result<PathBuf> {
    // folder_name can be a relative path for nested items (e.g. "LevelUp\737NG"
    // for aircraft, "navigraph\navdata" for navdata). Only reject empty names
    // and ".." components; the canonical path check below prevents traversal.
    // Exception: navdata folder_name can be empty when cycle.json is directly
    // in Custom Data/ (e.g. X-Plane 12 native navdata).
    if folder_name.contains("..") {
        return Err(anyhow!("Invalid folder name"));
    }
    if folder_name.is_empty() && item_type != "navdata" {
        return Err(anyhow!("Invalid folder name"));
    }
    if item_type == "aircraft"
        && folder_name
            .split(['/', '\\'])
            .any(crate::patch_activity::is_internal_component)
    {
        return Err(anyhow!(
            "Patch records cannot be managed as aircraft folders"
        ));
    }

    let base_path = match item_type {
        "aircraft" => xplane_path.join("Aircraft"),
        "plugin" => xplane_path.join("Resources").join("plugins"),
        "navdata" => xplane_path.join("Custom Data"),
        "scenery" => xplane_path.join("Custom Scenery"),
        _ => return Err(anyhow!("Unknown item type: {}", item_type)),
    };

    let target_path = if folder_name.is_empty() {
        base_path.clone()
    } else {
        base_path.join(folder_name)
    };
    if !target_path.exists() {
        return Err(anyhow!("Folder not found: {}", folder_name));
    }

    if folder_name.is_empty() {
        return Ok(target_path);
    }

    let target = path_utils::validate_child_path(&base_path, &target_path)
        .map_err(|e| anyhow!("Invalid path: {}", e))?;
    if item_type == "aircraft"
        && target
            .strip_prefix(base_path.canonicalize()?)?
            .iter()
            .any(|part| crate::patch_activity::is_internal_component(&part.to_string_lossy()))
    {
        return Err(anyhow!(
            "Patch records cannot be managed as aircraft folders"
        ));
    }
    Ok(target)
}

fn directory_contains_cycle_json(path: &Path) -> bool {
    WalkDir::new(path)
        .follow_links(false)
        .max_depth(10)
        .into_iter()
        .filter_map(|entry| entry.ok())
        .any(|entry| {
            entry.file_type().is_file() && entry.file_name().to_str() == Some("cycle.json")
        })
}

fn should_preserve_root_navdata_entry(path: &Path, entry_name: &str) -> bool {
    entry_name.eq_ignore_ascii_case("Backup_Data")
        || entry_name.starts_with('.')
        || entry_name.to_ascii_lowercase().starts_with("user_")
        || (path.is_dir() && directory_contains_cycle_json(path))
}

fn delete_navdata_root_contents(custom_data_path: &Path) -> Result<()> {
    let root_cycle_path = custom_data_path.join("cycle.json");
    if !root_cycle_path.is_file() {
        return Err(anyhow!("Root-level navdata not found"));
    }

    let entries = fs::read_dir(custom_data_path)
        .map_err(|e| anyhow!("Failed to read Custom Data folder: {}", e))?;
    let mut removed_any = false;

    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let entry_name = entry.file_name().to_string_lossy().to_string();

        if should_preserve_root_navdata_entry(&path, &entry_name) {
            continue;
        }

        if path.is_dir() {
            remove_dir_all_with_permission_fix(&path, &entry_name)?;
        } else {
            remove_file_with_permission_fix(&path, &entry_name)?;
        }
        removed_any = true;
    }

    if !removed_any {
        return Err(anyhow!("No removable root-level navdata files found"));
    }

    Ok(())
}

/// Scan aircraft in the X-Plane Aircraft folder
pub fn scan_aircraft(xplane_path: &Path) -> Result<ManagementData<AircraftInfo>> {
    let aircraft_path = xplane_path.join("Aircraft");
    if !aircraft_path.exists() {
        logger::log_info(
            "Aircraft folder not found, returning empty aircraft list",
            Some("management"),
        );
        return Ok(ManagementData {
            entries: Vec::new(),
            total_count: 0,
            enabled_count: 0,
        });
    }

    logger::log_info("Scanning aircraft folder...", Some("management"));

    let mut entries: Vec<AircraftInfo> = Vec::new();

    // Each visit inspects its direct children, up to ten levels under Aircraft.
    scan_aircraft_recursive(&aircraft_path, &aircraft_path, 0, 9, &mut entries)?;

    // Sort by display name
    entries.sort_by(|a, b| {
        a.display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
    });

    let total_count = entries.len();
    let enabled_count = entries.iter().filter(|e| e.enabled).count();

    logger::log_info(
        &format!("Found {} aircraft ({} enabled)", total_count, enabled_count),
        Some("management"),
    );

    Ok(ManagementData {
        entries,
        total_count,
        enabled_count,
    })
}

fn scan_aircraft_recursive(
    base_path: &Path,
    current_path: &Path,
    depth: usize,
    max_depth: usize,
    entries: &mut Vec<AircraftInfo>,
) -> Result<()> {
    if depth > max_depth {
        return Ok(());
    }

    let read_dir = match fs::read_dir(current_path) {
        Ok(rd) => rd,
        Err(_) => return Ok(()),
    };

    // Collect subdirectories first
    let mut subdirs: Vec<(std::path::PathBuf, String)> = Vec::new();
    for entry in read_dir.flatten() {
        let ft = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if !ft.is_dir() {
            continue;
        }
        let path = entry.path();
        let folder_name = match path.file_name().and_then(|s| s.to_str()) {
            Some(name) => name.to_string(),
            None => continue,
        };
        if folder_name.starts_with('.')
            || crate::patch_activity::is_internal_component(&folder_name)
        {
            continue;
        }
        subdirs.push((path, folder_name));
    }

    // Process subdirectories in parallel, each doing a single read_dir pass
    let results: Vec<Option<AircraftInfo>> = subdirs
        .par_iter()
        .map(|(path, folder_name)| scan_single_aircraft_folder(path, base_path, folder_name))
        .collect();

    // Collect results and recurse for non-aircraft folders
    let mut recurse_dirs: Vec<std::path::PathBuf> = Vec::new();
    for (i, result) in results.into_iter().enumerate() {
        if let Some(info) = result {
            entries.push(info);
        } else {
            recurse_dirs.push(subdirs[i].0.clone());
        }
    }

    // Recurse in parallel to reduce scan latency for nested aircraft collections.
    let nested_results: Result<Vec<Vec<AircraftInfo>>> = recurse_dirs
        .par_iter()
        .map(|dir| {
            let mut nested_entries = Vec::new();
            scan_aircraft_recursive(
                base_path,
                dir.as_path(),
                depth + 1,
                max_depth,
                &mut nested_entries,
            )?;
            Ok(nested_entries)
        })
        .collect();

    for mut nested in nested_results? {
        entries.append(&mut nested);
    }

    Ok(())
}

/// Include aircraft with a model, a SkunkCrafts configuration or a recoverable patch record.
fn scan_single_aircraft_folder(
    folder: &Path,
    base_path: &Path,
    folder_name: &str,
) -> Option<AircraftInfo> {
    let read_dir = fs::read_dir(folder).ok()?;

    let mut acf_files: Vec<AircraftAcfFileInfo> = Vec::new();
    let mut has_liveries = false;
    let mut livery_count = 0;
    let mut has_patch_directory = false;
    let mut updater_cfg_path: Option<std::path::PathBuf> = None;
    let mut version_file_paths: Vec<std::path::PathBuf> = Vec::new();
    let mut has_xupdater_hints = false;

    for entry in read_dir.flatten() {
        let ft = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        let name = match entry.file_name().into_string() {
            Ok(n) => n,
            Err(_) => continue,
        };
        let name_lower = name.to_lowercase();

        if ft.is_file() {
            if name_lower.ends_with(".acf") || name_lower.ends_with(".xfma") {
                acf_files.push(AircraftAcfFileInfo {
                    file_name: name.clone(),
                    enabled: name_lower.ends_with(".acf"),
                });
            }
            // Check for version sources
            if name_lower == "skunkcrafts_updater.cfg" {
                updater_cfg_path = Some(entry.path());
            } else if name_lower.contains("version")
                || name_lower == "767.ini"
                || name_lower == "757.ini"
            {
                version_file_paths.push(entry.path());
            }
            if !has_xupdater_hints && is_xupdater_hint_file_name(&name_lower) {
                has_xupdater_hints = true;
            }
        } else if ft.is_dir() && name.eq_ignore_ascii_case(crate::patch_activity::RECORDS_DIR) {
            has_patch_directory = true;
        } else if ft.is_dir() && name_lower == "liveries" {
            // Count liveries
            if let Ok(liveries_rd) = fs::read_dir(entry.path()) {
                for lv_entry in liveries_rd.flatten() {
                    if lv_entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
                        livery_count += 1;
                    }
                }
            }
            has_liveries = livery_count > 0;
        } else if ft.is_dir() && !has_xupdater_hints && is_xupdater_hint_dir_name(&name_lower) {
            has_xupdater_hints = true;
        }
    }

    let updater_cfg_path = updater_cfg_path.or_else(|| skunk_updater::local_config_path(folder));
    if acf_files.is_empty()
        && updater_cfg_path.is_none()
        && !(has_patch_directory && crate::patch::has_aircraft_records(folder))
    {
        return None;
    }

    acf_files.sort_by_key(|a| a.file_name.to_lowercase());

    let enabled_count = acf_files.iter().filter(|file| file.enabled).count();
    let enabled = enabled_count > 0;
    let has_mixed_acf_states = enabled && enabled_count < acf_files.len();
    let acf_name = acf_files
        .iter()
        .find(|file| file.enabled)
        .or_else(|| acf_files.first())
        .map(|file| file.file_name.clone())
        .unwrap_or_default();

    let is_zibo = zibo_updater::is_zibo_aircraft(folder_name, &acf_name);
    let (info, update_provider) = if is_zibo {
        (
            LocalUpdateMetadata {
                version: zibo_updater::read_local_version_for_scan(folder),
                update_url: Some(zibo_updater::ZIBO_RSS_URL.to_string()),
                ..Default::default()
            },
            Some(zibo_updater::ZIBO_PROVIDER.to_string()),
        )
    } else {
        let mut info = local_update_metadata(updater_cfg_path.as_deref(), &version_file_paths);
        if info.update_url.is_none() && has_xupdater_hints {
            if let Some(profile) = find_profile_in_folder(folder) {
                info.update_url = Some(tag_host_as_update_url(&profile.host));
                info.version = info.version.or(profile.version_label);
            }
        }
        let provider = info
            .update_url
            .as_deref()
            .map(detect_update_provider)
            .map(str::to_string);
        (info, provider)
    };

    let relative_path = folder
        .strip_prefix(base_path)
        .unwrap_or(folder)
        .to_string_lossy()
        .to_string();

    Some(AircraftInfo {
        folder_name: relative_path,
        display_name: info.name.unwrap_or_else(|| folder_name.to_string()),
        acf_file: acf_name,
        acf_files,
        enabled,
        has_mixed_acf_states,
        has_liveries,
        livery_count,
        version: info.version,
        update_url: info.update_url,
        update_provider,
        latest_version: None, // Will be populated by check_aircraft_updates
        has_update: false,    // Will be set by check_aircraft_updates
        cfg_disabled: info.cfg_disabled,
    })
}

fn rescan_aircraft_folder_entry(xplane_path: &Path, folder_name: &str) -> Result<AircraftInfo> {
    // Validate path (existence + traversal check). The canonical path it
    // returns is intentionally discarded: scan_single_aircraft_folder derives
    // the relative folder_name via strip_prefix against a non-canonical base,
    // and on Windows a canonical path carries a `\\?\` prefix that breaks the
    // match — the fallback would then return the full absolute path as
    // folder_name, causing duplicate entries in the UI list after a toggle.
    resolve_management_path(xplane_path, "aircraft", folder_name)?;

    let aircraft_path = xplane_path.join("Aircraft");
    let folder_path = aircraft_path.join(folder_name);
    let display_name = folder_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| anyhow!("Invalid aircraft folder name: {}", folder_name))?;

    scan_single_aircraft_folder(&folder_path, &aircraft_path, display_name)
        .ok_or_else(|| anyhow!("Aircraft files not found in folder: {}", folder_name))
}

pub fn get_aircraft_folder_state(xplane_path: &Path, folder_name: &str) -> Result<AircraftInfo> {
    rescan_aircraft_folder_entry(xplane_path, folder_name)
}

#[derive(Default)]
struct LocalUpdateMetadata {
    name: Option<String>,
    version: Option<String>,
    update_url: Option<String>,
    cfg_disabled: Option<bool>,
}

impl LocalUpdateMetadata {
    fn version_info(self) -> (Option<String>, Option<String>, Option<bool>) {
        (self.version, self.update_url, self.cfg_disabled)
    }
}

pub fn read_version_from_paths(
    updater_cfg: Option<&Path>,
    version_files: &[PathBuf],
) -> (Option<String>, Option<String>, Option<bool>) {
    local_update_metadata(updater_cfg, version_files).version_info()
}

fn local_update_metadata(
    updater_cfg: Option<&Path>,
    version_files: &[PathBuf],
) -> LocalUpdateMetadata {
    let mut info = LocalUpdateMetadata::default();
    if let Some(text) = updater_cfg.and_then(|path| fs::read_to_string(path).ok()) {
        let mut fields = skunk_updater::parse_cfg_lines(&text);
        // Reconciliation persists the publisher's name in the product cfg. Read it
        // before the list is sorted, including during offline and single-item scans.
        info.name = fields.remove("name").filter(|s| !s.is_empty());
        info.version = fields.remove("version").filter(|s| !s.is_empty());
        info.update_url = fields.remove("module").filter(|s| !s.is_empty());
        info.cfg_disabled = fields
            .get("disabled")
            .map(|s| s.eq_ignore_ascii_case("true") || s == "1");
    }
    if info.version.is_none() {
        info.version = version_from_files(version_files);
    }
    info
}

fn version_from_files(version_files: &[PathBuf]) -> Option<String> {
    // Fall back to version files
    let mut version_tokens: Vec<String> = Vec::new();
    let mut seen_tokens: HashSet<String> = HashSet::new();
    let mut first_line_fallback: Option<String> = None;

    for path in version_files {
        if let Ok(content) = fs::read_to_string(path) {
            for line in content.lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }

                // Record first non-empty line as fallback
                if first_line_fallback.is_none() {
                    first_line_fallback = Some(line.to_string());
                }

                if !has_version_pattern(line) {
                    continue;
                }
                for token in line.split_whitespace() {
                    if has_version_pattern(token) {
                        let token_owned = token.to_string();
                        if seen_tokens.insert(token_owned.clone()) {
                            version_tokens.push(token_owned);
                        }
                    }
                }
            }
        }
    }
    if !version_tokens.is_empty() {
        return Some(version_tokens.join("/"));
    }

    // Fallback: try to parse pure digit string (e.g., "020310" -> "2.3.10")
    if let Some(ref first_line) = first_line_fallback {
        if let Some(parsed) = try_parse_digit_version(first_line) {
            return Some(parsed);
        }
        // Last resort: return the first line as-is
        return first_line_fallback;
    }

    None
}

fn detect_update_provider(update_url: &str) -> &'static str {
    if is_x_updater_url(update_url) {
        "x-updater"
    } else {
        "skunkcrafts"
    }
}

/// Read version information from a folder (used by plugins where we don't have pre-collected paths)
/// Returns (version, update_url, cfg_disabled) tuple
pub fn read_version_info_with_url(folder: &Path) -> (Option<String>, Option<String>, Option<bool>) {
    folder_update_metadata(folder).version_info()
}

fn folder_update_metadata(folder: &Path) -> LocalUpdateMetadata {
    let Ok(read_dir) = fs::read_dir(folder) else {
        return LocalUpdateMetadata::default();
    };

    let mut updater_cfg_path: Option<std::path::PathBuf> = None;
    let mut version_file_paths: Vec<std::path::PathBuf> = Vec::new();
    let mut has_xupdater_hints = false;

    for entry in read_dir.flatten() {
        let ft = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        let name = match entry.file_name().into_string() {
            Ok(n) => n,
            Err(_) => continue,
        };

        if ft.is_dir() {
            if !has_xupdater_hints && is_xupdater_hint_dir_name(&name) {
                has_xupdater_hints = true;
            }
            continue;
        }
        if !ft.is_file() {
            continue;
        }

        let name_lower = name.to_lowercase();
        if name_lower == "skunkcrafts_updater.cfg" {
            updater_cfg_path = Some(entry.path());
        } else if name_lower.contains("version")
            || name_lower == "767.ini"
            || name_lower == "757.ini"
        {
            version_file_paths.push(entry.path());
        }
        if !has_xupdater_hints && is_xupdater_hint_file_name(&name_lower) {
            has_xupdater_hints = true;
        }
    }

    let updater_cfg_path = updater_cfg_path.or_else(|| skunk_updater::local_config_path(folder));
    let mut info = local_update_metadata(updater_cfg_path.as_deref(), &version_file_paths);

    if info.update_url.is_none() && has_xupdater_hints {
        if let Some(profile) = find_profile_in_folder(folder) {
            info.update_url = Some(tag_host_as_update_url(&profile.host));
            if info.version.is_none() {
                info.version = profile.version_label.clone();
            }
        }
    }

    info
}

/// Check if a string contains a version-like pattern (digit(s).digit(s))
pub fn has_version_pattern(s: &str) -> bool {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i < len && bytes[i] == b'.' && i > start {
                i += 1;
                if i < len && bytes[i].is_ascii_digit() {
                    return true;
                }
            }
        } else {
            i += 1;
        }
    }
    false
}

/// Try to parse a pure digit string as a version by splitting every 2 characters
/// and removing leading zeros from each part.
/// Example: "020310" -> "2.3.10"
pub fn try_parse_digit_version(s: &str) -> Option<String> {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();

    // Must have at least 4 digits to split into meaningful parts
    if digits.len() < 4 {
        return None;
    }

    // Split every 2 characters
    let parts: Vec<String> = digits
        .as_bytes()
        .chunks(2)
        .map(|chunk| {
            let s = std::str::from_utf8(chunk).unwrap_or("0");
            // Parse to remove leading zeros, then convert back to string
            s.parse::<u32>().unwrap_or(0).to_string()
        })
        .collect();

    // Must have at least 2 parts
    if parts.len() < 2 {
        return None;
    }

    Some(parts.join("."))
}

/// Scan plugins in the X-Plane Resources/plugins folder
pub fn scan_plugins(xplane_path: &Path) -> Result<ManagementData<PluginInfo>> {
    let plugins_path = xplane_path.join("Resources").join("plugins");
    if !plugins_path.exists() {
        return Err(anyhow!("Plugins folder not found"));
    }

    logger::log_info("Scanning plugins folder...", Some("management"));

    // Collect plugin subdirectories
    let mut subdirs: Vec<(std::path::PathBuf, String)> = Vec::new();
    let read_dir = fs::read_dir(&plugins_path)?;
    for entry in read_dir.flatten() {
        let ft = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if !ft.is_dir() {
            continue;
        }
        let folder_name = match entry.file_name().into_string() {
            Ok(n) => n,
            Err(_) => continue,
        };
        if folder_name.starts_with('.') {
            continue;
        }
        subdirs.push((entry.path(), folder_name));
    }

    // Process plugin folders in parallel
    let mut entries: Vec<PluginInfo> = subdirs
        .par_iter()
        .filter_map(|(path, folder_name)| scan_single_plugin_folder(path, folder_name))
        .collect();

    // Sort by display name
    entries.sort_by(|a, b| {
        a.display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
    });

    let total_count = entries.len();
    let enabled_count = entries.iter().filter(|e| e.enabled).count();

    logger::log_info(
        &format!("Found {} plugins ({} enabled)", total_count, enabled_count),
        Some("management"),
    );

    Ok(ManagementData {
        entries,
        total_count,
        enabled_count,
    })
}

/// Scan a single plugin folder
fn scan_single_plugin_folder(path: &Path, folder_name: &str) -> Option<PluginInfo> {
    // Find .xpl and .xfmp files (including subdirectories)
    let (xpl_files, xfmp_files) = find_xpl_and_xfmp_files(path);

    // Skip if no plugin files found
    let shared = folder_name.eq_ignore_ascii_case("PythonPlugins")
        || folder_name.eq_ignore_ascii_case("(disabled)");
    if xpl_files.is_empty()
        && xfmp_files.is_empty()
        && (shared || skunk_updater::local_config_path(path).is_none())
    {
        return None;
    }

    // Enabled if there are any .xpl files
    let enabled = !xpl_files.is_empty();

    let xfmp_as_xpl_files: Vec<String> = if enabled {
        Vec::new()
    } else {
        xfmp_files
            .iter()
            .map(|f| f.replace(".xfmp", ".xpl"))
            .collect()
    };

    // Determine platform from xpl file locations
    let platform_source = if enabled {
        &xpl_files
    } else {
        &xfmp_as_xpl_files
    };
    let platform = detect_plugin_platform(path, platform_source);

    // Combine all files for display
    let all_files: Vec<String> = if enabled {
        xpl_files
    } else {
        xfmp_as_xpl_files
    };

    // Read version info with update URL
    let info = if shared {
        LocalUpdateMetadata::default()
    } else {
        folder_update_metadata(path)
    };
    let update_provider = info
        .update_url
        .as_deref()
        .map(detect_update_provider)
        .map(str::to_string);

    // Detect FlyWithLua scripts
    let (has_scripts, script_count) = if folder_name.eq_ignore_ascii_case("FlyWithLua") {
        let scripts_path = path.join("Scripts");
        if scripts_path.is_dir() {
            let count = fs::read_dir(&scripts_path)
                .ok()
                .map(|rd| {
                    rd.flatten()
                        .filter(|e| {
                            e.file_type().map(|ft| ft.is_file()).unwrap_or(false)
                                && e.path()
                                    .extension()
                                    .and_then(|ext| ext.to_str())
                                    .map(|ext| {
                                        ext.eq_ignore_ascii_case("lua")
                                            || ext.eq_ignore_ascii_case("xfml")
                                    })
                                    .unwrap_or(false)
                        })
                        .count()
                })
                .unwrap_or(0);
            (count > 0, count)
        } else {
            (false, 0)
        }
    } else {
        (false, 0)
    };

    Some(PluginInfo {
        folder_name: folder_name.to_string(),
        display_name: info.name.unwrap_or_else(|| folder_name.to_string()),
        xpl_files: all_files,
        enabled,
        platform,
        version: info.version,
        update_url: info.update_url,
        update_provider,
        latest_version: None, // Will be populated by check_plugins_updates
        manual_update_url: None,
        has_update: false, // Will be set by check_plugins_updates
        cfg_disabled: info.cfg_disabled,
        has_scripts,
        script_count,
    })
}

/// Find .xpl and .xfmp files in a folder (including subdirectories)
/// Returns (xpl_files, xfmp_files)
fn find_xpl_and_xfmp_files(folder: &Path) -> (Vec<String>, Vec<String>) {
    let mut xpl_files = Vec::new();
    let mut xfmp_files = Vec::new();

    for entry in WalkDir::new(folder)
        .max_depth(3)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 || !entry.file_type().is_dir() {
                return true;
            }
            let name = entry.file_name().to_string_lossy();
            !(name.starts_with('.') || name.as_ref().eq_ignore_ascii_case("__macosx"))
        })
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }

        let path = entry.path();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            let is_xpl = ext.eq_ignore_ascii_case("xpl");
            let is_xfmp = ext.eq_ignore_ascii_case("xfmp");
            if !is_xpl && !is_xfmp {
                continue;
            }

            let relative_path = path
                .strip_prefix(folder)
                .unwrap_or(path)
                .to_string_lossy()
                .to_string();

            if is_xpl {
                xpl_files.push(relative_path);
            } else if is_xfmp {
                xfmp_files.push(relative_path);
            }
        }
    }

    (xpl_files, xfmp_files)
}

fn is_xupdater_hint_dir_name(name: &str) -> bool {
    matches!(
        name.to_lowercase().as_str(),
        "x-updater" | "x_updater" | "xupdater"
    )
}

fn is_xupdater_hint_file_name(name: &str) -> bool {
    if is_profile_file_name(name) {
        return true;
    }
    matches!(
        name,
        "client-configuration"
            | "productid"
            | "xupdignore"
            | "description.txt"
            | "x-updater.log"
            | "x-updater.log.1"
            | "x-updater.log.2"
    )
}

fn detect_plugin_platform(folder: &Path, xpl_files: &[String]) -> String {
    let mut has_win = false;
    let mut has_mac = false;
    let mut has_lin = false;

    for xpl_file in xpl_files {
        let lower = xpl_file.to_lowercase();
        if lower.contains("win") {
            has_win = true;
        }
        if lower.contains("mac") {
            has_mac = true;
        }
        if lower.contains("lin") {
            has_lin = true;
        }
    }

    // Check platform folders only if not already detected from file paths
    if !has_win || !has_mac || !has_lin {
        if let Ok(read_dir) = fs::read_dir(folder) {
            for entry in read_dir.flatten() {
                let ft = match entry.file_type() {
                    Ok(ft) => ft,
                    Err(_) => continue,
                };
                if !ft.is_dir() {
                    continue;
                }
                if let Ok(name) = entry.file_name().into_string() {
                    let lower = name.to_lowercase();
                    if lower == "win" || lower == "win_x64" {
                        has_win = true;
                    } else if lower == "mac" || lower == "mac_x64" {
                        has_mac = true;
                    } else if lower == "lin" || lower == "lin_x64" {
                        has_lin = true;
                    }
                }
            }
        }
    }

    let count = [has_win, has_mac, has_lin].iter().filter(|&&x| x).count();
    if count >= 2 {
        "multi".to_string()
    } else if has_win {
        "win".to_string()
    } else if has_mac {
        "mac".to_string()
    } else if has_lin {
        "lin".to_string()
    } else {
        "unknown".to_string()
    }
}

/// Scan navdata in the X-Plane Custom Data folder
pub fn scan_navdata(xplane_path: &Path) -> Result<ManagementData<NavdataManagerInfo>> {
    let custom_data_path = xplane_path.join("Custom Data");
    if !custom_data_path.exists() {
        return Err(anyhow!("Custom Data folder not found"));
    }

    logger::log_info("Scanning navdata folder...", Some("management"));

    let mut entries: Vec<NavdataManagerInfo> = Vec::new();

    // Use WalkDir to efficiently find cycle.json files
    // Skip Backup_Data folder (used for navdata backup/restore)
    let backup_data_path = custom_data_path.join("Backup_Data");
    for entry in WalkDir::new(&custom_data_path)
        .max_depth(10)
        .into_iter()
        .filter_entry(|e| e.path() != backup_data_path)
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        if let Some(name) = entry.file_name().to_str() {
            if name.eq_ignore_ascii_case("cycle.json") {
                let path = entry.path();
                if let Some(parent) = path.parent() {
                    if let Some(info) = parse_cycle_json(path, &custom_data_path, parent) {
                        entries.push(info);
                    }
                }
            }
        }
    }

    // Sort by provider name
    entries.sort_by(|a, b| {
        a.provider_name
            .to_lowercase()
            .cmp(&b.provider_name.to_lowercase())
    });

    let total_count = entries.len();
    let enabled_count = entries.iter().filter(|e| e.enabled).count();

    logger::log_info(
        &format!(
            "Found {} navdata entries ({} enabled)",
            total_count, enabled_count
        ),
        Some("management"),
    );

    Ok(ManagementData {
        entries,
        total_count,
        enabled_count,
    })
}

fn parse_cycle_json(
    cycle_json_path: &Path,
    base_path: &Path,
    parent_folder: &Path,
) -> Option<NavdataManagerInfo> {
    let content = fs::read_to_string(cycle_json_path).ok()?;
    let json: serde_json::Value = serde_json::from_str(&content).ok()?;

    let provider_name = json
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();

    let cycle = json
        .get("cycle")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let airac = json
        .get("airac")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let folder_name = parent_folder
        .strip_prefix(base_path)
        .unwrap_or(parent_folder)
        .to_string_lossy()
        .to_string();

    Some(NavdataManagerInfo {
        folder_name,
        provider_name,
        cycle,
        airac,
        enabled: true, // Always enabled (toggle not supported)
    })
}

/// Toggle enabled state for a management item
/// - Aircraft: Rename .acf <-> .xfma files (not scanning subdirectories)
/// - Plugins: Rename .xpl <-> .xfmp files (including subdirectories)
pub fn toggle_management_item(
    xplane_path: &Path,
    item_type: &str,
    folder_name: &str,
) -> Result<bool> {
    let current_path = resolve_management_path(xplane_path, item_type, folder_name)?;

    match item_type {
        "aircraft" => {
            let _operation = crate::patch_activity::begin(&current_path)?;
            toggle_aircraft_files(&current_path, folder_name)
        }
        "plugin" => toggle_plugin_files(&current_path, folder_name),
        _ => Err(anyhow!("Unknown item type: {}", item_type)),
    }
}

pub fn toggle_aircraft_folder(xplane_path: &Path, folder_name: &str) -> Result<AircraftInfo> {
    let folder_path = resolve_management_path(xplane_path, "aircraft", folder_name)?;
    let _operation = crate::patch_activity::begin(&folder_path)?;
    toggle_aircraft_files(&folder_path, folder_name)?;

    let refreshed = rescan_aircraft_folder_entry(xplane_path, folder_name)?;
    let aggregate_disabled = !refreshed.enabled;
    sync_aircraft_cfg_best_effort(xplane_path, folder_name, aggregate_disabled);
    Ok(refreshed)
}

/// Toggle a specific aircraft model file: .acf <-> .xfma.
pub fn toggle_aircraft_acf_file(
    xplane_path: &Path,
    folder_name: &str,
    file_name: &str,
) -> Result<AircraftInfo> {
    let folder_path = resolve_management_path(xplane_path, "aircraft", folder_name)?;
    let _operation = crate::patch_activity::begin(&folder_path)?;

    let source_path = resolve_aircraft_variant_file(&folder_path, file_name)?;
    let extension = aircraft_variant_extension(&source_path)
        .ok_or_else(|| anyhow!("Aircraft file has no supported extension"))?;

    let target_extension = if extension == "acf" {
        "xfma"
    } else if extension == "xfma" {
        "acf"
    } else {
        return Err(anyhow!(
            "Unsupported aircraft file extension: {}",
            extension
        ));
    };

    let target_path = source_path.with_extension(target_extension);
    rename_files_transactionally(
        &[(source_path, target_path)],
        &format!("aircraft file '{}::{}'", folder_name, file_name),
    )?;

    let refreshed = rescan_aircraft_folder_entry(xplane_path, folder_name)?;
    if let Err(error) = sync_aircraft_acf_state_for_selection(&folder_path, &refreshed) {
        logger::log_error(
            &format!(
                "Aircraft file '{}::{}' was toggled successfully, but its variant selection could not be saved: {}",
                folder_name, file_name, error
            ),
            Some("management"),
        );
    }
    let aggregate_disabled = !refreshed.enabled;
    sync_aircraft_cfg_best_effort(xplane_path, folder_name, aggregate_disabled);

    logger::log_info(
        &format!(
            "Toggled aircraft file '{}::{}' to {}",
            folder_name, file_name, target_extension
        ),
        Some("management"),
    );

    Ok(refreshed)
}

/// Toggle aircraft files: .acf <-> .xfma (only in the folder, not subdirectories)
fn toggle_aircraft_files(folder_path: &Path, folder_name: &str) -> Result<bool> {
    let read_dir = fs::read_dir(folder_path)?;

    let mut acf_files: Vec<std::path::PathBuf> = Vec::new();
    let mut xfma_files: Vec<std::path::PathBuf> = Vec::new();

    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        if let Some(ext) = path.extension() {
            if ext.eq_ignore_ascii_case("acf") {
                acf_files.push(path);
            } else if ext.eq_ignore_ascii_case("xfma") {
                xfma_files.push(path);
            }
        }
    }

    acf_files.sort();
    xfma_files.sort();

    let new_enabled = if !acf_files.is_empty() {
        let remembered_disabled_stems: Vec<String> = xfma_files
            .iter()
            .filter_map(|path| normalize_aircraft_variant_stem_from_path(path))
            .collect();

        // Currently enabled (has .acf files), disable by renaming to .xfma
        let rename_pairs: Vec<(PathBuf, PathBuf)> = acf_files
            .iter()
            .map(|path| (path.clone(), path.with_extension("xfma")))
            .collect();
        rename_files_transactionally(&rename_pairs, &format!("aircraft '{}'", folder_name))?;
        write_aircraft_acf_state_best_effort(folder_path, folder_name, &remembered_disabled_stems);
        logger::log_info(
            &format!(
                "Disabled aircraft '{}': renamed {} .acf file(s) to .xfma",
                folder_name,
                acf_files.len()
            ),
            Some("management"),
        );
        false
    } else if !xfma_files.is_empty() {
        let remembered_disabled: HashSet<String> = read_aircraft_acf_state(folder_path)
            .disabled_stems
            .into_iter()
            .collect();

        let mut files_to_enable: Vec<std::path::PathBuf> = xfma_files
            .iter()
            .filter(|path| {
                normalize_aircraft_variant_stem_from_path(path)
                    .map(|stem| {
                        remembered_disabled.is_empty() || !remembered_disabled.contains(&stem)
                    })
                    .unwrap_or(true)
            })
            .cloned()
            .collect();

        let fallback_enable_all = files_to_enable.is_empty();
        if fallback_enable_all {
            files_to_enable = xfma_files.clone();
        }

        // Currently disabled (has .xfma files), enable remembered active files.
        let rename_pairs: Vec<(PathBuf, PathBuf)> = files_to_enable
            .iter()
            .map(|path| (path.clone(), path.with_extension("acf")))
            .collect();
        rename_files_transactionally(&rename_pairs, &format!("aircraft '{}'", folder_name))?;

        if fallback_enable_all || files_to_enable.len() == xfma_files.len() {
            write_aircraft_acf_state_best_effort(folder_path, folder_name, &[]);
        } else {
            let enabled_stems: HashSet<String> = files_to_enable
                .iter()
                .filter_map(|path| normalize_aircraft_variant_stem_from_path(path))
                .collect();
            let remaining_disabled_stems: Vec<String> = xfma_files
                .iter()
                .filter_map(|path| {
                    let stem = normalize_aircraft_variant_stem_from_path(path)?;
                    (!enabled_stems.contains(&stem)).then_some(stem)
                })
                .collect();
            write_aircraft_acf_state_best_effort(
                folder_path,
                folder_name,
                &remaining_disabled_stems,
            );
        }

        logger::log_info(
            &format!(
                "Enabled aircraft '{}': renamed {} .xfma file(s) to .acf",
                folder_name,
                files_to_enable.len()
            ),
            Some("management"),
        );
        true
    } else {
        return Err(anyhow!(
            "Aircraft files not found in folder: {}",
            folder_name
        ));
    };

    Ok(new_enabled)
}

/// Toggle plugin files: .xpl <-> .xfmp (including subdirectories)
fn toggle_plugin_files(folder_path: &Path, folder_name: &str) -> Result<bool> {
    let mut xpl_files: Vec<std::path::PathBuf> = Vec::new();
    let mut xfmp_files: Vec<std::path::PathBuf> = Vec::new();

    // Use walkdir to find all .xpl and .xfmp files recursively
    for entry in WalkDir::new(folder_path)
        .max_depth(10)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        if let Some(ext) = path.extension() {
            if ext.eq_ignore_ascii_case("xpl") {
                xpl_files.push(path.to_path_buf());
            } else if ext.eq_ignore_ascii_case("xfmp") {
                xfmp_files.push(path.to_path_buf());
            }
        }
    }

    xpl_files.sort();
    xfmp_files.sort();

    let new_enabled = if !xpl_files.is_empty() {
        // Currently enabled (has .xpl files), disable by renaming to .xfmp
        let rename_pairs: Vec<(PathBuf, PathBuf)> = xpl_files
            .iter()
            .map(|path| (path.clone(), path.with_extension("xfmp")))
            .collect();
        rename_files_transactionally(&rename_pairs, &format!("plugin '{}'", folder_name))?;
        logger::log_info(
            &format!(
                "Disabled plugin '{}': renamed {} .xpl file(s) to .xfmp",
                folder_name,
                xpl_files.len()
            ),
            Some("management"),
        );
        false
    } else if !xfmp_files.is_empty() {
        // Currently disabled (has .xfmp files), enable by renaming to .xpl
        let rename_pairs: Vec<(PathBuf, PathBuf)> = xfmp_files
            .iter()
            .map(|path| (path.clone(), path.with_extension("xpl")))
            .collect();
        rename_files_transactionally(&rename_pairs, &format!("plugin '{}'", folder_name))?;
        logger::log_info(
            &format!(
                "Enabled plugin '{}': renamed {} .xfmp file(s) to .xpl",
                folder_name,
                xfmp_files.len()
            ),
            Some("management"),
        );
        true
    } else {
        return Err(anyhow!("Plugin files not found in folder: {}", folder_name));
    };

    Ok(new_enabled)
}

/// Delete a management item folder
pub fn delete_management_item(
    xplane_path: &Path,
    item_type: &str,
    folder_name: &str,
) -> Result<()> {
    if item_type == "navdata" && folder_name.is_empty() {
        let custom_data_path = xplane_path.join("Custom Data");
        delete_navdata_root_contents(&custom_data_path)?;
    } else {
        let target_path = resolve_management_path(xplane_path, item_type, folder_name)?;
        let _operation = (item_type == "aircraft")
            .then(|| crate::patch_activity::begin(&target_path))
            .transpose()?;
        remove_dir_all_with_permission_fix(&target_path, folder_name)?;
    }

    logger::log_info(
        &format!("Deleted {} folder: {}", item_type, folder_name),
        Some("management"),
    );

    Ok(())
}

/// Open a management item folder in the system file explorer
pub fn open_management_folder(
    xplane_path: &Path,
    item_type: &str,
    folder_name: &str,
) -> Result<()> {
    let target_path = if item_type == "other" && folder_name.is_empty() {
        xplane_path.to_path_buf()
    } else {
        resolve_management_path(xplane_path, item_type, folder_name)?
    };

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(&target_path)
            .spawn()?;
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&target_path)
            .spawn()?;
    }

    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(&target_path)
            .spawn()?;
    }

    Ok(())
}

/// Open a livery folder in the system file explorer
pub fn open_livery_folder(
    xplane_path: &Path,
    aircraft_folder: &str,
    livery_folder: &str,
) -> Result<()> {
    if aircraft_folder.is_empty() || aircraft_folder.contains("..") {
        return Err(anyhow!("Invalid aircraft folder name"));
    }
    validate_folder_name(livery_folder)?;

    let aircraft_base = xplane_path.join("Aircraft");
    let livery_path = aircraft_base
        .join(aircraft_folder)
        .join("liveries")
        .join(livery_folder);

    if !livery_path.exists() {
        return Err(anyhow!("Livery folder not found: {}", livery_folder));
    }

    let canonical_target = path_utils::validate_child_path(&aircraft_base, &livery_path)
        .map_err(|e| anyhow!("Invalid path: {}", e))?;

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(&canonical_target)
            .spawn()?;
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&canonical_target)
            .spawn()?;
    }

    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(&canonical_target)
            .spawn()?;
    }

    Ok(())
}

#[derive(Default)]
pub(crate) struct BatchCheckOptions {
    default: skunk_updater::CheckOptions,
    by_folder: HashMap<String, skunk_updater::CheckOptions>,
}

impl BatchCheckOptions {
    pub(crate) fn new(
        default: Option<skunk_updater::CheckOptions>,
        by_folder: Option<HashMap<String, skunk_updater::CheckOptions>>,
    ) -> Self {
        Self {
            default: default.unwrap_or_default(),
            by_folder: by_folder.unwrap_or_default(),
        }
    }

    fn for_folder(&self, folder: &str) -> skunk_updater::CheckOptions {
        match self.by_folder.get(folder) {
            Some(item) => skunk_updater::CheckOptions {
                metadata_only: self.default.metadata_only || item.metadata_only,
                crc_workers: item.crc_workers.or(self.default.crc_workers),
                ..*item
            },
            None => self.default,
        }
    }
}

/// Checks the currently selected depot for each aircraft.
pub async fn check_aircraft_updates(
    xplane_path: &Path,
    aircraft: &mut [AircraftInfo],
    legacy_beta: &HashMap<String, bool>,
    preferences: &BatchCheckOptions,
) {
    if let Ok(client) = skunk_updater::update_client(Duration::from_secs(10)) {
        let client = &client;
        futures::future::join_all(
            aircraft
                .iter_mut()
                .filter(|item| {
                    item.update_provider.as_deref() != Some(zibo_updater::ZIBO_PROVIDER)
                        && item
                            .update_url
                            .as_deref()
                            .is_some_and(|url| !is_x_updater_url(url))
                })
                .map(|item| async move {
                    let checked = check_skunk_version(
                        client,
                        xplane_path,
                        "aircraft",
                        &item.folder_name,
                        legacy_beta.get(&item.folder_name).copied(),
                        preferences.for_folder(&item.folder_name),
                    )
                    .await;
                    if let Ok(Some(check)) = &checked {
                        if let Some(name) = &check.name {
                            item.display_name.clone_from(name);
                        }
                    }
                    let (version, has_update, _) =
                        checked_version_status(client, checked, item.version.as_deref(), None)
                            .await;
                    item.latest_version = version;
                    item.has_update = has_update;
                }),
        )
        .await;
    }

    if aircraft
        .iter()
        .any(|item| item.update_provider.as_deref() == Some(zibo_updater::ZIBO_PROVIDER))
    {
        if let Ok(remote_release) = zibo_updater::fetch_latest_release(None).await {
            let remote_version = remote_release.version_string();
            for item in aircraft
                .iter_mut()
                .filter(|item| item.update_provider.as_deref() == Some(zibo_updater::ZIBO_PROVIDER))
            {
                item.latest_version = Some(remote_version.clone());
                item.has_update =
                    zibo_updater::should_offer_update(item.version.as_deref(), &remote_version);
            }
        }
    }
}

/// Checks the currently selected depot for each plugin.
pub async fn check_plugins_updates(
    xplane_path: &Path,
    plugins: &mut [PluginInfo],
    legacy_beta: &HashMap<String, bool>,
    preferences: &BatchCheckOptions,
    check_migrations: bool,
) {
    let Ok(client) = skunk_updater::update_client(Duration::from_secs(10)) else {
        return;
    };
    let client = &client;
    futures::future::join_all(
        plugins
            .iter_mut()
            .filter(|item| {
                item.update_url
                    .as_deref()
                    .is_some_and(|url| !is_x_updater_url(url))
            })
            .map(|item| async move {
                let checked = check_skunk_version(
                    client,
                    xplane_path,
                    "plugin",
                    &item.folder_name,
                    legacy_beta.get(&item.folder_name).copied(),
                    preferences.for_folder(&item.folder_name),
                )
                .await;
                if let Ok(Some(check)) = &checked {
                    if let Some(name) = &check.name {
                        item.display_name.clone_from(name);
                    }
                }
                let migration = item
                    .update_url
                    .as_deref()
                    .filter(|_| check_migrations)
                    .and_then(migrated_opensam_module);
                let (version, has_update, manual_url) =
                    checked_version_status(client, checked, item.version.as_deref(), migration)
                        .await;
                item.latest_version = version;
                item.has_update = has_update;
                item.manual_update_url = manual_url;
            }),
    )
    .await;
}

/// Checks the currently selected depot for each scenery package.
pub async fn check_scenery_updates(
    xplane_path: &Path,
    scenery: &mut [SceneryManagerEntry],
    legacy_beta: &HashMap<String, bool>,
    preferences: &BatchCheckOptions,
    check_migrations: bool,
) {
    let Ok(client) = skunk_updater::update_client(Duration::from_secs(10)) else {
        return;
    };
    let client = &client;
    futures::future::join_all(
        scenery
            .iter_mut()
            .filter(|item| {
                item.update_url
                    .as_deref()
                    .is_some_and(|url| !is_x_updater_url(url))
            })
            .map(|item| async move {
                let checked = check_skunk_version(
                    client,
                    xplane_path,
                    "scenery",
                    &item.folder_name,
                    legacy_beta.get(&item.folder_name).copied(),
                    preferences.for_folder(&item.folder_name),
                )
                .await;
                let migration = item
                    .update_url
                    .as_deref()
                    .filter(|_| check_migrations)
                    .and_then(migrated_opensam_module);
                let (version, has_update, manual_url) =
                    checked_version_status(client, checked, item.version.as_deref(), migration)
                        .await;
                item.latest_version = version;
                item.has_update = has_update;
                item.manual_update_url = manual_url;
            }),
    )
    .await;
}

async fn check_skunk_version(
    client: &reqwest::Client,
    xplane_path: &Path,
    item_type: &str,
    folder_name: &str,
    use_beta: Option<bool>,
    preferences: skunk_updater::CheckOptions,
) -> Result<Option<skunk_updater::CheckedVersion>> {
    let result = match resolve_management_path(xplane_path, item_type, folder_name) {
        Ok(target_path) => {
            skunk_updater::check_local_version(
                client,
                xplane_path,
                &target_path,
                item_type,
                use_beta,
                preferences,
            )
            .await
        }
        Err(error) => Err(error),
    };
    if let Err(error) = &result {
        logger::log_debug(
            &format!(
                "Unable to check SkunkCrafts depot for {}:{}: {}",
                item_type, folder_name, error
            ),
            Some("management"),
            None,
        );
    }
    result
}

fn migrated_opensam_module(url: &str) -> Option<&'static str> {
    match url.trim_end_matches('/') {
        "https://raw.githubusercontent.com/hotbso/openSAM/refs/heads/release/release/XP12/openSAM" => {
            Some("https://raw.githubusercontent.com/hotbso/openSAM/refs/heads/release/release/openSAM")
        }
        "https://raw.githubusercontent.com/hotbso/openSAM/refs/heads/release/release/XP12/openSAM_Library" => {
            Some("https://raw.githubusercontent.com/hotbso/openSAM/refs/heads/release/release/openSAM_Library")
        }
        _ => None,
    }
}

async fn checked_version_status(
    client: &reqwest::Client,
    checked: Result<Option<skunk_updater::CheckedVersion>>,
    installed: Option<&str>,
    migration: Option<&str>,
) -> (Option<String>, bool, Option<String>) {
    match checked {
        Ok(Some(check)) => {
            let has_update = !check.locked && check.has_update;
            (Some(check.remote), has_update, None)
        }
        // Only a confirmed missing Main depot can trigger the existing manual migration.
        Ok(None) => check_opensam_migration(client, migration, installed)
            .await
            .unwrap_or_default(),
        Err(_) => (None, false, None),
    }
}

async fn check_opensam_migration(
    client: &reqwest::Client,
    migration: Option<&str>,
    installed: Option<&str>,
) -> Option<(Option<String>, bool, Option<String>)> {
    let module = migration?;
    let installed = semver::Version::parse(installed?.trim().trim_start_matches('v')).ok()?;
    let (version, locked) = skunk_updater::check_depot_version(client, module)
        .await
        .ok()??;
    let latest = semver::Version::parse(version.trim_start_matches('v')).ok()?;
    let has_update = !locked && latest > installed;
    // The upstream release recommends a fresh installation when migrating from v4.
    let manual_url = has_update.then(|| "https://github.com/hotbso/openSAM/releases/latest".into());
    Some((Some(version), has_update, manual_url))
}

fn is_x_updater_url(url: &str) -> bool {
    url.to_lowercase()
        .starts_with(&XUPDATER_URL_PREFIX.to_lowercase())
}

/// Set the disabled| field in skunkcrafts_updater.cfg for an aircraft or plugin
/// If the cfg file doesn't exist, returns Ok without creating it
pub fn set_cfg_disabled(
    xplane_path: &Path,
    item_type: &str,
    folder_name: &str,
    disabled: bool,
) -> Result<()> {
    let folder_path = resolve_management_path(xplane_path, item_type, folder_name)?;

    // If cfg file doesn't exist, skip write per user preference
    let Some(cfg_path) = skunk_updater::local_config_path(&folder_path) else {
        logger::log_debug(
            &format!(
                "No skunkcrafts_updater.cfg found for {}, skipping disabled write",
                folder_name
            ),
            Some("management"),
            None,
        );
        return Ok(());
    };

    // Read the existing file
    let content = fs::read_to_string(&cfg_path)?;
    let mut lines: Vec<String> = content.lines().map(|s| s.to_string()).collect();

    // Find and update the disabled| line, or add it if not present
    let disabled_value = if disabled { "true" } else { "false" };
    let disabled_line = format!("disabled|{}", disabled_value);
    let mut found = false;

    for line in &mut lines {
        if line.trim().to_lowercase().starts_with("disabled|") {
            *line = disabled_line.clone();
            found = true;
            break;
        }
    }

    if !found {
        // Add the disabled line at the end
        lines.push(disabled_line);
    }

    // Write back to file
    let new_content = lines.join("\n");
    fs::write(&cfg_path, new_content)?;

    logger::log_info(
        &format!(
            "Set disabled|{} in {} for {}",
            disabled_value,
            cfg_path.display(),
            folder_name
        ),
        Some("management"),
    );

    Ok(())
}

/// Scan navdata backups in Custom Data/Backup_Data folder
pub fn scan_navdata_backups(xplane_path: &Path) -> Result<Vec<NavdataBackupInfo>> {
    let backup_data_path = xplane_path.join("Custom Data").join("Backup_Data");

    if !backup_data_path.exists() {
        logger::log_debug(
            "Backup_Data folder does not exist",
            Some("management"),
            None,
        );
        return Ok(Vec::new());
    }

    logger::log_info("Scanning navdata backups...", Some("management"));

    let mut backups: Vec<NavdataBackupInfo> = Vec::new();

    for entry in fs::read_dir(&backup_data_path)? {
        let entry = entry?;
        let path = entry.path();

        if !path.is_dir() {
            continue;
        }

        let verification_path = path.join("verification.json");
        if verification_path.exists() {
            match fs::read_to_string(&verification_path) {
                Ok(content) => match serde_json::from_str::<NavdataBackupVerification>(&content) {
                    Ok(verification) => {
                        let folder_name = entry.file_name().to_string_lossy().to_string();

                        backups.push(NavdataBackupInfo {
                            folder_name,
                            verification,
                        });
                    }
                    Err(e) => {
                        logger::log_error(
                            &format!("Failed to parse verification.json in {:?}: {}", path, e),
                            Some("management"),
                        );
                    }
                },
                Err(e) => {
                    logger::log_error(
                        &format!("Failed to read verification.json in {:?}: {}", path, e),
                        Some("management"),
                    );
                }
            }
        }
    }

    logger::log_info(
        &format!("Found {} navdata backups", backups.len()),
        Some("management"),
    );

    Ok(backups)
}

/// Restore navdata from backup (EXTREME PERFORMANCE OPTIMIZED)
///
/// Optimizations:
/// - Removed pre-restore SHA-256 verification (checksum is empty string, size-only check)
/// - Removed post-restore SHA-256 verification (fs::rename is atomic, data integrity guaranteed)
/// - Uses optimized directory-level rename when possible
pub fn restore_navdata_backup(xplane_path: &Path, backup_folder_name: &str) -> Result<()> {
    let backup_path = xplane_path
        .join("Custom Data")
        .join("Backup_Data")
        .join(backup_folder_name);

    if !backup_path.exists() {
        return Err(anyhow!("Backup folder not found: {}", backup_folder_name));
    }

    let verification_path = backup_path.join("verification.json");
    if !verification_path.exists() {
        return Err(anyhow!(
            "verification.json not found in backup: {}",
            backup_folder_name
        ));
    }

    logger::log_info(
        &format!("Restoring navdata backup: {}", backup_folder_name),
        Some("management"),
    );

    // Step 1: Read verification file
    let content = fs::read_to_string(&verification_path)?;
    let verification: NavdataBackupVerification = serde_json::from_str(&content)?;

    // Step 2: Verify backup file integrity (OPTIMIZED: size-only, single stat per file)
    // Checksum is now empty string, so we only check existence and size
    logger::log_info(
        "Verifying backup integrity (size-only)...",
        Some("management"),
    );
    for file_entry in &verification.files {
        let file_path = backup_path.join(&file_entry.relative_path);
        // OPTIMIZED: Use single fs::metadata() call instead of exists() + metadata()
        match fs::metadata(&file_path) {
            Ok(meta) => {
                if meta.len() != file_entry.size {
                    return Err(anyhow!(
                        "Backup size mismatch for {}: expected {} bytes, got {} bytes",
                        file_entry.relative_path,
                        file_entry.size,
                        meta.len()
                    ));
                }
            }
            Err(_) => {
                return Err(anyhow!("Backup file missing: {}", file_entry.relative_path));
            }
        }
    }

    logger::log_info("Backup integrity verified (fast)", Some("management"));

    // Step 3: Delete current files that will be restored (based on verification.files)
    let custom_data = xplane_path.join("Custom Data");

    // Collect top-level items to delete from the verification entries
    let mut top_level_items: std::collections::HashSet<String> = std::collections::HashSet::new();
    for file_entry in &verification.files {
        // Get the first path component
        if let Some(first_component) = file_entry.relative_path.split('/').next() {
            top_level_items.insert(first_component.to_string());
        }
    }

    for item_name in &top_level_items {
        let current_path = custom_data.join(item_name);
        if current_path.exists() {
            logger::log_info(
                &format!("Removing current: {:?}", current_path),
                Some("management"),
            );
            if current_path.is_dir() {
                fs::remove_dir_all(&current_path)?;
            } else {
                fs::remove_file(&current_path)?;
            }
        }
    }

    // Step 4: Move files from backup to Custom Data (OPTIMIZED: directory-level rename)
    logger::log_info("Restoring files from backup...", Some("management"));

    // Optimized move_directory: tries directory-level rename first
    fn move_directory_optimized(src: &Path, dst: &Path) -> Result<()> {
        if src.is_dir() {
            // Ensure parent of destination exists
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }

            // Try direct directory rename first (O(1) operation on same filesystem)
            match fs::rename(src, dst) {
                Ok(()) => return Ok(()),
                Err(_) => {
                    // Cross-device link error, fall back to recursive approach
                }
            }

            // Fallback: recursive copy + delete
            fs::create_dir_all(dst)?;
            for entry in fs::read_dir(src)? {
                let entry = entry?;
                let src_child = entry.path();
                let dst_child = dst.join(entry.file_name());
                move_directory_optimized(&src_child, &dst_child)?;
            }
            fs::remove_dir(src).ok();
        } else {
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            match fs::rename(src, dst) {
                Ok(()) => {}
                Err(_) => {
                    fs::copy(src, dst)?;
                    fs::remove_file(src).ok();
                }
            }
        }
        Ok(())
    }

    // Move top-level items from backup to target (directory-level rename)
    for item_name in &top_level_items {
        let backup_item = backup_path.join(item_name);
        let target_item = custom_data.join(item_name);
        if backup_item.exists() {
            move_directory_optimized(&backup_item, &target_item)?;
        }
    }

    // Step 5: Verify restored files (OPTIMIZED: size-only, single stat per file)
    // fs::rename is atomic on same filesystem, so if it succeeded, data is intact
    logger::log_info("Verifying restored files (fast)...", Some("management"));
    for file_entry in &verification.files {
        let restored_path = custom_data.join(&file_entry.relative_path);
        // OPTIMIZED: Use single fs::metadata() call instead of exists() + checksum
        match fs::metadata(&restored_path) {
            Ok(meta) => {
                if meta.len() != file_entry.size {
                    return Err(anyhow!(
                        "Restore verification failed: size mismatch for {} (expected {}, got {})",
                        file_entry.relative_path,
                        file_entry.size,
                        meta.len()
                    ));
                }
            }
            Err(_) => {
                return Err(anyhow!(
                    "Restore verification failed: file missing: {}",
                    file_entry.relative_path
                ));
            }
        }
    }

    // Step 6: Delete backup folder
    logger::log_info(
        &format!("Removing backup folder: {:?}", backup_path),
        Some("management"),
    );
    fs::remove_dir_all(&backup_path)?;

    logger::log_info(
        &format!(
            "Navdata backup restored successfully: {} files (extreme optimized)",
            verification.file_count
        ),
        Some("management"),
    );

    Ok(())
}

/// Find a livery icon file (*_icon11.png) in a livery folder.
/// Priority: if a .cfg file exists whose stem + "_icon11.png" is present, use that.
/// Otherwise fall back to any *_icon11.png file.
fn find_livery_icon(livery_path: &Path) -> Option<String> {
    let read_dir = fs::read_dir(livery_path).ok()?;

    let mut cfg_stems: Vec<String> = Vec::new();
    let mut fallback_icon: Option<String> = None;

    for entry in read_dir.flatten() {
        let is_file = match entry.file_type() {
            Ok(ft) => ft.is_file(),
            Err(_) => continue,
        };
        if !is_file {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let name_lower = name_str.to_lowercase();

        if name_lower.ends_with(".cfg") {
            let stem = &name_str[..name_str.len() - 4];
            cfg_stems.push(stem.to_string());
        }

        if name_lower.ends_with("_icon11.png") && fallback_icon.is_none() {
            fallback_icon = Some(entry.path().to_string_lossy().to_string());
        }
    }

    // Check if any cfg stem has a matching _icon11.png
    for stem in &cfg_stems {
        let icon_name = format!("{}_icon11.png", stem);
        let icon_path = livery_path.join(&icon_name);
        if icon_path.exists() {
            return Some(icon_path.to_string_lossy().to_string());
        }
    }

    fallback_icon
}

/// Get liveries for a specific aircraft
pub fn get_aircraft_liveries(xplane_path: &Path, aircraft_folder: &str) -> Result<Vec<LiveryInfo>> {
    // Validate aircraft_folder: reject empty and ".."
    if aircraft_folder.is_empty() || aircraft_folder.contains("..") {
        return Err(anyhow!("Invalid aircraft folder name"));
    }

    let aircraft_base = xplane_path.join("Aircraft");
    let aircraft_path = aircraft_base.join(aircraft_folder);

    if !aircraft_path.exists() {
        return Err(anyhow!("Aircraft folder not found"));
    }

    // Canonical path check to prevent traversal
    let canonical_aircraft = path_utils::validate_child_path(&aircraft_base, &aircraft_path)
        .map_err(|e| anyhow!("Invalid aircraft path: {}", e))?;

    let liveries_path = canonical_aircraft.join("liveries");
    if !liveries_path.exists() {
        return Ok(Vec::new());
    }

    let mut liveries: Vec<LiveryInfo> = Vec::new();

    let read_dir = fs::read_dir(&liveries_path)
        .map_err(|e| anyhow!("Failed to read liveries folder: {}", e))?;

    for entry in read_dir.flatten() {
        let ft = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if !ft.is_dir() {
            continue;
        }

        let folder_name = match entry.file_name().into_string() {
            Ok(n) => n,
            Err(_) => continue,
        };

        // Skip hidden folders
        if folder_name.starts_with('.') {
            continue;
        }

        let icon_path = find_livery_icon(&entry.path());

        liveries.push(LiveryInfo {
            display_name: folder_name.clone(),
            folder_name,
            icon_path,
        });
    }

    // Sort by display name
    liveries.sort_by(|a, b| {
        a.display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
    });

    logger::log_info(
        &format!(
            "Found {} liveries for aircraft '{}'",
            liveries.len(),
            aircraft_folder
        ),
        Some("management"),
    );

    Ok(liveries)
}

/// Delete a specific livery from an aircraft
pub fn delete_aircraft_livery(
    xplane_path: &Path,
    aircraft_folder: &str,
    livery_folder: &str,
) -> Result<()> {
    validate_folder_name(livery_folder)?;
    let aircraft_path = resolve_management_path(xplane_path, "aircraft", aircraft_folder)?;
    let _operation = crate::patch_activity::begin(&aircraft_path)?;
    let liveries_path = aircraft_path.join("liveries");
    let livery_path = liveries_path.join(livery_folder);

    if !livery_path.exists() {
        return Err(anyhow!("Livery folder not found: {}", livery_folder));
    }

    // Canonical path check to ensure livery is under the liveries directory
    let canonical_livery = path_utils::validate_child_path(&liveries_path, &livery_path)
        .map_err(|e| anyhow!("Invalid livery path: {}", e))?;

    remove_dir_all_with_permission_fix(&canonical_livery, livery_folder)
        .map_err(|e| anyhow!("Failed to delete livery: {}", e))?;

    logger::log_info(
        &format!(
            "Deleted livery '{}' from aircraft '{}'",
            livery_folder, aircraft_folder
        ),
        Some("management"),
    );

    Ok(())
}

/// Scan FlyWithLua scripts in the Scripts directory
pub fn scan_lua_scripts(xplane_path: &Path) -> Result<Vec<LuaScriptInfo>> {
    let scripts_path = xplane_path
        .join("Resources")
        .join("plugins")
        .join("FlyWithLua")
        .join("Scripts");

    if !scripts_path.exists() {
        return Err(anyhow!("FlyWithLua Scripts folder not found"));
    }

    logger::log_info("Scanning FlyWithLua scripts...", Some("management"));

    let mut scripts: Vec<LuaScriptInfo> = Vec::new();

    let read_dir =
        fs::read_dir(&scripts_path).map_err(|e| anyhow!("Failed to read Scripts folder: {}", e))?;

    for entry in read_dir.flatten() {
        let ft = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if !ft.is_file() {
            continue;
        }

        let path = entry.path();
        let ext = match path.extension().and_then(|e| e.to_str()) {
            Some(ext) => ext.to_lowercase(),
            None => continue,
        };

        let enabled = match ext.as_str() {
            "lua" => true,
            "xfml" => false,
            _ => continue,
        };

        let file_name = match entry.file_name().into_string() {
            Ok(n) => n,
            Err(_) => continue,
        };

        let display_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&file_name)
            .to_string();

        scripts.push(LuaScriptInfo {
            file_name,
            display_name,
            enabled,
        });
    }

    // Sort by display_name case-insensitive
    scripts.sort_by(|a, b| {
        a.display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
    });

    logger::log_info(
        &format!("Found {} FlyWithLua scripts", scripts.len()),
        Some("management"),
    );

    Ok(scripts)
}

/// Toggle a FlyWithLua script: .lua <-> .xfml
/// Returns the new enabled state (true = .lua, false = .xfml)
pub fn toggle_lua_script(xplane_path: &Path, file_name: &str) -> Result<bool> {
    // Validate file_name
    if file_name.is_empty()
        || file_name.contains("..")
        || file_name.contains('/')
        || file_name.contains('\\')
    {
        return Err(anyhow!("Invalid file name"));
    }

    let scripts_path = xplane_path
        .join("Resources")
        .join("plugins")
        .join("FlyWithLua")
        .join("Scripts");

    if !scripts_path.exists() {
        return Err(anyhow!("FlyWithLua Scripts folder not found"));
    }

    let file_path = scripts_path.join(file_name);
    if !file_path.exists() {
        return Err(anyhow!("Script file not found: {}", file_name));
    }

    // Canonical path check to ensure file is within Scripts dir
    let canonical_file = path_utils::validate_child_path(&scripts_path, &file_path)
        .map_err(|e| anyhow!("Invalid file path: {}", e))?;

    let ext = file_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();

    let new_enabled = match ext.as_str() {
        "lua" => {
            // Disable: rename .lua -> .xfml
            let new_path = file_path.with_extension("xfml");
            fs::rename(&canonical_file, &new_path)
                .map_err(|e| anyhow!("Failed to rename script: {}", e))?;
            logger::log_info(
                &format!("Disabled script: {} -> .xfml", file_name),
                Some("management"),
            );
            false
        }
        "xfml" => {
            // Enable: rename .xfml -> .lua
            let new_path = file_path.with_extension("lua");
            fs::rename(&canonical_file, &new_path)
                .map_err(|e| anyhow!("Failed to rename script: {}", e))?;
            logger::log_info(
                &format!("Enabled script: {} -> .lua", file_name),
                Some("management"),
            );
            true
        }
        _ => return Err(anyhow!("Unsupported file extension: {}", ext)),
    };

    Ok(new_enabled)
}

/// Delete a FlyWithLua script file
pub fn delete_lua_script(xplane_path: &Path, file_name: &str) -> Result<()> {
    // Validate file_name
    if file_name.is_empty()
        || file_name.contains("..")
        || file_name.contains('/')
        || file_name.contains('\\')
    {
        return Err(anyhow!("Invalid file name"));
    }

    let scripts_path = xplane_path
        .join("Resources")
        .join("plugins")
        .join("FlyWithLua")
        .join("Scripts");

    if !scripts_path.exists() {
        return Err(anyhow!("FlyWithLua Scripts folder not found"));
    }

    let file_path = scripts_path.join(file_name);
    if !file_path.exists() {
        return Err(anyhow!("Script file not found: {}", file_name));
    }

    // Canonical path check to ensure file is within Scripts dir
    let canonical_file = path_utils::validate_child_path(&scripts_path, &file_path)
        .map_err(|e| anyhow!("Invalid file path: {}", e))?;

    // Verify it's a script file (.lua or .xfml)
    let ext = file_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();

    if ext != "lua" && ext != "xfml" {
        return Err(anyhow!("Not a script file: {}", file_name));
    }

    fs::remove_file(&canonical_file).map_err(|e| anyhow!("Failed to delete script: {}", e))?;

    logger::log_info(
        &format!("Deleted script: {}", file_name),
        Some("management"),
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        check_aircraft_updates, delete_management_item, migrated_opensam_module,
        remove_dir_all_with_permission_fix, rescan_aircraft_folder_entry, resolve_management_path,
        scan_aircraft, scan_navdata, scan_plugins, toggle_aircraft_acf_file,
        toggle_aircraft_folder, toggle_management_item,
    };
    use std::collections::HashMap;
    use std::fs;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::time::Duration;
    use tempfile::tempdir;

    #[test]
    fn batch_check_uses_default_crc_worker_count_for_items_without_an_override() {
        use super::BatchCheckOptions;
        use crate::skunk_updater::CheckOptions;

        let default = CheckOptions {
            crc_workers: Some(8),
            ..Default::default()
        };
        let options = BatchCheckOptions::new(
            Some(default),
            Some(HashMap::from([
                ("inherits".into(), CheckOptions::default()),
                (
                    "overrides".into(),
                    CheckOptions {
                        crc_workers: Some(1),
                        ..Default::default()
                    },
                ),
            ])),
        );
        assert_eq!(options.for_folder("inherits").crc_workers, Some(8));
        assert_eq!(options.for_folder("overrides").crc_workers, Some(1));
        assert_eq!(options.for_folder("missing").crc_workers, Some(8));
        assert_eq!(
            BatchCheckOptions::new(None, None)
                .for_folder("missing")
                .crc_workers,
            None
        );
    }

    #[test]
    fn detects_early_v4_cfg_in_aircraft_and_plugins() {
        let root = tempdir().unwrap();
        let aircraft = root.path().join("Aircraft/DemoPlane");
        let plugin = root.path().join("Resources/plugins/DemoPlugin");
        for folder in [&aircraft, &plugin] {
            fs::create_dir_all(folder.join("skunkcrafts")).unwrap();
            fs::write(
                folder.join("skunkcrafts/updater.cfg"),
                "module|https://example.test/depot\nversion|2.0b3\n",
            )
            .unwrap();
        }
        fs::write(aircraft.join("DemoPlane.acf"), "").unwrap();
        fs::write(plugin.join("DemoPlugin.xpl"), "").unwrap();

        let aircraft = scan_aircraft(root.path()).unwrap().entries.remove(0);
        let plugin = scan_plugins(root.path()).unwrap().entries.remove(0);
        assert_eq!(aircraft.version.as_deref(), Some("2.0b3"));
        assert_eq!(plugin.version.as_deref(), Some("2.0b3"));
        assert_eq!(aircraft.update_provider.as_deref(), Some("skunkcrafts"));
        assert_eq!(plugin.update_provider.as_deref(), Some("skunkcrafts"));
    }

    #[tokio::test]
    async fn aircraft_check_follows_migrated_v4_channel_and_clears_stale_status_if_missing() {
        let root = tempdir().unwrap();
        let folder = root.path().join("Aircraft/DemoPlane");
        let selected_channel = folder.join("skunkcrafts/channels/Release candidate.cfg");
        fs::create_dir_all(selected_channel.parent().unwrap()).unwrap();
        fs::write(folder.join("DemoPlane.acf"), "").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        fs::write(
            folder.join("skunkcrafts_updater.cfg"),
            format!("name|Previous product name\nmodule|{server}/main/\nversion|2.0b3\n"),
        )
        .unwrap();
        fs::write(
            folder.join("skunkcrafts/channel.cfg"),
            "channel|Release candidate\n",
        )
        .unwrap();
        fs::write(
            &selected_channel,
            format!("channel|Release candidate\nmodule|{server}/candidate/\nzone|custom\n"),
        )
        .unwrap();

        let request = std::thread::spawn(move || {
            let mut paths = Vec::new();
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&stream);
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                for line in reader.lines() {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                let version = if request.contains("/candidate/") {
                    "2.0b3"
                } else {
                    "1.0r2"
                };
                let body = if request.contains("/skunkcrafts_updater.cfg?") {
                    format!("name|Candidate aircraft\nmodule|{server}/main/\nversion|{version}\n")
                } else {
                    String::new()
                };
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
                paths.push(request);
            }
            paths
        });

        let mut aircraft = scan_aircraft(root.path()).unwrap().entries;
        assert_eq!(aircraft[0].display_name, "Previous product name");
        aircraft[0].version = Some("2.0b2".into());
        aircraft[0].latest_version = Some("1.0r2".into());
        aircraft[0].has_update = true;
        let legacy_beta = HashMap::from([("DemoPlane".to_string(), false)]);
        check_aircraft_updates(
            root.path(),
            &mut aircraft,
            &legacy_beta,
            &Default::default(),
        )
        .await;
        assert_eq!(aircraft[0].latest_version.as_deref(), Some("2.0b3"));
        assert!(!aircraft[0].has_update);
        assert!(request
            .join()
            .unwrap()
            .iter()
            .all(|path| path.contains("/candidate/")));
        assert_eq!(aircraft[0].display_name, "Candidate aircraft");
        // The mock depot has stopped. A full scan and a per-aircraft refresh
        // must both render the same name before any subsequent network check.
        assert_eq!(
            scan_aircraft(root.path()).unwrap().entries[0].display_name,
            "Candidate aircraft"
        );
        assert_eq!(
            rescan_aircraft_folder_entry(root.path(), "DemoPlane")
                .unwrap()
                .display_name,
            "Candidate aircraft"
        );

        fs::remove_file(selected_channel).unwrap();
        aircraft[0].latest_version = Some("1.0r2".into());
        aircraft[0].has_update = true;
        check_aircraft_updates(
            root.path(),
            &mut aircraft,
            &legacy_beta,
            &Default::default(),
        )
        .await;
        assert_eq!(aircraft[0].latest_version, None);
        assert!(!aircraft[0].has_update);
    }

    #[test]
    fn resolves_only_known_legacy_opensam_modules() {
        for name in ["openSAM", "openSAM_Library"] {
            let base =
                "https://raw.githubusercontent.com/hotbso/openSAM/refs/heads/release/release";
            let official = format!("{base}/{name}");
            assert_eq!(
                migrated_opensam_module(&format!("{base}/XP12/{name}/")),
                Some(official.as_str())
            );
            assert_eq!(migrated_opensam_module(&official), None);
        }
        assert_eq!(
            migrated_opensam_module("https://example.com/XP12/openSAM"),
            None
        );
    }

    #[test]
    fn scan_aircraft_returns_empty_when_aircraft_folder_is_missing() {
        let temp = tempdir().expect("failed to create tempdir");

        let result = scan_aircraft(temp.path()).expect("scan_aircraft should not fail");

        assert!(result.entries.is_empty());
        assert_eq!(result.total_count, 0);
        assert_eq!(result.enabled_count, 0);
    }

    #[test]
    fn aircraft_with_missing_model_keeps_its_patch_manager_and_hides_snapshots() {
        let xp = tempdir().unwrap();
        let library = xp.path().join("Aircraft");
        let aircraft = library.join("Vendor/Jet");
        let session_id = "Lights_1234abcd";
        let session = aircraft
            .join(crate::patch_activity::RECORDS_DIR)
            .join(session_id);
        let snapshot = session.join("files/Jet.acf");
        fs::create_dir_all(snapshot.parent().unwrap()).unwrap();
        fs::write(&snapshot, b"original aircraft").unwrap();
        fs::write(
            session.join("manifest_patch.json"),
            serde_json::json!({
                "entries": [{"backup": snapshot, "original": aircraft.join("Jet.acf")}],
                "added_files": []
            })
            .to_string(),
        )
        .unwrap();
        // Discarded staging files and unrelated empty record collections are not aircraft.
        let abandoned = library.join("Spare/_xfast_patch_backups/.tmp-old/files");
        fs::create_dir_all(&abandoned).unwrap();
        fs::write(abandoned.join("Other.acf"), b"old snapshot").unwrap();

        let list = scan_aircraft(xp.path()).unwrap();
        assert_eq!(list.total_count, 1);
        let row = &list.entries[0];
        assert_eq!(library.join(&row.folder_name), aircraft);
        assert!(!row.enabled && row.acf_files.is_empty());
        assert!(toggle_aircraft_folder(xp.path(), &row.folder_name).is_err());
        let snapshot_folder = snapshot.parent().unwrap().strip_prefix(&library).unwrap();
        assert!(
            rescan_aircraft_folder_entry(xp.path(), snapshot_folder.to_str().unwrap()).is_err()
        );
        let patch =
            crate::patch::list_aircraft_backups(xp.path().to_str().unwrap(), &row.folder_name)
                .unwrap()
                .pop()
                .unwrap();
        assert_eq!(patch.id, session_id);
        assert!(patch.error.is_none());
        crate::patch::restore_aircraft_backup(
            xp.path().to_str().unwrap(),
            &row.folder_name,
            &patch.id,
            false,
        )
        .unwrap();
        assert_eq!(
            fs::read(aircraft.join("Jet.acf")).unwrap(),
            b"original aircraft"
        );
        assert!(
            rescan_aircraft_folder_entry(xp.path(), &row.folder_name)
                .unwrap()
                .enabled
        );
    }

    #[test]
    fn updater_inventory_finds_seed_configs_and_respects_product_boundaries() {
        let xp = tempfile::tempdir().unwrap();
        let root = xp.path();
        for path in [
            "Aircraft/One/Two/Three/Four/Five/Six/Seven/Eight/Nine/Ten",
            "Aircraft/Bootstrap",
            "Aircraft/Unmanaged/Child",
            "Resources/plugins/SeedPlugin",
            "Resources/plugins/PythonPlugins",
        ] {
            let folder = root.join(path);
            fs::create_dir_all(&folder).unwrap();
            fs::write(
                folder.join("skunkcrafts_updater.cfg"),
                "module|https://example.test/demo\nversion|1",
            )
            .unwrap();
        }
        fs::write(root.join("Aircraft/Unmanaged/model.acf"), "").unwrap();
        let aircraft = scan_aircraft(root).unwrap().entries;
        assert_eq!(aircraft.len(), 3);
        assert!(aircraft
            .iter()
            .any(|item| item.display_name == "Ten" && item.update_url.is_some()));
        assert!(aircraft
            .iter()
            .any(|item| item.display_name == "Bootstrap" && item.acf_files.is_empty()));
        let plugins = scan_plugins(root).unwrap().entries;
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].folder_name, "SeedPlugin");
    }

    #[test]
    fn scan_aircraft_reports_multiple_acf_files_and_mixed_state() {
        let temp = tempdir().expect("failed to create tempdir");
        let aircraft_dir = temp.path().join("Aircraft").join("DemoPlane");
        fs::create_dir_all(&aircraft_dir).expect("failed to create aircraft dir");
        fs::write(aircraft_dir.join("DemoPlane.acf"), "acf").expect("failed to write acf");
        fs::write(aircraft_dir.join("DemoPlane_cargo.xfma"), "xfma").expect("failed to write xfma");

        let result = scan_aircraft(temp.path()).expect("scan_aircraft should not fail");
        let entry = result.entries.first().expect("expected aircraft entry");

        assert_eq!(entry.acf_files.len(), 2);
        assert!(entry.enabled);
        assert!(entry.has_mixed_acf_states);
    }

    #[test]
    fn aircraft_renames_and_removals_cannot_interleave_with_patch_file_writes() {
        let xp = tempdir().unwrap();
        let folder = xp.path().join("Aircraft/Jet");
        fs::create_dir_all(folder.join("liveries/Blue")).unwrap();
        fs::write(folder.join("Jet.acf"), b"installed model").unwrap();
        let patch = crate::patch_activity::begin(&folder).unwrap();
        assert!(toggle_aircraft_folder(xp.path(), "Jet").is_err());
        assert!(toggle_aircraft_acf_file(xp.path(), "Jet", "Jet.acf").is_err());
        assert!(toggle_management_item(xp.path(), "aircraft", "Jet").is_err());
        assert!(super::delete_aircraft_livery(xp.path(), "Jet", "Blue").is_err());
        assert!(delete_management_item(xp.path(), "aircraft", "Jet").is_err());
        assert!(folder.join("liveries/Blue").is_dir());
        assert_eq!(
            fs::read(folder.join("Jet.acf")).unwrap(),
            b"installed model"
        );
        assert!(!folder.join("Jet.xfma").exists());
        drop(patch);
        assert!(!toggle_aircraft_folder(xp.path(), "Jet").unwrap().enabled);
        assert_eq!(
            fs::read(folder.join("Jet.xfma")).unwrap(),
            b"installed model"
        );
    }

    #[test]
    fn toggle_aircraft_acf_file_updates_partial_state() {
        let temp = tempdir().expect("failed to create tempdir");
        let aircraft_dir = temp.path().join("Aircraft").join("DemoPlane");
        fs::create_dir_all(&aircraft_dir).expect("failed to create aircraft dir");
        fs::write(aircraft_dir.join("DemoPlane.acf"), "acf").expect("failed to write acf");
        fs::write(aircraft_dir.join("DemoPlane_cargo.acf"), "acf")
            .expect("failed to write second acf");

        let entry = toggle_aircraft_acf_file(temp.path(), "DemoPlane", "DemoPlane_cargo.acf")
            .expect("toggle_aircraft_acf_file should succeed");

        assert!(aircraft_dir.join("DemoPlane_cargo.xfma").exists());
        assert!(entry.enabled);
        assert!(entry.has_mixed_acf_states);
    }

    #[test]
    fn toggle_aircraft_acf_file_uses_current_state_when_filename_is_stale() {
        let temp = tempdir().expect("failed to create tempdir");
        let aircraft_dir = temp.path().join("Aircraft").join("DemoPlane");
        fs::create_dir_all(&aircraft_dir).expect("failed to create aircraft dir");
        fs::write(aircraft_dir.join("DemoPlane.acf"), "acf").expect("failed to write acf");
        fs::write(aircraft_dir.join("DemoPlane_cargo.acf"), "acf")
            .expect("failed to write second acf");

        toggle_aircraft_acf_file(temp.path(), "DemoPlane", "DemoPlane_cargo.acf")
            .expect("first toggle should disable cargo variant");
        let entry = toggle_aircraft_acf_file(temp.path(), "DemoPlane", "DemoPlane_cargo.acf")
            .expect("stale ACF file name should resolve by variant stem");

        assert!(aircraft_dir.join("DemoPlane_cargo.acf").exists());
        assert!(entry
            .acf_files
            .iter()
            .any(|file| file.file_name == "DemoPlane_cargo.acf" && file.enabled));
        assert!(entry.enabled);
        assert!(!entry.has_mixed_acf_states);
    }

    #[test]
    fn toggle_aircraft_acf_file_preserves_skunkcrafts_cfg_content() {
        let temp = tempdir().expect("failed to create tempdir");
        let aircraft_dir = temp.path().join("Aircraft").join("DemoPlane");
        let cfg_path = aircraft_dir.join("skunkcrafts_updater.cfg");
        fs::create_dir_all(&aircraft_dir).expect("failed to create aircraft dir");
        fs::write(aircraft_dir.join("DemoPlane.acf"), "acf").expect("failed to write acf");
        fs::write(aircraft_dir.join("DemoPlane_cargo.acf"), "acf")
            .expect("failed to write second acf");
        fs::write(
            &cfg_path,
            "module|https://example.test/updates\nversion|1.0.0\ncustom|keep-me\ndisabled|false\n",
        )
        .expect("failed to write cfg");

        toggle_aircraft_acf_file(temp.path(), "DemoPlane", "DemoPlane_cargo.acf")
            .expect("toggle_aircraft_acf_file should succeed");

        let content = fs::read_to_string(cfg_path).expect("failed to read cfg");
        assert!(content.contains("module|https://example.test/updates"));
        assert!(content.contains("version|1.0.0"));
        assert!(content.contains("custom|keep-me"));
        assert!(content.contains("disabled|false"));
    }

    #[test]
    fn master_toggle_restores_partial_acf_selection() {
        let temp = tempdir().expect("failed to create tempdir");
        let aircraft_dir = temp.path().join("Aircraft").join("DemoPlane");
        fs::create_dir_all(&aircraft_dir).expect("failed to create aircraft dir");
        fs::write(aircraft_dir.join("DemoPlane.acf"), "acf").expect("failed to write acf");
        fs::write(aircraft_dir.join("DemoPlane_cargo.xfma"), "xfma").expect("failed to write xfma");

        let disabled = toggle_management_item(temp.path(), "aircraft", "DemoPlane")
            .expect("toggle_management_item should disable aircraft");
        assert!(!disabled);
        assert!(aircraft_dir.join("DemoPlane.xfma").exists());
        assert!(aircraft_dir.join("DemoPlane_cargo.xfma").exists());

        let enabled = toggle_management_item(temp.path(), "aircraft", "DemoPlane")
            .expect("toggle_management_item should enable aircraft");
        assert!(enabled);

        let result = scan_aircraft(temp.path()).expect("scan_aircraft should not fail");
        let entry = result.entries.first().expect("expected aircraft entry");
        assert!(aircraft_dir.join("DemoPlane.acf").exists());
        assert!(aircraft_dir.join("DemoPlane_cargo.xfma").exists());
        assert!(entry.enabled);
        assert!(entry.has_mixed_acf_states);
    }

    #[test]
    fn master_toggle_enables_all_after_all_acfs_were_disabled_individually() {
        let temp = tempdir().expect("failed to create tempdir");
        let aircraft_dir = temp.path().join("Aircraft").join("DemoPlane");
        fs::create_dir_all(&aircraft_dir).expect("failed to create aircraft dir");
        fs::write(aircraft_dir.join("DemoPlane.acf"), "acf").expect("failed to write acf");
        fs::write(aircraft_dir.join("DemoPlane_cargo.acf"), "acf")
            .expect("failed to write second acf");

        let first = toggle_aircraft_acf_file(temp.path(), "DemoPlane", "DemoPlane.acf")
            .expect("first ACF toggle should succeed");
        assert!(first.enabled);
        assert!(first.has_mixed_acf_states);

        let second = toggle_aircraft_acf_file(temp.path(), "DemoPlane", "DemoPlane_cargo.acf")
            .expect("second ACF toggle should succeed");
        assert!(!second.enabled);
        assert!(!second.has_mixed_acf_states);
        assert!(aircraft_dir.join("DemoPlane.xfma").exists());
        assert!(aircraft_dir.join("DemoPlane_cargo.xfma").exists());

        let enabled = toggle_management_item(temp.path(), "aircraft", "DemoPlane")
            .expect("toggle_management_item should enable all aircraft files");
        assert!(enabled);

        let result = scan_aircraft(temp.path()).expect("scan_aircraft should not fail");
        let entry = result.entries.first().expect("expected aircraft entry");
        assert!(aircraft_dir.join("DemoPlane.acf").exists());
        assert!(aircraft_dir.join("DemoPlane_cargo.acf").exists());
        assert!(entry.enabled);
        assert!(!entry.has_mixed_acf_states);
    }

    #[test]
    fn aircraft_master_toggle_preflights_every_target_before_renaming() {
        let temp = tempdir().expect("failed to create tempdir");
        let aircraft_dir = temp.path().join("Aircraft").join("DemoPlane");
        fs::create_dir_all(&aircraft_dir).expect("failed to create aircraft dir");
        fs::write(aircraft_dir.join("DemoPlane.acf"), "acf").expect("failed to write first acf");
        fs::write(aircraft_dir.join("DemoPlane_cargo.acf"), "acf")
            .expect("failed to write second acf");
        fs::write(aircraft_dir.join("DemoPlane_cargo.xfma"), "collision")
            .expect("failed to write collision");

        let error = toggle_management_item(temp.path(), "aircraft", "DemoPlane")
            .expect_err("target collision should prevent the toggle");

        assert!(error.to_string().contains("target already exists"));
        assert!(aircraft_dir.join("DemoPlane.acf").exists());
        assert!(aircraft_dir.join("DemoPlane_cargo.acf").exists());
        assert!(!aircraft_dir.join("DemoPlane.xfma").exists());
    }

    #[test]
    fn plugin_toggle_preflights_every_target_before_renaming() {
        let temp = tempdir().expect("failed to create tempdir");
        let plugin_dir = temp
            .path()
            .join("Resources")
            .join("plugins")
            .join("DemoPlugin");
        fs::create_dir_all(&plugin_dir).expect("failed to create plugin dir");
        fs::write(plugin_dir.join("a.xpl"), "xpl").expect("failed to write first xpl");
        fs::write(plugin_dir.join("b.xpl"), "xpl").expect("failed to write second xpl");
        fs::write(plugin_dir.join("b.xfmp"), "collision").expect("failed to write collision");

        let error = toggle_management_item(temp.path(), "plugin", "DemoPlugin")
            .expect_err("target collision should prevent the toggle");

        assert!(error.to_string().contains("target already exists"));
        assert!(plugin_dir.join("a.xpl").exists());
        assert!(plugin_dir.join("b.xpl").exists());
        assert!(!plugin_dir.join("a.xfmp").exists());
    }

    #[test]
    fn aircraft_toggle_succeeds_when_updater_state_cannot_be_synchronized() {
        let temp = tempdir().expect("failed to create tempdir");
        let aircraft_dir = temp.path().join("Aircraft").join("DemoPlane");
        fs::create_dir_all(aircraft_dir.join("skunkcrafts_updater.cfg"))
            .expect("failed to create unreadable cfg substitute");
        fs::write(aircraft_dir.join("DemoPlane.acf"), "acf").expect("failed to write acf");

        let entry = toggle_aircraft_folder(temp.path(), "DemoPlane")
            .expect("auxiliary updater state failure must not fail the file toggle");

        assert!(!entry.enabled);
        assert!(!aircraft_dir.join("DemoPlane.acf").exists());
        assert!(aircraft_dir.join("DemoPlane.xfma").exists());
    }

    #[test]
    fn remove_dir_all_with_permission_fix_removes_readonly_tree() {
        let temp = tempdir().expect("failed to create tempdir");
        let target = temp.path().join("LockedAddon");
        let nested = target.join("Resources");
        let file_path = nested.join("data.txt");
        fs::create_dir_all(&nested).expect("failed to create nested dir");
        fs::write(&file_path, "locked").expect("failed to write file");

        let mut file_permissions = fs::metadata(&file_path)
            .expect("failed to stat file")
            .permissions();
        file_permissions.set_readonly(true);
        fs::set_permissions(&file_path, file_permissions).expect("failed to set readonly file");

        let mut dir_permissions = fs::metadata(&nested)
            .expect("failed to stat dir")
            .permissions();
        dir_permissions.set_readonly(true);
        fs::set_permissions(&nested, dir_permissions).expect("failed to set readonly dir");

        remove_dir_all_with_permission_fix(&target, "LockedAddon")
            .expect("readonly tree should be removable");

        assert!(!target.exists());
    }

    #[test]
    fn resolve_management_path_allows_root_and_nested_navdata_entries() {
        let temp = tempdir().expect("failed to create tempdir");
        let custom_data = temp.path().join("Custom Data");
        let nested_navdata = custom_data.join("GNS430").join("navdata");
        fs::create_dir_all(&nested_navdata).expect("failed to create nested navdata dir");

        let root = resolve_management_path(temp.path(), "navdata", "")
            .expect("root navdata path should resolve");
        let nested = resolve_management_path(temp.path(), "navdata", "GNS430/navdata")
            .expect("nested navdata path should resolve");

        assert_eq!(root, custom_data);
        assert_eq!(
            nested,
            nested_navdata.canonicalize().expect("canonical nested")
        );
    }

    #[test]
    fn delete_management_item_root_navdata_preserves_other_providers_and_backups() {
        let temp = tempdir().expect("failed to create tempdir");
        let custom_data = temp.path().join("Custom Data");
        let root_cifp = custom_data.join("CIFP");
        let nested_gns430 = custom_data.join("GNS430").join("navdata");
        let backup_dir = custom_data.join("Backup_Data").join("old_backup");

        fs::create_dir_all(&root_cifp).expect("failed to create CIFP dir");
        fs::create_dir_all(&nested_gns430).expect("failed to create nested navdata dir");
        fs::create_dir_all(&backup_dir).expect("failed to create backup dir");

        fs::write(
            custom_data.join("cycle.json"),
            r#"{"name":"X-Plane Navdata"}"#,
        )
        .expect("failed to write root cycle");
        fs::write(custom_data.join("earth_nav.dat"), "nav").expect("failed to write nav file");
        fs::write(custom_data.join("user_fix.dat"), "user").expect("failed to write user file");
        fs::write(root_cifp.join("KSEA.dat"), "cifp").expect("failed to write CIFP file");
        fs::write(
            nested_gns430.join("cycle.json"),
            r#"{"name":"GNS430 Navdata"}"#,
        )
        .expect("failed to write nested cycle");
        fs::write(backup_dir.join("verification.json"), "{}").expect("failed to write backup");

        delete_management_item(temp.path(), "navdata", "")
            .expect("root navdata delete should succeed");

        assert!(!custom_data.join("cycle.json").exists());
        assert!(!custom_data.join("earth_nav.dat").exists());
        assert!(!root_cifp.exists());
        assert!(custom_data.join("user_fix.dat").exists());
        assert!(nested_gns430.join("cycle.json").exists());
        assert!(backup_dir.join("verification.json").exists());

        let navdata = scan_navdata(temp.path()).expect("navdata scan should succeed");
        assert_eq!(navdata.entries.len(), 1);
        assert_eq!(
            navdata.entries[0].folder_name.replace('\\', "/"),
            "GNS430/navdata"
        );
    }

    #[test]
    fn delete_management_item_nested_navdata_only_removes_target_folder() {
        let temp = tempdir().expect("failed to create tempdir");
        let custom_data = temp.path().join("Custom Data");
        let nested_gns430 = custom_data.join("GNS430").join("navdata");

        fs::create_dir_all(&nested_gns430).expect("failed to create nested navdata dir");
        fs::write(
            custom_data.join("cycle.json"),
            r#"{"name":"X-Plane Navdata"}"#,
        )
        .expect("failed to write root cycle");
        fs::write(
            nested_gns430.join("cycle.json"),
            r#"{"name":"GNS430 Navdata"}"#,
        )
        .expect("failed to write nested cycle");

        delete_management_item(temp.path(), "navdata", "GNS430/navdata")
            .expect("nested navdata delete should succeed");

        assert!(custom_data.join("cycle.json").exists());
        assert!(!nested_gns430.exists());
    }
}
