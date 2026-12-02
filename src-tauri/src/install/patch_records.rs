//! Per-aircraft patch inventories and recovery journals.
use super::{
    copy_next_to, current_checksum, file_checksum, matching, replace_if_unchanged,
    resolve_aircraft_dir_by_name, resolve_target, safe_relative_subpath, transact_patch_files,
    validate_destination, validate_destination_inner, Snapshot,
};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub(super) use crate::patch_activity::RECORDS_DIR;
const RECORD: &str = "installed.json";
const PENDING: &str = ".xfast-install-";
const RESTORING: &str = ".xfast-restore-";
const OWNER: &str = "xfast-journal.json";
const APPLYING: &str = "applying";
const ALLOW_UPDATES: &str = "allow-skunk-updates";

// Browsing can proceed during a download or an install. A live journal only
// becomes recoverable in the UI if its writer has actually stopped.
static WRITERS: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

fn writers() -> MutexGuard<'static, HashSet<PathBuf>> {
    WRITERS.lock().unwrap_or_else(|e| e.into_inner())
}

struct ActiveInstall(PathBuf);

impl ActiveInstall {
    pub(super) fn new(journal: &Path) -> Self {
        writers().insert(journal.to_owned());
        Self(journal.to_owned())
    }
}

#[derive(Serialize, Deserialize)]
struct JournalOwner {
    version: u32,
    directory: String,
    name: String,
    timestamp: u64,
    target_session: Option<String>,
}

pub(super) struct Journal {
    temp: tempfile::TempDir,
    _active: ActiveInstall,
}

impl Journal {
    fn new(root: &Path, prefix: &str, name: &str, target_session: Option<String>) -> Result<Self> {
        let base = root.join(RECORDS_DIR);
        validate_destination_inner(root, &base, true)?;
        fs::create_dir_all(&base)?;
        let temp = tempfile::Builder::new().prefix(prefix).tempdir_in(&base)?;
        let active = ActiveInstall::new(temp.path());
        let owner = JournalOwner {
            version: 1,
            name: name.to_owned(),
            target_session,
            directory: temp
                .path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            timestamp: SystemTime::now()
                .duration_since(UNIX_EPOCH)?
                .as_millis()
                .try_into()?,
        };
        let mut marker = tempfile::NamedTempFile::new_in(temp.path())?;
        serde_json::to_writer(marker.as_file_mut(), &owner)?;
        marker.as_file().sync_all()?;
        marker.persist(temp.path().join(OWNER))?;
        Ok(Self {
            temp,
            _active: active,
        })
    }

    pub(super) fn for_restore(root: &Path) -> Result<Self> {
        Self::new(root, RESTORING, "Patch restore", None)
    }

    pub(super) fn path(&self) -> &Path {
        self.temp.path()
    }
    pub(super) fn keep(self) -> PathBuf {
        self.temp.keep()
    }

    /// Keep the ownership marker until the potentially large snapshots are gone.
    fn remove_retired_session(self) -> Result<()> {
        if let Err(error) = fs::remove_dir_all(self.path().join("session")) {
            let path = self.keep();
            return Err(error)
                .with_context(|| format!("Recovery files remain in {}", path.display()));
        }
        Ok(self.temp.close()?)
    }
}

