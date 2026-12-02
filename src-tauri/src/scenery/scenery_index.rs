//! Scenery index management module
//!
//! This module manages a persistent SQLite database of scenery classifications
//! with cache invalidation based on directory modification times.

use crate::database::{SceneryQueries, CURRENT_SCHEMA_VERSION};
use crate::logger;
use crate::management_index::read_version_from_paths;
use crate::models::{
    is_global_airports_folder_name, SceneryCategory, SceneryIndex, SceneryIndexScanResult,
    SceneryIndexStats, SceneryIndexStatus, SceneryManagerData, SceneryManagerEntry,
    SceneryPackageInfo, GLOBAL_AIRPORTS_ENTRY_NAME,
};
use crate::scenery_classifier::classify_scenery;
use crate::scenery_sorting::simheaven_layer_number;
use crate::skunk_updater;
use anyhow::{anyhow, Result};
use rayon::prelude::*;
use sea_orm::DatabaseConnection;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

type AirportCoords = HashMap<(i32, i32), Vec<(String, Option<String>)>>;

// ============================================================================
// Windows Shortcut Resolution (COM API)
// ============================================================================

#[cfg(windows)]
mod shortcut_resolver {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use winapi::shared::guiddef::GUID;
    use winapi::shared::minwindef::MAX_PATH;
    use winapi::shared::winerror::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
    use winapi::um::combaseapi::{CoCreateInstance, CoInitializeEx, CoUninitialize};
    use winapi::um::objbase::COINIT_APARTMENTTHREADED;
    use winapi::um::objidl::IPersistFile;
    use winapi::um::shobjidl_core::IShellLinkW;
    use winapi::Interface;

    // CLSID_ShellLink: 00021401-0000-0000-C000-000000000046
    const CLSID_SHELL_LINK: GUID = GUID {
        Data1: 0x00021401,
        Data2: 0x0000,
        Data3: 0x0000,
        Data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    /// RAII wrapper for COM initialization
    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        /// Initialize COM with apartment threading model
        fn new() -> Option<Self> {
            unsafe {
                let hr = CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED);
                if hr == S_OK || hr == S_FALSE {
                    Some(Self {
                        should_uninit: true,
                    })
                } else if hr == RPC_E_CHANGED_MODE {
                    logger::log_info(
                        "  COM already initialized with different threading model",
                        Some("scenery_index"),
                    );
                    Some(Self {
                        should_uninit: false,
                    })
                } else {
                    logger::log_info(
                        &format!("  Failed to initialize COM, HRESULT: 0x{:08X}", hr),
                        Some("scenery_index"),
                    );
                    None
                }
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    /// RAII wrapper for IShellLinkW COM interface
    struct ShellLinkGuard {
        ptr: *mut IShellLinkW,
    }

    impl ShellLinkGuard {
        fn new() -> Option<Self> {
            unsafe {
                let mut shell_link: *mut IShellLinkW = ptr::null_mut();
                let hr = CoCreateInstance(
                    &CLSID_SHELL_LINK,
                    ptr::null_mut(),
                    1, // CLSCTX_INPROC_SERVER
                    &IShellLinkW::uuidof(),
                    &mut shell_link as *mut *mut _ as *mut *mut _,
                );
                if hr == S_OK && !shell_link.is_null() {
                    Some(Self { ptr: shell_link })
                } else {
                    logger::log_info(
                        &format!("  Failed to create IShellLink, HRESULT: 0x{:08X}", hr),
                        Some("scenery_index"),
                    );
                    None
                }
            }
        }

        fn as_ptr(&self) -> *mut IShellLinkW {
            self.ptr
        }
    }

    impl Drop for ShellLinkGuard {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                unsafe { (*self.ptr).Release() };
            }
        }
    }

    /// RAII wrapper for IPersistFile COM interface
    struct PersistFileGuard {
        ptr: *mut IPersistFile,
    }

    impl PersistFileGuard {
        fn from_shell_link(shell_link: &ShellLinkGuard) -> Option<Self> {
            unsafe {
                let mut persist_file: *mut IPersistFile = ptr::null_mut();
                let hr = (*shell_link.as_ptr()).QueryInterface(
                    &IPersistFile::uuidof(),
                    &mut persist_file as *mut *mut _ as *mut *mut _,
                );
                if hr == S_OK && !persist_file.is_null() {
                    Some(Self { ptr: persist_file })
                } else {
                    logger::log_info(
                        &format!("  Failed to query IPersistFile, HRESULT: 0x{:08X}", hr),
                        Some("scenery_index"),
                    );
                    None
                }
            }
        }

        fn load(&self, path: &Path) -> bool {
            unsafe {
                let wide_path: Vec<u16> = path
                    .as_os_str()
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                let hr = (*self.ptr).Load(wide_path.as_ptr(), 0);
                if hr != S_OK {
                    logger::log_info(
                        &format!("  Failed to load shortcut file, HRESULT: 0x{:08X}", hr),
                        Some("scenery_index"),
                    );
                }
                hr == S_OK
            }
        }
    }

    impl Drop for PersistFileGuard {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                unsafe { (*self.ptr).Release() };
            }
        }
    }

    /// Get the target path from a loaded shell link
    fn get_shell_link_target(shell_link: &ShellLinkGuard) -> Option<PathBuf> {
        unsafe {
            let mut target_path = vec![0u16; MAX_PATH];
            let hr = (*shell_link.as_ptr()).GetPath(
                target_path.as_mut_ptr(),
                MAX_PATH as i32,
                ptr::null_mut(),
                0,
            );
            if hr == S_OK {
                let len = target_path.iter().position(|&c| c == 0).unwrap_or(MAX_PATH);
                let target_str = String::from_utf16_lossy(&target_path[..len]);
                logger::log_info(
                    &format!("  Shortcut target (COM API): {:?}", target_str),
                    Some("scenery_index"),
                );
                let path = PathBuf::from(target_str);
                if path.exists() && path.is_dir() {
                    return Some(path);
                }
            } else {
                logger::log_info(
                    &format!("  GetPath failed with HRESULT: 0x{:08X}", hr),
                    Some("scenery_index"),
                );
            }
            None
        }
    }

    /// Resolve a Windows shortcut (.lnk) to its target path
    pub fn resolve(lnk_path: &Path) -> Option<PathBuf> {
        let _com = ComGuard::new()?;
        let shell_link = ShellLinkGuard::new()?;
        let persist_file = PersistFileGuard::from_shell_link(&shell_link)?;

        if !persist_file.load(lnk_path) {
            return None;
        }

        get_shell_link_target(&shell_link)
    }
}

/// Resolve Windows shortcut (.lnk) to actual path using Windows COM API
#[cfg(windows)]
pub(crate) fn resolve_shortcut(lnk_path: &Path) -> Option<PathBuf> {
    shortcut_resolver::resolve(lnk_path)
}

#[cfg(not(windows))]
pub(crate) fn resolve_shortcut(_lnk_path: &Path) -> Option<PathBuf> {
    None
}

fn is_sam_folder_name(folder_name: &str) -> bool {
    let folder_lower = folder_name.to_lowercase();

    let parts: Vec<&str> = folder_lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();

    let has_sam_word = parts.contains(&"sam");
    let has_sam_suffix = parts.iter().any(|&part| {
        part.ends_with("sam") && part.len() > 3 && {
            let prefix = &part[..part.len() - 3];
            matches!(prefix, "open" | "my" | "custom" | "new")
        }
    });

    has_sam_word || has_sam_suffix
}

fn is_lines3d_folder_name(folder_name: &str) -> bool {
    folder_name.trim().eq_ignore_ascii_case("lines3d")
}

fn should_promote_to_fixed_high_priority(folder_name: &str, info: &SceneryPackageInfo) -> bool {
    (is_sam_folder_name(folder_name) || is_lines3d_folder_name(folder_name))
        && info.has_library_txt
        && !info.has_dsf
        && !info.has_apt_dat
}

fn has_manual_category_override(info: &SceneryPackageInfo) -> bool {
    info.original_category.as_ref().is_some_and(|original| {
        &info.category != original
            && !(info.category == SceneryCategory::AirportMesh
                && original == &SceneryCategory::Mesh)
    })
}

fn preserve_user_managed_state(existing: &SceneryPackageInfo, classified: &mut SceneryPackageInfo) {
    classified.enabled = existing.enabled;

    if has_manual_category_override(existing) {
        classified.category = existing.category.clone();
        classified.sub_priority = existing.sub_priority;
    }
}

fn apply_known_package_profiles(packages: &mut [SceneryPackageInfo]) -> bool {
    let mut changed = false;

    for package in packages {
        let Some(layer_number) = simheaven_layer_number(&package.folder_name) else {
            continue;
        };

        let has_manual_override = has_manual_category_override(package);
        if package.original_category.as_ref() != Some(&SceneryCategory::RegionalOverlay) {
            package.original_category = Some(SceneryCategory::RegionalOverlay);
            changed = true;
        }

        if !has_manual_override && package.category != SceneryCategory::RegionalOverlay {
            package.category = SceneryCategory::RegionalOverlay;
            changed = true;
        }
        if package.category == SceneryCategory::RegionalOverlay
            && package.sub_priority != layer_number
        {
            package.sub_priority = layer_number;
            changed = true;
        }
    }

    changed
}

fn read_scenery_update_info(folder_path: &Path) -> (Option<String>, Option<String>, Option<bool>) {
    let cfg_path = skunk_updater::local_config_path(folder_path);
    read_version_from_paths(cfg_path.as_deref(), &[])
}

/// Common sorting comparison for non-FixedHighPriority scenery packages
/// This ensures consistent ordering between rebuild_index, recalculate_sort_order, and reset_sort_order
fn compare_packages_for_sorting(
    name_a: &str,
    info_a: &SceneryPackageInfo,
    name_b: &str,
    info_b: &SceneryPackageInfo,
) -> std::cmp::Ordering {
    let priority_a = (info_a.category.priority(), info_a.sub_priority);
    let priority_b = (info_b.category.priority(), info_b.sub_priority);

    match priority_a.cmp(&priority_b) {
        std::cmp::Ordering::Equal => {
            if info_a.category == SceneryCategory::FixedHighPriority
                && info_b.category == SceneryCategory::FixedHighPriority
            {
                // Keep Lines3D at the absolute top of FixedHighPriority.
                let lines3d_a = is_lines3d_folder_name(name_a);
                let lines3d_b = is_lines3d_folder_name(name_b);
                match lines3d_b.cmp(&lines3d_a) {
                    std::cmp::Ordering::Equal => {}
                    other => return other,
                }

                // Keep SAM entries near the top, after Lines3D.
                let sam_a = is_sam_folder_name(name_a);
                let sam_b = is_sam_folder_name(name_b);
                match sam_b.cmp(&sam_a) {
                    std::cmp::Ordering::Equal => {}
                    other => return other,
                }
            }

            if info_a.category == info_b.category
                && matches!(
                    info_a.category,
                    SceneryCategory::AirportMesh | SceneryCategory::Mesh
                )
            {
                // For Mesh category with sub_priority > 0 (XPME), sort only by folder name
                // XPME mesh should be at the bottom of Mesh category, sorted alphabetically
                if info_a.category == SceneryCategory::Mesh && info_a.sub_priority > 0 {
                    name_a.to_lowercase().cmp(&name_b.to_lowercase())
                } else {
                    // Non-XPME: sort by tile count first, then folder name
                    match info_a
                        .earth_nav_tile_count
                        .cmp(&info_b.earth_nav_tile_count)
                    {
                        std::cmp::Ordering::Equal => {
                            name_a.to_lowercase().cmp(&name_b.to_lowercase())
                        }
                        other => other,
                    }
                }
            } else {
                name_a.to_lowercase().cmp(&name_b.to_lowercase())
            }
        }
        other => other,
    }
}

