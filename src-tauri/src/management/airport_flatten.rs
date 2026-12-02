use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use sea_orm::sea_query::OnConflict;
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, Set};
use serde::{Deserialize, Serialize};
use tauri::State;
use tokio::sync::Mutex as TokioMutex;

use crate::activity;
use crate::app_dirs;
use crate::database::entities::airport_flatten_overrides as override_entity;
use crate::database::DatabaseState;
use crate::logger;
use crate::models::{
    AirportFlattenApplyAllResult, AirportFlattenApplyFailure, AirportFlattenOverride,
    AirportFlattenOverrideStatus, AirportFlattenSearchResult, AirportFlattenSourceKind,
    AirportFlattenTarget, SceneryCategory, SceneryPackageInfo, SetAirportFlattenRequest,
};
use crate::scenery_index::SceneryIndexManager;

#[path = "airport_flatten/apt.rs"]
mod apt;

static PARSED_APT_CACHE: LazyLock<RwLock<HashMap<String, ParsedAptCacheEntry>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));
static AIRPORT_FLATTEN_INDEX_CACHE: LazyLock<RwLock<HashMap<String, AirportFlattenIndex>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));
static AIRPORT_FLATTEN_INDEX_BUILD_LOCK: LazyLock<TokioMutex<()>> =
    LazyLock::new(|| TokioMutex::new(()));

const AIRPORT_FLATTEN_INDEX_VERSION: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FileStamp {
    modified_ms: Option<u64>,
    len: u64,
}

#[derive(Debug, Clone)]
struct ParsedAptCacheEntry {
    stamp: FileStamp,
    airports: Vec<CachedAirportRecord>,
}

#[derive(Debug, Clone)]
struct FlattenSourceRef {
    icao: String,
    source_kind: AirportFlattenSourceKind,
    source_label: String,
    source_path: String,
    folder_name: Option<String>,
    airport_name: String,
    flattened: bool,
}