impl Drop for ActiveInstall {
    fn drop(&mut self) {
        writers().remove(&self.0);
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct BackupEntry {
    /// Absolute path of the backed-up copy.
    backup: String,
    /// Absolute path the file was overwritten at (restore destination).
    original: String,
    #[serde(default)]
    checksum: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct AddedFile {
    /// Aircraft-relative destination and the exact bytes installed by this patch.
    path: String,
    checksum: String,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct PatchBackupManifest {
    #[serde(default)]
    patch: String,
    #[serde(default)]
    entries: Vec<BackupEntry>,
    /// None identifies older backups without an inventory of added files.
    #[serde(default)]
    added_files: Option<Vec<AddedFile>>,
}

#[derive(Serialize, Deserialize)]
struct InstalledPatch {
    version: u32,
    name: String,
    timestamp: u64,
    sequence: u64,
    keep_originals: bool,
    files: Vec<InstalledFile>,
}

#[derive(Serialize, Deserialize)]
struct InstalledFile {
    path: String,
    checksum: String,
    // Native inventories write an explicit null for additions. A missing field is a
    // damaged inventory and must never authorize removal of an original.
    #[serde(deserialize_with = "Option::<Original>::deserialize")]
    original: Option<Original>,
}

#[derive(Serialize, Deserialize)]
struct Original {
    checksum: String,
    size: u64,
}

pub(super) struct InstallRecord<'a> {
    pub dir: &'a Path,
    pub name: &'a str,
    pub keep_originals: bool,
    pub planned_overwrites: &'a [bool],
}

impl InstallRecord<'_> {
    pub(super) fn publish(&self, journal: &Path) -> Result<()> {
        let _catalog = writers();
        fs::rename(journal.join("record"), self.dir)
            .context("Could not publish the installed patch record")
    }

    pub(super) fn create_journal(&self, root: &Path) -> Result<Journal> {
        validate_session_dir(root, self.dir)?;
        if self.dir.try_exists()? {
            bail!("This patch installation already has a record");
        }
        Journal::new(
            root,
            PENDING,
            self.name,
            Some(self.dir.file_name().unwrap().to_string_lossy().into_owned()),
        )
    }

    /// The manifest is the last part of the journal to become visible. Until it
    /// exists no aircraft files have been changed. Committing moves just "record"
    /// into the permanent catalog, so opt-out snapshots stay in the temporary journal.
    pub(super) fn prepare(
        &self,
        root: &Path,
        journal: &Path,
        writes: &[(PathBuf, PathBuf)],
        originals: &[Option<Snapshot>],
    ) -> Result<()> {
        if writes.len() != originals.len() || writes.len() != self.planned_overwrites.len() {
            bail!("The patch write plan does not match its file snapshots");
        }
        for (((_, target), original), approved) in
            writes.iter().zip(originals).zip(self.planned_overwrites)
        {
            if original.is_some() != *approved {
                bail!(
                    "Aircraft files changed since the patch preview: {}",
                    target.display()
                );
            }
        }
        let previous = catalog(root)?;
        if previous
            .iter()
            .any(|s| !s.cleanup_only && (s.interrupted || s.error.is_some()))
        {
            bail!("Resolve the interrupted or unreadable patch record in Manage patches before installing another patch");
        }
        let sequence = previous
            .iter()
            .filter_map(|s| s.sequence)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .context("Patch install sequence overflow")?;
        let files = writes
            .iter()
            .zip(originals)
            .map(|((source, target), original)| {
                let original = original
                    .as_ref()
                    .map(|snapshot| -> Result<Original> {
                        Ok(Original {
                            size: fs::metadata(&snapshot.path)?.len(),
                            checksum: snapshot.checksum.clone(),
                        })
                    })
                    .transpose()?;
                Ok(InstalledFile {
                    path: target
                        .strip_prefix(root)?
                        .to_string_lossy()
                        .replace('\\', "/"),
                    checksum: file_checksum(source)?,
                    original,
                })
            })
            .collect::<Result<_>>()?;
        let record = InstalledPatch {
            version: 2,
            name: self.name.to_string(),
            timestamp: SystemTime::now()
                .duration_since(UNIX_EPOCH)?
                .as_millis()
                .try_into()?,
            sequence,
            keep_originals: self.keep_originals,
            files,
        };
        let staging = journal.join("record");
        fs::create_dir_all(&staging)?;
        let mut file = tempfile::NamedTempFile::new_in(&staging)?;
        serde_json::to_writer(file.as_file_mut(), &record)?;
        file.as_file().sync_all()?;
        file.persist(staging.join(RECORD))?;
        fs::File::create(journal.join(APPLYING))?.sync_all()?;
        Ok(())
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchBackupFile {
    pub path: String,
    pub size_bytes: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchBackupSession {
    pub id: String,
    pub name: String,
    pub timestamp: Option<u64>,
    pub files: Vec<PatchBackupFile>,
    pub added_files: Option<Vec<String>>,
    pub error: Option<String>,
    pub preserve_enabled: bool,
    pub has_backup: bool,
    pub blocked_by: Option<String>,
    pub legacy: bool,
    pub interrupted: bool,
    pub cleanup_only: bool,
    #[serde(skip)]
    sequence: Option<u64>,
}

impl PatchBackupSession {
    fn paths(&self) -> impl Iterator<Item = &String> {
        self.files
            .iter()
            .map(|f| &f.path)
            .chain(self.added_files.iter().flatten())
    }
}

struct RestoreFile {
    info: PatchBackupFile,
    snapshot: Option<PathBuf>,
    original_checksum: Option<String>,
    installed_checksum: Option<String>,
}

struct Contents {
    files: Vec<RestoreFile>,
    added_files: Option<Vec<AddedFile>>,
    has_backup: bool,
    added_models_follow_renames: bool,
    name: String,
    timestamp: Option<u64>,
    sequence: Option<u64>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchRestoreResult {
    pub restored_count: usize,
    pub removed_count: usize,
    pub skipped_count: usize,
    pub backup_cleanup_error: Option<String>,
}

fn aircraft_root(xplane_path: &str, aircraft_folder: &str) -> Result<PathBuf> {
    if let Some(aircraft) = resolve_aircraft_dir_by_name(xplane_path, aircraft_folder) {
        return Ok(fs::canonicalize(aircraft)?);
    }
    // A removed last ACF must not strand the owner's existing records.
    let relative = safe_relative_subpath(aircraft_folder)?;
    let aircraft = Path::new(xplane_path).join("Aircraft").join(&relative);
    if relative.is_empty() || !has_aircraft_records(&aircraft) {
        bail!("Aircraft folder not found: {aircraft_folder}");
    }
    Ok(fs::canonicalize(aircraft)?)
}

pub(super) fn backup_name(id: &str) -> &str {
    id.rsplit_once('_')
        .filter(|(_, suffix)| {
            Uuid::parse_str(suffix).is_ok()
                || (suffix.len() == 8 && suffix.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .map_or(id, |(name, _)| name)
}

fn validate_session_dir(root: &Path, dir: &Path) -> Result<()> {
    let id = dir
        .file_name()
        .and_then(|s| s.to_str())
        .context("Invalid patch record")?;
    if dir.parent() != Some(root.join(RECORDS_DIR).as_path()) || safe_relative_subpath(id)? != id {
        bail!("Invalid patch record directory");
    }
    validate_destination_inner(root, dir, true)
}

fn selected_session(root: &Path, id: &str) -> Result<PathBuf> {
    if id.is_empty() || id.contains('/') || safe_relative_subpath(id)? != id {
        bail!("Invalid patch record ID");
    }
    let dir = root.join(RECORDS_DIR).join(id);
    validate_session_dir(root, &dir)?;
    if !is_record(root, &dir, id)? {
        bail!("Patch record not found: {id}");
    }
    Ok(dir)
}

fn legacy_manifest(name: &str) -> bool {
    name.starts_with("manifest_") && name.ends_with(".json")
}

fn is_record(root: &Path, dir: &Path, id: &str) -> Result<bool> {
    // A generated session ID remains discoverable even if its inventory was lost.
    if Uuid::parse_str(id).is_ok() || backup_name(id) != id {
        return Ok(true);
    }
    if id.starts_with(".tmp") {
        return Ok(false);
    }
    validate_destination_inner(root, dir, true)?;
    if id.starts_with(PENDING) || id.starts_with(RESTORING) {
        let owner = dir.join(OWNER);
        validate_destination_inner(root, &owner, true)?;
        if owner.try_exists()? {
            return Ok(true);
        }
        let manifest = dir.join("record").join(RECORD);
        validate_destination_inner(root, &manifest, true)?;
        return Ok(manifest.try_exists()?);
    }
    if dir.join(RECORD).try_exists()? {
        return Ok(true);
    }
    for entry in fs::read_dir(dir)? {
        if legacy_manifest(&entry?.file_name().to_string_lossy()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A marked workspace without a live writer can be explicitly removed from Manage
/// patches. Never infer ownership of an old user folder from its prefix alone.
fn abandoned_workspace(root: &Path, dir: &Path, id: &str) -> Result<Option<(JournalOwner, bool)>> {
    let restoring = id.starts_with(RESTORING);
    if backup_name(id) != id || !(restoring || id.starts_with(PENDING)) {
        return Ok(None);
    }
    let record = dir.join("record").join(RECORD);
    validate_destination_inner(root, &record, true)?;
    if !restoring && record.try_exists()? {
        return Ok(None);
    }
    let marker = dir.join(OWNER);
    validate_destination_inner(root, &marker, true)?;
    let owner: JournalOwner = serde_json::from_slice(&fs::read(marker)?)?;
    if owner.version != 1 || owner.directory != id {
        bail!("Invalid patch recovery journal");
    }
    let cleanup_only = if restoring {
        true
    } else {
        let session = owner
            .target_session
            .as_deref()
            .context("Invalid patch recovery journal target")?;
        let published = root.join(RECORDS_DIR).join(session);
        validate_session_dir(root, &published)?;
        let applied = dir.join(APPLYING);
        validate_destination_inner(root, &applied, true)?;
        // Publishing atomically moves the entire "record" directory out of
        // this journal. That fact survives a later restore or Forget of the
        // completed installation, independently of its final record's lifetime.
        !applied.try_exists()? || !dir.join("record").try_exists()?
    };
    Ok(Some((owner, cleanup_only)))
}

/// Used only for otherwise empty aircraft rows. Avoid reading file inventories
/// on a management scan, including folders with a damaged but recognizable record.
pub(crate) fn has_aircraft_records(root: &Path) -> bool {
    let Ok(root) = root.canonicalize() else {
        return false;
    };
    let base = root.join(RECORDS_DIR);
    if validate_destination_inner(&root, &base, true).is_err() {
        return false;
    }
    let Ok(mut entries) = fs::read_dir(base) else {
        return false;
    };
    let active = writers();
    entries.any(|entry| {
        let Ok(entry) = entry else { return false };
        let dir = entry.path();
        !active.contains(&dir)
            && entry.file_type().is_ok_and(|ty| !ty.is_file())
            && !matches!(
                is_record(&root, &dir, &entry.file_name().to_string_lossy()),
                Ok(false)
            )
    })
}

pub(crate) fn patch_asset_key(path: &str) -> String {
    let mut key = matching::path_key(path);
    if cfg!(target_os = "macos") {
        key = key.to_lowercase();
    }
    key
}

/// Only aircraft-root models can be enabled or disabled in aircraft management.
pub(crate) fn patch_path_key(path: &str) -> String {
    let key = patch_asset_key(path);
    match matching::root_model_stem(&key) {
        Some(stem) => format!("{stem}.acf"),
        None => key,
    }
}

fn preservation_enabled(root: &Path, dir: &Path) -> Result<bool> {
    let flag = dir.join(ALLOW_UPDATES);
    validate_destination_inner(root, &flag, true)?;
    match fs::metadata(flag) {
        Ok(file) if file.is_file() => Ok(false),
        Ok(_) => bail!("Invalid patch preservation setting"),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
    }
}

fn catalog(root: &Path) -> Result<Vec<PatchBackupSession>> {
    let active = writers();
    let base = root.join(RECORDS_DIR);
    validate_destination_inner(root, &base, true)?;
    let entries = match fs::read_dir(&base) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut sessions = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            continue;
        }
        let id = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow!("Invalid patch record name"))?;
        let dir = entry.path();
        if active.contains(&dir) {
            continue;
        }
        if matches!(is_record(root, &dir, &id), Ok(false)) {
            continue;
        }
        let interrupted = id.starts_with(PENDING) && backup_name(&id) == id;
        let mut info = PatchBackupSession {
            name: backup_name(&id).into(),
            id,
            timestamp: None,
            files: Vec::new(),
            added_files: None,
            error: None,
            preserve_enabled: true,
            has_backup: false,
            sequence: None,
            blocked_by: None,
            legacy: false,
            interrupted,
            cleanup_only: false,
        };
        let loaded = (|| -> Result<()> {
            if let Some((owner, safe)) = abandoned_workspace(root, &dir, &info.id)? {
                info.interrupted = true;
                info.name = owner.name;
                info.timestamp = Some(owner.timestamp);
                info.cleanup_only = safe;
                info.preserve_enabled = !safe;
                bail!("An interrupted operation left temporary recovery files in {}. Forget this entry only when you no longer need those files.", dir.display());
            }
            let contents = read_contents(root, &dir, interrupted, false)?;
            info.files = contents.files.into_iter().map(|file| file.info).collect();
            info.added_files = contents
                .added_files
                .map(|files| files.into_iter().map(|file| file.path).collect());
            info.legacy = contents.sequence.is_none();
            info.timestamp = contents.timestamp;
            info.sequence = contents.sequence;
            info.name = contents.name;
            info.has_backup = contents.has_backup;
            info.preserve_enabled = interrupted || preservation_enabled(root, &dir)?;
            Ok(())
        })();
        if let Err(error) = loaded {
            info.error = Some(format!("{error:#}"));
        }
        sessions.push(info);
    }
    sessions.sort_by(|a, b| {
        b.error
            .is_some()
            .cmp(&a.error.is_some())
            .then_with(|| b.sequence.cmp(&a.sequence))
            .then_with(|| b.timestamp.cmp(&a.timestamp))
            .then_with(|| a.id.cmp(&b.id))
    });
    // A bad inventory cannot establish that its files are disjoint. It remains
    // individually removable without using any paths from the damaged manifest.
    let unreadable = sessions
        .iter()
        .find(|s| s.error.is_some() && !s.cleanup_only)
        .map(|s| s.name.clone());
    let mut newer = HashMap::new();
    for session in &mut sessions {
        session.blocked_by = unreadable.clone().or_else(|| {
            session
                .paths()
                .find_map(|p| newer.get(&patch_path_key(p)).cloned())
        });
        for file in session.paths() {
            newer
                .entry(patch_path_key(file))
                .or_insert_with(|| session.name.clone());
        }
    }
    Ok(sessions)
}

pub fn list_aircraft_backups(
    xplane_path: &str,
    aircraft_folder: &str,
) -> Result<Vec<PatchBackupSession>> {
    let root = aircraft_root(xplane_path, aircraft_folder)?;
    catalog(&root)
}

pub(crate) fn protected_patch_paths(root: &Path) -> Result<HashSet<String>> {
    let mut paths = HashSet::new();
    for session in catalog(root)? {
        if session.cleanup_only {
            continue;
        }
        if let Some(error) = session.error {
            bail!(
                "Cannot protect aircraft patch '{}': {error}. Review it in Manage patches.",
                session.name
            );
        }
        if session.preserve_enabled {
            paths.extend(session.paths().map(|path| patch_path_key(path)));
        }
    }
    Ok(paths)
}

pub fn set_patch_preservation(
    xplane_path: &str,
    aircraft_folder: &str,
    session_id: &str,
    enabled: bool,
) -> Result<()> {
    let root = aircraft_root(xplane_path, aircraft_folder)?;
    let _operation = crate::patch_activity::begin(&root)?;
    let dir = selected_session(&root, session_id)?;
    let pending = session_id.starts_with(PENDING) && backup_name(session_id) == session_id;
    if pending {
        bail!("Restore or forget this interrupted patch installation first");
    }
    read_contents(&root, &dir, false, false)?;
    if preservation_enabled(&root, &dir)? != enabled {
        let flag = dir.join(ALLOW_UPDATES);
        if enabled {
            fs::remove_file(flag)?;
        } else {
            tempfile::NamedTempFile::new_in(&dir)?.persist_noclobber(flag)?;
        }
    }
    Ok(())
}

fn valid_sha(checksum: &str) -> bool {
    checksum.len() == 64 && checksum.bytes().all(|c| c.is_ascii_hexdigit())
}

fn validate_record_path(path: &str) -> Result<()> {
    if path.is_empty() || safe_relative_subpath(path)? != path {
        bail!("Invalid file in the patch inventory: {path}");
    }
    Ok(())
}

fn check_relative(path: &str, seen: &mut HashSet<String>, key: fn(&str) -> String) -> Result<()> {
    validate_record_path(path)?;
    if !seen.insert(key(path)) {
        bail!("Invalid or duplicate file in the patch inventory: {path}");
    }
    Ok(())
}

fn checked_snapshot(root: &Path, source: &Path, expected: Option<&str>) -> Result<String> {
    validate_destination_inner(root, source, true)?;
    if !source.is_file() {
        bail!("Missing patch snapshot: {}", source.display());
    }
    let actual = file_checksum(source)?;
    if expected.is_some_and(|checksum| !checksum.eq_ignore_ascii_case(&actual)) {
        bail!(
            "Patch backup file failed integrity checking: {}",
            source.display()
        );
    }
    Ok(actual)
}

fn read_contents(root: &Path, dir: &Path, interrupted: bool, verify: bool) -> Result<Contents> {
    validate_session_dir(root, dir)?;
    let record_dir = if interrupted {
        dir.join("record")
    } else {
        dir.to_path_buf()
    };
    let manifest = record_dir.join(RECORD);
    validate_destination_inner(root, &manifest, true)?;
    let bytes = match fs::read(&manifest) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound && !interrupted => {
            return read_legacy(root, dir, verify)
        }
        Err(e) => return Err(e).context("Cannot read the patch inventory"),
    };
    let record: InstalledPatch =
        serde_json::from_slice(&bytes).context("Invalid installed patch inventory")?;
    if !matches!(record.version, 1 | 2)
        || record.sequence == 0
        || record.name.is_empty()
        || record.files.is_empty()
    {
        bail!("Invalid or unsupported installed patch inventory");
    }
    let has_backup = record.keep_originals || interrupted;
    let snapshots = if interrupted && !record.keep_originals {
        dir.join("files")
    } else {
        record_dir.join("files")
    };
    let mut files = Vec::new();
    let mut added = Vec::new();
    let mut seen = HashSet::new();
    let path_key = if record.version == 1 {
        patch_asset_key
    } else {
        patch_path_key
    };
    for file in record.files {
        check_relative(&file.path, &mut seen, path_key)?;
        if !valid_sha(&file.checksum) {
            bail!("Invalid installed file checksum: {}", file.path);
        }
        if let Some(original) = file.original {
            if !valid_sha(&original.checksum) {
                bail!("Invalid original file checksum: {}", file.path);
            }
            let snapshot = has_backup.then(|| snapshots.join(&file.path));
            if verify {
                if let Some(source) = &snapshot {
                    checked_snapshot(root, source, Some(&original.checksum))?;
                }
            }
            files.push(RestoreFile {
                snapshot,
                installed_checksum: Some(file.checksum),
                original_checksum: Some(original.checksum),
                info: PatchBackupFile {
                    path: file.path,
                    size_bytes: original.size,
                },
            });
        } else {
            if has_backup && snapshots.join(&file.path).try_exists()? {
                bail!(
                    "File marked as added has a retained original snapshot: {}",
                    file.path
                );
            }
            added.push(AddedFile {
                path: file.path,
                checksum: file.checksum,
            });
        }
    }
    files.sort_by(|a, b| a.info.path.cmp(&b.info.path));
    added.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Contents {
        files,
        added_files: Some(added),
        name: record.name,
        timestamp: Some(record.timestamp),
        sequence: Some(record.sequence),
        has_backup,
        added_models_follow_renames: record.version >= 2,
    })
}

/// Old manifests used absolute file pairs. Match their controller-owned suffix
/// and their common original root, then use only the validated relative name.
/// This also lets an owner move the aircraft together with its backup folder.
fn legacy_relative(entry: &BackupEntry, id: &str) -> Result<String> {
    let backup = entry.backup.replace('\\', "/");
    let marker = format!("/{RECORDS_DIR}/{id}/files/");
    let (prefix, relative) = backup
        .rsplit_once(&marker)
        .context("Invalid legacy patch snapshot location")?;
    if entry.original.replace('\\', "/") != format!("{prefix}/{relative}") {
        bail!("Patch backup entry does not match its original location");
    }
    Ok(relative.into())
}

fn read_legacy(root: &Path, dir: &Path, verify: bool) -> Result<Contents> {
    let id = dir
        .file_name()
        .and_then(|s| s.to_str())
        .context("Invalid legacy patch record")?;
    let mut files: Vec<RestoreFile> = Vec::new();
    let mut added_files = Some(Vec::new());
    let mut seen = HashSet::new();
    let mut originals_by_path: HashMap<String, usize> = HashMap::new();
    let mut timestamp = None;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !legacy_manifest(&entry.file_name().to_string_lossy()) {
            continue;
        }
        validate_destination_inner(root, &entry.path(), true)?;
        if !entry.file_type()?.is_file() {
            bail!("Invalid patch backup manifest");
        }
        let modified = entry
            .metadata()?
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .and_then(|d| d.as_millis().try_into().ok());
        timestamp = timestamp.max(modified);
        let manifest: PatchBackupManifest = serde_json::from_slice(&fs::read(entry.path())?)
            .context("Invalid legacy patch backup manifest")?;
        match (&mut added_files, manifest.added_files) {
            (Some(all), Some(files)) => all.extend(files),
            (_, None) => added_files = None,
            (None, Some(_)) => {}
        }
        for entry in manifest.entries {
            let path = legacy_relative(&entry, id)?;
            validate_record_path(&path)?;
            if entry
                .checksum
                .as_deref()
                .is_some_and(|hash| !valid_sha(hash))
            {
                bail!("Invalid original checksum: {path}");
            }
            let source = dir.join("files").join(&path);
            validate_destination_inner(root, &source, true)?;
            let metadata = fs::metadata(&source)
                .with_context(|| format!("Cannot read patch backup file: {path}"))?;
            if !metadata.is_file() {
                bail!("Invalid patch snapshot: {path}");
            }
            let original_checksum = if verify {
                Some(checked_snapshot(root, &source, entry.checksum.as_deref())?)
            } else {
                entry.checksum
            };
            let key = patch_asset_key(&path);
            if let Some(&index) = originals_by_path.get(&key) {
                // Per-mapping legacy manifests could reference the same snapshot
                // more than once. All supplied original hashes must agree.
                let previous = &mut files[index].original_checksum;
                if let (Some(a), Some(b)) = (previous.as_deref(), original_checksum.as_deref()) {
                    if !a.eq_ignore_ascii_case(b) {
                        bail!("Conflicting legacy snapshots for {path}");
                    }
                }
                if previous.is_none() {
                    *previous = original_checksum;
                }
                continue;
            }
            seen.insert(key.clone());
            originals_by_path.insert(key, files.len());
            files.push(RestoreFile {
                info: PatchBackupFile {
                    path,
                    size_bytes: metadata.len(),
                },
                installed_checksum: None,
                snapshot: Some(source),
                original_checksum,
            });
        }
    }
    if let Some(added) = &mut added_files {
        for file in &*added {
            check_relative(&file.path, &mut seen, patch_asset_key)?;
            if !valid_sha(&file.checksum) {
                bail!("Invalid added file checksum: {}", file.path);
            }
        }
        added.sort_by(|a, b| a.path.cmp(&b.path));
    }
    if files.is_empty() && added_files.as_ref().is_none_or(Vec::is_empty) {
        bail!("The patch backup has no readable file inventory");
    }
    files.sort_by(|a, b| a.info.path.cmp(&b.info.path));
    Ok(Contents {
        files,
        added_files,
        name: backup_name(id).into(),
        timestamp,
        sequence: None,
        has_backup: true,
        added_models_follow_renames: false,
    })
}

fn current_target(root: &Path, relative: &str, exact_models: &HashSet<String>) -> Result<PathBuf> {
    // Existing records may have installed both physical names separately. When
    // the recorded name is present, restore that exact file.
    let target = root.join(relative);
    validate_destination(root, &target)?;
    if target.try_exists()?
        || matching::root_model_stem(relative).is_none()
        || exact_models.contains(&patch_path_key(relative))
    {
        return Ok(target);
    }
    resolve_target(root, relative)
}

pub fn restore_aircraft_backup(
    xplane_path: &str,
    aircraft_folder: &str,
    session_id: &str,
    remove_added_files: bool,
) -> Result<PatchRestoreResult> {
    let root = aircraft_root(xplane_path, aircraft_folder)?;
    let dir = selected_session(&root, session_id)?;
    revert_patch(&dir, remove_added_files, replace_if_unchanged)
}

pub(super) fn revert_patch(
    dir: &Path,
    remove_added_files: bool,
    replace: impl Fn(&Path, &Path, Option<&str>) -> Result<String>,
) -> Result<PatchRestoreResult> {
    let root = dir
        .parent()
        .and_then(Path::parent)
        .context("Invalid patch record")?;
    let _operation = crate::patch_activity::begin(root)?;
    let id = dir
        .file_name()
        .and_then(|s| s.to_str())
        .context("Invalid patch record")?;
    let session = catalog(root)?
        .into_iter()
        .find(|s| s.id == id)
        .context("Patch record not found")?;
    if let Some(error) = &session.error {
        bail!("{error}");
    }
    if let Some(blocker) = &session.blocked_by {
        bail!("Resolve '{blocker}' before restoring this patch");
    }
    let contents = read_contents(root, dir, session.interrupted, true)?;
    let any_added = contents
        .added_files
        .as_ref()
        .is_some_and(|files| !files.is_empty());
    if session.interrupted && any_added && !remove_added_files {
        bail!("Select removal of added files to recover this interrupted installation");
    }
    if (!contents.has_backup || contents.files.is_empty()) && !(remove_added_files && any_added) {
        bail!("No original snapshots to restore. Remove recorded additions or forget this patch.");
    }
    // Older installs could record both physical forms of a model. If one is
    // now missing, its sibling still belongs to its own inventory entry.
    let mut variants = HashSet::new();
    let exact_models = session
        .paths()
        .filter(|path| matching::root_model_stem(path).is_some())
        .map(|path| patch_path_key(path))
        .filter(|key| !variants.insert(key.clone()))
        .collect();
    let mut result = PatchRestoreResult::default();
    let mut writes = Vec::new();
    let mut expected_current = HashMap::new();
    let mut originals = Vec::new();
    for file in contents.files {
        let Some(snapshot) = file.snapshot else {
            result.skipped_count += 1;
            continue;
        };
        let target = current_target(root, &file.info.path, &exact_models)?;
        let original = file
            .original_checksum
            .context("Missing original checksum")?;
        let actual = current_checksum(&target)?;
        if let Some(actual) = actual.as_deref() {
            if actual.eq_ignore_ascii_case(&original) {
                // An interrupted restore or installation may have left this original in place.
                originals.push((target, original));
                continue;
            }
            if file
                .installed_checksum
                .as_ref()
                .is_some_and(|installed| !actual.eq_ignore_ascii_case(installed))
            {
                bail!(
                    "{} has changed. Move the changed file aside and retry to restore the retained original backup.",
                    file.info.path
                );
            }
        }
        expected_current.insert(target.clone(), actual);
        originals.push((target.clone(), original));
        writes.push((snapshot, target));
    }
    let mut removals = Vec::new();
    if remove_added_files {
        let added = contents
            .added_files
            .context("This backup does not track files added by the patch")?;
        for file in added {
            let Ok(target) = current_target(root, &file.path, &exact_models) else {
                result.skipped_count += 1;
                continue;
            };
            // V1 and legacy installers could add one physical form alongside a
            // pre-existing model. Its sibling is not safe to remove, even when
            // it contains the same bytes.
            if !contents.added_models_follow_renames && target != root.join(&file.path) {
                result.skipped_count += 1;
                continue;
            }
            match fs::symlink_metadata(&target) {
                Ok(metadata)
                    if metadata.is_file()
                        && file_checksum(&target)?.eq_ignore_ascii_case(&file.checksum) =>
                {
                    removals.push((target, file.checksum));
                }
                Ok(_) => result.skipped_count += 1,
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    let mut retired = None;
    transact_patch_files(
        root,
        &writes,
        &removals,
        None,
        |source, target, snapshot| {
            let expected = expected_current[target].as_deref();
            if snapshot != expected {
                bail!("Patch file changed during restore: {}", target.display());
            }
            if expected.is_some() {
                return replace(source, target, expected);
            }
            let relative = target
                .strip_prefix(root)?
                .to_string_lossy()
                .replace('\\', "/");
            let temp = copy_next_to(source, target)?;
            let written = file_checksum(temp.path())?;
            if current_target(root, &relative, &exact_models)? != target {
                bail!("Aircraft variant changed during restore: {relative}");
            }
            temp.persist_noclobber(target)
                .context("A file appeared while restoring a missing patch destination")?;
            Ok(written)
        },
        || {
            for (target, original) in &originals {
                validate_destination(root, target)?;
                if !file_checksum(target)?.eq_ignore_ascii_case(original) {
                    bail!("Restored file failed verification: {}", target.display());
                }
            }
            for (target, _) in &removals {
                validate_destination(root, target)?;
                if target.try_exists()? {
                    bail!("Removed file is still present: {}", target.display());
                }
            }
            // If the atomic retirement fails, the aircraft file edits roll back too.
            retired = Some(detach_session(root, dir)?);
            Ok(())
        },
    )?;
    result.restored_count = writes.len();
    result.removed_count = removals.len();
    result.backup_cleanup_error = retired
        .and_then(|dir| dir.remove_retired_session().err())
        .map(|e| format!("{e:#}"));
    Ok(result)
}

fn detach_session(root: &Path, dir: &Path) -> Result<Journal> {
    validate_session_dir(root, dir)?;
    let cleanup = Journal::new(root, RESTORING, "Retired patch record", None)?;
    let _catalog = writers();
    fs::rename(dir, cleanup.path().join("session")).context("Could not retire the patch record")?;
    Ok(cleanup)
}

pub fn forget_aircraft_patch(
    xplane_path: &str,
    aircraft_folder: &str,
    session_id: &str,
) -> Result<()> {
    let root = aircraft_root(xplane_path, aircraft_folder)?;
    let _operation = crate::patch_activity::begin(&root)?;
    let dir = selected_session(&root, session_id)?;
    detach_session(&root, &dir)?
        .remove_retired_session()
        .context("The record was retired but backup cleanup failed")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retired_backups_remain_discoverable_until_the_files_are_removed() {
        let sim = tempfile::tempdir().unwrap();
        let aircraft = sim.path().join("Aircraft/Jet");
        fs::create_dir_all(&aircraft).unwrap();
        fs::write(aircraft.join("jet.acf"), b"current").unwrap();
        let root = aircraft.canonicalize().unwrap();
        let record = root.join(RECORDS_DIR).join(Uuid::new_v4().to_string());
        fs::create_dir_all(&record).unwrap();
        fs::write(record.join("snapshot"), b"retired original").unwrap();

        let cleanup = detach_session(&root, &record).unwrap().keep();
        let xp = sim.path().to_str().unwrap();
        let entries = list_aircraft_backups(xp, "Jet").unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].cleanup_only);
        assert_eq!(
            fs::read(cleanup.join("session/snapshot")).unwrap(),
            b"retired original"
        );
        forget_aircraft_patch(xp, "Jet", &entries[0].id).unwrap();
        assert!(list_aircraft_backups(xp, "Jet").unwrap().is_empty());
        assert_eq!(fs::read(root.join("jet.acf")).unwrap(), b"current");
    }
}