fn compare_fixed_high_priority_packages(
    name_a: &str,
    info_a: &SceneryPackageInfo,
    name_b: &str,
    info_b: &SceneryPackageInfo,
) -> std::cmp::Ordering {
    // Keep Lines3D at the absolute top of FixedHighPriority.
    let lines3d_a = is_lines3d_folder_name(name_a);
    let lines3d_b = is_lines3d_folder_name(name_b);
    match lines3d_b.cmp(&lines3d_a) {
        std::cmp::Ordering::Equal => {}
        other => return other,
    }

    // Keep SAM entries near the top, after Lines3D.
    let sam_a = is_sam_folder_name(name_a);
    let sam_b = is_sam_folder_name(name_b);
    match sam_b.cmp(&sam_a) {
        std::cmp::Ordering::Equal => {}
        other => return other,
    }

    match info_a.sort_order.cmp(&info_b.sort_order) {
        std::cmp::Ordering::Equal => name_a.to_lowercase().cmp(&name_b.to_lowercase()),
        other => other,
    }
}

fn is_darkblue_folder_name(folder_name: &str) -> bool {
    folder_name
        .get(..9)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("DarkBlue-"))
}

fn is_darkblue_package_linked_to_airport_by_prefix(
    package_folder_name: &str,
    airport_folder_name: &str,
) -> bool {
    let package_lower = package_folder_name.to_lowercase();
    let airport_lower = airport_folder_name.to_lowercase();
    if !package_lower.starts_with(&airport_lower) {
        return false;
    }

    let suffix = &package_folder_name[airport_folder_name.len()..];
    suffix.starts_with('_') || suffix.starts_with('-')
}

fn find_darkblue_airport_folder_for_package(
    package_folder_name: &str,
    airport_folder_names: &[String],
) -> Option<String> {
    let mut best_match: Option<String> = None;

    for airport_folder_name in airport_folder_names {
        if !is_darkblue_package_linked_to_airport_by_prefix(
            package_folder_name,
            airport_folder_name,
        ) {
            continue;
        }

        let should_replace = match best_match.as_ref() {
            Some(current) => airport_folder_name.len() > current.len(),
            None => true,
        };

        if should_replace {
            best_match = Some(airport_folder_name.clone());
        }
    }

    best_match
}

fn apply_darkblue_airport_package_anchors(
    packages: &mut Vec<SceneryPackageInfo>,
    airport_mesh_matches: &HashMap<String, String>,
) {
    if packages.is_empty() {
        return;
    }

    let ordered_names: Vec<String> = packages.iter().map(|pkg| pkg.folder_name.clone()).collect();
    let darkblue_airport_folders: Vec<String> = packages
        .iter()
        .filter(|pkg| pkg.category == SceneryCategory::Airport)
        .filter(|pkg| is_darkblue_folder_name(&pkg.folder_name))
        .map(|pkg| pkg.folder_name.clone())
        .collect();
    let available_names: HashSet<String> = ordered_names.iter().cloned().collect();
    let mut anchors_by_airport: HashMap<String, Vec<String>> = HashMap::new();
    let mut anchored_names: HashSet<String> = HashSet::new();

    for pkg in packages.iter() {
        if !matches!(
            pkg.category,
            SceneryCategory::Overlay | SceneryCategory::AirportMesh
        ) || !is_darkblue_folder_name(&pkg.folder_name)
        {
            continue;
        }

        let airport_folder = airport_mesh_matches
            .get(&pkg.folder_name)
            .cloned()
            .or_else(|| {
                find_darkblue_airport_folder_for_package(
                    &pkg.folder_name,
                    &darkblue_airport_folders,
                )
            });

        let Some(airport_folder) = airport_folder else {
            continue;
        };
        if !available_names.contains(&airport_folder) {
            continue;
        }

        anchors_by_airport
            .entry(airport_folder)
            .or_default()
            .push(pkg.folder_name.clone());
        anchored_names.insert(pkg.folder_name.clone());
    }

    if anchored_names.is_empty() {
        return;
    }

    let mut package_map: HashMap<String, SceneryPackageInfo> = packages
        .drain(..)
        .map(|pkg| (pkg.folder_name.clone(), pkg))
        .collect();
    let mut reordered = Vec::with_capacity(ordered_names.len());

    for name in &ordered_names {
        if anchored_names.contains(name) {
            continue;
        }

        if let Some(pkg) = package_map.remove(name) {
            reordered.push(pkg);
        }

        if let Some(anchored) = anchors_by_airport.get(name) {
            for anchored_name in anchored {
                if let Some(pkg) = package_map.remove(anchored_name) {
                    reordered.push(pkg);
                }
            }
        }
    }

    // Any unmatched leftovers keep their original relative order.
    for name in &ordered_names {
        if let Some(pkg) = package_map.remove(name) {
            reordered.push(pkg);
        }
    }

    *packages = reordered;
}

fn apply_airport_mesh_matches(
    packages: &mut [SceneryPackageInfo],
    airport_mesh_matches: &HashMap<String, String>,
) -> bool {
    let mut category_changed = false;

    for pkg in packages.iter_mut() {
        if pkg.category == SceneryCategory::Mesh
            && airport_mesh_matches.contains_key(&pkg.folder_name)
        {
            pkg.category = SceneryCategory::AirportMesh;
            category_changed = true;
        }
    }

    category_changed
}

fn sort_packages_with_special_rules(
    xplane_path: &Path,
    packages: &mut Vec<SceneryPackageInfo>,
) -> bool {
    let known_profile_changed = apply_known_package_profiles(packages);
    let airport_mesh_matches = detect_airport_mesh_matches_with_path(xplane_path, packages);
    let category_changed = apply_airport_mesh_matches(packages, &airport_mesh_matches);

    let airport_priority_changed = crate::scenery_sort_strategy::assign_sub_priorities(packages);

    let mut fixed_packages = Vec::new();
    let mut other_packages = Vec::new();

    for pkg in packages.drain(..) {
        if pkg.category == SceneryCategory::FixedHighPriority {
            fixed_packages.push(pkg);
        } else {
            other_packages.push(pkg);
        }
    }

    fixed_packages
        .sort_by(|a, b| compare_fixed_high_priority_packages(&a.folder_name, a, &b.folder_name, b));
    other_packages
        .sort_by(|a, b| compare_packages_for_sorting(&a.folder_name, a, &b.folder_name, b));

    fixed_packages.extend(other_packages);
    apply_darkblue_airport_package_anchors(&mut fixed_packages, &airport_mesh_matches);
    *packages = fixed_packages;

    known_profile_changed || category_changed || airport_priority_changed
}

/// Manager for scenery index operations
pub struct SceneryIndexManager {
    xplane_path: PathBuf,
    db: DatabaseConnection,
}

impl SceneryIndexManager {
    /// Create a new index manager
    pub fn new(xplane_path: &Path, db: DatabaseConnection) -> Self {
        Self {
            xplane_path: xplane_path.to_path_buf(),
            db,
        }
    }

    /// Only a complete scan establishes a baseline, including for an empty root.
    pub async fn has_index(&self) -> Result<bool> {
        Ok(SceneryQueries::get_metadata(&self.db, "version")
            .await
            .map_err(|e| anyhow!("{}", e))?
            .is_some())
    }

    /// Load index from database or create new empty index
    pub async fn load_index(&self) -> Result<SceneryIndex> {
        // Check if database has any packages
        let has_packages = SceneryQueries::has_packages(&self.db)
            .await
            .map_err(|e| anyhow!("{}", e))?;

        if has_packages || self.has_index().await? {
            SceneryQueries::load_all(&self.db)
                .await
                .map_err(|e| anyhow!("{}", e))
        } else {
            Ok(self.create_empty_index())
        }
    }

    /// Save index to database
    pub async fn save_index(&self, index: &SceneryIndex) -> Result<()> {
        SceneryQueries::save_all(&self.db, index)
            .await
            .map_err(|e| anyhow!("{}", e))
    }

    /// Update or add a single package in the index
    pub async fn update_package(&self, package_info: SceneryPackageInfo) -> Result<()> {
        SceneryQueries::update_package(&self.db, &package_info)
            .await
            .map_err(|e| anyhow!("{}", e))
    }

    /// Scan all scenery packages and replace the existing index in one transaction.
    pub async fn rebuild_index(&self) -> Result<SceneryIndex> {
        let custom_scenery_path = self.xplane_path.join("Custom Scenery");
        if !custom_scenery_path.exists() {
            return Err(anyhow!("Custom Scenery folder not found"));
        }

        let first_baseline = !self.has_index().await?;
        let xplane_path = self.xplane_path.clone();
        let custom_scenery_path = custom_scenery_path.clone();

        let mut index = tokio::task::spawn_blocking(move || -> Result<SceneryIndex> {
            // Collect all scenery folders (including symlinks and .lnk shortcuts)
            // Track shortcuts by their target path to correctly map shortcut names
            // Key: canonical target path, Value: (shortcut_name without .lnk, normalized_target_path for ini)
            let mut shortcut_target_map: HashMap<PathBuf, (String, String)> = HashMap::new();

            let scenery_folders: Vec<PathBuf> = fs::read_dir(&custom_scenery_path)?
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    let path = e.path();

                    // Check if it's a .lnk file (Windows shortcut)
                    if path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
                    {
                        // Use shortcut file name (without .lnk extension) as the entry name
                        // This prevents conflicts when multiple shortcuts point to folders with the same name
                        let shortcut_name = path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| "<unknown>".to_string());
                        logger::log_info(
                            &format!("Attempting to resolve shortcut: {}.lnk", shortcut_name),
                            Some("scenery_index"),
                        );

                        // Try to resolve the shortcut
                        if let Some(target) = resolve_shortcut(&path) {
                            logger::log_info(
                                &format!(
                                    "✓ Resolved shortcut {}.lnk -> {:?}",
                                    shortcut_name, target
                                ),
                                Some("scenery_index"),
                            );

                            // Store the mapping from target path to shortcut info
                            let target_path_str = target.to_string_lossy().to_string();
                            // Convert backslashes to forward slashes for scenery_packs.ini compatibility
                            let normalized_path_str = target_path_str.replace('\\', "/");
                            shortcut_target_map
                                .insert(target.clone(), (shortcut_name, normalized_path_str));

                            return Some(target);
                        } else {
                            logger::log_info(
                                &format!("✗ Failed to resolve shortcut: {:?}", path),
                                Some("scenery_index"),
                            );
                            return None;
                        }
                    }

                    // Check if it's a directory (including symlinks)
                    if path.metadata().map(|m| m.is_dir()).unwrap_or(false) {
                        return Some(path);
                    }

                    None
                })
                .collect();

            logger::log_info(
                &format!(
                    "Rebuilding scenery index for {} packages",
                    scenery_folders.len()
                ),
                Some("scenery_index"),
            );

            // Classify all packages
            // Track which path each package came from to correctly handle shortcuts
            // Use sequential processing in debug log mode for ordered logs, parallel otherwise
            let packages_with_paths: Vec<(PathBuf, SceneryPackageInfo)> =
                if logger::is_debug_enabled() {
                    // Sequential processing for ordered debug logs
                    scenery_folders
                        .iter()
                        .filter_map(|folder| match classify_scenery(folder, &xplane_path) {
                            Ok(info) => Some((folder.clone(), info)),
                            Err(e) => {
                                logger::log_info(
                                    &format!("Failed to classify {:?}: {}", folder, e),
                                    Some("scenery_index"),
                                );
                                None
                            }
                        })
                        .collect()
                } else {
                    // Parallel processing for better performance when not in debug mode
                    scenery_folders
                        .par_iter()
                        .filter_map(|folder| match classify_scenery(folder, &xplane_path) {
                            Ok(info) => Some((folder.clone(), info)),
                            Err(e) => {
                                logger::log_info(
                                    &format!("Failed to classify {:?}: {}", folder, e),
                                    Some("scenery_index"),
                                );
                                None
                            }
                        })
                        .collect()
                };