#[derive(Debug, Clone)]
struct AirportFlattenIndex {
    source_files: HashMap<String, SourceFileIndexEntry>,
    search_rows: Vec<AirportFlattenSearchResult>,
    sources_by_icao: HashMap<String, Vec<FlattenSourceRef>>,
    single_custom_sources_by_folder: HashMap<String, FlattenSourceRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedAirportRecord {
    icao: String,
    airport_name: String,
    flattened: bool,
    any_flattened: bool,
}

impl CachedAirportRecord {
    // An override is in sync only when all blocks sharing the airport ID match it.
    fn current_state_for(&self, desired: bool) -> bool {
        if desired {
            self.flattened
        } else {
            self.any_flattened
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SourceFileIndexEntry {
    source_kind: AirportFlattenSourceKind,
    source_label: String,
    source_path: String,
    folder_name: Option<String>,
    stamp: FileStamp,
    airports: Vec<CachedAirportRecord>,
}

impl SourceFileIndexEntry {
    fn airport(&self, icao: &str) -> Option<&CachedAirportRecord> {
        let index = self
            .airports
            .binary_search_by(|airport| airport.icao.as_str().cmp(icao))
            .ok()?;
        Some(&self.airports[index])
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedAirportFlattenIndex {
    version: u32,
    xplane_root: String,
    source_files: Vec<SourceFileIndexEntry>,
}

#[derive(Debug, Clone)]
struct CandidateSourceFile {
    source_kind: AirportFlattenSourceKind,
    source_label: String,
    source_path: String,
    folder_name: Option<String>,
}

fn read_file_stamp(path: &Path) -> io::Result<FileStamp> {
    let metadata = fs::metadata(path)?;
    Ok(FileStamp {
        modified_ms: metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64),
        len: metadata.len(),
    })
}

fn read_optional_file_stamp(path: &Path) -> Option<FileStamp> {
    read_file_stamp(path).ok()
}

fn parsed_apt_blocks(path: &Path) -> io::Result<Vec<CachedAirportRecord>> {
    let key = canonical_source_path(path);
    let stamp = read_file_stamp(path)?;

    if let Some(cached) = PARSED_APT_CACHE
        .read()
        .ok()
        .and_then(|cache| cache.get(&key).cloned())
    {
        if cached.stamp == stamp {
            return Ok(cached.airports);
        }
    }

    let airports = apt::read_airports(path)?;

    if let Ok(mut cache) = PARSED_APT_CACHE.write() {
        cache.insert(
            key,
            ParsedAptCacheEntry {
                stamp,
                airports: airports.clone(),
            },
        );
    }

    Ok(airports)
}

fn global_airports_apt_path(xplane_root: &Path) -> PathBuf {
    xplane_root
        .join("Global Scenery")
        .join("Global Airports")
        .join("Earth nav data")
        .join("apt.dat")
}

fn summarize_single_scenery_target(
    scenery_dir: &Path,
    folder_name: &str,
) -> io::Result<Option<AirportFlattenTarget>> {
    let apt_path = scenery_dir.join("Earth nav data").join("apt.dat");
    if !apt_path.is_file() {
        return Ok(None);
    }

    let airports = parsed_apt_blocks(&apt_path)?;
    if airports.len() != 1 {
        return Ok(None);
    }

    let airport = &airports[0];
    Ok(Some(AirportFlattenTarget {
        icao: airport.icao.clone(),
        airport_name: airport.airport_name.clone(),
        source_kind: AirportFlattenSourceKind::Custom,
        source_label: folder_name.to_string(),
        source_path: canonical_source_path(&apt_path),
        folder_name: Some(folder_name.to_string()),
        flattened: airport.flattened,
    }))
}

fn resolve_scenery_dir(xplane_root: &Path, info: &SceneryPackageInfo) -> PathBuf {
    if let Some(actual_path) = info.actual_path.as_deref() {
        let resolved = PathBuf::from(actual_path);
        if resolved.is_absolute() {
            return resolved;
        } else {
            return xplane_root.join(resolved);
        }
    }

    let custom_scenery_path = xplane_root.join("Custom Scenery");
    let direct_path = custom_scenery_path.join(&info.folder_name);
    if direct_path.exists() {
        return direct_path;
    }

    #[cfg(windows)]
    {
        let shortcut_path = custom_scenery_path.join(format!("{}.lnk", &info.folder_name));
        if let Some(target) = crate::scenery_index::resolve_shortcut(&shortcut_path) {
            return target;
        }
    }

    direct_path
}

pub fn inspect_scenery_flatten_target(
    xplane_root: &Path,
    info: &SceneryPackageInfo,
) -> Option<AirportFlattenTarget> {
    if info.category == SceneryCategory::DefaultAirport
        || !info.has_apt_dat
        || info
            .folder_name
            .trim()
            .eq_ignore_ascii_case("Global Airports")
        || info.airport_id.as_deref().unwrap_or("").is_empty()
    {
        return None;
    }

    let scenery_dir = resolve_scenery_dir(xplane_root, info);
    summarize_single_scenery_target(&scenery_dir, &info.folder_name)
        .ok()
        .flatten()
}

#[cfg(target_os = "windows")]
#[allow(clippy::permissions_set_readonly_false)]
fn clear_readonly_attribute(path: &Path) -> io::Result<()> {
    let metadata = match fs::metadata(path) {
        Ok(value) => value,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut permissions = metadata.permissions();
    if permissions.readonly() {
        permissions.set_readonly(false);
        fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

#[cfg(unix)]
fn clear_readonly_attribute(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = match fs::metadata(path) {
        Ok(value) => value,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut permissions = metadata.permissions();
    permissions.set_mode(permissions.mode() | 0o200);
    fs::set_permissions(path, permissions)
}

#[cfg(not(any(target_os = "windows", unix)))]
fn clear_readonly_attribute(_path: &Path) -> io::Result<()> {
    Ok(())
}

fn build_target_from_source_ref(
    source_ref: &FlattenSourceRef,
    icao: &str,
) -> Result<AirportFlattenTarget, String> {
    Ok(AirportFlattenTarget {
        icao: icao.to_string(),
        airport_name: source_ref.airport_name.clone(),
        source_kind: source_ref.source_kind.clone(),
        source_label: source_ref.source_label.clone(),
        source_path: source_ref.source_path.clone(),
        folder_name: source_ref.folder_name.clone(),
        flattened: source_ref.flattened,
    })
}

fn upsert_search_entry(
    rows: &mut std::collections::HashMap<String, AirportFlattenSearchResult>,
    icao: String,
    airport_name: String,
    source_kind: AirportFlattenSourceKind,
) {
    let entry = rows
        .entry(icao.clone())
        .or_insert_with(|| AirportFlattenSearchResult {
            icao,
            airport_name: airport_name.clone(),
            has_default_source: false,
            custom_source_count: 0,
        });

    if entry.airport_name.is_empty() {
        entry.airport_name = airport_name;
    }

    match source_kind {
        AirportFlattenSourceKind::Default => entry.has_default_source = true,
        AirportFlattenSourceKind::Custom => entry.custom_source_count += 1,
    }
}

fn search_score(row: &AirportFlattenSearchResult, query_upper: &str) -> (i32, usize, usize) {
    let name_upper = row.airport_name.to_uppercase();
    let primary = if row.icao == query_upper {
        0
    } else if row.icao.starts_with(query_upper) {
        1
    } else if row.icao.contains(query_upper) {
        2
    } else if name_upper.starts_with(query_upper) {
        3
    } else {
        4
    };

    (primary, row.icao.len(), row.airport_name.len())
}

fn airport_flatten_cache_key(xplane_root: &Path) -> String {
    normalize_xplane_root_key(xplane_root)
}

fn normalize_xplane_root_key(xplane_root: &Path) -> String {
    let value = xplane_root.to_string_lossy();
    crate::database::root_identity(&value).unwrap_or_else(|_| value.into_owned())
}

pub(crate) fn canonical_source_path(path: &Path) -> String {
    path.canonicalize()
        .as_deref()
        .unwrap_or(path)
        .display()
        .to_string()
}

fn airport_flatten_cache_path(xplane_root: &Path) -> PathBuf {
    let normalized = normalize_xplane_root_key(xplane_root);
    let mut hasher = DefaultHasher::new();
    normalized.hash(&mut hasher);
    let file_name = format!("airport_flatten_{:016x}.json", hasher.finish());
    app_dirs::get_app_data_dir()
        .join("cache")
        .join("airport_flatten")
        .join(file_name)
}

fn load_persisted_airport_flatten_source_files(
    xplane_root: &Path,
) -> Result<Option<HashMap<String, SourceFileIndexEntry>>, String> {
    let cache_path = airport_flatten_cache_path(xplane_root);
    if !cache_path.is_file() {
        return Ok(None);
    }

    let content = fs::read_to_string(&cache_path)
        .map_err(|error| format!("Failed to read {}: {}", cache_path.display(), error))?;
    let persisted: PersistedAirportFlattenIndex = match serde_json::from_str(&content) {
        Ok(value) => value,
        Err(error) => {
            logger::log_info(
                &format!(
                    "Discarding incompatible airport flatten cache {}: {}",
                    cache_path.display(),
                    error
                ),
                Some("airport_flatten"),
            );
            let _ = fs::remove_file(&cache_path);
            return Ok(None);
        }
    };

    if persisted.version != AIRPORT_FLATTEN_INDEX_VERSION
        || persisted.xplane_root != normalize_xplane_root_key(xplane_root)
    {
        return Ok(None);
    }

    Ok(Some(
        persisted
            .source_files
            .into_iter()
            .map(|entry| (entry.source_path.clone(), entry))
            .collect(),
    ))
}

fn persist_airport_flatten_source_files(
    xplane_root: &Path,
    source_files: &HashMap<String, SourceFileIndexEntry>,
) -> Result<(), String> {
    let cache_path = airport_flatten_cache_path(xplane_root);
    if let Some(parent) = cache_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Failed to create {}: {}", parent.display(), error))?;
    }

    let persisted = PersistedAirportFlattenIndex {
        version: AIRPORT_FLATTEN_INDEX_VERSION,
        xplane_root: normalize_xplane_root_key(xplane_root),
        source_files: source_files.values().cloned().collect(),
    };
    let json = serde_json::to_string_pretty(&persisted)
        .map_err(|error| format!("Failed to serialize airport flatten index: {}", error))?;
    let temp_path = cache_path.with_extension("tmp");
    fs::write(&temp_path, json)
        .map_err(|error| format!("Failed to write {}: {}", temp_path.display(), error))?;
    fs::rename(&temp_path, &cache_path)
        .map_err(|error| format!("Failed to replace {}: {}", cache_path.display(), error))?;

    Ok(())
}

fn candidate_source_files(
    xplane_root: &Path,
    packages: &[SceneryPackageInfo],
) -> Vec<CandidateSourceFile> {
    let mut files = Vec::new();
    let default_apt = global_airports_apt_path(xplane_root);
    if default_apt.is_file() {
        files.push(CandidateSourceFile {
            source_kind: AirportFlattenSourceKind::Default,
            source_label: "Global Airports".to_string(),
            source_path: canonical_source_path(&default_apt),
            folder_name: None,
        });
    }

    for info in packages.iter().filter(|info| {
        info.category != SceneryCategory::DefaultAirport
            && info.has_apt_dat
            && !info
                .folder_name
                .trim()
                .eq_ignore_ascii_case("Global Airports")
    }) {
        let apt_path = resolve_scenery_dir(xplane_root, info)
            .join("Earth nav data")
            .join("apt.dat");
        if !apt_path.is_file() {
            continue;
        }

        files.push(CandidateSourceFile {
            source_kind: AirportFlattenSourceKind::Custom,
            source_label: info.folder_name.clone(),
            source_path: canonical_source_path(&apt_path),
            folder_name: Some(info.folder_name.clone()),
        });
    }

    files
}

fn derive_airport_flatten_index(
    source_files: HashMap<String, SourceFileIndexEntry>,
) -> AirportFlattenIndex {
    let mut search_rows = HashMap::<String, AirportFlattenSearchResult>::new();
    let mut sources_by_icao = HashMap::<String, Vec<FlattenSourceRef>>::new();
    let mut single_custom_sources_by_folder = HashMap::<String, FlattenSourceRef>::new();

    for source_file in source_files.values() {
        let is_single_custom_source = source_file.source_kind == AirportFlattenSourceKind::Custom
            && source_file.airports.len() == 1;

        for airport in &source_file.airports {
            upsert_search_entry(
                &mut search_rows,
                airport.icao.clone(),
                airport.airport_name.clone(),
                source_file.source_kind.clone(),
            );

            let source_ref = FlattenSourceRef {
                icao: airport.icao.clone(),
                source_kind: source_file.source_kind.clone(),
                source_label: source_file.source_label.clone(),
                source_path: source_file.source_path.clone(),
                folder_name: source_file.folder_name.clone(),
                airport_name: airport.airport_name.clone(),
                flattened: airport.flattened,
            };

            if is_single_custom_source {
                if let Some(folder_name) = source_file.folder_name.as_ref() {
                    single_custom_sources_by_folder.insert(folder_name.clone(), source_ref.clone());
                }
            }

            sources_by_icao
                .entry(airport.icao.clone())
                .or_default()
                .push(source_ref);
        }
    }

    for refs in sources_by_icao.values_mut() {
        refs.sort_by(|left, right| left.source_label.cmp(&right.source_label));
    }

    let mut search_rows: Vec<AirportFlattenSearchResult> = search_rows.into_values().collect();
    search_rows.sort_by(|left, right| left.icao.cmp(&right.icao));

    AirportFlattenIndex {
        source_files,
        search_rows,
        sources_by_icao,
        single_custom_sources_by_folder,
    }
}

async fn load_scenery_packages(
    db: DatabaseConnection,
    xplane_root: &Path,
) -> Result<Vec<SceneryPackageInfo>, String> {
    let manager = SceneryIndexManager::new(xplane_root, db);
    let mut index = manager
        .load_index()
        .await
        .map_err(|error| format!("Failed to load scenery index: {}", error))?;

    if !manager
        .has_index()
        .await
        .map_err(|error| error.to_string())?
        && xplane_root.join("Custom Scenery").is_dir()
    {
        index = manager
            .rebuild_index()
            .await
            .map_err(|error| format!("Failed to build scenery index: {}", error))?;
    } else if xplane_root.join("Custom Scenery").is_dir() {
        match manager.update_index().await {
            Ok(updated) => index = updated,
            Err(error) => logger::log_info(
                &format!(
                    "Failed to refresh scenery index before airport flatten scan, using cached index: {}",
                    error
                ),
                Some("airport_flatten"),
            ),
        }
    }

    Ok(index.packages.into_values().collect())
}

async fn refresh_airport_flatten_source_files(
    db: DatabaseConnection,
    xplane_root: &Path,
    previous: HashMap<String, SourceFileIndexEntry>,
) -> Result<HashMap<String, SourceFileIndexEntry>, String> {
    let packages = load_scenery_packages(db, xplane_root).await?;
    let candidates = candidate_source_files(xplane_root, &packages);
    let mut refreshed = HashMap::<String, SourceFileIndexEntry>::new();

    for candidate in candidates {
        let path = PathBuf::from(&candidate.source_path);
        let stamp = match read_file_stamp(&path) {
            Ok(value) => value,
            Err(error) => {
                return Err(format!("Failed to stat {}: {}", path.display(), error));
            }
        };

        if let Some(existing) = previous.get(&candidate.source_path) {
            if existing.stamp == stamp
                && existing.source_kind == candidate.source_kind
                && existing.source_label == candidate.source_label
                && existing.folder_name == candidate.folder_name
            {
                refreshed.insert(candidate.source_path.clone(), existing.clone());
                continue;
            }
        }

        let airports = apt::read_airports(&path)
            .map_err(|error| format!("Failed to inspect {}: {}", path.display(), error))?;
        if airports.is_empty() {
            continue;
        }

        refreshed.insert(
            candidate.source_path.clone(),
            SourceFileIndexEntry {
                source_kind: candidate.source_kind,
                source_label: candidate.source_label,
                source_path: candidate.source_path,
                folder_name: candidate.folder_name,
                stamp,
                airports,
            },
        );
    }

    Ok(refreshed)
}

fn store_airport_flatten_index(
    xplane_root: &Path,
    built: &AirportFlattenIndex,
) -> Result<(), String> {
    let key = airport_flatten_cache_key(xplane_root);

    if let Ok(mut cache) = AIRPORT_FLATTEN_INDEX_CACHE.write() {
        cache.insert(key, built.clone());
    }

    persist_airport_flatten_source_files(xplane_root, &built.source_files)
        .map_err(|error| format!("Failed to persist airport flatten index: {}", error))?;

    Ok(())
}

async fn rebuild_airport_flatten_index(
    db: DatabaseConnection,
    xplane_root: &Path,
) -> Result<AirportFlattenIndex, String> {
    let key = airport_flatten_cache_key(xplane_root);
    let previous_source_files = AIRPORT_FLATTEN_INDEX_CACHE
        .read()
        .ok()
        .and_then(|cache| cache.get(&key).cloned())
        .map(|cached| cached.source_files)
        .or_else(|| {
            load_persisted_airport_flatten_source_files(xplane_root)
                .ok()
                .flatten()
        })
        .unwrap_or_default();

    let refreshed_source_files =
        refresh_airport_flatten_source_files(db, xplane_root, previous_source_files).await?;
    let built = derive_airport_flatten_index(refreshed_source_files);

    if let Err(error) = store_airport_flatten_index(xplane_root, &built) {
        logger::log_info(&error, Some("airport_flatten"));
    }

    Ok(built)
}

async fn get_or_build_airport_flatten_index(
    db: DatabaseConnection,
    xplane_root: &Path,
) -> Result<AirportFlattenIndex, String> {
    if let Some(index) = cached_airport_flatten_index(xplane_root) {
        return Ok(index);
    }
    let _guard = AIRPORT_FLATTEN_INDEX_BUILD_LOCK.lock().await;
    get_or_build_airport_flatten_index_locked(db, xplane_root).await
}

fn cached_airport_flatten_index(xplane_root: &Path) -> Option<AirportFlattenIndex> {
    AIRPORT_FLATTEN_INDEX_CACHE
        .read()
        .ok()?
        .get(&airport_flatten_cache_key(xplane_root))
        .cloned()
}

async fn get_or_build_airport_flatten_index_locked(
    db: DatabaseConnection,
    xplane_root: &Path,
) -> Result<AirportFlattenIndex, String> {
    if let Some(index) = cached_airport_flatten_index(xplane_root) {
        return Ok(index);
    }
    rebuild_airport_flatten_index(db, xplane_root).await
}

async fn get_airport_flatten_index_for_request(
    db: DatabaseConnection,
    xplane_root: &Path,
    force_refresh: bool,
) -> Result<AirportFlattenIndex, String> {
    if !force_refresh {
        return get_or_build_airport_flatten_index(db, xplane_root).await;
    }

    let _build_guard = AIRPORT_FLATTEN_INDEX_BUILD_LOCK.lock().await;
    rebuild_airport_flatten_index(db, xplane_root).await
}

fn find_flatten_source_ref_in_index(
    index: &AirportFlattenIndex,
    normalized_icao: &str,
    request: &SetAirportFlattenRequest,
) -> Option<FlattenSourceRef> {
    let refs = index.sources_by_icao.get(normalized_icao);

    if let Some(source_path) = request.source_path.as_deref() {
        if let Some(found) = refs.and_then(|rows| {
            rows.iter()
                .find(|source| source.source_path == source_path)
                .cloned()
        }) {
            return Some(found);
        }
    }

    match request.source_kind {
        AirportFlattenSourceKind::Default => refs.and_then(|rows| {
            rows.iter()
                .find(|source| source.source_kind == AirportFlattenSourceKind::Default)
                .cloned()
        }),
        AirportFlattenSourceKind::Custom => {
            let folder_name = request.folder_name.as_deref()?;

            refs.and_then(|rows| {
                rows.iter()
                    .find(|source| {
                        source.source_kind == AirportFlattenSourceKind::Custom
                            && source.folder_name.as_deref() == Some(folder_name)
                    })
                    .cloned()
            })
        }
    }
}

fn missing_flatten_source_message(
    normalized_icao: &str,
    request: &SetAirportFlattenRequest,
) -> String {
    match request.source_kind {
        AirportFlattenSourceKind::Default => format!(
            "Airport flatten source was not found for {}. Refresh the scenery index and try again.",
            normalized_icao
        ),
        AirportFlattenSourceKind::Custom => match request.folder_name.as_deref() {
            Some(folder_name) => format!(
                "Airport flatten source is no longer available for {} in {}. Refresh the scenery index and try again.",
                normalized_icao, folder_name
            ),
            None => format!(
                "Airport flatten source is no longer available for {}. Refresh the scenery index and try again.",
                normalized_icao
            ),
        },
    }
}

fn store_updated_sources(xplane_root: &Path, sources: HashMap<String, SourceFileIndexEntry>) {
    let updated_index = derive_airport_flatten_index(sources);
    if let Err(error) = store_airport_flatten_index(xplane_root, &updated_index) {
        logger::log_info(&error, Some("airport_flatten"));
    }
}

async fn apply_to_source(
    source: &mut SourceFileIndexEntry,
    desired: HashMap<String, bool>,
) -> Result<HashSet<String>, String> {
    let path = PathBuf::from(&source.source_path);
    let update = tokio::task::spawn_blocking(move || apt::apply(&path, &desired))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("Failed to update {}: {}", source.source_path, error))?;
    source.airports = update.airports;
    source.stamp = update.stamp;
    if let Ok(mut cache) = PARSED_APT_CACHE.write() {
        cache.remove(&source.source_path);
    }
    Ok(update.changed)
}

#[tauri::command]
pub async fn airport_flatten_search_airports(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    query: String,
    limit: Option<usize>,
    force_refresh: Option<bool>,
) -> Result<Vec<AirportFlattenSearchResult>, String> {
    let xplane_root = PathBuf::from(&xplane_path);
    crate::validate_xplane_root_path(&xplane_root)?;

    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let normalized_query_upper = trimmed.to_uppercase();
    let limit = limit.unwrap_or(20).clamp(1, 100);

    let index = get_airport_flatten_index_for_request(
        db.get_for_root(&xplane_path)
            .await
            .map_err(|e| e.to_string())?,
        &xplane_root,
        force_refresh.unwrap_or(false),
    )
    .await?;
    let query_lower = trimmed.to_lowercase();
    let mut results: Vec<AirportFlattenSearchResult> = index
        .search_rows
        .iter()
        .filter(|row| {
            row.icao.contains(&normalized_query_upper)
                || row.airport_name.to_lowercase().contains(&query_lower)
        })
        .cloned()
        .collect();
    results.sort_by(|left, right| {
        search_score(left, &normalized_query_upper)
            .cmp(&search_score(right, &normalized_query_upper))
            .then_with(|| left.icao.cmp(&right.icao))
    });
    results.truncate(limit);

    Ok(results)
}

#[tauri::command]
pub async fn airport_flatten_get_targets(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    icao: String,
    force_refresh: Option<bool>,
) -> Result<Vec<AirportFlattenTarget>, String> {
    let xplane_root = PathBuf::from(&xplane_path);
    crate::validate_xplane_root_path(&xplane_root)?;

    let normalized_icao = icao.trim().to_uppercase();
    if normalized_icao.is_empty() {
        return Err("ICAO is required".to_string());
    }

    let force_refresh = force_refresh.unwrap_or(false);
    let conn = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;
    let mut index =
        get_airport_flatten_index_for_request(conn.clone(), &xplane_root, force_refresh).await?;

    if !index.sources_by_icao.contains_key(&normalized_icao) && !force_refresh {
        index = get_airport_flatten_index_for_request(conn, &xplane_root, true).await?;
    }

    let Some(source_refs) = index.sources_by_icao.get(&normalized_icao) else {
        return Ok(Vec::new());
    };

    let mut targets = Vec::with_capacity(source_refs.len());
    for source_ref in source_refs {
        targets.push(build_target_from_source_ref(source_ref, &normalized_icao)?);
    }

    Ok(targets)
}

#[tauri::command]
pub async fn scenery_get_flatten_target(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    folder_name: String,
) -> Result<Option<AirportFlattenTarget>, String> {
    let xplane_root = PathBuf::from(&xplane_path);
    crate::validate_xplane_root_path(&xplane_root)?;

    let conn = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;
    let index = get_or_build_airport_flatten_index(conn, &xplane_root).await?;
    let Some(source_ref) = index.single_custom_sources_by_folder.get(&folder_name) else {
        return Ok(None);
    };

    Ok(Some(build_target_from_source_ref(
        source_ref,
        &source_ref.icao,
    )?))
}

#[tauri::command]
pub async fn airport_flatten_set_state(
    db: State<'_, DatabaseState>,
    request: SetAirportFlattenRequest,
) -> Result<AirportFlattenTarget, String> {
    let xplane_root = PathBuf::from(&request.xplane_path);
    crate::validate_xplane_root_path(&xplane_root)?;

    let operation = if request.enabled { "enable" } else { "disable" };
    let icao_for_log = request.icao.trim().to_uppercase();
    let conn = db
        .get_for_root(&request.xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let result = apply_flatten_state_inner(&conn, &xplane_root, request).await;

    match &result {
        Ok(target) => {
            activity::log_activity(
                &conn,
                operation,
                "airport_flatten",
                &target.icao,
                Some(format!(
                    "sourceKind={:?}; sourceLabel={}; enabled={}",
                    target.source_kind, target.source_label, target.flattened
                )),
                true,
            )
            .await;
        }
        Err(error) => {
            activity::log_activity(
                &conn,
                operation,
                "airport_flatten",
                &icao_for_log,
                Some(error.clone()),
                false,
            )
            .await;
        }
    }

    result
}

async fn apply_flatten_state_inner(
    db: &DatabaseConnection,
    xplane_root: &Path,
    request: SetAirportFlattenRequest,
) -> Result<AirportFlattenTarget, String> {
    let normalized_icao = request.icao.trim().to_uppercase();
    if normalized_icao.is_empty() {
        return Err("ICAO is required".to_string());
    }

    let _guard = AIRPORT_FLATTEN_INDEX_BUILD_LOCK.lock().await;
    let mut index = get_or_build_airport_flatten_index_locked(db.clone(), xplane_root).await?;
    let mut source_ref = find_flatten_source_ref_in_index(&index, &normalized_icao, &request);
    if !source_ref
        .as_ref()
        .is_some_and(|source| Path::new(&source.source_path).is_file())
    {
        index = rebuild_airport_flatten_index(db.clone(), xplane_root).await?;
        source_ref = find_flatten_source_ref_in_index(&index, &normalized_icao, &request);
    }
    let source_ref =
        source_ref.ok_or_else(|| missing_flatten_source_message(&normalized_icao, &request))?;
    let source = index
        .source_files
        .get_mut(&source_ref.source_path)
        .ok_or_else(|| missing_flatten_source_message(&normalized_icao, &request))?;
    let desired = HashMap::from([(source_ref.icao.clone(), request.enabled)]);
    apply_to_source(source, desired).await?;
    let airport = source.airport(&source_ref.icao);
    let target = airport.map(|airport| AirportFlattenTarget {
        icao: airport.icao.clone(),
        airport_name: airport.airport_name.clone(),
        source_kind: source.source_kind.clone(),
        source_label: source.source_label.clone(),
        source_path: source.source_path.clone(),
        folder_name: source.folder_name.clone(),
        flattened: request.enabled,
    });
    store_updated_sources(xplane_root, index.source_files);
    let target =
        target.ok_or_else(|| missing_flatten_source_message(&normalized_icao, &request))?;

    if let Err(error) = upsert_override(db, xplane_root, &target).await {
        logger::log_info(
            &format!("Failed to persist airport flatten override: {}", error),
            Some("airport_flatten"),
        );
    }

    Ok(target)
}

fn source_kind_to_db_str(kind: &AirportFlattenSourceKind) -> &'static str {
    match kind {
        AirportFlattenSourceKind::Default => "default",
        AirportFlattenSourceKind::Custom => "custom",
    }
}

fn source_kind_from_db_str(value: &str) -> AirportFlattenSourceKind {
    if value.eq_ignore_ascii_case("default") {
        AirportFlattenSourceKind::Default
    } else {
        AirportFlattenSourceKind::Custom
    }
}

async fn upsert_override(
    db: &DatabaseConnection,
    xplane_root: &Path,
    target: &AirportFlattenTarget,
) -> Result<(), sea_orm::DbErr> {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0);

    let active = override_entity::ActiveModel {
        xplane_path: Set(normalize_xplane_root_key(xplane_root)),
        icao: Set(target.icao.clone()),
        source_path: Set(target.source_path.clone()),
        source_kind: Set(source_kind_to_db_str(&target.source_kind).to_string()),
        source_label: Set(target.source_label.clone()),
        folder_name: Set(target.folder_name.clone()),
        airport_name: Set(target.airport_name.clone()),
        desired_flattened: Set(target.flattened),
        updated_at: Set(now_ms),
        ..Default::default()
    };

    override_entity::Entity::insert(active)
        .on_conflict(
            OnConflict::columns([
                override_entity::Column::XplanePath,
                override_entity::Column::SourcePath,
                override_entity::Column::Icao,
            ])
            .update_columns([
                override_entity::Column::SourceKind,
                override_entity::Column::SourceLabel,
                override_entity::Column::FolderName,
                override_entity::Column::AirportName,
                override_entity::Column::DesiredFlattened,
                override_entity::Column::UpdatedAt,
            ])
            .to_owned(),
        )
        .exec(db)
        .await?;

    Ok(())
}

fn classify_override_status(current: Option<bool>, desired: bool) -> AirportFlattenOverrideStatus {
    match current {
        None => AirportFlattenOverrideStatus::SourceMissing,
        Some(value) if value == desired => AirportFlattenOverrideStatus::InSync,
        Some(_) => AirportFlattenOverrideStatus::Drifted,
    }
}

fn status_priority(status: AirportFlattenOverrideStatus) -> u8 {
    match status {
        AirportFlattenOverrideStatus::Drifted => 0,
        AirportFlattenOverrideStatus::SourceMissing => 1,
        AirportFlattenOverrideStatus::InSync => 2,
    }
}

fn current_flattened_for(
    index: &AirportFlattenIndex,
    source_path: &str,
    icao: &str,
    desired: bool,
) -> Option<bool> {
    index
        .source_files
        .get(source_path)
        .and_then(|source_file| source_file.airport(icao))
        .map(|airport| airport.current_state_for(desired))
}

#[tauri::command]
pub async fn airport_flatten_list_overrides(
    db: State<'_, DatabaseState>,
    xplane_path: String,
) -> Result<Vec<AirportFlattenOverride>, String> {
    let xplane_root = PathBuf::from(&xplane_path);
    crate::validate_xplane_root_path(&xplane_root)?;

    let conn = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;
    let xplane_key = normalize_xplane_root_key(&xplane_root);

    let rows = override_entity::Entity::find()
        .filter(override_entity::Column::XplanePath.eq(xplane_key))
        .all(&conn)
        .await
        .map_err(|error| format!("Failed to load airport flatten overrides: {}", error))?;

    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let mut index = get_or_build_airport_flatten_index(conn.clone(), &xplane_root).await?;
    let paths: HashSet<_> = rows.iter().map(|row| row.source_path.as_str()).collect();
    if paths.iter().any(|path| {
        read_optional_file_stamp(Path::new(path)).as_ref()
            != index.source_files.get(*path).map(|source| &source.stamp)
    }) {
        index = get_airport_flatten_index_for_request(conn, &xplane_root, true).await?;
    }

    let mut results: Vec<AirportFlattenOverride> = rows
        .into_iter()
        .map(|row| {
            let current_flattened =
                current_flattened_for(&index, &row.source_path, &row.icao, row.desired_flattened);
            let status = classify_override_status(current_flattened, row.desired_flattened);
            let source_kind = source_kind_from_db_str(&row.source_kind);
            AirportFlattenOverride {
                icao: row.icao,
                airport_name: row.airport_name,
                source_kind,
                source_label: row.source_label,
                source_path: row.source_path,
                folder_name: row.folder_name,
                desired_flattened: row.desired_flattened,
                current_flattened,
                status,
                updated_at: row.updated_at,
            }
        })
        .collect();

    results.sort_by(|left, right| {
        status_priority(left.status)
            .cmp(&status_priority(right.status))
            .then_with(|| left.icao.cmp(&right.icao))
    });

    Ok(results)
}

#[tauri::command]
pub async fn airport_flatten_clear_override(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    icao: String,
    source_path: String,
) -> Result<(), String> {
    let xplane_root = PathBuf::from(&xplane_path);
    crate::validate_xplane_root_path(&xplane_root)?;

    let normalized_icao = icao.trim().to_uppercase();
    if normalized_icao.is_empty() {
        return Err("ICAO is required".to_string());
    }

    let conn = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;
    let xplane_key = normalize_xplane_root_key(&xplane_root);

    override_entity::Entity::delete_many()
        .filter(override_entity::Column::XplanePath.eq(xplane_key))
        .filter(override_entity::Column::Icao.eq(normalized_icao))
        .filter(override_entity::Column::SourcePath.eq(source_path))
        .exec(&conn)
        .await
        .map_err(|error| format!("Failed to delete airport flatten override: {}", error))?;

    Ok(())
}

#[tauri::command]
pub async fn airport_flatten_apply_all_drifted(
    db: State<'_, DatabaseState>,
    xplane_path: String,
) -> Result<AirportFlattenApplyAllResult, String> {
    let xplane_root = PathBuf::from(&xplane_path);
    crate::validate_xplane_root_path(&xplane_root)?;

    let conn = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;
    apply_all_drifted(&conn, &xplane_root).await
}

async fn apply_all_drifted(
    conn: &DatabaseConnection,
    xplane_root: &Path,
) -> Result<AirportFlattenApplyAllResult, String> {
    let _guard = AIRPORT_FLATTEN_INDEX_BUILD_LOCK.lock().await;
    let rows = override_entity::Entity::find()
        .filter(override_entity::Column::XplanePath.eq(normalize_xplane_root_key(xplane_root)))
        .all(conn)
        .await
        .map_err(|error| format!("Failed to load airport flatten overrides: {}", error))?;
    let mut result = AirportFlattenApplyAllResult {
        applied: 0,
        skipped: 0,
        failed: Vec::new(),
    };
    if rows.is_empty() {
        return Ok(result);
    }
    let mut index = get_or_build_airport_flatten_index_locked(conn.clone(), xplane_root).await?;
    let mut by_source: HashMap<String, Vec<override_entity::Model>> = HashMap::new();
    for row in rows {
        by_source
            .entry(row.source_path.clone())
            .or_default()
            .push(row);
    }

    for (path, rows) in by_source {
        let Some(source) = index.source_files.get_mut(&path) else {
            result.skipped += rows.len();
            continue;
        };
        if !Path::new(&path).is_file() {
            result.skipped += rows.len();
            index.source_files.remove(&path);
            continue;
        }
        let desired = rows
            .iter()
            .map(|row| (row.icao.clone(), row.desired_flattened))
            .collect();
        let changed = apply_to_source(source, desired).await;
        // A failed replacement leaves the original intact. If we can still read it,
        // report failures only for overrides that actually needed that write.
        let mut state_known = changed.is_ok();
        if !state_known {
            let apt = PathBuf::from(&path);
            if let Ok(Ok((stamp, airports))) = tokio::task::spawn_blocking(move || {
                Ok::<_, io::Error>((read_file_stamp(&apt)?, apt::read_airports(&apt)?))
            })
            .await
            {
                source.stamp = stamp;
                source.airports = airports;
                state_known = true;
            }
        }
        for row in rows {
            if state_known {
                match source.airport(&row.icao) {
                    None => {
                        result.skipped += 1;
                        continue;
                    }
                    Some(airport)
                        if changed.is_err()
                            && airport.current_state_for(row.desired_flattened)
                                == row.desired_flattened =>
                    {
                        continue
                    }
                    _ => {}
                }
            }
            let operation = if row.desired_flattened {
                "enable"
            } else {
                "disable"
            };
            let details = match &changed {
                Ok(ids) if ids.contains(&row.icao) => {
                    result.applied += 1;
                    format!(
                        "applyAll; sourceLabel={}; enabled={}",
                        source.source_label, row.desired_flattened
                    )
                }
                Ok(_) => continue,
                Err(error) => {
                    result.failed.push(AirportFlattenApplyFailure {
                        icao: row.icao.clone(),
                        source_path: path.clone(),
                        error: error.clone(),
                    });
                    format!("applyAll: {error}")
                }
            };
            activity::log_activity(
                conn,
                operation,
                "airport_flatten",
                &row.icao,
                Some(details),
                changed.is_ok(),
            )
            .await;
        }
    }
    store_updated_sources(xplane_root, index.source_files);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_APT: &str = "I\n1100 Generated by test\n1 0 0 0 KSEA Seattle Intl\n1302 datum_lat 47.449\n1302 datum_lon -122.309\n100 45 1 0 0 0 0 0 16L 47.45 -122.31 34R 47.44 -122.30\n1 0 0 0 KPDX Portland Intl\n1302 datum_lat 45.589\n100 45 1 0 0 0 0 0 10L 45.58 -122.59 28R 45.60 -122.58\n";

    #[tokio::test]
    async fn batch_reapplies_drifted_airports_after_source_replacement() {
        let root = tempfile::tempdir().unwrap();
        let apt = global_airports_apt_path(root.path());
        fs::create_dir_all(apt.parent().unwrap()).unwrap();
        fs::write(&apt, SAMPLE_APT).unwrap();
        let db = crate::database::open_memory_connection_async()
            .await
            .unwrap();
        crate::database::apply_migrations_async(&db).await.unwrap();
        get_or_build_airport_flatten_index(db.clone(), root.path())
            .await
            .unwrap();
        for (icao, flattened) in [
            ("EHAM", true),
            ("EKHA", false),
            ("KSEA", false),
            ("GONE", true),
        ] {
            let target = AirportFlattenTarget {
                icao: icao.into(),
                airport_name: icao.into(),
                source_kind: AirportFlattenSourceKind::Default,
                source_label: "Global Airports".into(),
                source_path: canonical_source_path(&apt),
                folder_name: None,
                flattened,
            };
            upsert_override(&db, root.path(), &target).await.unwrap();
        }
        // The replaced file contains reordered blocks, local line endings, and a repeated ID.
        let prefix = b"I\r\n1200 Header\r\n17      0 0 0 EKHA [H] Halfdan A Helideck\r\n1302 icao_code EKHA\r\n";
        let middle = b"\xff\r\n1    -11 0 0 EHAM Schiphol\r\n1302 city Amsterdam\r\n";
        let suffix = b"17 0 0 0 EKHA Second Site\r\n1 0 0 0 KSEA Seattle Intl\r\n99\r\n";
        let original = [prefix.as_slice(), b"1302 flatten 1\r\n", middle, suffix].concat();
        fs::write(&apt, &original).unwrap();
        let backup = apt.with_file_name("apt.dat.xfast.bak");
        fs::create_dir(&backup).unwrap();
        let blocked = apply_all_drifted(&db, root.path()).await.unwrap();
        assert_eq!((blocked.applied, blocked.skipped), (0, 1));
        let failed: HashSet<_> = blocked
            .failed
            .iter()
            .map(|failure| failure.icao.as_str())
            .collect();
        assert_eq!(failed, HashSet::from(["EHAM", "EKHA"]));
        assert_eq!(fs::read(&apt).unwrap(), original);
        assert_eq!(fs::read_dir(apt.parent().unwrap()).unwrap().count(), 2);
        fs::remove_dir(&backup).unwrap();
        let outcome = apply_all_drifted(&db, root.path()).await.unwrap();
        assert_eq!(
            (outcome.applied, outcome.skipped, outcome.failed.len()),
            (2, 1, 0)
        );
        let expected = [prefix.as_slice(), middle, b"1302 flatten 1\r\n", suffix].concat();
        assert_eq!(fs::read(&apt).unwrap(), expected);
        assert_eq!(fs::read(&backup).unwrap(), original);
        let second = apply_all_drifted(&db, root.path()).await.unwrap();
        assert_eq!(
            (second.applied, second.skipped, second.failed.len()),
            (0, 1, 0)
        );
        assert_eq!(fs::read(&apt).unwrap(), expected);
    }

    #[tokio::test]
    async fn single_edit_uses_current_airport_after_scenery_update() {
        let root = tempfile::tempdir().unwrap();
        let apt = global_airports_apt_path(root.path());
        fs::create_dir_all(apt.parent().unwrap()).unwrap();
        fs::write(&apt, SAMPLE_APT).unwrap();
        let db = crate::database::open_memory_connection_async()
            .await
            .unwrap();
        crate::database::apply_migrations_async(&db).await.unwrap();
        get_or_build_airport_flatten_index(db.clone(), root.path())
            .await
            .unwrap();
        let changed = SAMPLE_APT.replace("KSEA Seattle Intl", &format!("KSEA {}", "x".repeat(300)));
        fs::write(&apt, &changed).unwrap();
        let request = SetAirportFlattenRequest {
            xplane_path: root.path().display().to_string(),
            icao: "KPDX".into(),
            source_kind: AirportFlattenSourceKind::Default,
            source_path: Some(canonical_source_path(&apt)),
            folder_name: None,
            enabled: true,
        };
        let target = apply_flatten_state_inner(&db, root.path(), request)
            .await
            .unwrap();
        assert_eq!(target.airport_name, "Portland Intl");
        assert_eq!(
            fs::read_to_string(&apt).unwrap(),
            changed.replace("45.589\n", "45.589\n1302 flatten 1\n")
        );
        assert_eq!(
            fs::read_to_string(apt.with_file_name("apt.dat.xfast.bak")).unwrap(),
            changed
        );
    }

    #[cfg(unix)]
    #[test]
    fn clear_readonly_adds_only_owner_write_permission() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("apt.dat");
        fs::write(&file, SAMPLE_APT).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();

        clear_readonly_attribute(&file).unwrap();

        assert_eq!(
            fs::metadata(file).unwrap().permissions().mode() & 0o777,
            0o644
        );
    }

    #[test]
    fn summarize_apt_text_detects_flatten_metadata() {
        let text = "I\n1100 Generated by test\n1 0 0 0 KSEA Seattle Intl\n1302 flatten 1\n100 45 1 0 0 0 0 0 16L 47.45 -122.31 34R 47.44 -122.30\n";
        let dir = tempfile::tempdir().unwrap();
        let apt = dir.path().join("apt.dat");
        fs::write(&apt, text).unwrap();
        let airports = apt::read_airports(&apt).unwrap();

        assert_eq!(airports.len(), 1);
        assert_eq!(airports[0].icao, "KSEA");
        assert!(airports[0].flattened);
    }

    #[test]
    fn scenery_target_uses_apt_header_id_instead_of_icao_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let apt_dir = dir.path().join("Earth nav data");
        fs::create_dir_all(&apt_dir).unwrap();
        let apt_path = apt_dir.join("apt.dat");
        let original = "I\n1200 Generated by test\n1 0 0 0 XZHYC Yichang\n1302 icao_code ZHYC\n";
        fs::write(&apt_path, original).unwrap();
        let target = summarize_single_scenery_target(dir.path(), "Yichang")
            .unwrap()
            .unwrap();
        assert_eq!(target.icao, "XZHYC");
        apt::apply(&apt_path, &HashMap::from([(target.icao, true)])).unwrap();
        let updated = fs::read_to_string(&apt_path).unwrap();
        assert!(updated.contains("1302 icao_code ZHYC"));
        assert!(updated.contains("1302 flatten 1"));
    }

    #[test]
    fn enabling_flatten_updates_only_target_airport() {
        let dir = tempfile::tempdir().unwrap();
        let apt_path = dir.path().join("apt.dat");
        fs::write(&apt_path, SAMPLE_APT).unwrap();
        let result = apt::apply(&apt_path, &HashMap::from([("KSEA".into(), true)])).unwrap();
        let airport_name = &result
            .airports
            .iter()
            .find(|record| record.icao == "KSEA")
            .unwrap()
            .airport_name;
        let updated = fs::read_to_string(apt_path).unwrap();

        assert_eq!(airport_name, "Seattle Intl");
        assert!(updated.contains("1 0 0 0 KSEA Seattle Intl\n1302 datum_lat 47.449\n1302 datum_lon -122.309\n1302 flatten 1\n100 45 1 0 0 0 0 0 16L 47.45 -122.31 34R 47.44 -122.30"));
        assert!(!updated.contains("KPDX Portland Intl\n1302 flatten 1"));
    }

    #[test]
    fn disabling_flatten_preserves_other_metadata() {
        let text = "I\n1100 Generated by test\n1 0 0 0 KSEA Seattle Intl\n1302 datum_lat 47.449\n1302 flatten 1\n1302 datum_lon -122.309\n100 45 1 0 0 0 0 0 16L 47.45 -122.31 34R 47.44 -122.30\n";
        let dir = tempfile::tempdir().unwrap();
        let apt_path = dir.path().join("apt.dat");
        fs::write(&apt_path, text).unwrap();
        apt::apply(&apt_path, &HashMap::from([("KSEA".into(), false)])).unwrap();
        let updated = fs::read_to_string(apt_path).unwrap();

        assert!(updated.contains("1302 datum_lat 47.449"));
        assert!(updated.contains("1302 datum_lon -122.309"));
        assert!(!updated.contains("1302 flatten 1"));
    }

    #[test]
    fn summarize_single_scenery_target_requires_single_airport() {
        let dir = tempfile::tempdir().unwrap();
        let apt_dir = dir.path().join("Earth nav data");
        fs::create_dir_all(&apt_dir).unwrap();
        fs::write(apt_dir.join("apt.dat"), SAMPLE_APT).unwrap();

        let result = summarize_single_scenery_target(dir.path(), "Demo Airport").unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn find_flatten_source_ref_falls_back_to_folder_name_when_source_path_is_stale() {
        let source_ref = FlattenSourceRef {
            icao: "KSEA".to_string(),
            source_kind: AirportFlattenSourceKind::Custom,
            source_label: "Demo Airport".to_string(),
            source_path: "E:/Scenery/Demo Airport/Earth nav data/apt.dat".to_string(),
            folder_name: Some("Demo Airport".to_string()),
            airport_name: "Seattle Intl".to_string(),
            flattened: false,
        };

        let index = AirportFlattenIndex {
            source_files: HashMap::new(),
            search_rows: Vec::new(),
            sources_by_icao: HashMap::from([("KSEA".to_string(), vec![source_ref.clone()])]),
            single_custom_sources_by_folder: HashMap::from([(
                "Demo Airport".to_string(),
                source_ref.clone(),
            )]),
        };

        let request = SetAirportFlattenRequest {
            xplane_path: "E:/X-Plane".to_string(),
            icao: "KSEA".to_string(),
            source_kind: AirportFlattenSourceKind::Custom,
            folder_name: Some("Demo Airport".to_string()),
            source_path: Some("E:/OldPath/Earth nav data/apt.dat".to_string()),
            enabled: true,
        };

        let resolved = find_flatten_source_ref_in_index(&index, "KSEA", &request).unwrap();
        assert_eq!(resolved.source_path, source_ref.source_path);
        assert_eq!(resolved.folder_name, source_ref.folder_name);
    }

    #[test]
    fn missing_flatten_source_message_mentions_folder_name_for_custom_sources() {
        let request = SetAirportFlattenRequest {
            xplane_path: "E:/X-Plane".to_string(),
            icao: "KSEA".to_string(),
            source_kind: AirportFlattenSourceKind::Custom,
            folder_name: Some("Demo Airport".to_string()),
            source_path: None,
            enabled: true,
        };

        let message = missing_flatten_source_message("KSEA", &request);
        assert!(message.contains("Demo Airport"));
        assert!(message.contains("Refresh the scenery index"));
    }
}
