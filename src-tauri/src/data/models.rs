use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::SystemTime;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "PascalCase")]
pub enum AddonType {
    Aircraft,
    /// Scenery with Earth nav data (.dsf files)
    Scenery,
    /// Scenery library with library.txt
    SceneryLibrary,
    Plugin,
    Navdata,
    /// Aircraft livery (auto-detected by pattern)
    Livery,
    /// FlyWithLua Lua script
    LuaScript,
    /// Aircraft model patch — overlaid (merged) into an existing aircraft folder.
    /// User-directed (never auto-detected); placement is decided by the patch
    /// mapping inference engine rather than signature detection.
    Patch,
}

/// Represents a nested archive within another archive
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NestedArchiveInfo {
    /// Path within parent archive (e.g., "aircraft/A330.zip")
    pub internal_path: String,
    /// Password for this specific nested archive (if different from parent)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// Archive format: "zip", "7z", or "rar"
    pub format: String,
}

/// Extraction chain for nested archives (outer to inner order)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractionChain {
    /// Ordered list of archives to extract (outer to inner)
    /// First element is the outermost archive
    pub archives: Vec<NestedArchiveInfo>,
    /// Final internal root after all extractions
    #[serde(skip_serializing_if = "Option::is_none")]
    pub final_internal_root: Option<String>,
}

/// Navdata cycle information for display
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NavdataInfo {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cycle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub airac: Option<String>,
}

/// Version information for Aircraft/Plugin
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// Navdata backup file entry with checksum
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupFileEntry {
    /// Relative path from backup root
    pub relative_path: String,
    /// SHA-256 checksum
    pub checksum: String,
    /// File size in bytes
    pub size: u64,
}

/// Navdata backup verification record
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NavdataBackupVerification {
    /// Provider name from cycle.json
    pub provider_name: String,
    /// Cycle info (e.g., "2601")
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cycle: Option<String>,
    /// AIRAC info
    #[serde(skip_serializing_if = "Option::is_none")]
    pub airac: Option<String>,
    /// Backup timestamp (RFC3339 format)
    pub backup_time: String,
    /// List of backed up files with checksums
    pub files: Vec<BackupFileEntry>,
    /// Total file count
    pub file_count: usize,
}