            // Post-process: Set folder_name and actual_path for shortcut entries
            // For shortcuts, use the shortcut name (not target folder name) to avoid conflicts
            let mut packages_vec: Vec<SceneryPackageInfo> =
                Vec::with_capacity(packages_with_paths.len());
            for (path, mut info) in packages_with_paths {
                if let Some((shortcut_name, actual_path)) = shortcut_target_map.get(&path) {
                    // This entry came from a shortcut - use shortcut name and set actual_path
                    logger::log_info(
                        &format!(
                            "Shortcut entry: {} (target folder: {}) -> actual_path: {}",
                            shortcut_name, info.folder_name, actual_path
                        ),
                        Some("scenery_index"),
                    );
                    info.folder_name = shortcut_name.clone();
                    info.actual_path = Some(actual_path.clone());
                }
                packages_vec.push(info);
            }

            // Apply shared post-processing and sorting rules.
            if crate::scenery_sorting::auto_sort_enabled() {
                sort_packages_with_special_rules(&xplane_path, &mut packages_vec);
            } else {
                packages_vec.sort_by(|a, b| a.folder_name.cmp(&b.folder_name));
            }

            // Assign sort_order and set default enabled state
            // Fresh rebuild: Unrecognized packages default to disabled, others default to enabled
            let packages: HashMap<String, SceneryPackageInfo> = packages_vec
                .into_iter()
                .enumerate()
                .map(|(index, mut info)| {
                    info.sort_order = index as u32;
                    // Unrecognized packages default to disabled, others default to enabled
                    info.enabled = info.category != SceneryCategory::Unrecognized;
                    (info.folder_name.clone(), info)
                })
                .collect();

            Ok(SceneryIndex {
                version: CURRENT_SCHEMA_VERSION as u32,
                packages,
                last_updated: SystemTime::now(),
            })
        })
        .await
        .map_err(|e| anyhow!("Blocking task failed: {}", e))??;

        // A fresh database (including after upgrade) must use this installation's
        // existing load order and enabled flags as its baseline, even with auto-sort on.
        if first_baseline && crate::scenery_sorting::auto_sort_enabled() {
            crate::scenery_packs_manager::SceneryPacksManager::new(
                &self.xplane_path,
                self.db.clone(),
            )
            .import_file_state(&mut index)
            .await?;
        }
        let index = self.update_missing_libraries(index).await?;
        logger::log_info(
            &format!(
                "Scenery index rebuilt with {} packages",
                index.packages.len()
            ),
            Some("scenery_index"),
        );

        Ok(index)
    }

    /// Update missing libraries for all packages using the complete index
    async fn update_missing_libraries(&self, mut index: SceneryIndex) -> Result<SceneryIndex> {
        if !crate::scenery_sorting::auto_sort_enabled() {
            crate::scenery_packs_manager::SceneryPacksManager::new(
                &self.xplane_path,
                self.db.clone(),
            )
            .import_file_state(&mut index)
            .await?;
        }
        logger::log_info(
            "Updating missing libraries for all packages...",
            Some("scenery_index"),
        );

        // Build library index from the complete scenery index
        let library_index = build_library_index_from_scenery_index(&index);

        // Update each package's missing_libraries
        for (folder_name, package_info) in index.packages.iter_mut() {
            let mut missing = Vec::new();

            for lib_name in &package_info.required_libraries {
                // Skip self-references
                if lib_name.eq_ignore_ascii_case(folder_name) {
                    continue;
                }

                // Check if this is a subdirectory within the current scenery package
                let scenery_path = self.xplane_path.join("Custom Scenery").join(folder_name);
                let subdir_path = scenery_path.join(lib_name);
                if subdir_path.exists() && subdir_path.is_dir() {
                    continue;
                }

                // Check if this library name is in the library index
                if !library_index.contains_key(&lib_name.to_lowercase()) {
                    missing.push(lib_name.clone());
                }
            }

            package_info.missing_libraries = missing;
        }

        // Save the updated index
        self.save_index(&index).await?;
        logger::log_info(
            "Missing libraries updated for all packages",
            Some("scenery_index"),
        );

        Ok(index)
    }

    /// Recalculate sort_order for all packages using the same sorting logic as rebuild_index
    /// This ensures incremental updates produce consistent ordering with full rebuilds
    fn recalculate_sort_order(index: &mut SceneryIndex, xplane_path: &Path) {
        if index.packages.is_empty() {
            return;
        }

        // Promote special high-priority libraries (Lines3D, SAM) before sorting.
        for (name, info) in index.packages.iter_mut() {
            if is_global_airports_folder_name(name)
                && (info.category != SceneryCategory::DefaultAirport || info.sub_priority != 0)
            {
                info.category = SceneryCategory::DefaultAirport;
                info.sub_priority = 0;
            }

            if should_promote_to_fixed_high_priority(name, info)
                && info.category != SceneryCategory::FixedHighPriority
            {
                info.category = SceneryCategory::FixedHighPriority;
                info.sub_priority = 0;
            }
        }

        let mut packages_vec: Vec<SceneryPackageInfo> =
            index.packages.drain().map(|(_, v)| v).collect();
        sort_packages_with_special_rules(xplane_path, &mut packages_vec);
        let package_count = packages_vec.len();

        for (new_order, mut info) in packages_vec.into_iter().enumerate() {
            info.sort_order = new_order as u32;
            index.packages.insert(info.folder_name.clone(), info);
        }

        logger::log_info(
            &format!("Recalculated sort order for {} packages", package_count),
            Some("scenery_index"),
        );
    }

    /// Update index incrementally - only re-classify modified packages
    pub async fn update_index(&self) -> Result<SceneryIndex> {
        self.update_index_with_locked_entries(Vec::new()).await
    }

    /// Update index incrementally while preserving locked scenery sort positions.
    pub async fn update_index_with_locked_entries(
        &self,
        locked_folder_names: Vec<String>,
    ) -> Result<SceneryIndex> {
        let custom_scenery_path = self.xplane_path.join("Custom Scenery");
        if !custom_scenery_path.exists() {
            return Err(anyhow!("Custom Scenery folder not found"));
        }

        let index = self.load_index().await?;
        let xplane_path = self.xplane_path.clone();
        let custom_scenery_path = custom_scenery_path.clone();
        let locked_folder_names_for_sort = locked_folder_names.clone();
        let locked_name_set: HashSet<String> = locked_folder_names
            .iter()
            .map(|name| name.trim().to_lowercase())
            .filter(|name| !name.is_empty())
            .collect();

        let index = tokio::task::spawn_blocking(move || -> Result<SceneryIndex> {
            let mut index = index;

            // Track shortcuts by their target path
            // Key: target path, Value: (shortcut_name without .lnk, normalized_target_path for ini)
            let mut shortcut_target_map: HashMap<PathBuf, (String, String)> = HashMap::new();

            // Get current scenery folders (including symlinks and .lnk shortcuts)
            // Key: entry name (shortcut name for shortcuts, folder name for directories)
            // Value: actual path to scan
            let current_folders: HashMap<String, PathBuf> = fs::read_dir(&custom_scenery_path)?
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    let path = e.path();

                    // Check if it's a .lnk file (Windows shortcut)
                    if path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
                    {
                        // Try to resolve the shortcut
                        if let Some(target) = resolve_shortcut(&path) {
                            // Use shortcut file name (without .lnk) as the entry name
                            // This prevents conflicts when multiple shortcuts point to folders with the same name
                            let shortcut_name = path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| "<unknown>".to_string());
                            // Track the resolved target path for writing to scenery_packs.ini
                            let target_path_str = target.to_string_lossy().to_string();
                            // Convert backslashes to forward slashes for scenery_packs.ini compatibility
                            let normalized_path_str = target_path_str.replace('\\', "/");
                            shortcut_target_map.insert(
                                target.clone(),
                                (shortcut_name.clone(), normalized_path_str),
                            );
                            return Some((shortcut_name, target));
                        }
                        return None;
                    }

                    // Check if it's a directory (including symlinks)
                    if path.metadata().map(|m| m.is_dir()).unwrap_or(false) {
                        if let Some(name) = e.file_name().to_str() {
                            return Some((name.to_string(), path));
                        }
                    }

                    None
                })
                .collect();

            // Remove stale entries (deleted folders)
            let stale_keys: Vec<String> = index
                .packages
                .keys()
                .filter(|name| !current_folders.contains_key(*name))
                .cloned()
                .collect();

            for key in stale_keys {
                index.packages.remove(&key);
                crate::log_debug!(&format!("Removed stale entry: {}", key), "scenery_index");
            }

            // Find packages that need updating
            let packages_to_update: Vec<PathBuf> = current_folders
                .iter()
                .filter(|(name, path)| {
                    // Skip dynamic content packages (e.g., AutoOrtho XPME_* packages)
                    // These packages generate content on-the-fly and their modification time
                    // changes frequently, which would cause unnecessary re-indexing
                    if name.starts_with("XPME_") {
                        // Only update if not in index (new package)
                        return !index.packages.contains_key(*name);
                    }

                    // Check if package is new or modified
                    if let Some(existing) = index.packages.get(*name) {
                        // Older indexes classified numbered X-WORLD layers with only library.txt
                        // as ordinary libraries. Refresh their detected category on upgrade.
                        if existing
                            .original_category
                            .as_ref()
                            .unwrap_or(&existing.category)
                            == &SceneryCategory::Library
                            && path
                                .file_name()
                                .and_then(|name| name.to_str())
                                .and_then(simheaven_layer_number)
                                .is_some()
                        {
                            return true;
                        }

                        // Recovery path: if a package has library.txt but currently no exported
                        // library names in index, force one re-classification so parser fixes
                        // are applied during incremental scans (e.g., non-UTF8 library.txt).
                        if existing.has_library_txt && existing.exported_library_names.is_empty() {
                            return true;
                        }

                        // Compare modification times
                        if let Ok(metadata) = fs::metadata(path) {
                            if let Ok(modified) = metadata.modified() {
                                return modified > existing.indexed_at;
                            }
                        }
                        false
                    } else {
                        true // New package
                    }
                })
                .map(|(_, path)| path.clone())
                .collect();

            if !packages_to_update.is_empty() {
                logger::log_info(
                    &format!("Updating {} scenery packages", packages_to_update.len()),
                    Some("scenery_index"),
                );

                // Keep current sort slots for locked entries before recalculation.
                let locked_anchor_orders: HashMap<String, usize> = index
                    .packages
                    .iter()
                    .filter(|(name, _)| locked_name_set.contains(&name.to_lowercase()))
                    .map(|(name, info)| (name.to_lowercase(), info.sort_order as usize))
                    .collect();

                // Classify updated packages
                // Track which path each package came from to correctly handle shortcuts
                // Use sequential processing in debug log mode for ordered logs, parallel otherwise
                let packages_with_paths: Vec<(PathBuf, SceneryPackageInfo)> =
                    if logger::is_debug_enabled() {
                        // Sequential processing for ordered debug logs
                        packages_to_update
                            .iter()
                            .filter_map(|folder| {
                                classify_scenery(folder, &xplane_path)
                                    .ok()
                                    .map(|info| (folder.clone(), info))
                            })
                            .collect()
                    } else {
                        // Parallel processing for better performance when not in debug mode
                        packages_to_update
                            .par_iter()
                            .filter_map(|folder| {
                                classify_scenery(folder, &xplane_path)
                                    .ok()
                                    .map(|info| (folder.clone(), info))
                            })
                            .collect()
                    };

                for (path, mut info) in packages_with_paths {
                    // Check if this entry came from a shortcut
                    if let Some((shortcut_name, actual_path)) = shortcut_target_map.get(&path) {
                        // Use shortcut name and set actual_path
                        info.folder_name = shortcut_name.clone();
                        info.actual_path = Some(actual_path.clone());
                    }
                    if let Some(existing) = index.packages.get(&info.folder_name) {
                        preserve_user_managed_state(existing, &mut info);
                    }
                    index.packages.insert(info.folder_name.clone(), info);
                }

                // After adding new packages, recalculate sort_order using the same logic as rebuild_index
                // This ensures incremental updates produce the same ordering as full rebuilds
                if crate::scenery_sorting::auto_sort_enabled() {
                    Self::recalculate_sort_order(&mut index, &xplane_path);
                }

                if crate::scenery_sorting::auto_sort_enabled() && !locked_anchor_orders.is_empty() {
                    let mut sorted_entries: Vec<(&String, &SceneryPackageInfo)> =
                        index.packages.iter().collect();
                    sorted_entries.sort_by(|(name_a, info_a), (name_b, info_b)| {
                        info_a
                            .sort_order
                            .cmp(&info_b.sort_order)
                            .then_with(|| name_a.to_lowercase().cmp(&name_b.to_lowercase()))
                    });
                    let sorted_names: Vec<String> = sorted_entries
                        .into_iter()
                        .map(|(name, _)| name.clone())
                        .collect();

                    let (_, locked_applied) = Self::apply_sort_order_with_locked_slots(
                        &mut index,
                        &sorted_names,
                        &locked_folder_names_for_sort,
                        Some(&locked_anchor_orders),
                    );
                    if locked_applied > 0 {
                        logger::log_info(
                            &format!(
                                "Incremental update preserved {} locked scenery positions",
                                locked_applied
                            ),
                            Some("scenery_index"),
                        );
                    }
                }
            }

            // Also update actual_path for existing entries that are shortcuts
            // (in case they weren't updated but the shortcut info needs to be preserved)
            for (folder_name, info) in index.packages.iter_mut() {
                // Look up by folder_name in shortcut_target_map values (shortcut names)
                for (shortcut_name, actual_path) in shortcut_target_map.values() {
                    if folder_name == shortcut_name {
                        if info.actual_path.is_none()
                            || info.actual_path.as_ref() != Some(actual_path)
                        {
                            info.actual_path = Some(actual_path.clone());
                        }
                        break;
                    }
                }
            }

            index.last_updated = SystemTime::now();

            Ok(index)
        })
        .await
        .map_err(|e| anyhow!("Blocking task failed: {}", e))??;
        let index = self.update_missing_libraries(index).await?;

        Ok(index)
    }

    /// Check if a package needs re-classification
    pub async fn is_package_stale(&self, folder_name: &str, folder_path: &Path) -> Result<bool> {
        let index = self.load_index().await?;
        let folder_name = folder_name.to_string();
        let folder_path = folder_path.to_path_buf();

        tokio::task::spawn_blocking(move || {
            if let Some(existing) = index.packages.get(&folder_name) {
                if let Ok(metadata) = fs::metadata(&folder_path) {
                    if let Ok(modified) = metadata.modified() {
                        return Ok(modified > existing.indexed_at);
                    }
                }
            }

            Ok(true) // Assume stale if we can't determine
        })
        .await
        .map_err(|e| anyhow!("Blocking task failed: {}", e))?
    }

    /// Get package info from index
    pub async fn get_package(&self, folder_name: &str) -> Result<Option<SceneryPackageInfo>> {
        let index = self.load_index().await?;
        Ok(index.packages.get(folder_name).cloned())
    }

    /// Get or classify a package (uses cache if available and not stale)
    pub async fn get_or_classify(&self, folder_path: &Path) -> Result<SceneryPackageInfo> {
        let folder_name = folder_path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| anyhow!("Invalid folder name"))?;

        // Check if we have a valid cached entry
        if !self.is_package_stale(folder_name, folder_path).await? {
            if let Some(info) = self.get_package(folder_name).await? {
                return Ok(info);
            }
        }

        // Classify and update index
        let folder_path = folder_path.to_path_buf();
        let xplane_path = self.xplane_path.clone();
        let mut info =
            tokio::task::spawn_blocking(move || classify_scenery(&folder_path, &xplane_path))
                .await
                .map_err(|e| anyhow!("Blocking task failed: {}", e))??;
        if let Some(existing) = self.get_package(&info.folder_name).await? {
            preserve_user_managed_state(&existing, &mut info);
        }
        self.update_package(info.clone()).await?;
        Ok(info)
    }

    pub async fn index_status(&self) -> Result<SceneryIndexStatus> {
        let total_packages = SceneryQueries::get_package_count(&self.db)
            .await
            .map_err(|e| anyhow!("{}", e))?;
        let index_exists = self.has_index().await?;

        Ok(SceneryIndexStatus {
            index_exists,
            total_packages,
        })
    }

    pub async fn quick_scan_and_update(&self) -> Result<SceneryIndexScanResult> {
        self.quick_scan_and_update_with_locked_entries(Vec::new())
            .await
    }

    pub async fn quick_scan_and_update_with_locked_entries(
        &self,
        locked_folder_names: Vec<String>,
    ) -> Result<SceneryIndexScanResult> {
        if !self.has_index().await? {
            return Ok(SceneryIndexScanResult {
                index_exists: false,
                added: Vec::new(),
                removed: Vec::new(),
                updated: Vec::new(),
            });
        }

        let before_index = self.load_index().await?;
        let before_keys: HashSet<String> = before_index.packages.keys().cloned().collect();

        let after_index = self
            .update_index_with_locked_entries(locked_folder_names)
            .await?;
        let after_keys: HashSet<String> = after_index.packages.keys().cloned().collect();

        let mut added: Vec<String> = after_keys.difference(&before_keys).cloned().collect();
        added.sort();
        let mut removed: Vec<String> = before_keys.difference(&after_keys).cloned().collect();
        removed.sort();

        // For "updated", compare actual content changes (not just indexed_at timestamp)
        // Some folders get re-indexed every time due to mtime changes from antivirus/sync tools,
        // but their actual classification hasn't changed - don't report those as updates.
        let mut updated: Vec<String> = after_index
            .packages
            .iter()
            .filter(|(name, info)| {
                // Must exist in both before and after (not added/removed)
                if let Some(before_info) = before_index.packages.get(*name) {
                    // Only count as updated if indexed_at changed AND actual content differs
                    info.indexed_at > before_info.indexed_at
                        && (info.category != before_info.category
                            || info.sub_priority != before_info.sub_priority
                            || info.enabled != before_info.enabled
                            || info.has_apt_dat != before_info.has_apt_dat
                            || info.has_dsf != before_info.has_dsf
                            || info.has_library_txt != before_info.has_library_txt
                            || info.missing_libraries != before_info.missing_libraries
                            || info.exported_library_names != before_info.exported_library_names
                            || info.earth_nav_tile_count != before_info.earth_nav_tile_count)
                } else {
                    false
                }
            })
            .map(|(name, _)| name.clone())
            .collect();
        updated.sort();

        Ok(SceneryIndexScanResult {
            index_exists: true,
            added,
            removed,
            updated,
        })
    }

    /// Get index statistics
    pub async fn get_stats(&self) -> Result<SceneryIndexStats> {
        let index = self.load_index().await?;

        let mut by_category: HashMap<String, usize> = HashMap::new();
        for info in index.packages.values() {
            let category_name = format!("{:?}", info.category);
            *by_category.entry(category_name).or_insert(0) += 1;
        }

        Ok(SceneryIndexStats {
            total_packages: index.packages.len(),
            by_category,
            last_updated: index.last_updated,
        })
    }

    /// Batch update multiple entries' enabled state and sort_order from UI
    pub async fn batch_update_entries(
        &self,
        entries: &[crate::models::SceneryEntryUpdate],
    ) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }

        SceneryQueries::batch_update_entries(&self.db, entries)
            .await
            .map_err(|e| anyhow!("{}", e))?;

        logger::log_info(
            &format!("Batch updated {} entries in scenery index", entries.len()),
            Some("scenery_index"),
        );

        Ok(())
    }

    /// Update a single entry's enabled state, sort_order, and/or category
    pub async fn update_entry(
        &self,
        folder_name: &str,
        enabled: Option<bool>,
        sort_order: Option<u32>,
        category: Option<SceneryCategory>,
    ) -> Result<()> {
        SceneryQueries::update_entry(
            &self.db,
            folder_name,
            enabled,
            sort_order,
            category.as_ref(),
        )
        .await
        .map_err(|e| anyhow!("{}", e))?;
        Ok(())
    }

    /// Remove an entry from the index
    pub async fn remove_entry(&self, folder_name: &str) -> Result<()> {
        let deleted = SceneryQueries::delete_package(&self.db, folder_name)
            .await
            .map_err(|e| anyhow!("{}", e))?;

        if deleted {
            logger::log_info(
                &format!("Removed entry from scenery index: {}", folder_name),
                Some("scenery_index"),
            );
        }

        Ok(())
    }

    /// Move an entry from one position to another, auto-adjusting other entries
    pub async fn move_entry(&self, folder_name: &str, new_sort_order: u32) -> Result<()> {
        let mut index = self.load_index().await?;

        // Get current sort_order
        let current_sort_order = match index.packages.get(folder_name) {
            Some(info) => info.sort_order,
            None => return Err(anyhow!("Package not found: {}", folder_name)),
        };

        // Validate and clamp new_sort_order to valid range [0, packages.len() - 1]
        let max_valid_order = index.packages.len().saturating_sub(1) as u32;
        let new_sort_order = new_sort_order.min(max_valid_order);

        if current_sort_order == new_sort_order {
            return Ok(()); // No change needed
        }

        // Adjust sort_orders of other entries
        if new_sort_order < current_sort_order {
            // Moving up: increment sort_order of entries in between
            for info in index.packages.values_mut() {
                if info.sort_order >= new_sort_order && info.sort_order < current_sort_order {
                    info.sort_order += 1;
                }
            }
        } else {
            // Moving down: decrement sort_order of entries in between
            for info in index.packages.values_mut() {
                if info.sort_order > current_sort_order && info.sort_order <= new_sort_order {
                    info.sort_order -= 1;
                }
            }
        }

        // Set the new sort_order for the moved entry
        if let Some(info) = index.packages.get_mut(folder_name) {
            info.sort_order = new_sort_order;
        }

        index.last_updated = SystemTime::now();
        self.save_index(&index).await?;

        Ok(())
    }

    /// Reset sort_order for all packages based on category priority
    /// This recalculates the sort order using the classification algorithm
    /// without writing to the ini file
    /// Returns true if the sort order was changed, false if it was already correct
    pub async fn reset_sort_order(&self) -> Result<bool> {
        self.reset_sort_order_with_locked_entries(Vec::new()).await
    }

    /// Reset sort_order while preserving the current sort slots of locked scenery entries.
    /// Locked entries are identified by folder name (case-insensitive).
    pub async fn reset_sort_order_with_locked_entries(
        &self,
        locked_folder_names: Vec<String>,
    ) -> Result<bool> {
        let mut index = self.load_index().await?;

        if index.packages.is_empty() {
            return Ok(false);
        }

        // Promote special high-priority libraries (Lines3D, SAM) before sorting.
        let mut category_changed = false;
        for (name, info) in index.packages.iter_mut() {
            if is_global_airports_folder_name(name)
                && (info.category != SceneryCategory::DefaultAirport || info.sub_priority != 0)
            {
                info.category = SceneryCategory::DefaultAirport;
                info.sub_priority = 0;
                category_changed = true;
            }

            if should_promote_to_fixed_high_priority(name, info)
                && info.category != SceneryCategory::FixedHighPriority
            {
                info.category = SceneryCategory::FixedHighPriority;
                info.sub_priority = 0;
                category_changed = true;
            }
        }

        let mut packages_vec: Vec<SceneryPackageInfo> =
            index.packages.drain().map(|(_, v)| v).collect();
        let airport_mesh_category_changed =
            sort_packages_with_special_rules(&self.xplane_path, &mut packages_vec);
        let sorted_names: Vec<String> = packages_vec
            .iter()
            .map(|info| info.folder_name.clone())
            .collect();
        index.packages = packages_vec
            .into_iter()
            .map(|info| (info.folder_name.clone(), info))
            .collect();
        let (sort_changed, locked_applied) = Self::apply_sort_order_with_locked_slots(
            &mut index,
            &sorted_names,
            &locked_folder_names,
            None,
        );
        let has_changes = category_changed || airport_mesh_category_changed || sort_changed;

        if has_changes {
            index.last_updated = SystemTime::now();
            self.save_index(&index).await?;

            if locked_applied > 0 {
                logger::log_info(
                    &format!(
                        "Reset sort order for {} packages (preserved {} locked positions)",
                        sorted_names.len(),
                        locked_applied
                    ),
                    Some("scenery_index"),
                );
            } else {
                logger::log_info(
                    &format!("Reset sort order for {} packages", sorted_names.len()),
                    Some("scenery_index"),
                );
            }
        } else {
            logger::log_info(
                "Sort order is already correct, no changes needed",
                Some("scenery_index"),
            );
        }

        Ok(has_changes)
    }

    fn find_nearest_free_slot(occupied: &[bool], desired: usize) -> Option<usize> {
        let len = occupied.len();
        if len == 0 {
            return None;
        }

        let desired = desired.min(len - 1);
        if !occupied[desired] {
            return Some(desired);
        }

        for offset in 1..len {
            let forward = desired + offset;
            if forward < len && !occupied[forward] {
                return Some(forward);
            }

            if desired >= offset {
                let backward = desired - offset;
                if !occupied[backward] {
                    return Some(backward);
                }
            }
        }

        None
    }

    fn apply_sort_order_with_locked_slots(
        index: &mut SceneryIndex,
        sorted_names: &[String],
        locked_folder_names: &[String],
        locked_anchor_orders: Option<&HashMap<String, usize>>,
    ) -> (bool, usize) {
        if sorted_names.is_empty() {
            return (false, 0);
        }

        let assign_sequential =
            |index: &mut SceneryIndex, sorted_names: &[String]| -> (bool, usize) {
                let mut has_changes = false;
                for (new_order, folder_name) in sorted_names.iter().enumerate() {
                    if let Some(info) = index.packages.get_mut(folder_name) {
                        let new_order_u32 = new_order as u32;
                        if info.sort_order != new_order_u32 {
                            info.sort_order = new_order_u32;
                            has_changes = true;
                        }
                    }
                }
                (has_changes, 0)
            };

        let locked_names: HashSet<String> = locked_folder_names
            .iter()
            .map(|name| name.trim().to_lowercase())
            .filter(|name| !name.is_empty())
            .collect();

        if locked_names.is_empty() {
            return assign_sequential(index, sorted_names);
        }

        let total = sorted_names.len();
        let mut locked_candidates: Vec<(String, usize)> = sorted_names
            .iter()
            .filter(|name| locked_names.contains(&name.to_lowercase()))
            .filter_map(|name| {
                index.packages.get(name).map(|info| {
                    let normalized_name = name.to_lowercase();
                    let desired_slot = locked_anchor_orders
                        .and_then(|anchors| anchors.get(&normalized_name).copied())
                        .unwrap_or(info.sort_order as usize)
                        .min(total - 1);
                    (name.clone(), desired_slot)
                })
            })
            .collect();

        if locked_candidates.is_empty() {
            return assign_sequential(index, sorted_names);
        }

        locked_candidates.sort_by(|(name_a, order_a), (name_b, order_b)| {
            order_a
                .cmp(order_b)
                .then_with(|| name_a.to_lowercase().cmp(&name_b.to_lowercase()))
        });

        let mut occupied = vec![false; total];
        let mut final_order: Vec<Option<String>> = vec![None; total];
        let mut locked_applied: HashSet<String> = HashSet::new();

        for (name, desired_slot) in locked_candidates {
            if let Some(slot) = Self::find_nearest_free_slot(&occupied, desired_slot) {
                occupied[slot] = true;
                final_order[slot] = Some(name.clone());
                locked_applied.insert(name);
            }
        }

        let mut unlocked_iter = sorted_names
            .iter()
            .filter(|name| !locked_applied.contains(*name))
            .cloned();

        for slot in final_order.iter_mut().take(total) {
            if slot.is_none() {
                *slot = unlocked_iter.next();
            }
        }

        let mut has_changes = false;
        for (new_order, folder_name_opt) in final_order.into_iter().enumerate() {
            if let Some(folder_name) = folder_name_opt {
                if let Some(info) = index.packages.get_mut(&folder_name) {
                    let new_order_u32 = new_order as u32;
                    if info.sort_order != new_order_u32 {
                        info.sort_order = new_order_u32;
                        has_changes = true;
                    }
                }
            }
        }

        (has_changes, locked_applied.len())
    }

    /// Get scenery manager data for UI
    pub async fn get_manager_data(&self) -> Result<SceneryManagerData> {
        let mut index = self.load_index().await?;

        // Check if ini is synced with index
        let packs_manager = crate::scenery_packs_manager::SceneryPacksManager::new(
            &self.xplane_path,
            self.db.clone(),
        );
        if !crate::scenery_sorting::auto_sort_enabled() {
            let changes = packs_manager.import_file_state(&mut index).await?;
            if !changes.is_empty() {
                self.batch_update_entries(&changes).await?;
            }
        }
        let needs_sync = !packs_manager.is_synced_with_index().await.unwrap_or(true);

        // Detect duplicate tiles within Mesh and AirportMesh categories
        let custom_scenery_path = self.xplane_path.join("Custom Scenery");
        let raw_tile_overlaps = detect_raw_tile_overlaps(&index.packages, &custom_scenery_path);
        let duplicate_tiles_map =
            filter_tile_overlaps_with_xpme_rules(&raw_tile_overlaps, &index.packages);

        // Detect duplicate airports (same airport_id across multiple packages)
        let duplicate_airports_map = detect_duplicate_airports(&index.packages);

        let all_packages: Vec<_> = index.packages.values().collect();
        let global_airports = packs_manager
            .get_global_airports_state_for_packages(&all_packages)
            .await?;

        let mut packages: Vec<_> = index
            .packages
            .values()
            .filter(|info| !is_global_airports_folder_name(&info.folder_name))
            .collect();
        let mut entries_with_sort: Vec<(u32, bool, SceneryManagerEntry)> =
            Vec::with_capacity(packages.len() + 1);

        for info in packages.drain(..) {
            let flatten_target =
                crate::airport_flatten::inspect_scenery_flatten_target(&self.xplane_path, info);
            let (version, update_url, cfg_disabled) =
                read_scenery_update_info(&custom_scenery_path.join(&info.folder_name));
            let update_provider = update_url.as_ref().map(|_| "skunkcrafts".to_string());
            entries_with_sort.push((
                info.sort_order,
                false,
                SceneryManagerEntry {
                    folder_name: info.folder_name.clone(),
                    category: info.category.clone(),
                    sub_priority: info.sub_priority,
                    enabled: info.enabled,
                    sort_order: info.sort_order,
                    cfg_disabled,
                    update_url,
                    update_provider,
                    version,
                    latest_version: None,
                    manual_update_url: None,
                    has_update: false,
                    missing_libraries: info.missing_libraries.clone(),
                    required_libraries: info.required_libraries.clone(),
                    continent: info.continent.clone(),
                    duplicate_tiles: duplicate_tiles_map
                        .get(&info.folder_name)
                        .cloned()
                        .unwrap_or_default(),
                    duplicate_airports: duplicate_airports_map
                        .get(&info.folder_name)
                        .cloned()
                        .unwrap_or_default(),
                    airport_id: info.airport_id.clone(),
                    original_category: info.original_category.clone(),
                    flatten_available: flatten_target.is_some(),
                    flattened: flatten_target
                        .as_ref()
                        .map(|target| target.flattened)
                        .unwrap_or(false),
                },
            ));
        }

        entries_with_sort.push((
            global_airports.sort_order,
            true,
            SceneryManagerEntry {
                folder_name: GLOBAL_AIRPORTS_ENTRY_NAME.to_string(),
                category: global_airports.category.clone(),
                sub_priority: 0,
                enabled: global_airports.enabled,
                sort_order: global_airports.sort_order,
                cfg_disabled: None,
                update_url: None,
                update_provider: None,
                version: None,
                latest_version: None,
                manual_update_url: None,
                has_update: false,
                missing_libraries: Vec::new(),
                required_libraries: Vec::new(),
                continent: None,
                duplicate_tiles: Vec::new(),
                duplicate_airports: Vec::new(),
                airport_id: None,
                original_category: None,
                flatten_available: false,
                flattened: false,
            },
        ));

        entries_with_sort.sort_by(|(sort_a, global_a, _), (sort_b, global_b, _)| {
            sort_a.cmp(sort_b).then_with(|| global_b.cmp(global_a))
        });

        let mut entries: Vec<SceneryManagerEntry> = entries_with_sort
            .into_iter()
            .map(|(_, _, entry)| entry)
            .collect();
        for (index, entry) in entries.iter_mut().enumerate() {
            entry.sort_order = index as u32;
        }

        // Calculate statistics
        let total_count = entries.len();
        let enabled_count = entries.iter().filter(|e| e.enabled).count();
        let missing_deps_count = entries
            .iter()
            .filter(|e| !e.missing_libraries.is_empty())
            .count();
        let duplicate_tiles_count = entries
            .iter()
            .filter(|e| !e.duplicate_tiles.is_empty())
            .count();
        let duplicate_airports_count = entries
            .iter()
            .filter(|e| !e.duplicate_airports.is_empty())
            .count();

        Ok(SceneryManagerData {
            entries,
            total_count,
            enabled_count,
            missing_deps_count,
            duplicate_tiles_count,
            duplicate_airports_count,
            needs_sync,
            tile_overlaps: raw_tile_overlaps,
        })
    }

    /// Create an empty index
    fn create_empty_index(&self) -> SceneryIndex {
        SceneryIndex {
            version: CURRENT_SCHEMA_VERSION as u32,
            packages: HashMap::new(),
            last_updated: SystemTime::now(),
        }
    }
}