/// Navdata backup info for frontend display
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NavdataBackupInfo {
    /// Folder name of the backup
    pub folder_name: String,
    /// Verification data
    pub verification: NavdataBackupVerification,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallTask {
    pub id: String,
    #[serde(rename = "type")]
    pub addon_type: AddonType,
    pub source_path: String,
    /// Stable internal source path used when the original source may be transient.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_source_path: Option<String>,
    /// Original input path (the file/folder that was dragged or right-clicked)
    /// This is used for deletion after successful installation
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_input_path: Option<String>,
    pub target_path: String,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflict_exists: Option<bool>,
    /// For archives: the root folder path inside the archive to extract from
    /// e.g., "MyScenery" if archive contains "MyScenery/Earth nav data/..."
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive_internal_root: Option<String>,
    /// For nested archives: extraction chain (takes precedence over archive_internal_root)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extraction_chain: Option<ExtractionChain>,
    /// Whether to overwrite existing folder (delete before install)
    #[serde(default)]
    pub should_overwrite: bool,
    /// Password for encrypted archives
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// Estimated uncompressed size in bytes (for archives)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_size: Option<u64>,
    /// Source revision observed when analyzing a standalone ZIP.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zip_source: Option<crate::zip_package::FileSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sevenz_source: Option<crate::zip_package::FileSnapshot>,
    /// Size warning message if archive is suspiciously large or has high compression ratio
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_warning: Option<String>,
    /// Whether user has confirmed they trust this archive (for large/suspicious archives)
    #[serde(default)]
    pub size_confirmed: bool,
    /// For Navdata: existing cycle info (if conflict exists)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub existing_navdata_info: Option<NavdataInfo>,
    /// For Navdata: new cycle info to be installed
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_navdata_info: Option<NavdataInfo>,
    /// For Aircraft/Plugin: existing version info (if conflict exists)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub existing_version_info: Option<VersionInfo>,
    /// For Aircraft/Plugin: new version info to be installed
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_version_info: Option<VersionInfo>,
    /// Whether to backup liveries during clean install (Aircraft only)
    pub backup_liveries: bool,
    /// Whether to backup configuration files during clean install (Aircraft only)
    pub backup_config_files: bool,
    /// Glob patterns for config files to backup (Aircraft only)
    pub config_file_patterns: Vec<String>,
    /// Whether to backup navdata during clean install (Navdata only)
    #[serde(default = "default_true")]
    pub backup_navdata: bool,
    /// Verification metadata for this execution, keyed by installed relative path.
    #[serde(skip)]
    pub file_hashes: Option<HashMap<String, FileHash>>,
    /// Whether hash verification is enabled for this task
    #[serde(default = "default_true")]
    pub enable_verification: bool,
    /// For Livery: the aircraft type this livery belongs to (e.g., "FF777")
    #[serde(skip_serializing_if = "Option::is_none")]
    pub livery_aircraft_type: Option<String>,
    /// For Livery: whether the target aircraft is installed
    #[serde(default = "default_true")]
    pub livery_aircraft_found: bool,
    /// For LuaScript: whether FlyWithLua plugin is installed
    #[serde(default = "default_true")]
    pub flywithlua_installed: bool,
    /// Whether this standalone plugin is an XLua runtime.
    #[serde(default)]
    pub is_xlua_runtime: bool,
    /// For LuaScript: companion files/folders referenced by SCRIPT_DIRECTORY
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub companion_paths: Vec<String>,
    /// Optional replacements bundled alongside a scenery's default files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scenery_options: Vec<SceneryInstallOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_scenery_option: Option<String>,
    /// Files selected by the confirmed patch plan, relative to the archive and aircraft roots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patch_files: Vec<PatchFileWrite>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_plan_id: Option<String>,
    /// For Patch: back up files that will be overwritten before merging (revertable).
    #[serde(default)]
    pub patch_backup: bool,
    /// Per-install record directory, including optional copies of the original files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch_backup_dir: Option<String>,
    /// Selected aircraft boundary, rechecked before a patch writes any files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_aircraft_root: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneryOptionFile {
    /// Path relative to the option folder.
    pub source: String,
    /// Path relative to the base scenery.
    pub destination: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneryInstallOption {
    pub root: String,
    pub name: String,
    /// How each option file maps into the scenery's Earth nav data folder.
    pub files: Vec<SceneryOptionFile>,
}

impl SceneryInstallOption {
    pub fn source_for(&self, destination: &str) -> Option<&str> {
        self.files
            .iter()
            .find(|file| file.destination == destination)
            .map(|file| file.source.as_str())
    }

    pub fn destination_for(&self, source: &str) -> Option<&str> {
        self.files
            .iter()
            .find(|file| file.source == source)
            .map(|file| file.destination.as_str())
    }

    pub fn has_destination(&self, destination: &str) -> bool {
        self.files
            .iter()
            .any(|file| file.destination == destination)
    }
}

impl InstallTask {
    pub fn scenery_option(&self) -> Option<&SceneryInstallOption> {
        let root = self.selected_scenery_option.as_deref()?;
        self.scenery_options
            .iter()
            .find(|option| option.root == root)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchFileWrite {
    pub archive_path: String,
    pub destination: String,
    pub overwrite: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisResult {
    pub tasks: Vec<InstallTask>,
    pub errors: Vec<String>,
    /// List of archive paths that require a password
    #[serde(default)]
    pub password_required: Vec<String>,
    /// Map of nested archive paths to their parent archive
    /// Key format: "parent.zip/nested.zip", Value: "parent.zip"
    #[serde(default)]
    pub nested_password_required: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
pub struct NavdataCycle {
    pub name: String,
    #[serde(default)]
    pub cycle: Option<String>,
    #[serde(default)]
    pub airac: Option<String>,
}

#[derive(Debug)]
pub struct DetectedItem {
    pub addon_type: AddonType,
    pub path: String,
    /// Original input path (the file/folder that was dragged or right-clicked)
    pub original_input_path: String,
    pub display_name: String,
    /// For archives: the root folder path inside the archive
    pub archive_internal_root: Option<String>,
    /// For nested archives: extraction chain (takes precedence over archive_internal_root)
    pub extraction_chain: Option<ExtractionChain>,
    /// For Navdata: cycle info from the new navdata to be installed
    pub navdata_info: Option<NavdataInfo>,
    /// For Livery: the aircraft type this livery belongs to (e.g., "FF777")
    pub livery_aircraft_type: Option<String>,
    /// For Aircraft/Plugin: version info from the addon to be installed
    pub version_info: Option<VersionInfo>,
    pub is_xlua_runtime: bool,
    /// For LuaScript: companion files/folders referenced by SCRIPT_DIRECTORY
    pub companion_paths: Vec<String>,
    pub scenery_options: Vec<SceneryInstallOption>,
}

/// Installation progress event sent to frontend
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallProgress {
    /// Overall progress percentage (0.0 - 100.0)
    pub percentage: f64,
    /// Total bytes to process (all tasks)
    pub total_bytes: u64,
    /// Bytes processed so far (all tasks)
    pub processed_bytes: u64,
    /// Current task index (0-based)
    pub current_task_index: usize,
    /// Total number of tasks
    pub total_tasks: usize,
    /// Display name of current task
    pub current_task_name: String,
    /// Current file being processed
    pub current_file: Option<String>,
    /// Current phase
    pub phase: InstallPhase,
    /// Verification progress (0.0 - 100.0), only used during Verifying phase
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verification_progress: Option<f64>,
    /// Current task progress percentage (0.0 - 100.0)
    /// This represents the progress of the current task only, not the overall progress
    pub current_task_percentage: f64,
    /// Current task total bytes
    pub current_task_total_bytes: u64,
    /// Current task processed bytes
    pub current_task_processed_bytes: u64,
    /// Active tasks in parallel mode (only present when parallel install is active)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_tasks: Option<Vec<ParallelTaskProgress>>,
    /// Count of completed tasks in parallel mode
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_task_count: Option<usize>,
    /// IDs of completed tasks in parallel mode (for UI to show checkmarks)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_task_ids: Option<Vec<String>>,
}

/// Progress information for a single task during parallel installation
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParallelTaskProgress {
    pub task_id: String,
    pub task_index: usize,
    pub task_name: String,
    pub phase: InstallPhase,
    pub percentage: f64,
    pub current_file: Option<String>,
}

/// Installation phase
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum InstallPhase {
    /// Calculating total size
    Calculating,
    /// Installing files
    Installing,
    /// Verifying installed files
    Verifying,
    /// Finalizing
    Finalizing,
}

/// Result of a single task installation
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskResult {
    pub task_id: String,
    pub task_name: String,
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    /// Verification statistics (if verification was performed)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verification_stats: Option<VerificationStats>,
}

/// Overall installation result
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallResult {
    pub total_tasks: usize,
    pub successful_tasks: usize,
    pub failed_tasks: usize,
    pub task_results: Vec<TaskResult>,
}

/// Hash algorithm used for verification
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum HashAlgorithm {
    Crc32,  // For ZIP and RAR
    Sha256, // For 7z (computed during extraction)
}

/// File hash information
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileHash {
    /// Relative path within the addon (e.g., "A330/A330.acf")
    pub path: String,
    /// Hash value as hex string
    pub hash: String,
    /// Algorithm used
    pub algorithm: HashAlgorithm,
}

/// Verification result for a single file
#[derive(Debug, Clone)]
pub struct FileVerificationResult {
    pub path: String,
    pub expected_hash: String,
    pub actual_hash: Option<String>,
    pub success: bool,
    pub retry_count: u8,
    pub error: Option<String>,
}

/// Verification statistics
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationStats {
    pub total_files: usize,
    pub verified_files: usize,
    pub failed_files: usize,
    pub retried_files: usize,
    pub skipped_files: usize,
}

/// Default value for enable_verification
fn default_true() -> bool {
    true
}

// ========== Scenery Auto-Sorting Data Structures ==========

/// Scenery classification categories for sorting
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "PascalCase")]
pub enum SceneryCategory {
    /// Fixed high priority scenery (e.g., SAM libraries)
    FixedHighPriority,
    /// Airport scenery with apt.dat
    Airport,
    /// Default X-Plane airports (*GLOBAL_AIRPORTS*)
    DefaultAirport,
    /// Regional overlay packages with an author-defined layer order (e.g., SimHeaven X-WORLD)
    RegionalOverlay,
    /// Library scenery (library.txt without Earth nav data)
    Library,
    /// Overlay scenery (modifies default terrain/objects)
    Overlay,
    /// Airport-associated mesh scenery (small mesh that matches airport coordinates)
    AirportMesh,
    /// Mesh scenery (terrain replacement, including orthophotos)
    Mesh,
    /// Other/unknown scenery
    Other,
    /// Unrecognized package (no Earth nav data, library.txt, or plugins)
    Unrecognized,
}

impl SceneryCategory {
    /// Get sorting priority (lower = higher priority)
    pub fn priority(&self) -> u8 {
        match self {
            SceneryCategory::FixedHighPriority => 0,
            SceneryCategory::Airport => 1,
            SceneryCategory::DefaultAirport => 2,
            SceneryCategory::Other => 3,
            SceneryCategory::RegionalOverlay => 4,
            SceneryCategory::Library => 5,
            SceneryCategory::Overlay => 6,
            SceneryCategory::AirportMesh => 7, // Between Overlay and regular Mesh
            SceneryCategory::Mesh => 8,
            SceneryCategory::Unrecognized => 9, // Lowest priority, always at bottom
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum AirportFlattenSourceKind {
    Default,
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AirportFlattenTarget {
    pub icao: String,
    pub airport_name: String,
    pub source_kind: AirportFlattenSourceKind,
    pub source_label: String,
    pub source_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_name: Option<String>,
    pub flattened: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AirportFlattenSearchResult {
    pub icao: String,
    pub airport_name: String,
    pub has_default_source: bool,
    pub custom_source_count: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetAirportFlattenRequest {
    pub xplane_path: String,
    pub icao: String,
    pub source_kind: AirportFlattenSourceKind,
    #[serde(default)]
    pub folder_name: Option<String>,
    #[serde(default)]
    pub source_path: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum AirportFlattenOverrideStatus {
    InSync,
    Drifted,
    SourceMissing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AirportFlattenOverride {
    pub icao: String,
    pub airport_name: String,
    pub source_kind: AirportFlattenSourceKind,
    pub source_label: String,
    pub source_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_name: Option<String>,
    pub desired_flattened: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_flattened: Option<bool>,
    pub status: AirportFlattenOverrideStatus,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AirportFlattenApplyFailure {
    pub icao: String,
    pub source_path: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AirportFlattenApplyAllResult {
    pub applied: usize,
    pub skipped: usize,
    pub failed: Vec<AirportFlattenApplyFailure>,
}

pub const GLOBAL_AIRPORTS_ENTRY_NAME: &str = "*GLOBAL_AIRPORTS*";

pub fn is_global_airports_folder_name(folder_name: &str) -> bool {
    folder_name.trim().eq_ignore_ascii_case("Global Airports")
}

/// Information about a classified scenery package
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneryPackageInfo {
    pub folder_name: String,
    pub category: SceneryCategory,
    /// Sub-priority within the same category (0 = highest)
    /// Used for special cases like XPME scenery
    pub sub_priority: u8,
    #[serde(with = "systemtime_serde")]
    pub last_modified: SystemTime,
    pub has_apt_dat: bool,
    /// Airport identifier parsed from apt.dat (e.g., "KJFK", "EGLL")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub airport_id: Option<String>,
    pub has_dsf: bool,
    pub has_library_txt: bool,
    pub has_textures: bool,
    pub has_objects: bool,
    pub texture_count: usize,
    /// Number of 10-degree tile folders under Earth nav data (e.g., "+30+110")
    #[serde(default)]
    pub earth_nav_tile_count: u32,
    #[serde(with = "systemtime_serde")]
    pub indexed_at: SystemTime,
    pub required_libraries: Vec<String>,
    pub missing_libraries: Vec<String>,
    /// Library names exported by this package (from library.txt EXPORT lines)
    /// Only populated for Library category scenery packages
    #[serde(default)]
    pub exported_library_names: Vec<String>,
    /// Whether this scenery package is enabled in scenery_packs.ini
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Sort order in scenery_packs.ini (lower = higher priority)
    #[serde(default)]
    pub sort_order: u32,
    /// Actual path for shortcuts/symlinks - if set, this path should be written to scenery_packs.ini
    /// instead of "Custom Scenery/{folder_name}/". Contains the resolved target path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_path: Option<String>,
    /// Continent name (e.g., "Asia", "Europe", "North America")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continent: Option<String>,
    /// Original category assigned during initial classification (before any manual changes)
    /// Used to preserve the original label when package is manually moved to a different group
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_category: Option<SceneryCategory>,
}

/// DSF file header information
#[derive(Debug, Clone)]
pub struct DsfHeader {
    pub is_overlay: bool,
    pub creation_agent: Option<String>,
    pub object_references: Vec<String>,
    pub terrain_references: Vec<String>,
}

/// Entry in scenery_packs.ini
#[derive(Debug, Clone)]
pub struct SceneryPackEntry {
    /// true = SCENERY_PACK, false = SCENERY_PACK_DISABLED
    pub enabled: bool,
    /// Path relative to X-Plane root (e.g., "Custom Scenery/folder1/")
    pub path: String,
    /// Special marker for *GLOBAL_AIRPORTS*
    pub is_global_airports: bool,
}

/// Persistent index of scenery classifications
#[derive(Debug, Serialize, Deserialize)]
pub struct SceneryIndex {
    pub version: u32,
    pub packages: HashMap<String, SceneryPackageInfo>,
    #[serde(with = "systemtime_serde")]
    pub last_updated: SystemTime,
}

/// Statistics about scenery index
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneryIndexStats {
    pub total_packages: usize,
    pub by_category: HashMap<String, usize>,
    #[serde(with = "systemtime_serde")]
    pub last_updated: SystemTime,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneryIndexStatus {
    pub index_exists: bool,
    pub total_packages: usize,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneryIndexScanResult {
    pub index_exists: bool,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub updated: Vec<String>,
}

/// Entry for scenery manager UI
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneryManagerEntry {
    pub folder_name: String,
    pub category: SceneryCategory,
    pub sub_priority: u8,
    pub enabled: bool,
    pub sort_order: u32,
    /// URL for checking updates (from skunkcrafts_updater.cfg module| field)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cfg_disabled: Option<bool>,
    /// Update provider (currently always "skunkcrafts" when update_url is set)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_provider: Option<String>,
    /// Local version from skunkcrafts_updater.cfg version| field
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Latest version fetched from remote (populated by check_scenery_updates)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_update_url: Option<String>,
    /// True when latest_version differs from local version (set by check_scenery_updates)
    #[serde(default)]
    pub has_update: bool,
    pub missing_libraries: Vec<String>,
    pub required_libraries: Vec<String>,
    /// Continent name (e.g., "Asia", "Europe", "North America")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continent: Option<String>,
    /// Folder names of other packages with overlapping DSF tiles (within same category)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub duplicate_tiles: Vec<String>,
    /// Folder names of other packages defining the same airport (by airport_id)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub duplicate_airports: Vec<String>,
    /// Airport identifier parsed from apt.dat (for display in duplicate airports modal)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub airport_id: Option<String>,
    /// Original category assigned during initial classification
    /// Used to show original label when package is manually moved to FixedHighPriority
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_category: Option<SceneryCategory>,
    #[serde(default)]
    pub flatten_available: bool,
    #[serde(default)]
    pub flattened: bool,
}

/// Simplified entry for batch updates (only fields that can be changed)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneryEntryUpdate {
    pub folder_name: String,
    pub enabled: bool,
    pub sort_order: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<SceneryCategory>,
}

/// Data for scenery manager UI
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneryManagerData {
    pub entries: Vec<SceneryManagerEntry>,
    pub total_count: usize,
    pub enabled_count: usize,
    pub missing_deps_count: usize,
    /// Count of packages with duplicate DSF tiles
    pub duplicate_tiles_count: usize,
    /// Count of packages with duplicate airport identifiers
    pub duplicate_airports_count: usize,
    /// Whether the index differs from the ini file and needs to be synced
    pub needs_sync: bool,
    /// Raw tile overlap data (all overlaps, before XPME filtering) for frontend real-time recalculation
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub tile_overlaps: HashMap<String, Vec<String>>,
}

// ========== Management Data Structures ==========

/// Individual aircraft model file state within an aircraft folder
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AircraftAcfFileInfo {
    pub file_name: String,
    pub enabled: bool,
}

/// Aircraft information for management UI
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AircraftInfo {
    pub folder_name: String,
    pub display_name: String,
    pub acf_file: String,
    pub acf_files: Vec<AircraftAcfFileInfo>,
    pub enabled: bool,
    pub has_mixed_acf_states: bool,
    pub has_liveries: bool,
    pub livery_count: usize,
    pub version: Option<String>,
    /// URL for checking updates (from skunkcrafts_updater.cfg module| field)
    pub update_url: Option<String>,
    /// Update provider type (e.g. skunkcrafts, x-updater, zibo)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_provider: Option<String>,
    /// Latest version from remote server (populated by check_aircraft_updates)
    pub latest_version: Option<String>,
    /// Whether an update is available
    pub has_update: bool,
    /// Whether disabled in skunkcrafts_updater.cfg (disabled|true)
    pub cfg_disabled: Option<bool>,
}

/// Livery information for livery management UI
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveryInfo {
    pub folder_name: String,
    pub display_name: String,
    pub icon_path: Option<String>,
}

/// Plugin information for management UI
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    pub folder_name: String,
    pub display_name: String,
    pub xpl_files: Vec<String>,
    pub enabled: bool,
    pub platform: String,
    pub version: Option<String>,
    /// URL for checking updates (from skunkcrafts_updater.cfg module| field)
    pub update_url: Option<String>,
    /// Update provider type (e.g. skunkcrafts, x-updater)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_provider: Option<String>,
    /// Latest version from remote server (populated by check_plugins_updates)
    pub latest_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_update_url: Option<String>,
    /// Whether an update is available
    pub has_update: bool,
    /// Whether disabled in skunkcrafts_updater.cfg (disabled|true)
    pub cfg_disabled: Option<bool>,
    /// Whether this plugin has a Scripts directory (FlyWithLua)
    pub has_scripts: bool,
    /// Number of scripts in the Scripts directory
    pub script_count: usize,
}

/// FlyWithLua script information for script management UI
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LuaScriptInfo {
    /// File name with extension (e.g. "auto_ortho.lua" or "auto_ortho.xfml")
    pub file_name: String,
    /// Display name without extension (e.g. "auto_ortho")
    pub display_name: String,
    /// Whether the script is enabled (.lua = true, .xfml = false)
    pub enabled: bool,
}

/// Navdata manager information for management UI
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NavdataManagerInfo {
    pub folder_name: String,
    pub provider_name: String,
    pub cycle: Option<String>,
    pub airac: Option<String>,
    pub enabled: bool,
}

/// Management data for UI
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagementData<T> {
    pub entries: Vec<T>,
    pub total_count: usize,
    pub enabled_count: usize,
}

// SystemTime serialization helper
mod systemtime_serde {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::time::{SystemTime, UNIX_EPOCH};

    pub fn serialize<S>(time: &SystemTime, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let duration = time
            .duration_since(UNIX_EPOCH)
            .map_err(serde::ser::Error::custom)?;
        duration.as_secs().serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<SystemTime, D::Error>
    where
        D: Deserializer<'de>,
    {
        let secs = u64::deserialize(deserializer)?;
        Ok(UNIX_EPOCH + std::time::Duration::from_secs(secs))
    }
}

// ========== Activity Log Data Structures ==========

/// A single activity log entry returned to frontend
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityLogEntry {
    pub id: i64,
    pub timestamp: i64,
    pub operation: String,
    pub item_type: String,
    pub item_name: String,
    pub details: Option<String>,
    pub success: bool,
}

/// Paginated activity log response
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityLogPage {
    pub entries: Vec<ActivityLogEntry>,
    pub total_count: u64,
}

// ========== Preset Data Structures ==========

/// Summary of a preset for the list view
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetSummary {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub addon_counts: PresetAddonCounts,
}

/// Counts of enabled/total addons in a preset snapshot
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetAddonCounts {
    pub aircraft_total: usize,
    pub aircraft_enabled: usize,
    pub plugins_total: usize,
    pub plugins_enabled: usize,
    pub scenery_total: usize,
    pub scenery_enabled: usize,
    pub lua_total: usize,
    pub lua_enabled: usize,
}

/// The actual snapshot stored as JSON in the database
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PresetLockState {
    #[serde(default)]
    pub aircraft: Vec<String>,
    #[serde(default)]
    pub plugin: Vec<String>,
    #[serde(default)]
    pub scenery: Vec<String>,
    #[serde(default)]
    pub lua: Vec<String>,
}

/// The actual snapshot stored as JSON in the database
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PresetSnapshot {
    #[serde(default)]
    pub aircraft: HashMap<String, bool>,
    #[serde(default)]
    pub plugins: HashMap<String, bool>,
    #[serde(default)]
    pub scenery: HashMap<String, bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lua_scripts: Option<HashMap<String, bool>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_state: Option<PresetLockState>,
}

impl PresetSnapshot {
    pub fn counts(&self) -> PresetAddonCounts {
        fn count(map: &HashMap<String, bool>) -> (usize, usize) {
            let total = map.len();
            let enabled = map.values().filter(|v| **v).count();
            (total, enabled)
        }
        let (at, ae) = count(&self.aircraft);
        let (pt, pe) = count(&self.plugins);
        let (st, se) = count(&self.scenery);
        let (lt, le) = self.lua_scripts.as_ref().map(count).unwrap_or((0, 0));
        PresetAddonCounts {
            aircraft_total: at,
            aircraft_enabled: ae,
            plugins_total: pt,
            plugins_enabled: pe,
            scenery_total: st,
            scenery_enabled: se,
            lua_total: lt,
            lua_enabled: le,
        }
    }
}

/// Result of applying a preset
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetApplyResult {
    pub changes_made: usize,
    pub errors: Vec<String>,
    pub missing_items: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_state: Option<PresetLockState>,
}

/// Format for importing/exporting presets
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetExportFormat {
    pub version: u32,
    pub name: String,
    pub description: Option<String>,
    pub created_at: i64,
    pub snapshot: PresetSnapshot,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_addon_type_serialization() {
        let aircraft = AddonType::Aircraft;
        let json = serde_json::to_string(&aircraft).unwrap();
        assert_eq!(json, r#""Aircraft""#);

        let scenery = AddonType::Scenery;
        let json = serde_json::to_string(&scenery).unwrap();
        assert_eq!(json, r#""Scenery""#);

        let livery = AddonType::Livery;
        let json = serde_json::to_string(&livery).unwrap();
        assert_eq!(json, r#""Livery""#);
    }

    #[test]
    fn test_addon_type_deserialization() {
        let aircraft: AddonType = serde_json::from_str(r#""Aircraft""#).unwrap();
        assert_eq!(aircraft, AddonType::Aircraft);

        let scenery_lib: AddonType = serde_json::from_str(r#""SceneryLibrary""#).unwrap();
        assert_eq!(scenery_lib, AddonType::SceneryLibrary);
    }

    #[test]
    fn test_preset_snapshot_ignores_legacy_navdata_fields() {
        let json = r#"{
            "aircraft": {"A": true},
            "plugins": {"P": false},
            "scenery": {"S": true},
            "navdata": {"legacy": true},
            "luaScripts": {"Script": true},
            "lockState": {
                "aircraft": ["aircraft-a"],
                "plugin": ["plugin-a"],
                "navdata": ["legacy-navdata"],
                "scenery": ["scenery-a"],
                "lua": ["lua-a"]
            }
        }"#;

        let snapshot: PresetSnapshot = serde_json::from_str(json).unwrap();
        let lock_state = snapshot.lock_state.clone().unwrap();

        assert_eq!(snapshot.aircraft.len(), 1);
        assert_eq!(snapshot.plugins.len(), 1);
        assert_eq!(snapshot.scenery.len(), 1);
        assert_eq!(snapshot.lua_scripts.as_ref().unwrap().len(), 1);
        assert_eq!(lock_state.aircraft, vec!["aircraft-a"]);
        assert_eq!(lock_state.plugin, vec!["plugin-a"]);
        assert_eq!(lock_state.scenery, vec!["scenery-a"]);
        assert_eq!(lock_state.lua, vec!["lua-a"]);

        let serialized = serde_json::to_string(&snapshot).unwrap();
        assert!(!serialized.contains("navdata"));
    }

    #[test]
    fn test_scenery_category_priority_ordering() {
        // FixedHighPriority should have lowest number (highest priority)
        assert!(
            SceneryCategory::FixedHighPriority.priority() < SceneryCategory::Airport.priority()
        );
        assert!(SceneryCategory::Airport.priority() < SceneryCategory::DefaultAirport.priority());
        assert!(SceneryCategory::DefaultAirport.priority() < SceneryCategory::Other.priority());
        assert!(SceneryCategory::Other.priority() < SceneryCategory::RegionalOverlay.priority());
        assert!(SceneryCategory::RegionalOverlay.priority() < SceneryCategory::Library.priority());
        assert!(SceneryCategory::Library.priority() < SceneryCategory::Overlay.priority());
        assert!(SceneryCategory::Overlay.priority() < SceneryCategory::AirportMesh.priority());
        assert!(SceneryCategory::AirportMesh.priority() < SceneryCategory::Mesh.priority());
        assert!(SceneryCategory::Mesh.priority() < SceneryCategory::Unrecognized.priority());
    }

    #[test]
    fn test_scenery_category_serialization() {
        let airport = SceneryCategory::Airport;
        let json = serde_json::to_string(&airport).unwrap();
        assert_eq!(json, r#""Airport""#);

        let mesh = SceneryCategory::Mesh;
        let json = serde_json::to_string(&mesh).unwrap();
        assert_eq!(json, r#""Mesh""#);
    }

    #[test]
    fn test_hash_algorithm_serialization() {
        let crc32 = HashAlgorithm::Crc32;
        let json = serde_json::to_string(&crc32).unwrap();
        assert_eq!(json, r#""crc32""#);

        let sha256 = HashAlgorithm::Sha256;
        let json = serde_json::to_string(&sha256).unwrap();
        assert_eq!(json, r#""sha256""#);
    }

    #[test]
    fn test_hash_algorithm_equality() {
        assert_eq!(HashAlgorithm::Crc32, HashAlgorithm::Crc32);
        assert_eq!(HashAlgorithm::Sha256, HashAlgorithm::Sha256);
        assert_ne!(HashAlgorithm::Crc32, HashAlgorithm::Sha256);
    }

    #[test]
    fn test_install_phase_serialization() {
        let phase = InstallPhase::Installing;
        let json = serde_json::to_string(&phase).unwrap();
        assert_eq!(json, r#""installing""#);

        let verifying = InstallPhase::Verifying;
        let json = serde_json::to_string(&verifying).unwrap();
        assert_eq!(json, r#""verifying""#);
    }

    #[test]
    fn test_install_result_counters() {
        let result = InstallResult {
            total_tasks: 5,
            successful_tasks: 3,
            failed_tasks: 2,
            task_results: vec![],
        };

        assert_eq!(
            result.total_tasks,
            result.successful_tasks + result.failed_tasks
        );
    }

    #[test]
    fn test_task_result_success() {
        let success_result = TaskResult {
            task_id: "task-1".to_string(),
            task_name: "Test Aircraft".to_string(),
            success: true,
            error_message: None,
            verification_stats: None,
        };
        assert!(success_result.success);
        assert!(success_result.error_message.is_none());
    }

    #[test]
    fn test_task_result_failure() {
        let fail_result = TaskResult {
            task_id: "task-2".to_string(),
            task_name: "Test Scenery".to_string(),
            success: false,
            error_message: Some("Permission denied".to_string()),
            verification_stats: None,
        };
        assert!(!fail_result.success);
        assert!(fail_result.error_message.is_some());
    }

    #[test]
    fn test_verification_stats() {
        let stats = VerificationStats {
            total_files: 100,
            verified_files: 95,
            failed_files: 3,
            retried_files: 5,
            skipped_files: 2,
        };

        // Verified + Failed + Skipped should account for total
        assert_eq!(
            stats.verified_files + stats.failed_files + stats.skipped_files,
            stats.total_files
        );
    }

    #[test]
    fn test_file_hash_structure() {
        let hash = FileHash {
            path: "aircraft/A330/A330.acf".to_string(),
            hash: "abc123def456".to_string(),
            algorithm: HashAlgorithm::Crc32,
        };

        let json = serde_json::to_string(&hash).unwrap();
        assert!(json.contains("A330.acf"));
        assert!(json.contains("abc123def456"));
        assert!(json.contains("crc32"));
    }

    #[test]
    fn test_analysis_result_defaults() {
        let json = r#"{"tasks":[],"errors":[]}"#;
        let result: AnalysisResult = serde_json::from_str(json).unwrap();

        assert!(result.tasks.is_empty());
        assert!(result.errors.is_empty());
        assert!(result.password_required.is_empty()); // Default
        assert!(result.nested_password_required.is_empty()); // Default
    }

    #[test]
    fn test_navdata_info() {
        let navdata = NavdataInfo {
            name: "Navigraph".to_string(),
            cycle: Some("2401".to_string()),
            airac: Some("2401".to_string()),
        };

        let json = serde_json::to_string(&navdata).unwrap();
        assert!(json.contains("Navigraph"));
        assert!(json.contains("2401"));
    }

    #[test]
    fn test_default_true_helper() {
        assert!(default_true());
    }

    #[test]
    fn test_scenery_manager_entry_serialization() {
        let entry = SceneryManagerEntry {
            folder_name: "MyAirport".to_string(),
            category: SceneryCategory::Airport,
            sub_priority: 0,
            enabled: true,
            sort_order: 10,
            cfg_disabled: None,
            update_url: Some("https://example.com".to_string()),
            update_provider: Some("skunkcrafts".to_string()),
            version: Some("1.0".to_string()),
            latest_version: None,
            manual_update_url: None,
            has_update: false,
            missing_libraries: vec![],
            required_libraries: vec!["opensceneryx".to_string()],
            continent: Some("Asia".to_string()),
            duplicate_tiles: vec![],
            duplicate_airports: vec![],
            airport_id: None,
            original_category: Some(SceneryCategory::Airport),
            flatten_available: true,
            flattened: false,
        };

        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("MyAirport"));
        assert!(json.contains("Airport"));
        assert!(json.contains("opensceneryx"));
    }

    #[test]
    fn test_management_data_structure() {
        let data = ManagementData {
            entries: vec![AircraftInfo {
                folder_name: "A320".to_string(),
                display_name: "Airbus A320".to_string(),
                acf_file: "A320.acf".to_string(),
                acf_files: vec![AircraftAcfFileInfo {
                    file_name: "A320.acf".to_string(),
                    enabled: true,
                }],
                enabled: true,
                has_mixed_acf_states: false,
                has_liveries: true,
                livery_count: 5,
                version: Some("1.0".to_string()),
                update_url: None,
                update_provider: None,
                latest_version: None,
                has_update: false,
                cfg_disabled: None,
            }],
            total_count: 1,
            enabled_count: 1,
        };

        assert_eq!(data.entries.len(), data.total_count);
        assert!(data.enabled_count <= data.total_count);
    }

    #[test]
    fn test_scenery_entry_update() {
        let update = SceneryEntryUpdate {
            folder_name: "test_scenery".to_string(),
            enabled: false,
            sort_order: 42,
            category: Some(SceneryCategory::RegionalOverlay),
        };

        let json = serde_json::to_string(&update).unwrap();
        let parsed: SceneryEntryUpdate = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.folder_name, "test_scenery");
        assert!(!parsed.enabled);
        assert_eq!(parsed.sort_order, 42);
        assert_eq!(parsed.category, Some(SceneryCategory::RegionalOverlay));
    }
}