/// Parse library.txt file and extract all exported library names
/// Returns a set of library name prefixes that this library exports
pub fn parse_library_exports(library_txt_path: &Path) -> HashSet<String> {
    let mut library_names = HashSet::new();

    // Check if library.txt exists
    if !library_txt_path.exists() {
        return library_names;
    }

    // Read and parse library.txt
    // Use lossy UTF-8 decoding so ANSI / non-UTF8 comments don't abort parsing.
    if let Ok(bytes) = fs::read(library_txt_path) {
        let content = String::from_utf8_lossy(&bytes);

        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }

            // Format: EXPORT <virtual_path> <actual_path>
            //     or EXPORT_EXTEND <virtual_path> <actual_path>
            let mut parts = trimmed.split_whitespace();
            let directive = match parts.next() {
                Some(value) => value,
                None => continue,
            };

            if !directive.eq_ignore_ascii_case("EXPORT")
                && !directive.eq_ignore_ascii_case("EXPORT_EXTEND")
            {
                continue;
            }

            let virtual_path = match parts.next() {
                Some(value) => value,
                None => continue,
            };

            // Extract first path component (library name)
            // Support both forward slash and backslash
            if let Some(component) = virtual_path.split(&['/', '\\'][..]).next() {
                if !component.is_empty() {
                    library_names.insert(component.to_string());
                }
            }
        }
    }

    library_names
}

/// Build a library name index from scenery index
/// Returns a HashMap mapping library names to folder names
pub fn build_library_index_from_scenery_index(index: &SceneryIndex) -> HashMap<String, String> {
    let mut library_index: HashMap<String, String> = HashMap::new();

    for (folder_name, package_info) in &index.packages {
        // Only process packages with exported library names
        if !package_info.exported_library_names.is_empty() {
            for lib_name in &package_info.exported_library_names {
                library_index.insert(lib_name.to_lowercase(), folder_name.clone());
            }
        }
    }

    logger::log_info(
        &format!(
            "Built library index from scenery index with {} entries",
            library_index.len()
        ),
        Some("library_index"),
    );

    library_index
}

/// Remove a scenery entry from the index (public helper function)
pub async fn remove_scenery_entry(
    db: &DatabaseConnection,
    xplane_path: &str,
    folder_name: &str,
) -> Result<()> {
    let manager = SceneryIndexManager::new(Path::new(xplane_path), db.clone());
    manager.remove_entry(folder_name).await
}

/// Parse airport apt.dat to extract coordinates and ICAO code
/// Returns (latitude_floor, longitude_floor, Option<icao_code>)
/// Tries datum_lat/datum_lon first, falls back to runway coordinates
fn parse_airport_coords(scenery_path: &Path) -> Option<(i32, i32, Option<String>)> {
    // Find apt.dat file
    let apt_dat_path = scenery_path.join("Earth nav data").join("apt.dat");
    if !apt_dat_path.exists() {
        return None;
    }

    let file = fs::File::open(&apt_dat_path).ok()?;
    let reader = BufReader::new(file);

    let mut datum_lat: Option<f64> = None;
    let mut datum_lon: Option<f64> = None;
    let mut icao_code: Option<String> = None;
    let mut runway_lat: Option<f64> = None;
    let mut runway_lon: Option<f64> = None;

    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();

        // Look for 1302 metadata lines
        if trimmed.starts_with("1302 ") {
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if parts.len() >= 3 {
                match parts[1] {
                    "datum_lat" => {
                        if let Ok(lat) = parts[2].parse::<f64>() {
                            // Validate latitude range
                            if (-90.0..=90.0).contains(&lat) {
                                datum_lat = Some(lat);
                            }
                        }
                    }
                    "datum_lon" => {
                        if let Ok(lon) = parts[2].parse::<f64>() {
                            // Validate longitude range
                            if (-180.0..=180.0).contains(&lon) {
                                datum_lon = Some(lon);
                            }
                        }
                    }
                    "icao_code" => {
                        icao_code = Some(parts[2].to_string());
                    }
                    _ => {}
                }
            }
        }
        // Fallback: parse runway line (row code 100) for coordinates
        // Format: 100 width surface shoulder smoothness centerline edge autosign runway_number lat lon ...
        // See X-Plane apt.dat specification for full format
        else if trimmed.starts_with("100 ") && runway_lat.is_none() {
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            // Runway line requires at least 11 parts to have lat/lon at indices 9 and 10
            if parts.len() >= 11 {
                if let (Ok(lat), Ok(lon)) = (parts[9].parse::<f64>(), parts[10].parse::<f64>()) {
                    // Validate coordinate ranges to catch malformed data
                    // Latitude: -90 to 90, Longitude: -180 to 180
                    if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
                        runway_lat = Some(lat);
                        runway_lon = Some(lon);
                    }
                }
            }
        }

        // If we have datum coords and icao, we can stop early
        if datum_lat.is_some() && datum_lon.is_some() && icao_code.is_some() {
            break;
        }
    }

    // Prefer datum coordinates, fall back to runway coordinates
    let (lat, lon) = match (datum_lat, datum_lon) {
        (Some(lat), Some(lon)) => (lat, lon),
        _ => match (runway_lat, runway_lon) {
            (Some(lat), Some(lon)) => (lat, lon),
            _ => return None,
        },
    };

    // Floor the coordinates to get the tile
    let lat_floor = lat.floor() as i32;
    let lon_floor = lon.floor() as i32;
    Some((lat_floor, lon_floor, icao_code))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum AirportMeshMatchStrength {
    Prefix = 1,
    Icao = 2,
}

fn resolve_airport_mesh_match_for_candidates(
    pkg: &SceneryPackageInfo,
    airports: &[(String, Option<String>)],
    airport_prefixes: &HashSet<String>,
) -> Option<(String, AirportMeshMatchStrength)> {
    let folder_upper = pkg.folder_name.to_uppercase();

    // Prefer packages whose folder name contains the ICAO code.
    for (airport_folder, icao) in airports {
        if let Some(ref code) = icao {
            if folder_upper.contains(code) {
                return Some((airport_folder.clone(), AirportMeshMatchStrength::Icao));
            }
        }
    }

    // If no ICAO match, fall back to the existing prefix-based association rule.
    if let Some(prefix) = extract_scenery_prefix(&pkg.folder_name) {
        if airport_prefixes.contains(&prefix) {
            if let Some((airport_folder, _)) = airports.first() {
                return Some((airport_folder.clone(), AirportMeshMatchStrength::Prefix));
            }
        }
    }

    None
}

/// Detect mesh packages that are associated with airports.
/// Uses an explicit X-Plane path to avoid borrowing &self in blocking contexts.
fn detect_airport_mesh_matches_with_path(
    xplane_path: &Path,
    packages: &[SceneryPackageInfo],
) -> HashMap<String, String> {
    logger::log_info(
        "Detecting airport-associated mesh packages...",
        Some("scenery_index"),
    );

    // Step 1: Collect all airports with their coordinates, ICAO codes, and folder names
    let mut airport_coords: AirportCoords = HashMap::new();

    // Also collect airport folder name prefixes for prefix matching
    let mut airport_prefixes: HashSet<String> = HashSet::new();

    for pkg in packages.iter() {
        if pkg.category == SceneryCategory::Airport && pkg.has_apt_dat {
            // Parse apt.dat to get coordinates and ICAO code
            let scenery_path = xplane_path.join("Custom Scenery").join(&pkg.folder_name);
            if let Some((lat, lon, icao)) = parse_airport_coords(&scenery_path) {
                let coord_key = (lat, lon);
                airport_coords
                    .entry(coord_key)
                    .or_default()
                    .push((pkg.folder_name.clone(), icao));

                // Extract common prefix (e.g., "ACS_Singapore" from "ACS_Singapore_0_Airport")
                if let Some(prefix) = extract_scenery_prefix(&pkg.folder_name) {
                    airport_prefixes.insert(prefix);
                }
            }
        }
    }

    logger::log_info(
        &format!("Found {} airport coordinate tiles", airport_coords.len()),
        Some("scenery_index"),
    );

    // Step 2: Resolve mesh packages with small DSF counts to their matching airport.
    let custom_scenery_path = xplane_path.join("Custom Scenery");
    let mut matches = HashMap::new();

    for pkg in packages.iter() {
        if !matches!(
            pkg.category,
            SceneryCategory::Mesh | SceneryCategory::AirportMesh
        ) {
            continue;
        }

        // Skip Ortho4XP packages - they are regional orthophotos, not airport-specific
        if pkg.folder_name.starts_with("zOrtho4XP") {
            continue;
        }

        let scenery_path = custom_scenery_path.join(&pkg.folder_name);

        // Count DSF files and get their coordinates
        if let Some(dsf_coords) = get_mesh_dsf_coordinates(&scenery_path) {
            // Only consider meshes with 4 or fewer DSF files
            if dsf_coords.len() > 4 {
                continue;
            }

            let mut best_match: Option<(String, AirportMeshMatchStrength)> = None;

            for (lat, lon) in &dsf_coords {
                if let Some(airports) = airport_coords.get(&(*lat, *lon)) {
                    crate::log_debug!(
                        &format!(
                            "  Mesh candidate: {} at ({}, {})",
                            pkg.folder_name, lat, lon
                        ),
                        "scenery_index"
                    );

                    if let Some(candidate_match) =
                        resolve_airport_mesh_match_for_candidates(pkg, airports, &airport_prefixes)
                    {
                        let should_replace = match best_match.as_ref() {
                            Some((_, strength)) => candidate_match.1 > *strength,
                            None => true,
                        };

                        if should_replace {
                            let is_icao_match = candidate_match.1 == AirportMeshMatchStrength::Icao;
                            best_match = Some(candidate_match);
                            if is_icao_match {
                                break;
                            }
                        }
                    }
                }
            }

            if let Some((airport_folder, _)) = best_match {
                matches.insert(pkg.folder_name.clone(), airport_folder);
            }
        }
    }

    logger::log_info(
        &format!("Matched {} airport-associated mesh packages", matches.len()),
        Some("scenery_index"),
    );

    matches
}

/// Get DSF file coordinates from a mesh scenery package
/// Returns list of (latitude, longitude) tuples extracted from DSF filenames
fn get_mesh_dsf_coordinates(scenery_path: &Path) -> Option<Vec<(i32, i32)>> {
    let earth_nav_data = scenery_path.join("Earth nav data");
    if !earth_nav_data.exists() {
        return None;
    }

    let mut coordinates: Vec<(i32, i32)> = Vec::new();

    // Iterate through subdirectories (e.g., +30+135)
    if let Ok(entries) = fs::read_dir(&earth_nav_data) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }

            // Look for .dsf files in this directory
            if let Ok(dsf_entries) = fs::read_dir(&path) {
                for dsf_entry in dsf_entries.flatten() {
                    let dsf_path = dsf_entry.path();
                    if let Some(ext) = dsf_path.extension() {
                        if ext.eq_ignore_ascii_case("dsf") {
                            // Parse coordinates from filename (e.g., +30+135.dsf)
                            if let Some(coord) = parse_dsf_filename(&dsf_path) {
                                coordinates.push(coord);
                            }
                        }
                    }
                }
            }
        }
    }

    if coordinates.is_empty() {
        None
    } else {
        Some(coordinates)
    }
}

/// Parse DSF filename to extract coordinates
/// Format: +30+135.dsf or -45-073.dsf (latitude + longitude)
fn parse_dsf_filename(dsf_path: &Path) -> Option<(i32, i32)> {
    let stem = dsf_path.file_stem()?.to_str()?;

    // DSF filenames are in format: [+-]NN[+-]NNN
    // e.g., +30+135, -45-073, +09-079
    if stem.len() < 7 {
        return None;
    }

    // Find the second sign character (start of longitude)
    let chars: Vec<char> = stem.chars().collect();
    let mut lon_start = None;

    for (i, ch) in chars.iter().enumerate().skip(1) {
        if *ch == '+' || *ch == '-' {
            lon_start = Some(i);
            break;
        }
    }

    let lon_start = lon_start?;

    let lat_str = &stem[0..lon_start];
    let lon_str = &stem[lon_start..];

    let lat: i32 = lat_str.parse().ok()?;
    let lon: i32 = lon_str.parse().ok()?;

    Some((lat, lon))
}

/// Detect duplicate airports: packages that define the same airport identifier.
/// Returns a map of folder_name -> list of other folder names sharing the same airport_id.
fn detect_duplicate_airports(
    packages: &HashMap<String, SceneryPackageInfo>,
) -> HashMap<String, Vec<String>> {
    // Build map: airport_id -> Vec<folder_name>
    let mut id_map: HashMap<String, Vec<String>> = HashMap::new();
    for (folder_name, info) in packages {
        if let Some(ref airport_id) = info.airport_id {
            id_map
                .entry(airport_id.clone())
                .or_default()
                .push(folder_name.clone());
        }
    }

    // For each airport_id with >1 package, record overlaps
    let mut result: HashMap<String, Vec<String>> = HashMap::new();
    for folders in id_map.values() {
        if folders.len() > 1 {
            for folder in folders {
                let others: Vec<String> =
                    folders.iter().filter(|f| *f != folder).cloned().collect();
                result.entry(folder.clone()).or_default().extend(others);
            }
        }
    }

    // Deduplicate
    for v in result.values_mut() {
        v.sort();
        v.dedup();
    }

    result
}

/// Detect all DSF tile overlaps within Mesh and AirportMesh categories separately.
/// Returns a raw map of folder_name -> list of ALL overlapping folder names (no XPME filtering).
/// Cross-category duplicates (Mesh vs AirportMesh) are NOT flagged.
fn detect_raw_tile_overlaps(
    packages: &HashMap<String, SceneryPackageInfo>,
    custom_scenery_path: &Path,
) -> HashMap<String, Vec<String>> {
    let mut result: HashMap<String, Vec<String>> = HashMap::new();

    // Process each category separately
    for category in [SceneryCategory::Mesh, SceneryCategory::AirportMesh] {
        // Build coordinate index: (lat, lon) -> list of folder names
        let mut coord_map: HashMap<(i32, i32), Vec<String>> = HashMap::new();

        for (folder_name, info) in packages.iter() {
            if info.category != category {
                continue;
            }

            // Use actual_path if available (for shortcuts/symlinks), otherwise use folder_name
            let scenery_path = if let Some(ref actual_path) = info.actual_path {
                PathBuf::from(actual_path)
            } else {
                custom_scenery_path.join(folder_name)
            };

            if let Some(coords) = get_mesh_dsf_coordinates(&scenery_path) {
                for coord in coords {
                    coord_map
                        .entry(coord)
                        .or_default()
                        .push(folder_name.clone());
                }
            }
        }

        // For each coordinate with multiple packages, record all overlaps
        for folder_names in coord_map.values() {
            if folder_names.len() > 1 {
                for folder in folder_names {
                    let others: Vec<String> = folder_names
                        .iter()
                        .filter(|f| *f != folder)
                        .cloned()
                        .collect();

                    if !others.is_empty() {
                        result.entry(folder.clone()).or_default().extend(others);
                    }
                }
            }
        }
    }

    // Deduplicate each folder's overlap list
    for duplicates in result.values_mut() {
        duplicates.sort();
        duplicates.dedup();
    }

    result
}

/// Apply XPME filtering rules to raw tile overlaps based on current sort_order.
/// - XPME_ packages never receive duplicate warnings themselves.
/// - Non-XPME packages are only warned about XPME overlap when they are
///   sorted below (higher sort_order = lower priority than) the XPME package.
fn filter_tile_overlaps_with_xpme_rules(
    raw_overlaps: &HashMap<String, Vec<String>>,
    packages: &HashMap<String, SceneryPackageInfo>,
) -> HashMap<String, Vec<String>> {
    let mut result: HashMap<String, Vec<String>> = HashMap::new();

    for (folder, overlaps) in raw_overlaps {
        // XPME_ packages never get flagged
        if folder.starts_with("XPME_") {
            continue;
        }

        let folder_sort = packages
            .get(folder.as_str())
            .map(|i| i.sort_order)
            .unwrap_or(u32::MAX);

        let filtered: Vec<String> = overlaps
            .iter()
            .filter(|other| {
                if other.starts_with("XPME_") {
                    let xpme_sort = packages
                        .get(other.as_str())
                        .map(|i| i.sort_order)
                        .unwrap_or(0);
                    return folder_sort > xpme_sort;
                }
                true
            })
            .cloned()
            .collect();

        if !filtered.is_empty() {
            result.insert(folder.clone(), filtered);
        }
    }

    result
}

/// Extract scenery package naming prefix for matching related packages
/// Examples:
///   "ACS_Singapore_0_Airport" -> "ACS_Singapore"
///   "ACS_Singapore_3_Orthos" -> "ACS_Singapore"
///   "Taimodels_WSSS_Singapore_Changi-MESH" -> "Taimodels_WSSS_Singapore_Changi"
///   "FlyTampa_Amsterdam_3_mesh" -> "FlyTampa_Amsterdam"
/// The prefix is the part before "_<number>_" pattern (if found)
fn extract_scenery_prefix(folder_name: &str) -> Option<String> {
    // Look for pattern: prefix_<number>_suffix
    // We want to extract "prefix" part
    let parts: Vec<&str> = folder_name.split('_').collect();

    // Need at least 3 parts to have "prefix_number_suffix" pattern
    if parts.len() >= 3 {
        // Find index of numeric part
        for i in 1..parts.len() - 1 {
            if parts[i].chars().all(|c| c.is_ascii_digit()) && !parts[i].is_empty() {
                // Found numeric part, prefix is everything before it
                let prefix = parts[..i].join("_");
                if !prefix.is_empty() {
                    return Some(prefix);
                }
            }
        }
    }

    // Fallback: if no "_<number>_" pattern found, try to extract meaningful prefix
    // by taking everything before common suffixes like "-MESH", "_Mesh", "_Orthos", "_Airport"
    let folder_lower = folder_name.to_lowercase();
    let suffixes = ["-mesh", "_mesh", "_orthos", "_orthophoto", "_airport"];

    for suffix in suffixes {
        if let Some(pos) = folder_lower.rfind(suffix) {
            let prefix = &folder_name[..pos];
            // Strip trailing underscore or dash if present
            let prefix = prefix.trim_end_matches(['_', '-']);
            if !prefix.is_empty() {
                return Some(prefix.to_string());
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn auto_sort_off_rebuild_and_scan_preserve_file_order_and_enabled_state() {
        let temp = tempfile::tempdir().unwrap();
        write_test_airport(temp.path(), "Z First Airport", "ZBAA", 40.0, 116.0);
        write_test_airport(temp.path(), "A Second Airport", "ZSPD", 31.0, 121.0);
        let ini = temp.path().join("Custom Scenery/scenery_packs.ini");
        let before = "# deliberate order\nSCENERY_PACK_DISABLED Custom Scenery/Z First Airport/\nSCENERY_PACK *GLOBAL_AIRPORTS*\nSCENERY_PACK Custom Scenery/A Second Airport/\nSCENERY_PACK E:/Unmanaged/Keep/\n";
        fs::write(&ini, before).unwrap();
        let db = crate::database::open_memory_connection().unwrap();
        crate::database::apply_migrations(&db).unwrap();
        let manager = SceneryIndexManager::new(temp.path(), db);
        tauri::async_runtime::block_on(async {
            let rebuilt = manager.rebuild_index().await.unwrap();
            assert!(!rebuilt.packages["Z First Airport"].enabled);
            assert!(
                rebuilt.packages["Z First Airport"].sort_order
                    < rebuilt.packages["A Second Airport"].sort_order
            );
            write_test_airport(temp.path(), "0 New Airport", "ZGGG", 23.0, 113.0);
            let scanned = manager.update_index().await.unwrap();
            assert!(!scanned.packages["Z First Airport"].enabled);
            assert!(
                scanned.packages["A Second Airport"].sort_order
                    < scanned.packages["0 New Airport"].sort_order
            );
            assert_eq!(fs::read_to_string(&ini).unwrap(), before);
            let data = manager.get_manager_data().await.unwrap();
            let names: Vec<_> = data
                .entries
                .iter()
                .map(|entry| entry.folder_name.as_str())
                .collect();
            assert_eq!(
                names,
                vec![
                    "Z First Airport",
                    GLOBAL_AIRPORTS_ENTRY_NAME,
                    "A Second Airport",
                    "0 New Airport"
                ]
            );
        });
    }

    fn make_package(
        folder_name: &str,
        category: SceneryCategory,
        sort_order: u32,
    ) -> SceneryPackageInfo {
        SceneryPackageInfo {
            folder_name: folder_name.to_string(),
            category,
            sub_priority: 0,
            last_modified: SystemTime::UNIX_EPOCH,
            has_apt_dat: false,
            airport_id: None,
            has_dsf: false,
            has_library_txt: false,
            has_textures: false,
            has_objects: false,
            texture_count: 0,
            earth_nav_tile_count: 1,
            indexed_at: SystemTime::UNIX_EPOCH,
            required_libraries: Vec::new(),
            missing_libraries: Vec::new(),
            exported_library_names: Vec::new(),
            enabled: true,
            sort_order,
            actual_path: None,
            continent: None,
            original_category: None,
        }
    }

    fn write_test_airport(
        xplane_root: &Path,
        folder_name: &str,
        airport_id: &str,
        lat: f64,
        lon: f64,
    ) {
        let airport_path = xplane_root
            .join("Custom Scenery")
            .join(folder_name)
            .join("Earth nav data");
        fs::create_dir_all(&airport_path).unwrap();
        fs::write(
            airport_path.join("apt.dat"),
            format!(
                "I\n1100 Test\n1 0 0 0 {airport_id} Test Airport\n1302 datum_lat {lat}\n1302 datum_lon {lon}\n1302 icao_code {airport_id}\n"
            ),
        )
        .unwrap();
    }

    fn write_test_mesh(xplane_root: &Path, folder_name: &str, dsf_name: &str) {
        let mesh_path = xplane_root
            .join("Custom Scenery")
            .join(folder_name)
            .join("Earth nav data")
            .join("+40-130");
        fs::create_dir_all(&mesh_path).unwrap();
        fs::write(mesh_path.join(dsf_name), b"test").unwrap();
    }

    #[test]
    fn test_empty_index_creation() {
        let temp_dir = tempfile::tempdir().unwrap();
        let db = crate::database::open_memory_connection().unwrap();
        crate::database::apply_migrations(&db).unwrap();
        let manager = SceneryIndexManager::new(temp_dir.path(), db);
        let index = manager.create_empty_index();

        assert_eq!(index.version, CURRENT_SCHEMA_VERSION as u32);
        assert!(index.packages.is_empty());
    }

    #[test]
    fn test_extract_scenery_prefix() {
        // Test "_<number>_" pattern extraction
        assert_eq!(
            extract_scenery_prefix("ACS_Singapore_0_Airport"),
            Some("ACS_Singapore".to_string())
        );
        assert_eq!(
            extract_scenery_prefix("ACS_Singapore_3_Orthos"),
            Some("ACS_Singapore".to_string())
        );
        assert_eq!(
            extract_scenery_prefix("FlyTampa_Amsterdam_3_mesh"),
            Some("FlyTampa_Amsterdam".to_string())
        );

        // Test suffix-based extraction fallback
        assert_eq!(
            extract_scenery_prefix("Taimodels_WSSS_Singapore_Changi-MESH"),
            Some("Taimodels_WSSS_Singapore_Changi".to_string())
        );

        // Test names without patterns
        assert_eq!(extract_scenery_prefix("SimpleFolder"), None);
    }

    #[test]
    fn test_lines3d_folder_detection() {
        assert!(is_lines3d_folder_name("Lines3D"));
        assert!(is_lines3d_folder_name("lines3d"));
        assert!(!is_lines3d_folder_name("Lines3D_expanded_documentation"));
        assert!(!is_lines3d_folder_name(
            "Simple_Ground_Equipment_and_Services"
        ));
    }

    #[test]
    fn test_apply_darkblue_airport_package_anchors_moves_darkblue_overlay_and_mesh_below_airport() {
        let mut packages = vec![
            make_package("DarkBlue-KSEA", SceneryCategory::Airport, 0),
            make_package("MisterX Library", SceneryCategory::Library, 1),
            make_package("DarkBlue-KSEA_Overlays1", SceneryCategory::Overlay, 2),
            make_package("DarkBlue-KSEA_Overlays2", SceneryCategory::AirportMesh, 3),
            make_package("Regular-KSEA Mesh", SceneryCategory::AirportMesh, 4),
        ];
        let airport_mesh_matches = HashMap::from([
            (
                "DarkBlue-KSEA_Overlays2".to_string(),
                "DarkBlue-KSEA".to_string(),
            ),
            ("Regular-KSEA Mesh".to_string(), "DarkBlue-KSEA".to_string()),
        ]);

        apply_darkblue_airport_package_anchors(&mut packages, &airport_mesh_matches);

        let ordered_names: Vec<&str> = packages
            .iter()
            .map(|pkg| pkg.folder_name.as_str())
            .collect();
        assert_eq!(
            ordered_names,
            vec![
                "DarkBlue-KSEA",
                "DarkBlue-KSEA_Overlays1",
                "DarkBlue-KSEA_Overlays2",
                "MisterX Library",
                "Regular-KSEA Mesh"
            ]
        );
    }

    #[test]
    fn test_apply_darkblue_airport_package_anchors_ignores_unmatched_or_non_darkblue() {
        let mut packages = vec![
            make_package("DarkBlue-KSEA", SceneryCategory::Airport, 0),
            make_package("MisterX Library", SceneryCategory::Library, 1),
            make_package("DarkBlue-KJFK Overlay", SceneryCategory::Overlay, 2),
            make_package("DarkBlue-KJFK Mesh", SceneryCategory::AirportMesh, 3),
            make_package("Regular-KSEA Overlay", SceneryCategory::Overlay, 4),
        ];
        let original_names: Vec<String> =
            packages.iter().map(|pkg| pkg.folder_name.clone()).collect();
        let airport_mesh_matches = HashMap::from([(
            "DarkBlue-KJFK Mesh".to_string(),
            "Missing Airport".to_string(),
        )]);

        apply_darkblue_airport_package_anchors(&mut packages, &airport_mesh_matches);

        let ordered_names: Vec<String> =
            packages.iter().map(|pkg| pkg.folder_name.clone()).collect();
        assert_eq!(ordered_names, original_names);
    }

    #[test]
    fn test_sort_packages_with_special_rules_promotes_and_anchors_darkblue_overlays_and_meshes() {
        let temp_dir = tempfile::tempdir().unwrap();
        write_test_airport(temp_dir.path(), "DarkBlue-KSEA", "KSEA", 47.4489, -122.3094);
        write_test_mesh(temp_dir.path(), "DarkBlue-KSEA_Overlays1", "+47-123.dsf");
        write_test_mesh(temp_dir.path(), "DarkBlue-KSEA_Overlays2", "+47-123.dsf");
        write_test_mesh(temp_dir.path(), "Regular-KSEA Mesh", "+47-123.dsf");

        let mut airport = make_package("DarkBlue-KSEA", SceneryCategory::Airport, 0);
        airport.has_apt_dat = true;
        airport.airport_id = Some("KSEA".to_string());

        let mut packages = vec![
            airport,
            make_package("MisterX Library", SceneryCategory::Library, 1),
            make_package("DarkBlue-KSEA_Overlays1", SceneryCategory::Overlay, 2),
            make_package("DarkBlue-KSEA_Overlays2", SceneryCategory::Mesh, 3),
            make_package("Regular-KSEA Mesh", SceneryCategory::Mesh, 4),
        ];

        let category_changed = sort_packages_with_special_rules(temp_dir.path(), &mut packages);

        assert!(category_changed);
        let ordered_names: Vec<&str> = packages
            .iter()
            .map(|pkg| pkg.folder_name.as_str())
            .collect();
        assert_eq!(
            ordered_names,
            vec![
                "DarkBlue-KSEA",
                "DarkBlue-KSEA_Overlays1",
                "DarkBlue-KSEA_Overlays2",
                "MisterX Library",
                "Regular-KSEA Mesh"
            ]
        );
        assert_eq!(packages[1].category, SceneryCategory::Overlay);
        assert_eq!(packages[2].category, SceneryCategory::AirportMesh);
        assert_eq!(packages[4].category, SceneryCategory::AirportMesh);
    }

    #[test]
    fn incremental_scan_repairs_cached_simheaven_region_categories() {
        let root = tempfile::tempdir().unwrap();
        let db = crate::database::open_memory_connection().unwrap();
        crate::database::apply_migrations(&db).unwrap();
        let manager = SceneryIndexManager::new(root.path(), db);
        let name = "simHeaven_X-WORLD-Pro_Asia-04-regions";
        let folder = root.path().join("Custom Scenery").join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("library.txt"),
            "EXPORT simheaven/trees.obj trees.obj\n",
        )
        .unwrap();
        tauri::async_runtime::block_on(async {
            let mut index = manager.rebuild_index().await.unwrap();
            let entry = index.packages.get_mut(name).unwrap();
            entry.category = SceneryCategory::Library;
            entry.original_category = Some(SceneryCategory::Library);
            entry.sub_priority = 0;
            entry.indexed_at = SystemTime::now() + std::time::Duration::from_secs(60);
            manager.save_index(&index).await.unwrap();
            let refreshed = manager.update_index().await.unwrap();
            assert_eq!(
                refreshed.packages[name].category,
                SceneryCategory::RegionalOverlay
            );
            assert_eq!(refreshed.packages[name].sub_priority, 4);
        });
    }

    #[test]
    fn test_sort_packages_places_simheaven_layers_between_other_and_libraries() {
        let temp_dir = tempfile::tempdir().unwrap();
        let mut stale_layer = make_package(
            "simHeaven_X-World_Europe-10-network",
            SceneryCategory::Airport,
            0,
        );
        stale_layer.original_category = Some(SceneryCategory::Airport);

        let mut packages = vec![
            make_package(
                "simHeaven_X-World_Vegetation_Library",
                SceneryCategory::Library,
                0,
            ),
            stale_layer,
            make_package(
                "simHeaven_X-World_Europe-2-regions",
                SceneryCategory::Overlay,
                0,
            ),
            make_package("Library A", SceneryCategory::Library, 0),
            make_package("Regional City Pack", SceneryCategory::Other, 0),
            make_package("yOrtho4XP_Overlays", SceneryCategory::Overlay, 0),
        ];

        assert!(sort_packages_with_special_rules(
            temp_dir.path(),
            &mut packages
        ));

        let ordered_names: Vec<&str> = packages
            .iter()
            .map(|package| package.folder_name.as_str())
            .collect();
        assert_eq!(
            ordered_names,
            vec![
                "Regional City Pack",
                "simHeaven_X-World_Europe-2-regions",
                "simHeaven_X-World_Europe-10-network",
                "Library A",
                "simHeaven_X-World_Vegetation_Library",
                "yOrtho4XP_Overlays",
            ]
        );
        assert_eq!(packages[1].category, SceneryCategory::RegionalOverlay);
        assert_eq!(packages[1].sub_priority, 2);
        assert_eq!(packages[2].category, SceneryCategory::RegionalOverlay);
        assert_eq!(packages[2].sub_priority, 10);
    }

    #[test]
    fn test_reclassification_preserves_manual_category_and_enabled_state() {
        let mut existing = make_package("Unknown Pack", SceneryCategory::Library, 7);
        existing.original_category = Some(SceneryCategory::Unrecognized);
        existing.enabled = false;
        existing.sub_priority = 3;

        let mut classified = make_package("Unknown Pack", SceneryCategory::Unrecognized, 0);
        classified.original_category = Some(SceneryCategory::Unrecognized);
        classified.enabled = true;

        preserve_user_managed_state(&existing, &mut classified);

        assert_eq!(classified.category, SceneryCategory::Library);
        assert_eq!(
            classified.original_category,
            Some(SceneryCategory::Unrecognized)
        );
        assert_eq!(classified.sub_priority, 3);
        assert!(!classified.enabled);
    }

    #[test]
    fn test_reset_sort_order_detects_darkblue_anchor_difference() {
        let temp_dir = tempfile::tempdir().unwrap();
        write_test_airport(temp_dir.path(), "KSEA Demo", "KSEA", 47.4489, -122.3094);
        write_test_mesh(temp_dir.path(), "DarkBlue-KSEA Mesh", "+47-123.dsf");

        let db = crate::database::open_memory_connection().unwrap();
        crate::database::apply_migrations(&db).unwrap();
        let manager = SceneryIndexManager::new(temp_dir.path(), db);

        let mut airport = make_package("KSEA Demo", SceneryCategory::Airport, 0);
        airport.has_apt_dat = true;
        airport.airport_id = Some("KSEA".to_string());

        let mut darkblue_mesh = make_package("DarkBlue-KSEA Mesh", SceneryCategory::AirportMesh, 2);
        darkblue_mesh.airport_id = Some("KSEA".to_string());

        let index = SceneryIndex {
            version: CURRENT_SCHEMA_VERSION as u32,
            packages: HashMap::from([
                ("KSEA Demo".to_string(), airport),
                (
                    "MisterX Library".to_string(),
                    make_package("MisterX Library", SceneryCategory::Library, 1),
                ),
                ("DarkBlue-KSEA Mesh".to_string(), darkblue_mesh),
            ]),
            last_updated: SystemTime::UNIX_EPOCH,
        };

        tauri::async_runtime::block_on(manager.save_index(&index)).unwrap();
        let has_changes = tauri::async_runtime::block_on(
            manager.reset_sort_order_with_locked_entries(Vec::new()),
        )
        .unwrap();
        assert!(has_changes);

        let updated_index = tauri::async_runtime::block_on(manager.load_index()).unwrap();
        let mut ordered_entries: Vec<(&String, &SceneryPackageInfo)> =
            updated_index.packages.iter().collect();
        ordered_entries.sort_by_key(|(_, info)| info.sort_order);
        let ordered_names: Vec<&str> = ordered_entries
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();

        assert_eq!(
            ordered_names,
            vec!["KSEA Demo", "DarkBlue-KSEA Mesh", "MisterX Library"]
        );
    }

    #[test]
    fn custom_airports_rank_above_aerosoft_and_global_airports() {
        let temp = tempfile::tempdir().unwrap();
        let mut packages = vec![
            make_package("Aerosoft - LFPG Paris", SceneryCategory::Airport, 0),
            make_package("Global Airports", SceneryCategory::DefaultAirport, 1),
            make_package("Z Custom KSEA", SceneryCategory::Airport, 2),
            make_package("MyAerosoftReplacement", SceneryCategory::Airport, 3),
            make_package("AerosoftReplacement", SceneryCategory::Airport, 4),
        ];
        sort_packages_with_special_rules(temp.path(), &mut packages);
        let names: Vec<_> = packages.iter().map(|p| p.folder_name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "AerosoftReplacement",
                "MyAerosoftReplacement",
                "Z Custom KSEA",
                "Aerosoft - LFPG Paris",
                "Global Airports"
            ]
        );
    }

    #[test]
    fn airport_priority_changes_are_reported_for_persistence() {
        let temp = tempfile::tempdir().unwrap();
        let mut packages = vec![make_package(
            "Aerosoft - LFPG Paris",
            SceneryCategory::Airport,
            0,
        )];
        assert!(sort_packages_with_special_rules(temp.path(), &mut packages));
        assert_eq!(packages[0].sub_priority, 1);
        assert!(!sort_packages_with_special_rules(
            temp.path(),
            &mut packages
        ));
    }

    #[test]
    fn airport_rule_preserves_non_airport_sub_priorities() {
        let temp = tempfile::tempdir().unwrap();
        let mut mesh = make_package("Aerosoft Mesh", SceneryCategory::Mesh, 0);
        mesh.sub_priority = 2;
        let mut packages = vec![mesh];
        assert!(!sort_packages_with_special_rules(
            temp.path(),
            &mut packages
        ));
        assert_eq!(packages[0].sub_priority, 2);
    }

    #[test]
    fn orthophotos_stay_below_overlays_and_darkblue_anchors() {
        let temp = tempfile::tempdir().unwrap();
        let mut packages = vec![
            make_package("zOrtho4XP_+50+005", SceneryCategory::Mesh, 0),
            make_package("DarkBlue-KSEA", SceneryCategory::Airport, 1),
            make_package("MisterX Library", SceneryCategory::Library, 2),
            make_package("DarkBlue-KSEA_Overlays", SceneryCategory::Overlay, 3),
            make_package("Some Overlay", SceneryCategory::Overlay, 4),
        ];
        sort_packages_with_special_rules(temp.path(), &mut packages);
        let names: Vec<_> = packages.iter().map(|p| p.folder_name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "DarkBlue-KSEA",
                "DarkBlue-KSEA_Overlays",
                "MisterX Library",
                "Some Overlay",
                "zOrtho4XP_+50+005"
            ]
        );
    }

    #[test]
    fn no_overlay_keeps_orthophotos_above_unknown_packages() {
        let temp = tempfile::tempdir().unwrap();
        let mut packages = vec![
            make_package("zOrtho4XP_+50+005", SceneryCategory::Mesh, 0),
            make_package("Unknown", SceneryCategory::Unrecognized, 1),
        ];
        sort_packages_with_special_rules(temp.path(), &mut packages);
        assert_eq!(packages[0].folder_name, "zOrtho4XP_+50+005");
        assert_eq!(packages[1].folder_name, "Unknown");
    }
}
