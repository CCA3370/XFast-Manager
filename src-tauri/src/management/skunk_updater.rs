use anyhow::{anyhow, Context, Result};
use crc32fast::Hasher;
use futures::stream::{self, StreamExt};
use rayon::prelude::*;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::Semaphore;

use crate::task_control::TaskControl;

#[path = "skunk_updater/channels.rs"]
mod channels;
#[path = "skunk_updater/report.rs"]
mod report;
#[path = "skunk_updater/running.rs"]
mod running;
pub(crate) use running::cancel_operation;
pub use running::RunningAction;
#[path = "skunk_updater/crc_cache.rs"]
mod crc_cache;
#[path = "skunk_updater/inventory.rs"]
pub(crate) mod inventory;
#[path = "skunk_updater/metadata.rs"]
mod metadata;
#[path = "skunk_updater/packs.rs"]
pub(crate) mod packs;
#[path = "skunk_updater/patches.rs"]
mod patches;
pub(crate) use inventory::resolve_target_path;
use metadata::fetch_text_optional;
pub(crate) use metadata::installed_notes;
pub use metadata::DepotNotes;

pub use channels::SkunkChannelChoices;
use channels::{is_protected_path, public_channels, read_local_config, same_depot, LocalConfig};
pub(crate) use channels::{
    local_channel_choices, local_config_path, remove_channel, select_channel, set_liveries,
};

const LOCAL_CFG_FILE: &str = "skunkcrafts_updater.cfg";
const LOCAL_IGNORE_FILE: &str = "skunkcrafts_updater_ignore.txt";
const REMOTE_CFG_FILE: &str = "skunkcrafts_updater.cfg";
const REMOTE_MANIFEST_FILE: &str = "skunkcrafts_updater_manifest.txt";
const REMOTE_WHITELIST_FILE: &str = "skunkcrafts_updater_whitelist.txt";
const REMOTE_SIZESLIST_FILE: &str = "skunkcrafts_updater_sizeslist.txt";
const REMOTE_BLACKLIST_FILE: &str = "skunkcrafts_updater_blacklist.txt";
pub(crate) const XPLANE_RUNNING: &str = "SKUNK_XPLANE_RUNNING";
const CHANNEL_CHANGED: &str =
    "SkunkCrafts update channel changed. Review the new plan before updating.";
const CRC_READ_BUFFER_SIZE: usize = 64 * 1024;
const CHUNKED_DOWNLOAD_MIN_SIZE: u64 = 512 * 1024;
const CONTENT_DOWNLOAD_MAX_ATTEMPTS: usize = 5;
const CONTENT_DOWNLOAD_RETRY_BASE_DELAY_MS: u64 = 350;
const CONTENT_DOWNLOAD_RETRY_MAX_DELAY_MS: u64 = 2_000;
const CONTENT_DOWNLOAD_CANCEL_POLL_MS: u64 = 100;
const CONTENT_DOWNLOAD_PREALLOCATE_MAX_BYTES: u64 = 8 * 1024 * 1024;
const CONTENT_DOWNLOAD_LOG_CONTEXT: &str = "addon_updater";

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkunkUpdateOptions {
    #[serde(default)]
    pub use_beta: Option<bool>,
    #[serde(default)]
    pub expected_skunk_module: Option<String>,
    pub include_liveries: bool,
    #[serde(default)]
    pub item_liveries: Option<bool>,
    pub apply_blacklist: bool,
    #[serde(default)]
    pub preserve_installed_patches: Option<bool>,
    pub rollback_on_failure: bool,
    #[serde(default)]
    pub parallel_downloads: Option<usize>,
    #[serde(default)]
    pub crc_workers: Option<usize>,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub fresh_install: bool,
    #[serde(default)]
    pub full_check: bool,
    #[serde(default)]
    pub running_action: Option<RunningAction>,
    #[serde(default)]
    pub preserve_liveries: bool,
    #[serde(default)]
    pub preserve_config_files: bool,
    #[serde(default)]
    pub chunked_download_enabled: Option<bool>,
    #[serde(default)]
    pub threads_per_task: Option<usize>,
    #[serde(default)]
    pub total_threads: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkunkUpdatePlan {
    #[serde(default)]
    pub provider: String,
    pub item_type: String,
    pub folder_name: String,
    pub local_version: Option<String>,
    pub remote_version: Option<String>,
    pub remote_module: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_download_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_download_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zibo_install_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<DepotNotes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub livery_updates: Option<bool>,
    pub remote_locked: bool,
    pub has_update: bool,
    pub estimated_download_bytes: u64,
    pub add_files: Vec<String>,
    pub replace_files: Vec<String>,
    pub delete_files: Vec<String>,
    pub skip_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignored_files: Vec<String>,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub has_beta_config: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skunk_channels: Option<SkunkChannelChoices>,
    #[serde(default)]
    pub legacy_beta_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkunkUpdateResult {
    #[serde(default)]
    pub provider: String,
    pub success: bool,
    pub message: String,
    pub item_type: String,
    pub folder_name: String,
    pub local_version: Option<String>,
    pub remote_version: Option<String>,
    pub updated_files: usize,
    pub deleted_files: usize,
    pub skipped_files: usize,
    pub rollback_used: bool,
}

#[derive(Debug, Clone)]
pub struct SkunkUpdateProgressEvent {
    pub stage: String,
    pub status: String,
    pub percentage: f64,
    pub processed_units: u64,
    pub total_units: u64,
    pub processed_bytes: u64,
    pub total_bytes: u64,
    pub speed_bytes_per_sec: f64,
    pub current_file: Option<String>,
    pub message: Option<String>,
}

pub type SkunkUpdateProgressCallback = Arc<dyn Fn(SkunkUpdateProgressEvent) + Send + Sync>;

fn emit_progress_event(
    callback: &Option<SkunkUpdateProgressCallback>,
    event: SkunkUpdateProgressEvent,
) {
    let Some(cb) = callback.as_ref() else {
        return;
    };
    cb(event);
}

fn ensure_not_cancelled(task_control: Option<&TaskControl>, stage: &str) -> Result<()> {
    if task_control.map(|tc| tc.is_cancelled()).unwrap_or(false) {
        return Err(anyhow!(
            "Addon update {} cancelled by user",
            stage.trim().to_lowercase()
        ));
    }
    Ok(())
}

fn is_cancelled_error(err: &anyhow::Error) -> bool {
    err.to_string().to_lowercase().contains("cancelled")
}

#[derive(Debug, Clone)]
struct RemoteConfig {
    version: String,
    locked: bool,
    zone: Option<String>,
    module: Option<String>,
    name: Option<String>,
    main_name: Option<String>,
    changelog: Option<String>,
    readme: Option<String>,
    public_channels: BTreeMap<String, String>,
    member_fields: BTreeMap<String, String>,
    channel_name: Option<String>,
    protocol: u32,
}

#[derive(Debug, Clone)]
struct WhitelistEntry {
    path: String,
    crc32: i64,
}

#[derive(Debug, Clone, Default)]
struct RemoteManifest {
    whitelist: Vec<WhitelistEntry>,
    sizes: HashMap<String, u64>,
    blacklist: HashSet<String>,
    warnings: Vec<String>,
}

#[derive(Debug)]
struct RemoteDepot {
    url: String,
    channel: Option<String>,
    config: RemoteConfig,
}

#[derive(Debug)]
struct PreparedUpdate {
    local: LocalConfig,
    remote: RemoteConfig,
    manifest: RemoteManifest,
    notes: Option<DepotNotes>,
    module_url: String,
    active_channel: Option<String>,
    target_path: PathBuf,
    protected: patches::Protection,
    read_only_channels: bool,
}

impl PreparedUpdate {
    fn keeps_version_file(&self) -> bool {
        self.local
            .cfg_path
            .strip_prefix(&self.target_path)
            .is_ok_and(|p| {
                self.protected
                    .contains(&p.to_string_lossy().replace('\\', "/"))
            })
    }

    fn save_version(&self) -> Result<()> {
        if self.keeps_version_file() {
            return Ok(());
        }
        update_local_cfg_fields(&self.local.cfg_path, &self.remote)
    }

    fn with_current<T>(&self, action: impl FnOnce() -> Result<T>) -> Result<T> {
        channels::with_current(
            &self.target_path,
            &self.local,
            self.read_only_channels,
            action,
        )
    }

    fn writable_path(&self, rel: &str) -> Result<PathBuf> {
        available_content_path(&self.target_path, rel, Some(&self.protected))?.with_context(|| {
            format!("The path for '{rel}' is now protected. Check the files again.")
        })
    }
}

#[derive(Debug, Clone)]
struct BackupEntry {
    original: PathBuf,
    backup: PathBuf,
}

#[derive(Debug)]
struct RollbackState {
    enabled: bool,
    temp_dir: Option<tempfile::TempDir>,
    created_paths: Vec<PathBuf>,
    backups: Vec<BackupEntry>,
}

impl RollbackState {
    fn new(enabled: bool) -> Result<Self> {
        let temp_dir = if enabled {
            Some(tempfile::tempdir().context("Failed to create rollback temp dir")?)
        } else {
            None
        };
        Ok(Self {
            enabled,
            temp_dir,
            created_paths: Vec::new(),
            backups: Vec::new(),
        })
    }

    fn contains_backup_for(&self, path: &Path) -> bool {
        self.backups.iter().any(|b| b.original == path)
    }

    fn backup_if_needed(&mut self, path: &Path) -> Result<()> {
        if !self.enabled || !path.exists() || self.contains_backup_for(path) {
            return Ok(());
        }

        let temp_root = self
            .temp_dir
            .as_ref()
            .ok_or_else(|| anyhow!("Rollback temp dir is unavailable"))?
            .path()
            .to_path_buf();
        let backup_path = temp_root.join(format!("backup_{}", self.backups.len()));

        if !path.is_file() {
            anyhow::bail!("Cannot back up non-file '{}'", path.display());
        }
        fs::copy(path, &backup_path)
            .with_context(|| format!("Failed to back up '{}'", path.display()))?;
        self.backups.push(BackupEntry {
            original: path.to_path_buf(),
            backup: backup_path,
        });

        Ok(())
    }

    fn record_created_path(&mut self, path: &Path) {
        if !self.enabled {
            return;
        }
        self.created_paths.push(path.to_path_buf());
    }

    fn rollback(&self) -> Result<()> {
        if !self.enabled {
            return Ok(());
        }

        for created in self.created_paths.iter().rev() {
            if created.exists() {
                fs::remove_file(created)?;
            }
        }

        for backup in self.backups.iter().rev() {
            if let Some(parent) = backup.original.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&backup.backup, &backup.original)
                .with_context(|| format!("Failed to restore '{}'", backup.original.display()))?;
        }

        Ok(())
    }
}

#[cfg(test)]
async fn build_update_plan(
    xplane_path: &Path,
    item_type: &str,
    folder_name: &str,
    options: SkunkUpdateOptions,
) -> Result<SkunkUpdatePlan> {
    check_product(xplane_path, item_type, folder_name, options, None).await
}

pub(crate) async fn check_product(
    xplane_path: &Path,
    item_type: &str,
    folder_name: &str,
    mut options: SkunkUpdateOptions,
    control: Option<TaskControl>,
) -> Result<SkunkUpdatePlan> {
    options.parallel_downloads = None;
    let target = resolve_target_path(xplane_path, item_type, folder_name)?;
    let client = update_client(Duration::from_secs(20))?;
    check_files(
        xplane_path,
        &target,
        &client,
        item_type,
        folder_name,
        options,
        control,
    )
    .await?
    .context("SkunkCrafts Main depot configuration was not found")
}

async fn check_files(
    root: &Path,
    target: &Path,
    client: &reqwest::Client,
    kind: &str,
    folder: &str,
    options: SkunkUpdateOptions,
    control: Option<TaskControl>,
) -> Result<Option<SkunkUpdatePlan>> {
    let control = control.unwrap_or_else(TaskControl::new);
    let _operation = running::Operation::begin(target, &control).await?;
    let result = async {
        let guard = patches::reserve(kind, target)?;
        let preserve = guard.is_some() && options.preserve_installed_patches.unwrap_or(true);
        let prepared = tokio::select! {
            result = inspect_depot(client, target, options.use_beta, None, preserve) => result?,
            _ = running::cancelled(&control) => anyhow::bail!("Addon update scan cancelled by user"),
        };
        let Some(prepared) = prepared else {
            return Ok(None);
        };
        let (kind, folder) = (kind.to_owned(), folder.to_owned());
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            build_plan_internal(&prepared, &kind, &folder, &options, Some(&control))
        })
        .await?
        .map(Some)
    }.await;
    report::checked(root, target, &result);
    result
}

pub async fn execute_update(
    xplane_path: &Path,
    item_type: &str,
    folder_name: &str,
    options: SkunkUpdateOptions,
    task_control: Option<TaskControl>,
    progress_callback: Option<SkunkUpdateProgressCallback>,
) -> Result<SkunkUpdateResult> {
    let target_path = resolve_target_path(xplane_path, item_type, folder_name)?;
    let control = task_control.unwrap_or_else(TaskControl::new);
    let _operation = running::Operation::begin(&target_path, &control).await?;
    let prepare = async {
        loop {
            ensure_not_cancelled(Some(&control), "install")?;
            let mut guard = patches::reserve(item_type, &target_path)?;
            let preserve = guard.is_some() && options.preserve_installed_patches.unwrap_or(true);
            let prepared = tokio::select! {
                r = prepare_update_context(&target_path, options.use_beta, options.expected_skunk_module.as_deref(), preserve) => r?,
                _ = running::cancelled(&control) => anyhow::bail!("Addon update cancelled by user"),
            };
            let plan = build_plan_internal(&prepared, item_type, folder_name, &options, Some(&control))?;
            if !plan.has_update || !running::wait_if_needed(xplane_path, options.running_action, Some(&control), || drop(guard.take())).await? {
                break Ok((prepared, plan, guard));
            }
            // Re-check the selected channel, version and files after the simulator closes.
        }
    }.await;
    let (prepared, plan, _guard) = prepare.inspect_err(|e: &anyhow::Error| {
        if e.to_string() != XPLANE_RUNNING {
            report::record(xplane_path, &target_path, "update", None, &format!("{e:#}"));
        }
    })?;
    let result = apply_update(prepared, &plan, options, Some(control), progress_callback).await;
    let status = match &result {
        Ok(r) => format!(
            "Completed: {} updated, {} deleted, {} kept",
            r.updated_files, r.deleted_files, r.skipped_files
        ),
        Err(e) => format!("{e:#}"),
    };
    report::record(xplane_path, &target_path, "update", Some(&plan), &status);
    result
}

async fn apply_update(
    prepared: PreparedUpdate,
    plan: &SkunkUpdatePlan,
    options: SkunkUpdateOptions,
    task_control: Option<TaskControl>,
    progress_callback: Option<SkunkUpdateProgressCallback>,
) -> Result<SkunkUpdateResult> {
    let item_type = &plan.item_type;
    let folder_name = &plan.folder_name;
    let target_path = &prepared.target_path;
    let install_started = Instant::now();

    emit_progress_event(
        &progress_callback,
        SkunkUpdateProgressEvent {
            stage: "install".to_string(),
            status: "started".to_string(),
            percentage: 0.0,
            processed_units: 0,
            total_units: 0,
            processed_bytes: 0,
            total_bytes: plan.estimated_download_bytes,
            speed_bytes_per_sec: 0.0,
            current_file: None,
            message: Some("Preparing installation".to_string()),
        },
    );
    ensure_not_cancelled(task_control.as_ref(), "install")?;

    if plan.remote_locked {
        return Err(anyhow!(
            "Remote repository is locked and cannot be updated currently"
        ));
    }

    if plan.add_files.is_empty() && plan.replace_files.is_empty() && plan.delete_files.is_empty() {
        prepared.with_current(|| prepared.save_version())?;
        emit_progress_event(
            &progress_callback,
            SkunkUpdateProgressEvent {
                stage: "install".to_string(),
                status: "completed".to_string(),
                percentage: 100.0,
                processed_units: 0,
                total_units: 0,
                processed_bytes: 0,
                total_bytes: 0,
                speed_bytes_per_sec: 0.0,
                current_file: None,
                message: Some("No file changes required".to_string()),
            },
        );
        return Ok(SkunkUpdateResult {
            provider: "manifest".to_string(),
            success: true,
            message: "No file changes required".to_string(),
            item_type: item_type.to_string(),
            folder_name: folder_name.to_string(),
            local_version: prepared.local.version.clone(),
            remote_version: plan.remote_version.clone(),
            updated_files: 0,
            deleted_files: 0,
            skipped_files: plan.skip_files.len(),
            rollback_used: false,
        });
    }

    let free_bytes = fs2::available_space(&target_path)
        .context("Could not check available disk space for the add-on")?;
    // 4.2.18 leaves 200 MiB for the simulator on the target volume.
    const SIMULATOR_RESERVE: u64 = 200 * 1024 * 1024;
    if plan
        .estimated_download_bytes
        .saturating_add(SIMULATOR_RESERVE)
        > free_bytes
        && plan.estimated_download_bytes > 0
    {
        anyhow::bail!(
            "Not enough disk space: {} bytes needed, {} free",
            plan.estimated_download_bytes,
            free_bytes
        );
    }

    let mut whitelist_crc: HashMap<String, i64> = HashMap::new();
    for item in &prepared.manifest.whitelist {
        whitelist_crc.insert(item.path.clone(), item.crc32);
    }

    let mut download_targets: Vec<String> = Vec::new();
    download_targets.extend(plan.add_files.clone());
    download_targets.extend(plan.replace_files.clone());

    let total_download_units = download_targets.len() as u64;
    let total_download_bytes = plan.estimated_download_bytes;
    let download_phase_weight = if total_download_units > 0 { 90.0 } else { 0.0 };
    let processed_download_bytes = Arc::new(AtomicU64::new(0));
    let processed_download_units = Arc::new(AtomicU64::new(0));
    let last_emit = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(1)));

    let chunk_progress_callback: Option<Arc<dyn Fn(String, u64) + Send + Sync>> =
        progress_callback.as_ref().map(|_| {
            let progress_callback = progress_callback.clone();
            let processed_download_bytes = Arc::clone(&processed_download_bytes);
            let processed_download_units = Arc::clone(&processed_download_units);
            let last_emit = Arc::clone(&last_emit);
            Arc::new(move |rel_path: String, chunk_size: u64| {
                let processed =
                    processed_download_bytes.fetch_add(chunk_size, Ordering::Relaxed) + chunk_size;
                let processed_units = processed_download_units.load(Ordering::Relaxed);
                let mut should_emit = true;
                if let Ok(mut guard) = last_emit.lock() {
                    if guard.elapsed() < Duration::from_millis(120) {
                        should_emit = false;
                    } else {
                        *guard = Instant::now();
                    }
                }
                if !should_emit {
                    return;
                }

                let ratio = if total_download_bytes > 0 {
                    processed as f64 / total_download_bytes as f64
                } else if total_download_units > 0 {
                    processed_units as f64 / total_download_units as f64
                } else {
                    1.0
                };
                let percentage = (ratio * download_phase_weight).clamp(0.0, download_phase_weight);
                let elapsed = install_started.elapsed().as_secs_f64().max(0.001);
                let speed = processed as f64 / elapsed;
                emit_progress_event(
                    &progress_callback,
                    SkunkUpdateProgressEvent {
                        stage: "install".to_string(),
                        status: "in_progress".to_string(),
                        percentage,
                        processed_units,
                        total_units: total_download_units,
                        processed_bytes: processed,
                        total_bytes: total_download_bytes,
                        speed_bytes_per_sec: speed,
                        current_file: Some(rel_path),
                        message: Some("Downloading".to_string()),
                    },
                );
            }) as Arc<dyn Fn(String, u64) + Send + Sync>
        });

    let file_completed_callback: Option<Arc<dyn Fn(String) + Send + Sync>> =
        progress_callback.as_ref().map(|_| {
            let progress_callback = progress_callback.clone();
            let processed_download_bytes = Arc::clone(&processed_download_bytes);
            let processed_download_units = Arc::clone(&processed_download_units);
            Arc::new(move |rel_path: String| {
                let processed_units = processed_download_units.fetch_add(1, Ordering::Relaxed) + 1;
                let processed = processed_download_bytes.load(Ordering::Relaxed);
                let ratio = if total_download_bytes > 0 {
                    processed as f64 / total_download_bytes as f64
                } else if total_download_units > 0 {
                    processed_units as f64 / total_download_units as f64
                } else {
                    1.0
                };
                let percentage = (ratio * download_phase_weight).clamp(0.0, download_phase_weight);
                let elapsed = install_started.elapsed().as_secs_f64().max(0.001);
                let speed = processed as f64 / elapsed;
                emit_progress_event(
                    &progress_callback,
                    SkunkUpdateProgressEvent {
                        stage: "install".to_string(),
                        status: "in_progress".to_string(),
                        percentage,
                        processed_units,
                        total_units: total_download_units,
                        processed_bytes: processed,
                        total_bytes: total_download_bytes,
                        speed_bytes_per_sec: speed,
                        current_file: Some(rel_path),
                        message: Some("Downloading".to_string()),
                    },
                );
            }) as Arc<dyn Fn(String) + Send + Sync>
        });

    let parallel = options.parallel_downloads.unwrap_or(4).clamp(1, 8);
    let chunked_enabled = options.chunked_download_enabled.unwrap_or(true);
    let threads_per_task = options.threads_per_task.unwrap_or(6).clamp(1, 32);
    let total_threads = options.total_threads.unwrap_or(32).clamp(1, 64);
    let mut rollback = RollbackState::new(options.rollback_on_failure)?;
    let mut updated_files = 0;
    let mut deleted_files = 0;
    let total_apply_units = total_download_units + plan.delete_files.len() as u64;
    let apply_result: Result<()> = async {
        download_files(
            &prepared.module_url,
            &download_targets,
            ContentDownloadBatchConfig {
                expected_crc: &whitelist_crc,
                parallel_downloads: parallel,
                task_control: task_control.clone(),
                chunk_progress_callback,
                file_completed_callback,
                file_sizes: &prepared.manifest.sizes,
                chunked_enabled,
                threads_per_task,
                total_threads,
            },
            |rel_path, bytes| {
                ensure_not_cancelled(task_control.as_ref(), "install")?;
                prepared.with_current(|| {
                    let destination = prepared.writable_path(rel_path)?;
                    if whitelist_crc.get(rel_path) == Some(&-1) && destination.exists() {
                        return Ok(());
                    }
                    if destination.exists() {
                        rollback.backup_if_needed(&destination)?;
                    } else {
                        rollback.record_created_path(&destination);
                    }
                    write_file_atomic(
                        &destination,
                        bytes,
                        options.running_action == Some(RunningAction::Force)
                            && !prepared.protected.contains(&format!("{rel_path}.skuold")),
                    )?;
                    updated_files += 1;
                    Ok(())
                })
            },
        )
        .await?;
        prepared.with_current(|| {
            for rel_path in &plan.delete_files {
                ensure_not_cancelled(task_control.as_ref(), "install")?;
                let destination = prepared.writable_path(rel_path)?;
                if destination.is_file() {
                    rollback.backup_if_needed(&destination)?;
                    fs::remove_file(&destination)
                        .with_context(|| format!("Failed to delete obsolete file '{rel_path}'"))?;
                    deleted_files += 1;
                }
            }
            ensure_not_cancelled(task_control.as_ref(), "install")?;
            prepared.save_version()
        })
    }
    .await;

    if let Err(e) = apply_result {
        if options.rollback_on_failure {
            let rollback_result = rollback.rollback();
            if let Err(rollback_err) = rollback_result {
                return Err(anyhow!(
                    "Update failed: {}. Rollback also failed: {}",
                    e,
                    rollback_err
                ));
            }
        }
        let status = if is_cancelled_error(&e) {
            "cancelled"
        } else {
            "failed"
        };
        emit_progress_event(
            &progress_callback,
            SkunkUpdateProgressEvent {
                stage: "install".to_string(),
                status: status.to_string(),
                percentage: 0.0,
                processed_units: (updated_files + deleted_files) as u64,
                total_units: total_apply_units,
                processed_bytes: processed_download_bytes.load(Ordering::Relaxed),
                total_bytes: total_download_bytes,
                speed_bytes_per_sec: 0.0,
                current_file: None,
                message: Some(e.to_string()),
            },
        );
        if e.to_string() == CHANNEL_CHANGED {
            return Err(e);
        }
        return Err(anyhow!("Update failed: {}", e));
    }

    emit_progress_event(
        &progress_callback,
        SkunkUpdateProgressEvent {
            stage: "install".to_string(),
            status: "completed".to_string(),
            percentage: 100.0,
            processed_units: total_apply_units,
            total_units: total_apply_units,
            processed_bytes: total_download_bytes,
            total_bytes: total_download_bytes,
            speed_bytes_per_sec: 0.0,
            current_file: None,
            message: Some("Installation completed".to_string()),
        },
    );

    Ok(SkunkUpdateResult {
        provider: "manifest".to_string(),
        success: true,
        message: "Update completed successfully".to_string(),
        item_type: item_type.to_string(),
        folder_name: folder_name.to_string(),
        local_version: prepared.local.version,
        remote_version: plan.remote_version.clone(),
        updated_files,
        deleted_files,
        skipped_files: plan.skip_files.len(),
        rollback_used: false,
    })
}

fn build_plan_internal(
    prepared: &PreparedUpdate,
    item_type: &str,
    folder_name: &str,
    options: &SkunkUpdateOptions,
    control: Option<&TaskControl>,
) -> Result<SkunkUpdatePlan> {
    let mut add_files: Vec<String> = Vec::new();
    let mut replace_files: Vec<String> = Vec::new();
    let mut delete_files: Vec<String> = Vec::new();
    let mut skip_files: Vec<String> = Vec::new();
    let mut crc_candidates: Vec<(String, PathBuf, i64)> = Vec::new();
    let mut warnings = prepared.manifest.warnings.clone();
    let mut ignored_paths = match fs::read_to_string(prepared.target_path.join(LOCAL_IGNORE_FILE)) {
        Ok(content) => parse_path_set(&content, &mut warnings),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => HashSet::new(),
        Err(error) => return Err(error).context("Failed to read SkunkCrafts local ignore list"),
    };

    let mut whitelist_paths: HashSet<String> = HashSet::new();
    for entry in &prepared.manifest.whitelist {
        whitelist_paths.insert(entry.path.clone());
    }
    // Use the depot spelling in the plan and reports, and the aircraft's path
    // identity (including disabled ACF variants) to decide what is protected.
    for path in whitelist_paths.iter().chain(&prepared.manifest.blacklist) {
        if prepared.protected.contains(path) {
            ignored_paths.insert(path.clone());
        }
    }

    let aircraft_liveries = options
        .item_liveries
        .or(prepared.local.liveries)
        .unwrap_or(options.include_liveries);
    let include_liveries = item_type != "aircraft"
        || (aircraft_liveries && !(options.fresh_install && options.preserve_liveries));
    let preserve_prefs = |rel: &str| {
        options.fresh_install
            && options.preserve_config_files
            && !rel.contains('/')
            && rel.to_ascii_lowercase().ends_with("_prefs.txt")
    };
    let force_all = options.fresh_install;

    for entry in &prepared.manifest.whitelist {
        let rel_path = &entry.path;
        ensure_not_cancelled(control, "scan")?;

        if !include_liveries && is_livery_path(rel_path) {
            skip_files.push(rel_path.clone());
            continue;
        }

        if is_protected_path(rel_path) || ignored_paths.contains(rel_path) {
            skip_files.push(rel_path.clone());
            continue;
        }

        let Some(local_path) =
            available_content_path(&prepared.target_path, rel_path, Some(&prepared.protected))?
        else {
            ignored_paths.insert(rel_path.clone());
            skip_files.push(rel_path.clone());
            continue;
        };
        #[cfg(windows)]
        if is_plugin_binary(&local_path) && local_path.is_file() {
            let old = plugin_backup(&local_path);
            if old.is_file() && !prepared.protected.contains(&format!("{rel_path}.skuold")) {
                let _ = fs::remove_file(old);
            }
        }
        if preserve_prefs(rel_path) && local_path.is_file() {
            skip_files.push(rel_path.clone());
            continue;
        }
        if entry.crc32 == -1 {
            if local_path.exists() {
                skip_files.push(rel_path.clone());
            } else {
                add_files.push(rel_path.clone());
            }
            continue;
        }
        if force_all && local_path.is_file() {
            replace_files.push(rel_path.clone());
            continue;
        }

        if !local_path.exists() {
            add_files.push(rel_path.clone());
            continue;
        }

        if local_path.is_dir() {
            warnings.push(format!(
                "Remote entry '{}' points to a directory locally; skipping",
                rel_path
            ));
            skip_files.push(rel_path.clone());
            continue;
        }

        crc_candidates.push((rel_path.clone(), local_path, entry.crc32));
    }

    // Rayon can nest jobs on one worker stack. Keep each job's reusable read buffer on the heap.
    let cache = crc_cache::Cache::load(&prepared.target_path);
    let checks: Vec<_> = crc_cache::with_workers(options.crc_workers, || {
        crc_candidates
            .par_iter()
            .map_init(
                || vec![0; CRC_READ_BUFFER_SIZE],
                |buffer, (rel, path, expected)| {
                    ensure_not_cancelled(control, "scan")?;
                    let entry = cache.check(rel, path, buffer, options.full_check)?;
                    Ok((rel.as_str(), entry, entry.crc as i64 != *expected))
                },
            )
            .collect()
    })?;
    if !checks.is_empty() && !prepared.protected.contains("skunkcrafts/crc_cache.txt") {
        if let Err(error) = cache.save(&prepared.target_path, &checks) {
            warnings.push(format!("Cannot save CRC cache: {error}"));
        }
    }
    for (rel, _, changed) in checks {
        if changed {
            replace_files.push(rel.to_owned());
        } else {
            skip_files.push(rel.to_owned());
        }
    }

    if options.apply_blacklist {
        delete_files = blacklisted_files(
            &prepared.target_path,
            &prepared.manifest.blacklist,
            &mut ignored_paths,
            &prepared.protected,
            include_liveries,
        )?;
    }

    delete_files.retain(|rel| !preserve_prefs(rel));
    let mut estimated_download_bytes: u64 = 0;
    for rel_path in add_files.iter().chain(replace_files.iter()) {
        if let Some(size) = prepared.manifest.sizes.get(rel_path) {
            estimated_download_bytes = estimated_download_bytes.saturating_add(*size);
        }
    }

    let mut ignored_files: Vec<_> = ignored_paths
        .intersection(&whitelist_paths)
        .cloned()
        .collect();
    ignored_files.extend(
        prepared
            .manifest
            .blacklist
            .intersection(&ignored_paths)
            .cloned(),
    );
    ignored_files.sort();
    ignored_files.dedup();

    let local_version = prepared.local.version.clone();
    let remote_version = Some(prepared.remote.version.clone());
    let keep_version = prepared.keeps_version_file();
    if keep_version && remote_version != local_version {
        warnings.push("An installed patch protects the updater configuration. Its recorded version will be kept.".into());
    }
    let has_update = !prepared.remote.locked
        && ((!keep_version && remote_version != local_version)
            || !add_files.is_empty()
            || !replace_files.is_empty()
            || !delete_files.is_empty());

    if prepared.remote.locked {
        warnings.push("Remote repository is locked".to_string());
    }

    Ok(SkunkUpdatePlan {
        provider: "manifest".to_string(),
        item_type: item_type.to_string(),
        folder_name: folder_name.to_string(),
        local_version,
        remote_version,
        remote_module: Some(prepared.module_url.clone()),
        manual_download_url: None,
        manual_download_reason: None,
        zibo_install_mode: None,
        notes: prepared.notes.clone(),
        product_name: prepared.local.name.clone(),
        livery_updates: (item_type == "aircraft").then_some(aircraft_liveries),
        remote_locked: prepared.remote.locked,
        has_update,
        estimated_download_bytes,
        add_files,
        replace_files,
        delete_files,
        skip_files,
        ignored_files,
        warnings,
        has_beta_config: false,
        active_channel: prepared.active_channel.clone(),
        skunk_channels: prepared.local.choices(),
        legacy_beta_enabled: false,
    })
}

fn blacklisted_files(
    target_root: &Path,
    blacklist: &HashSet<String>,
    ignored: &mut HashSet<String>,
    protected: &patches::Protection,
    include_liveries: bool,
) -> Result<Vec<String>> {
    let mut files = Vec::new();
    for path in blacklist {
        if is_protected_path(path)
            || ignored.contains(path)
            || (!include_liveries && is_livery_path(path))
        {
            continue;
        }
        // Depot entries designate individual files. A directory or a wildcard cannot
        // authorize deleting files a user added to the add-on.
        if path.contains(['*', '?']) {
            continue;
        }
        match available_content_path(target_root, path, Some(protected))? {
            Some(destination) if destination.is_file() => files.push(path.clone()),
            None => {
                ignored.insert(path.clone());
            }
            _ => {}
        }
    }
    files.sort();
    Ok(files)
}

pub(crate) fn update_client(timeout: Duration) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(timeout)
        .user_agent("Mozilla/5.0 (X11; Linux x86_64; rv:132.0) Gecko/20100101 Firefox/132.0")
        .build()
        .context("Failed to build HTTP client")
}

#[derive(Clone, Copy, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct CheckOptions {
    /// Background version checks must not download manifests or scan local files.
    pub metadata_only: bool,
    pub include_liveries: bool,
    pub item_liveries: Option<bool>,
    pub apply_blacklist: bool,
    pub preserve_installed_patches: bool,
    pub crc_workers: Option<usize>,
}
impl Default for CheckOptions {
    fn default() -> Self {
        Self {
            metadata_only: false,
            include_liveries: true,
            item_liveries: None,
            apply_blacklist: true,
            preserve_installed_patches: true,
            crc_workers: None,
        }
    }
}

#[derive(Debug)]
pub(crate) struct CheckedVersion {
    pub(crate) remote: String,
    pub(crate) name: Option<String>,
    pub(crate) locked: bool,
    pub(crate) has_update: bool,
}

pub(crate) async fn check_local_version(
    client: &reqwest::Client,
    root: &Path,
    target: &Path,
    item_type: &str,
    use_beta: Option<bool>,
    preferences: CheckOptions,
) -> Result<Option<CheckedVersion>> {
    if preferences.metadata_only {
        return check_version_metadata(client, target, item_type, use_beta, preferences).await;
    }
    let options = SkunkUpdateOptions {
        use_beta,
        include_liveries: preferences.include_liveries,
        item_liveries: preferences.item_liveries,
        apply_blacklist: preferences.apply_blacklist,
        preserve_installed_patches: Some(preferences.preserve_installed_patches),
        crc_workers: preferences.crc_workers,
        ..Default::default()
    };
    let target = target.canonicalize()?;
    let folder = target.file_name().unwrap_or_default().to_string_lossy();
    Ok(
        check_files(root, &target, client, item_type, &folder, options, None)
            .await?
            .map(|plan| CheckedVersion {
                name: plan.product_name,
                remote: plan.remote_version.unwrap_or_default(),
                locked: plan.remote_locked,
                has_update: plan.has_update,
            }),
    )
}

/// Resolve the selected depot and its version without inspecting any payload files.
/// Manual checks and update plans still use the complete manifest/CRC path.
async fn check_version_metadata(
    client: &reqwest::Client,
    target: &Path,
    item_type: &str,
    use_beta: Option<bool>,
    preferences: CheckOptions,
) -> Result<Option<CheckedVersion>> {
    let target = target.canonicalize()?;
    let control = TaskControl::new();
    let _operation = running::Operation::begin(&target, &control).await?;
    let guard = patches::reserve(item_type, &target)?;
    let preserve = guard.is_some() && preferences.preserve_installed_patches;
    let protected = patches::Protection::at_target(&target, preserve)?;
    let read_only = protected.protects_channel_state();
    let local = channels::read_config(&target, use_beta, read_only)?;
    let depot = tokio::select! {
        result = resolve_remote_depot(client, &local) => result?,
        _ = running::cancelled(&control) => anyhow::bail!("Addon update scan cancelled by user"),
    };
    let Some(depot) = depot else {
        return Ok(None);
    };
    let local = if read_only {
        local
    } else {
        channels::reconcile(&target, &local, &depot.url, &depot.config)?
    };
    let keep_version = local.cfg_path.strip_prefix(&target).is_ok_and(|path| {
        protected.contains(&path.to_string_lossy().replace('\\', "/"))
    });
    let has_update = !depot.config.locked
        && !keep_version
        && local.version.as_deref() != Some(depot.config.version.as_str());
    Ok(Some(CheckedVersion {
        remote: depot.config.version,
        name: local.name,
        locked: depot.config.locked,
        has_update,
    }))
}

pub(crate) async fn check_depot_version(
    client: &reqwest::Client,
    base_url: &str,
) -> Result<Option<(String, bool)>> {
    Ok(fetch_remote_config(client, base_url)
        .await?
        .map(|config| (config.version, config.locked)))
}

async fn prepare_update_context(
    target_path: &Path,
    use_beta: Option<bool>,
    expected_module: Option<&str>,
    preserve_patches: bool,
) -> Result<PreparedUpdate> {
    let client = update_client(Duration::from_secs(20))?;
    inspect_depot(
        &client,
        target_path,
        use_beta,
        expected_module,
        preserve_patches,
    )
    .await?
    .context("SkunkCrafts Main depot configuration was not found")
}

async fn inspect_depot(
    client: &reqwest::Client,
    target_path: &Path,
    use_beta: Option<bool>,
    expected_module: Option<&str>,
    preserve_patches: bool,
) -> Result<Option<PreparedUpdate>> {
    let mut protected = patches::Protection::at_target(target_path, preserve_patches)?;
    let read_only_channels = protected.protects_channel_state();
    let local = channels::read_config(target_path, use_beta, read_only_channels)?;
    let Some(depot) = resolve_remote_depot(client, &local).await? else {
        return Ok(None);
    };
    let was_main = local.selected.is_none() && same_depot(&depot.url, &local.main_url);
    let content_url = if was_main && !depot.config.locked {
        match depot.config.module.as_deref() {
            Some(module) => resolve_module_url(
                depot.config.zone.as_deref().or(local.main_zone.as_deref()),
                module,
            )?,
            None => depot.url.clone(),
        }
    } else {
        depot.url.clone()
    };
    if expected_module.is_some_and(|expected| !same_depot(expected, &content_url)) {
        return Err(anyhow!(CHANNEL_CHANGED));
    }
    let mut local = if read_only_channels {
        local
    } else {
        channels::reconcile(target_path, &local, &depot.url, &depot.config)?
    };
    let mut manifest = if depot.config.locked {
        RemoteManifest::default()
    } else {
        fetch_remote_manifest(client, &content_url, &depot.config).await?
    };
    let notes = if depot.config.locked {
        None
    } else {
        metadata::notes(client, &content_url, &depot.config, &mut manifest).await
    };
    let mut offers = Vec::new();
    if preserve_patches {
        protected.include_members(target_path, &manifest)?;
    }
    for entry in manifest.whitelist.iter().filter(|_| !read_only_channels) {
        let Some(alias) = channels::tester_filename(&entry.path) else {
            continue;
        };
        let url = join_url(&content_url, &entry.path)?;
        if let Some(text) = fetch_text_optional(client, &url, ("v", &depot.config.version)).await? {
            if entry.crc32 >= 0 && i64::from(crc32fast::hash(text.as_bytes())) != entry.crc32 {
                anyhow::bail!("CRC mismatch for channel file '{}'", entry.path);
            }
            offers.push((alias.to_owned(), parse_cfg_lines(&text)));
        }
    }
    if !offers.is_empty() {
        local = channels::accept_offers(target_path, &local, &offers)?;
    }
    let active_channel = if was_main {
        local.choices().map(|c| c.main_label)
    } else {
        local
            .selected
            .as_ref()
            .map(|c| c.name.clone())
            .or(depot.channel)
    };
    Ok(Some(PreparedUpdate {
        local,
        remote: depot.config,
        notes,
        manifest,
        module_url: content_url,
        active_channel,
        target_path: target_path.to_path_buf(),
        protected,
        read_only_channels,
    }))
}

async fn resolve_remote_depot(
    client: &reqwest::Client,
    local: &LocalConfig,
) -> Result<Option<RemoteDepot>> {
    if local.disabled {
        anyhow::bail!("Online updates are disabled for this add-on");
    }
    if let Some(channel) = &local.selected {
        let mut url = channel.url.clone();
        let mut config = fetch_remote_config(client, &url).await?.with_context(|| {
            format!("SkunkCrafts channel '{}' depot was not found", channel.name)
        })?;
        // A selected public depot can advertise its own move, independently of Main.
        if channel.public && !config.locked {
            if let Some(next) = config.public_channels.get(&channel.name) {
                if !same_depot(next, &url) && !same_depot(next, &local.main_url) {
                    let next_config =
                        fetch_remote_config(client, next).await?.with_context(|| {
                            format!(
                                "SkunkCrafts channel '{}' moved to a depot that was not found",
                                channel.name
                            )
                        })?;
                    url = next.clone();
                    config = next_config;
                }
            }
        }
        let label = Some(channel.name.clone());
        return Ok(Some(RemoteDepot {
            url,
            channel: label,
            config,
        }));
    }

    if let Some(config) = fetch_remote_config(client, &local.main_url).await? {
        let channel = config.main_name.clone().or_else(|| {
            local
                .main_name
                .clone()
                .or_else(|| (!config.public_channels.is_empty()).then(|| "Main".to_owned()))
        });
        return Ok(Some(RemoteDepot {
            url: local.main_url.clone(),
            channel,
            config,
        }));
    }

    // The publishing guide permits fallback to the first public channel only
    // when Main returns 404. Private selections and other errors stay on their depot.
    {
        if let Some(channel) = local.channels.values().find(|channel| channel.public) {
            let url = &channel.url;
            let config = fetch_remote_config(client, url).await?.with_context(|| {
                format!(
                    "SkunkCrafts public channel '{}' depot was not found",
                    channel.name
                )
            })?;
            return Ok(Some(RemoteDepot {
                url: url.clone(),
                channel: Some(channel.name.clone()),
                config,
            }));
        }
    }
    Ok(None)
}

async fn fetch_remote_config(
    client: &reqwest::Client,
    base_url: &str,
) -> Result<Option<RemoteConfig>> {
    let cfg_url = join_url(base_url, REMOTE_CFG_FILE)?;
    let timestamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .to_string();
    let Some(content) = fetch_text_optional(client, &cfg_url, ("t", &timestamp)).await? else {
        return Ok(None);
    };

    let mut map = parse_cfg_lines(&content);
    let public_channels = public_channels(&map);
    validate_config_fields(&map, "Remote")?;
    let version = map.remove("version").unwrap_or_default();
    let zone = map.remove("zone").filter(|v| !v.is_empty());
    let module = map.remove("module").filter(|v| !v.is_empty());
    let name = map.remove("name").filter(|v| !v.is_empty());
    let main_name = map.remove("main_name").filter(|v| !v.is_empty());
    let protocol = map
        .get("protocol")
        .filter(|v| !v.is_empty())
        .map(|v| {
            v.parse::<u32>()
                .context("Invalid SkunkCrafts depot protocol")
        })
        .transpose()?
        .unwrap_or(1);
    let locked = map
        .get("locked")
        .and_then(|v| parse_bool(v))
        .unwrap_or(false);

    if let Some(module_value) = module.as_deref() {
        if module_value.contains("://") {
            ensure_http_or_https(module_value)?;
        } else if zone.is_some() {
            let _ = resolve_module_url(zone.as_deref(), module_value)?;
        }
    }

    Ok(Some(RemoteConfig {
        version,
        locked,
        zone,
        module,
        name,
        main_name,
        public_channels,
        changelog: map.remove("changelog").filter(|name| !name.is_empty()),
        readme: map.remove("readme").filter(|name| !name.is_empty()),
        channel_name: map.remove("channel"),
        member_fields: ["pack", "member", "pack_name", "pack_members"]
            .into_iter()
            .filter_map(|key| map.remove(key).map(|v| (key.to_owned(), v)))
            .collect(),
        protocol,
    }))
}

async fn fetch_remote_manifest(
    client: &reqwest::Client,
    base_url: &str,
    config: &RemoteConfig,
) -> Result<RemoteManifest> {
    let version = ("v", config.version.as_str());
    let combined = config.protocol >= 2;
    let file_list = if combined {
        REMOTE_MANIFEST_FILE
    } else {
        REMOTE_WHITELIST_FILE
    };
    let url = join_url(base_url, file_list)?;
    let text = fetch_text_optional(client, &url, version)
        .await?
        .with_context(|| format!("Required SkunkCrafts file '{file_list}' was not found"))?;
    let mut warnings = Vec::new();
    let (whitelist, mut sizes) = parse_file_list(&text, combined, &mut warnings)?;

    if !combined {
        // The publisher applies its local ignorelist and oncelist when building the
        // whitelist, omitting ignored files and marking install-once files with CRC -1.
        let url = join_url(base_url, REMOTE_SIZESLIST_FILE)?;
        if let Some(text) = fetch_text_optional(client, &url, version).await? {
            sizes = parse_sizes_list(&text, &mut warnings);
        }
    }

    let url = join_url(base_url, REMOTE_BLACKLIST_FILE)?;
    let mut blacklist = fetch_text_optional(client, &url, version)
        .await?
        .map(|text| parse_path_set(&text, &mut warnings))
        .unwrap_or_default();
    if !blacklist.is_empty() {
        // A file still shipped by the depot takes priority over a stale deletion entry.
        let published: HashSet<_> = whitelist
            .iter()
            .map(|entry| crate::patch::patch_asset_key(&entry.path))
            .collect();
        blacklist.retain(|path| !published.contains(&crate::patch::patch_asset_key(path)));
    }

    Ok(RemoteManifest {
        whitelist,
        sizes,
        blacklist,
        warnings,
    })
}

/// Probe whether the server supports HTTP Range requests.
/// Returns `Some(content_length)` if supported, `None` otherwise.
async fn probe_range_support(client: &reqwest::Client, url: &str) -> Result<Option<u64>> {
    let resp = client
        .head(url)
        .send()
        .await
        .with_context(|| format!("HEAD request failed for '{}'", url))?;

    if !resp.status().is_success() {
        return Ok(None);
    }

    let accepts_ranges = resp
        .headers()
        .get("accept-ranges")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_lowercase())
        .unwrap_or_default();

    if accepts_ranges.contains("bytes") {
        let content_length = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        Ok(content_length)
    } else {
        Ok(None)
    }
}

fn content_download_status_is_retryable(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::REQUEST_TIMEOUT
        || status == reqwest::StatusCode::TOO_EARLY
        || status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error()
}

fn content_download_retry_delay(failed_attempt: usize) -> Duration {
    let exponent = failed_attempt.saturating_sub(1).min(6) as u32;
    let millis = CONTENT_DOWNLOAD_RETRY_BASE_DELAY_MS.saturating_mul(1u64 << exponent);
    Duration::from_millis(millis.min(CONTENT_DOWNLOAD_RETRY_MAX_DELAY_MS))
}

async fn sleep_before_content_download_retry(
    delay: Duration,
    task_control: Option<&TaskControl>,
) -> Result<()> {
    if task_control.is_none() {
        tokio::time::sleep(delay).await;
        return Ok(());
    }

    let deadline = Instant::now() + delay;
    loop {
        ensure_not_cancelled(task_control, "install")?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        tokio::time::sleep(remaining.min(Duration::from_millis(CONTENT_DOWNLOAD_CANCEL_POLL_MS)))
            .await;
    }
}

async fn schedule_content_download_retry(
    operation: &str,
    url: &str,
    failed_attempt: usize,
    error: &anyhow::Error,
    task_control: Option<&TaskControl>,
) -> Result<bool> {
    if failed_attempt >= CONTENT_DOWNLOAD_MAX_ATTEMPTS {
        return Ok(false);
    }

    let delay = content_download_retry_delay(failed_attempt);
    crate::logger::log_info(
        &format!(
            "Retrying content download {} from '{}' after attempt {}/{} in {} ms: {}",
            operation,
            url,
            failed_attempt,
            CONTENT_DOWNLOAD_MAX_ATTEMPTS,
            delay.as_millis(),
            error
        ),
        Some(CONTENT_DOWNLOAD_LOG_CONTEXT),
    );
    sleep_before_content_download_retry(delay, task_control).await?;
    Ok(true)
}

async fn read_content_download_response(
    response: reqwest::Response,
    expected_bytes: Option<u64>,
    task_control: Option<&TaskControl>,
    chunk_progress_callback: &Option<Arc<dyn Fn(String, u64) + Send + Sync>>,
    rel_path: &str,
    operation: &str,
    url: &str,
    progress_high_water: &mut u64,
) -> Result<Vec<u8>> {
    let capacity = expected_bytes
        .and_then(|size| usize::try_from(size.min(CONTENT_DOWNLOAD_PREALLOCATE_MAX_BYTES)).ok())
        .unwrap_or(0);
    let mut data = Vec::with_capacity(capacity);
    let mut stream = response.bytes_stream();
    while let Some(next_chunk) = stream.next().await {
        ensure_not_cancelled(task_control, "install")?;
        let chunk = next_chunk
            .with_context(|| format!("Failed to stream {} for '{}'", operation.trim(), url))?;
        data.extend_from_slice(&chunk);

        let received = data.len() as u64;
        let reportable_received = expected_bytes
            .map(|expected| received.min(expected))
            .unwrap_or(received);
        if reportable_received > *progress_high_water {
            let delta = reportable_received - *progress_high_water;
            *progress_high_water = reportable_received;
            if let Some(callback) = chunk_progress_callback.as_ref() {
                callback(rel_path.to_string(), delta);
            }
        }
    }

    if let Some(expected) = expected_bytes {
        let actual = data.len() as u64;
        if actual != expected {
            return Err(anyhow!(
                "Downloaded size mismatch for {} from '{}': expected {}, got {}",
                operation,
                url,
                expected,
                actual
            ));
        }
    }

    Ok(data)
}

#[derive(Clone, Copy)]
struct ContentDownloadContext<'a> {
    client: &'a reqwest::Client,
    url: &'a str,
    expected_file_bytes: Option<u64>,
    semaphore: &'a Semaphore,
    task_control: Option<&'a TaskControl>,
    progress_callback: &'a Option<Arc<dyn Fn(String, u64) + Send + Sync>>,
    rel_path: &'a str,
}

async fn download_file_single_with_retry(context: ContentDownloadContext<'_>) -> Result<Vec<u8>> {
    let mut progress_high_water = 0u64;

    for attempt in 1..=CONTENT_DOWNLOAD_MAX_ATTEMPTS {
        ensure_not_cancelled(context.task_control, "install")?;
        let permit = context
            .semaphore
            .acquire()
            .await
            .map_err(|_| anyhow!("Semaphore closed"))?;
        let response = match context.client.get(context.url).send().await {
            Ok(response) => response,
            Err(request_error) => {
                drop(permit);
                let error = anyhow!("request failed: {}", request_error);
                if schedule_content_download_retry(
                    &format!("for '{}'", context.rel_path),
                    context.url,
                    attempt,
                    &error,
                    context.task_control,
                )
                .await?
                {
                    continue;
                }
                return Err(error.context(format!(
                    "Failed to download '{}' after {} attempts",
                    context.url, attempt
                )));
            }
        };

        let status = response.status();
        if !status.is_success() {
            drop(permit);
            let error = anyhow!("HTTP {}", status);
            if content_download_status_is_retryable(status)
                && schedule_content_download_retry(
                    &format!("for '{}'", context.rel_path),
                    context.url,
                    attempt,
                    &error,
                    context.task_control,
                )
                .await?
            {
                continue;
            }
            if content_download_status_is_retryable(status) {
                return Err(error.context(format!(
                    "Failed to download '{}' after {} attempts",
                    context.url, attempt
                )));
            }
            return Err(anyhow!(
                "Download failed for '{}': HTTP {}",
                context.url,
                status
            ));
        }

        let result = read_content_download_response(
            response,
            context.expected_file_bytes,
            context.task_control,
            context.progress_callback,
            context.rel_path,
            "response body",
            context.url,
            &mut progress_high_water,
        )
        .await;
        drop(permit);

        match result {
            Ok(data) => return Ok(data),
            Err(error) if is_cancelled_error(&error) => return Err(error),
            Err(error) => {
                if schedule_content_download_retry(
                    &format!("for '{}'", context.rel_path),
                    context.url,
                    attempt,
                    &error,
                    context.task_control,
                )
                .await?
                {
                    continue;
                }
                return Err(error.context(format!(
                    "Failed to download '{}' after {} attempts",
                    context.url, attempt
                )));
            }
        }
    }

    unreachable!("content download retry loop always returns")
}

async fn download_chunk_with_retry(
    context: ContentDownloadContext<'_>,
    index: usize,
    start: u64,
    end: u64,
) -> Result<(usize, Vec<u8>, bool)> {
    let expected_chunk_bytes = end.saturating_sub(start).saturating_add(1);
    let mut progress_high_water = 0u64;

    for attempt in 1..=CONTENT_DOWNLOAD_MAX_ATTEMPTS {
        ensure_not_cancelled(context.task_control, "install")?;
        let permit = context
            .semaphore
            .acquire()
            .await
            .map_err(|_| anyhow!("Semaphore closed"))?;
        let range_header = format!("bytes={}-{}", start, end);
        let response = match context
            .client
            .get(context.url)
            .header("Range", &range_header)
            .send()
            .await
        {
            Ok(response) => response,
            Err(request_error) => {
                drop(permit);
                let error = anyhow!("request failed: {}", request_error);
                if schedule_content_download_retry(
                    &format!("chunk {}", index),
                    context.url,
                    attempt,
                    &error,
                    context.task_control,
                )
                .await?
                {
                    continue;
                }
                return Err(error.context(format!(
                    "Failed to download chunk {} of '{}' after {} attempts",
                    index, context.url, attempt
                )));
            }
        };

        let status = response.status();
        if status == reqwest::StatusCode::OK && index > 0 {
            return Ok((index, Vec::new(), true));
        }

        if status != reqwest::StatusCode::PARTIAL_CONTENT && status != reqwest::StatusCode::OK {
            drop(permit);
            let error = anyhow!("HTTP {}", status);
            if content_download_status_is_retryable(status)
                && schedule_content_download_retry(
                    &format!("chunk {}", index),
                    context.url,
                    attempt,
                    &error,
                    context.task_control,
                )
                .await?
            {
                continue;
            }
            if content_download_status_is_retryable(status) {
                return Err(error.context(format!(
                    "Failed to download chunk {} of '{}' after {} attempts",
                    index, context.url, attempt
                )));
            }
            return Err(anyhow!(
                "Download failed for '{}' chunk {}: HTTP {}",
                context.url,
                index,
                status
            ));
        }

        let is_full_body_fallback = status == reqwest::StatusCode::OK;
        let expected_bytes = if is_full_body_fallback {
            context
                .expected_file_bytes
                .ok_or_else(|| anyhow!("Missing expected file size for chunked download"))?
        } else {
            expected_chunk_bytes
        };
        let operation = if is_full_body_fallback {
            "response body".to_string()
        } else {
            format!("chunk {}", index)
        };
        let result = read_content_download_response(
            response,
            Some(expected_bytes),
            context.task_control,
            context.progress_callback,
            context.rel_path,
            &operation,
            context.url,
            &mut progress_high_water,
        )
        .await;
        drop(permit);

        match result {
            Ok(data) => return Ok((index, data, is_full_body_fallback)),
            Err(error) if is_cancelled_error(&error) => return Err(error),
            Err(error) => {
                if schedule_content_download_retry(
                    &format!("chunk {}", index),
                    context.url,
                    attempt,
                    &error,
                    context.task_control,
                )
                .await?
                {
                    continue;
                }
                return Err(error.context(format!(
                    "Failed to download chunk {} of '{}' after {} attempts",
                    index, context.url, attempt
                )));
            }
        }
    }

    unreachable!("content chunk retry loop always returns")
}

/// Download a single file using multiple concurrent HTTP Range connections.
/// Each chunk acquires a permit from the semaphore before downloading.
async fn download_file_chunked(
    client: &reqwest::Client,
    url: &str,
    file_size: u64,
    num_chunks: usize,
    semaphore: &Arc<Semaphore>,
    task_control: &Option<TaskControl>,
    chunk_progress_callback: &Option<Arc<dyn Fn(String, u64) + Send + Sync>>,
    rel_path: &str,
) -> Result<Vec<u8>> {
    if file_size == 0 {
        return Err(anyhow!("Cannot split an empty download into chunks"));
    }
    if num_chunks == 0 || num_chunks as u64 > file_size {
        return Err(anyhow!(
            "Invalid chunk count {} for a {} byte download",
            num_chunks,
            file_size
        ));
    }

    let chunk_size = file_size / num_chunks as u64;
    let mut ranges: Vec<(u64, u64)> = Vec::with_capacity(num_chunks);
    for i in 0..num_chunks {
        let start = i as u64 * chunk_size;
        let end = if i == num_chunks - 1 {
            file_size - 1
        } else {
            (i as u64 + 1) * chunk_size - 1
        };
        ranges.push((start, end));
    }

    let mut handles = Vec::with_capacity(num_chunks);
    for (idx, (start, end)) in ranges.iter().enumerate() {
        let client = client.clone();
        let url = url.to_string();
        let semaphore = Arc::clone(semaphore);
        let task_control = task_control.clone();
        let chunk_progress_callback = chunk_progress_callback.clone();
        let rel_path = rel_path.to_string();
        let start = *start;
        let end = *end;

        let handle = tokio::spawn(async move {
            download_chunk_with_retry(
                ContentDownloadContext {
                    client: &client,
                    url: &url,
                    expected_file_bytes: Some(file_size),
                    semaphore: &semaphore,
                    task_control: task_control.as_ref(),
                    progress_callback: &chunk_progress_callback,
                    rel_path: &rel_path,
                },
                idx,
                start,
                end,
            )
            .await
        });

        handles.push(handle);
    }

    let mut chunks: Vec<(usize, Vec<u8>)> = Vec::with_capacity(num_chunks);
    let mut full_body_fallback = false;

    let mut first_error = None;
    for handle in handles {
        match handle.await {
            Ok(Ok((idx, data, is_fallback))) => {
                if is_fallback {
                    full_body_fallback = true;
                }
                chunks.push((idx, data));
            }
            Ok(Err(error)) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(anyhow!("Chunk download task panicked: {}", error));
                }
            }
        }
    }

    if let Some(error) = first_error {
        return Err(error);
    }

    if full_body_fallback {
        // Find the first chunk's data (which has the complete body)
        chunks.sort_by_key(|(idx, _)| *idx);
        if let Some((_, data)) = chunks
            .into_iter()
            .find(|(idx, data)| *idx == 0 && !data.is_empty())
        {
            return Ok(data);
        }
        return Err(anyhow!("Range fallback failed: no data from first chunk"));
    }

    // Concatenate chunks in order
    chunks.sort_by_key(|(idx, _)| *idx);
    let total_size = chunks.iter().map(|(_, d)| d.len()).sum();
    let mut result = Vec::with_capacity(total_size);
    for (_, data) in chunks {
        result.extend_from_slice(&data);
    }

    Ok(result)
}

struct ContentDownloadBatchConfig<'a> {
    expected_crc: &'a HashMap<String, i64>,
    parallel_downloads: usize,
    task_control: Option<TaskControl>,
    chunk_progress_callback: Option<Arc<dyn Fn(String, u64) + Send + Sync>>,
    file_completed_callback: Option<Arc<dyn Fn(String) + Send + Sync>>,
    file_sizes: &'a HashMap<String, u64>,
    chunked_enabled: bool,
    threads_per_task: usize,
    total_threads: usize,
}

async fn download_files(
    base_url: &str,
    paths: &[String],
    config: ContentDownloadBatchConfig<'_>,
    mut install: impl FnMut(&str, &[u8]) -> Result<()>,
) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }

    let ContentDownloadBatchConfig {
        expected_crc,
        parallel_downloads,
        task_control,
        chunk_progress_callback,
        file_completed_callback,
        file_sizes,
        chunked_enabled,
        threads_per_task,
        total_threads,
    } = config;

    let client = update_client(Duration::from_secs(30))?;

    let base = base_url.trim_end_matches('/').to_string();
    let expected_crc = Arc::new(expected_crc.clone());

    // Probe Range support once using first file URL
    let range_supported = if chunked_enabled && threads_per_task > 1 {
        if let Some(first_path) = paths.first() {
            let probe_url = join_url(&base, first_path)?;
            matches!(
                probe_range_support(&client, probe_url.as_str()).await,
                Ok(Some(_))
            )
        } else {
            false
        }
    } else {
        false
    };

    let semaphore = Arc::new(Semaphore::new(total_threads));
    let file_sizes = Arc::new(file_sizes.clone());

    let stream = stream::iter(paths.iter().cloned()).map(|rel_path| {
        let client = client.clone();
        let base = base.clone();
        let expected_crc = Arc::clone(&expected_crc);
        let task_control = task_control.clone();
        let chunk_progress_callback = chunk_progress_callback.clone();
        let semaphore = Arc::clone(&semaphore);
        let file_sizes = Arc::clone(&file_sizes);
        async move {
            ensure_not_cancelled(task_control.as_ref(), "install")?;
            let url = join_url(&base, &rel_path)?;

            let file_size = file_sizes.get(&rel_path).copied().unwrap_or(0);
            let use_chunked = chunked_enabled
                && range_supported
                && threads_per_task > 1
                && file_size >= CHUNKED_DOWNLOAD_MIN_SIZE;

            for attempt in 1..=3 {
                ensure_not_cancelled(task_control.as_ref(), "install")?;
                let data = if use_chunked {
                    download_file_chunked(
                        &client,
                        url.as_str(),
                        file_size,
                        threads_per_task,
                        &semaphore,
                        &task_control,
                        &chunk_progress_callback,
                        &rel_path,
                    )
                    .await?
                } else {
                    download_file_single_with_retry(ContentDownloadContext {
                        client: &client,
                        url: url.as_str(),
                        expected_file_bytes: file_sizes.get(&rel_path).copied(),
                        semaphore: &semaphore,
                        task_control: task_control.as_ref(),
                        progress_callback: &chunk_progress_callback,
                        rel_path: &rel_path,
                    })
                    .await?
                };
                if let Some(expected) = expected_crc.get(&rel_path).copied().filter(|n| *n >= 0) {
                    let actual = i64::from(crc32fast::hash(&data));
                    if actual != expected {
                        if attempt < 3 {
                            continue;
                        }
                        anyhow::bail!(
                            "CRC mismatch for '{rel_path}': expected {expected}, got {actual}"
                        );
                    }
                }
                return Ok((rel_path, data));
            }
            unreachable!("the final checksum mismatch returns an error")
        }
    });

    let mut buffered = stream.buffer_unordered(parallel_downloads);
    while let Some(item) = buffered.next().await {
        let (path, data) = item?;
        install(&path, &data)?;
        if let Some(cb) = &file_completed_callback {
            cb(path);
        }
    }

    Ok(())
}

fn write_file_atomic(destination: &Path, bytes: &[u8], allow_in_use: bool) -> Result<()> {
    let parent = destination
        .parent()
        .context("Missing destination directory")?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(old) = destination.metadata() {
            file.as_file().set_permissions(old.permissions())?;
        } else if destination
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("xpl"))
        {
            file.as_file()
                .set_permissions(fs::Permissions::from_mode(0o755))?;
        }
    }
    match file.persist(destination) {
        Ok(_) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if allow_in_use
                && is_plugin_binary(destination)
                && matches!(error.error.raw_os_error(), Some(5 | 32 | 33)) =>
        {
            let backup = plugin_backup(destination);
            if backup.exists() {
                anyhow::bail!(
                    "Close X-Plane to release the previous copy of '{}'",
                    destination.display()
                );
            }
            fs::rename(destination, &backup).context("Close X-Plane to release this plugin")?;
            if let Err(write_error) = error.file.persist(destination) {
                fs::rename(&backup, destination).context("Could not restore the in-use plugin")?;
                return Err(write_error.into());
            }
            Ok(())
        }
        Err(error) => {
            let _ = allow_in_use;
            Err(error).with_context(|| format!("Failed to replace '{}'", destination.display()))
        }
    }
}

#[cfg(windows)]
fn is_plugin_binary(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("xpl"))
}

#[cfg(windows)]
fn plugin_backup(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".skuold");
    PathBuf::from(name)
}

fn update_local_cfg_fields(cfg: &Path, remote: &RemoteConfig) -> Result<()> {
    channels::edit_fields(cfg, &[("version", Some(&remote.version))])
}

fn normalize_manifest_path(path: &str) -> Result<String> {
    let mut normalized = path.trim().replace('\\', "/");
    while normalized.starts_with("./") {
        normalized = normalized[2..].to_string();
    }
    if normalized.starts_with('/') {
        anyhow::bail!("An add-on file must have a relative path: {path}");
    }
    if normalized.is_empty() {
        return Err(anyhow!("Path is empty"));
    }

    let mut parts: Vec<String> = Vec::new();
    for comp in normalized.split('/') {
        let seg = comp.trim();
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(anyhow!("Path traversal is not allowed: {}", path));
        }
        if seg.contains(':') {
            return Err(anyhow!("Absolute paths are not allowed: {}", path));
        }
        parts.push(seg.to_string());
    }

    if parts.is_empty() {
        return Err(anyhow!("Path is empty"));
    }

    Ok(parts.join("/"))
}

fn resolve_entry_path(target_root: &Path, rel_path: &str) -> Result<PathBuf> {
    available_content_path(target_root, rel_path, None)?
        .context("SkunkCrafts cannot access an aircraft patch record or recovery file")
}

fn available_content_path(
    target_root: &Path,
    rel_path: &str,
    protected: Option<&patches::Protection>,
) -> Result<Option<PathBuf>> {
    let normalized = normalize_manifest_path(rel_path)?;
    let unavailable = |path: &str| {
        path.split('/')
            .any(crate::patch_activity::is_internal_component)
            || protected.is_some_and(|p| p.contains(path))
    };
    if unavailable(&normalized) {
        return Ok(None);
    }
    let path = target_root.join(normalized);
    // Resolve directory links too, including when the requested file is missing.
    let canonical_root = target_root.canonicalize()?;
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(_) => {
                let resolved = ancestor.canonicalize()?;
                let mut relative = resolved
                    .strip_prefix(&canonical_root)
                    .context("Add-on path escapes the target folder")?
                    .to_path_buf();
                if ancestor != path {
                    relative.push(path.strip_prefix(ancestor)?);
                }
                if unavailable(&relative.to_string_lossy().replace('\\', "/")) {
                    return Ok(None);
                }
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(Some(path))
}

fn is_livery_path(rel_path: &str) -> bool {
    let lower = rel_path.to_lowercase();
    lower.starts_with("liveries/")
}

fn resolve_module_url(zone: Option<&str>, module: &str) -> Result<String> {
    let module_value = module.trim();
    if module_value.is_empty() {
        return Err(anyhow!("Missing 'module|' value"));
    }

    if ensure_http_or_https(module_value).is_ok() {
        let mut url = Url::parse(module_value)?;
        if url.host_str() == Some("72.2.11.34") && url.port() == Some(8080) {
            url.set_host(Some("updates.thranda.org"))?;
            url.set_port(None)
                .map_err(|_| anyhow!("Invalid Thranda depot address"))?;
            return Ok(url.to_string());
        }
        return Ok(module_value.to_string());
    }

    let zone_value = zone
        .map(|z| z.trim())
        .filter(|z| !z.is_empty())
        .ok_or_else(|| {
            anyhow!(
                "Module '{}' is not an absolute URL and no valid 'zone|' was provided",
                module_value
            )
        })?;
    if ensure_http_or_https(zone_value).is_ok() {
        return join_url(zone_value, module_value);
    }

    // Older SkunkCrafts depots use a CDN zone name instead of a full URL.
    if zone_value.eq_ignore_ascii_case("custom")
        || zone_value.len() > 59
        || zone_value.starts_with('-')
        || zone_value.ends_with('-')
        || !zone_value
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
    {
        return Err(anyhow!(
            "Invalid SkunkCrafts zone '{zone_value}' for a relative module"
        ));
    }
    join_url(
        &format!("http://{}-ccd.kxcdn.com/", zone_value.to_ascii_lowercase()),
        module_value,
    )
}

fn compute_file_crc32(path: &Path, buffer: &mut [u8]) -> Result<u32> {
    let mut file = fs::File::open(path)
        .with_context(|| format!("Failed to open file '{}' for CRC32", path.display()))?;
    let mut hasher = Hasher::new();
    loop {
        let n = file.read(buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }

    Ok(hasher.finalize())
}

fn validate_config_fields(fields: &HashMap<String, String>, source: &str) -> Result<()> {
    for key in ["name", "module", "version"] {
        if !fields.contains_key(key) {
            anyhow::bail!("{source} SkunkCrafts configuration is missing '{key}|'");
        }
    }
    Ok(())
}

pub(crate) fn parse_cfg_lines(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for raw_line in content.trim_start_matches('\u{feff}').lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('|') {
            let k = k.trim();
            let lower = k.to_ascii_lowercase();
            let key = if let Some(name) = lower.strip_prefix("channel.") {
                format!("channel.{}", &k[k.len() - name.len()..])
            } else {
                lower
            };
            let value = v.trim().to_string();
            if !key.is_empty() {
                map.insert(key, value);
            }
        }
    }
    map
}

fn parse_file_list(
    content: &str,
    combined: bool,
    warnings: &mut Vec<String>,
) -> Result<(Vec<WhitelistEntry>, HashMap<String, u64>)> {
    let mut files = BTreeMap::new();
    let mut sizes = HashMap::new();
    let mut rows = 0;
    for line in content
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
    {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        rows += 1;
        let Some((raw_path, metadata)) = line.split_once('|') else {
            warnings.push(format!(
                "Skipped malformed SkunkCrafts file list entry '{line}'"
            ));
            continue;
        };
        let path = match normalize_manifest_path(raw_path) {
            Ok(path) => path,
            Err(error) => {
                warnings.push(format!(
                    "Skipped unsafe file list path '{raw_path}': {error}"
                ));
                continue;
            }
        };
        let (raw_crc, size) = if combined {
            let Some((crc, size)) = metadata.split_once('|') else {
                warnings.push(format!("Skipped manifest entry '{path}' with no size"));
                continue;
            };
            let Ok(size) = size.trim().parse::<u64>() else {
                warnings.push(format!("Skipped manifest entry '{path}' with invalid size"));
                continue;
            };
            (crc, Some(size))
        } else {
            (metadata, None)
        };
        let Ok(crc32) = raw_crc.trim().parse::<i64>() else {
            warnings.push(format!("Skipped file list entry '{path}' with invalid CRC"));
            continue;
        };
        if crc32 != -1 && u32::try_from(crc32).is_err() {
            warnings.push(format!(
                "Skipped file list entry '{path}' with unsupported CRC"
            ));
            continue;
        }
        if let Some(size) = size {
            sizes.insert(path.clone(), size);
        }
        files.insert(path, crc32);
    }
    if rows != 0 && files.is_empty() {
        return Err(anyhow!("SkunkCrafts file list contains no valid entries"));
    }
    let whitelist = files
        .into_iter()
        .map(|(path, crc32)| WhitelistEntry { path, crc32 })
        .collect();
    Ok((whitelist, sizes))
}

fn parse_path_set(content: &str, warnings: &mut Vec<String>) -> HashSet<String> {
    let mut set = HashSet::new();
    for raw_line in content.trim_start_matches('\u{feff}').lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let path_raw = line.split('|').next().unwrap_or(line);
        match normalize_manifest_path(path_raw) {
            Ok(path) => {
                set.insert(path);
            }
            Err(e) => {
                warnings.push(format!(
                    "Skipped unsafe list path '{}': {}",
                    path_raw.trim(),
                    e
                ));
            }
        }
    }
    set
}

fn parse_sizes_list(content: &str, warnings: &mut Vec<String>) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    for raw_line in content.trim_start_matches('\u{feff}').lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (path_raw, size_raw) = match line.split_once('|') {
            Some(parts) => parts,
            None => {
                warnings.push(format!("Skipped malformed sizeslist line '{}'", line));
                continue;
            }
        };
        let path = match normalize_manifest_path(path_raw) {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!(
                    "Skipped unsafe sizeslist path '{}': {}",
                    path_raw.trim(),
                    e
                ));
                continue;
            }
        };
        let size = match size_raw.trim().parse::<u64>() {
            Ok(v) => v,
            Err(_) => {
                warnings.push(format!(
                    "Skipped sizeslist path '{}' due to invalid size '{}'",
                    path,
                    size_raw.trim()
                ));
                continue;
            }
        };
        map.insert(path, size);
    }
    map
}

fn ensure_http_or_https(url: &str) -> Result<()> {
    let parsed = Url::parse(url).with_context(|| format!("Invalid module URL '{}'", url))?;
    match parsed.scheme() {
        "http" | "https" => Ok(()),
        _ => Err(anyhow!("Only HTTP(S) module URLs are supported")),
    }
}

fn join_url(base_url: &str, path: &str) -> Result<String> {
    ensure_http_or_https(base_url)?;
    let mut base = Url::parse(base_url).with_context(|| format!("Invalid URL '{base_url}'"))?;
    let normalized = normalize_manifest_path(path)?;
    base.path_segments_mut()
        .map_err(|_| anyhow!("URL cannot be used for path segments"))?
        .pop_if_empty()
        .extend(normalized.split('/'));
    base.set_fragment(None);
    Ok(base.to_string())
}

fn parse_bool(value: &str) -> Option<bool> {
    let v = value.trim().to_lowercase();
    match v.as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::thread::{self, JoinHandle};

    struct TestResponse {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    type TestHttpHandler = dyn Fn(&str) -> Option<TestResponse> + Send + Sync + 'static;

    struct TestHttpServer {
        base_url: String,
        address: SocketAddr,
        shutdown: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    }

    impl TestHttpServer {
        fn start(handler: Arc<TestHttpHandler>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind test HTTP server");
            let address = listener.local_addr().expect("read test server address");
            listener
                .set_nonblocking(true)
                .expect("set test server nonblocking");
            let shutdown = Arc::new(AtomicBool::new(false));
            let shutdown_for_thread = Arc::clone(&shutdown);
            let handle = thread::spawn(move || {
                while !shutdown_for_thread.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            if shutdown_for_thread.load(Ordering::SeqCst) {
                                break;
                            }
                            // The listening socket is non-blocking so the server can poll
                            // the shutdown flag. On BSD-derived platforms such as macOS,
                            // accepted sockets may retain that mode, which makes the first
                            // request read race with the client and fail with WouldBlock.
                            // Handle each accepted connection in blocking mode instead.
                            stream
                                .set_nonblocking(false)
                                .expect("set test client blocking");
                            let request = read_http_request(&mut stream);
                            if let Some(response) = handler(&request) {
                                write_http_response(&mut stream, response);
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(error) => panic!("test HTTP server accept failed: {error}"),
                    }
                }
            });

            Self {
                base_url: format!("http://{address}"),
                address,
                shutdown,
                handle: Some(handle),
            }
        }
    }

    impl Drop for TestHttpServer {
        fn drop(&mut self) {
            self.shutdown.store(true, Ordering::SeqCst);
            let _ = TcpStream::connect(self.address);
            if let Some(handle) = self.handle.take() {
                handle.join().expect("join test HTTP server");
            }
        }
    }

    fn read_http_request(stream: &mut TcpStream) -> String {
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("set test request timeout");
        let mut request = Vec::new();
        let mut buffer = [0u8; 1024];
        loop {
            let read = stream.read(&mut buffer).expect("read test HTTP request");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        String::from_utf8(request).expect("test HTTP request is UTF-8")
    }

    fn write_http_response(stream: &mut TcpStream, response: TestResponse) {
        let reason = match response.status {
            200 => "OK",
            206 => "Partial Content",
            404 => "Not Found",
            503 => "Service Unavailable",
            _ => "Test Response",
        };
        let mut head = format!(
            "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
            response.status,
            reason,
            response.body.len()
        );
        for (name, value) in response.headers {
            head.push_str(&format!("{}: {}\r\n", name, value));
        }
        head.push_str("\r\n");
        stream
            .write_all(head.as_bytes())
            .expect("write test response headers");
        stream
            .write_all(&response.body)
            .expect("write test response body");
    }

    fn request_header(request: &str, name: &str) -> Option<String> {
        request.lines().find_map(|line| {
            let (header_name, value) = line.split_once(':')?;
            header_name
                .eq_ignore_ascii_case(name)
                .then(|| value.trim().to_string())
        })
    }

    fn test_response(status: u16, body: impl Into<Vec<u8>>) -> TestResponse {
        TestResponse {
            status,
            headers: Vec::new(),
            body: body.into(),
        }
    }

    fn depot_config(request: &str, main: &str, extra: impl AsRef<str>) -> TestResponse {
        let host = request_header(request, "host").unwrap();
        test_response(
            200,
            format!("name|Demo\nmodule|http://{host}{main}\n{}", extra.as_ref()),
        )
    }

    fn update_options() -> SkunkUpdateOptions {
        serde_json::from_value(serde_json::json!({
            "includeLiveries": true,
            "applyBlacklist": true,
            "rollbackOnFailure": true,
            "chunkedDownloadEnabled": false,
        }))
        .unwrap()
    }

    fn write_fixture(path: &Path, relative_path: &str, text: &str) {
        let path = path.join(relative_path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn remote_version(check: CheckedVersion) -> (String, bool) {
        (check.remote, check.locked)
    }

    fn install_test_patch(root: &Path, aircraft: &str, files: &[(&str, &str)]) -> String {
        let archive = root.join("Sound and model.zip");
        let staged = tempfile::tempdir().unwrap();
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        for (name, value) in files {
            write_fixture(staged.path(), name, value);
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(value.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let xp = root.to_str().unwrap();
        let tasks = crate::patch::build_install_tasks(
            archive.to_str().unwrap(),
            None,
            xp,
            aircraft,
            vec![crate::patch::PatchMappingInput {
                archive_subpath: String::new(),
                dest_subpath: String::new(),
            }],
            false,
            None,
        )
        .unwrap();
        let target = root.join("Aircraft").join(aircraft).canonicalize().unwrap();
        crate::patch::apply_staged_patch(staged.path(), &target, &tasks[0], &TaskControl::new())
            .unwrap();
        crate::patch::list_aircraft_backups(xp, aircraft)
            .unwrap()
            .remove(0)
            .id
    }

    #[tokio::test]
    async fn batch_check_aircraft_options_follow_the_local_folder_and_official_livery_cfg() {
        let crc = crc32fast::hash(b"official");
        let server = TestHttpServer::start(Arc::new(move |request| {
            let url = request.split_whitespace().nth(1)?.split('?').next()?;
            Some(match url {
                "/skunkcrafts_updater.cfg" => depot_config(request, "", "version|1\nprotocol|2"),
                "/skunkcrafts_updater_manifest.txt" => test_response(
                    200,
                    format!("objects/model|{crc}|8\nliveries/new/paint|{crc}|8"),
                ),
                "/skunkcrafts_updater_blacklist.txt" => test_response(200, "retired.dat"),
                _ => test_response(404, ""),
            })
        }));
        let xp = tempfile::tempdir().unwrap();
        let root = xp.path();
        let folders = [
            "One/Demo",
            "Two/Demo",
            "Livery",
            "Blacklist",
            "Cfg",
            "Saved",
        ];
        for folder in folders {
            let target = root.join("Aircraft").join(folder);
            write_fixture(
                &target,
                LOCAL_CFG_FILE,
                &format!("name|Demo\nmodule|{}\nversion|1", server.base_url),
            );
            write_fixture(&target, "variant.acf", "aircraft");
            write_fixture(&target, "objects/model", "official");
            if !matches!(folder, "Livery" | "Cfg" | "Saved") {
                write_fixture(&target, "liveries/new/paint", "official");
            }
        }
        for folder in ["One/Demo", "Two/Demo"] {
            install_test_patch(root, folder, &[("objects/model", "installed patch")]);
        }
        write_fixture(&root.join("Aircraft/Blacklist"), "retired.dat", "obsolete");

        let aircraft = crate::management_index::scan_aircraft(root)
            .unwrap()
            .entries;
        assert_eq!(aircraft.len(), folders.len());
        for enabled in [true, false] {
            set_liveries(root, "Cfg", !enabled).unwrap();
            set_liveries(root, "Saved", !enabled).unwrap();
            let saved_cfg = root.join("Aircraft/Saved").join(LOCAL_CFG_FILE);
            let original_cfg = fs::read(&saved_cfg).unwrap();
            let options = CheckOptions {
                metadata_only: false,
                include_liveries: enabled,
                item_liveries: None,
                apply_blacklist: enabled,
                preserve_installed_patches: enabled,
                crc_workers: None,
            };
            let default = CheckOptions {
                metadata_only: false,
                include_liveries: !enabled,
                item_liveries: None,
                apply_blacklist: !enabled,
                preserve_installed_patches: !enabled,
                crc_workers: Some(1),
            };
            // Only One/Demo opts in. The other Demo shares its depot, basename,
            // and patch, and inherits the opposite preservation preference.
            let by_folder = aircraft
                .iter()
                .filter(|item| item.folder_name.replace('\\', "/") != "Two/Demo")
                .map(|item| {
                    (
                        item.folder_name.clone(),
                        CheckOptions {
                            item_liveries: (item.folder_name == "Saved").then_some(enabled),
                            ..options
                        },
                    )
                })
                .collect();
            let checked = crate::check_aircraft_updates(
                root.to_str().unwrap().into(),
                aircraft.clone(),
                None,
                None,
                Some(default),
                Some(by_folder),
            )
            .await
            .unwrap();
            for item in checked {
                let folder = item.folder_name.replace('\\', "/");
                let expected = match folder.as_str() {
                    "One/Demo" | "Cfg" => !enabled,
                    "Two/Demo" | "Livery" | "Blacklist" | "Saved" => enabled,
                    _ => panic!("Unexpected checked folder: {folder}"),
                };
                assert_eq!(item.latest_version.as_deref(), Some("1"), "{folder}");
                assert_eq!(item.has_update, expected, "{folder}, enabled={enabled}");
            }
            assert_eq!(fs::read(saved_cfg).unwrap(), original_cfg);
        }
    }

    #[tokio::test]
    async fn batch_check_plugin_and_scenery_blacklists_use_their_own_folder_options() {
        let server = TestHttpServer::start(Arc::new(|request| {
            let url = request.split_whitespace().nth(1)?.split('?').next()?;
            Some(match url {
                "/skunkcrafts_updater.cfg" => depot_config(request, "", "version|1\nprotocol|2"),
                "/skunkcrafts_updater_manifest.txt" => test_response(200, ""),
                "/skunkcrafts_updater_blacklist.txt" => test_response(200, "retired.dat"),
                _ => test_response(404, ""),
            })
        }));
        let xp = tempfile::tempdir().unwrap();
        let folders = ["Custom", "Fallback"];
        let mut scenery = Vec::new();
        for folder in folders {
            for base in ["Resources/plugins", "Custom Scenery"] {
                let target = xp.path().join(base).join(folder);
                write_fixture(
                    &target,
                    LOCAL_CFG_FILE,
                    &format!("name|Shared package\nmodule|{}\nversion|1", server.base_url),
                );
                write_fixture(&target, "retired.dat", "obsolete");
                if base == "Resources/plugins" {
                    write_fixture(&target, "example.xpl", "plugin");
                }
            }
            scenery.push(
                serde_json::from_value(serde_json::json!({
                    "folderName": folder, "category": "Library", "subPriority": 0, "enabled": true,
                    "sortOrder": 0, "missingLibraries": [], "requiredLibraries": [],
                    "version": "1", "updateUrl": server.base_url
                }))
                .unwrap(),
            );
        }
        let root = xp.path().to_str().unwrap();
        let plugins = crate::management_index::scan_plugins(xp.path())
            .unwrap()
            .entries;
        assert_eq!(plugins.len(), folders.len());
        let options = |apply_blacklist| CheckOptions {
            apply_blacklist,
            ..Default::default()
        };
        for enabled in [true, false] {
            let checked_plugins = crate::check_plugins_updates(
                root.into(),
                plugins.clone(),
                None,
                None,
                Some(options(!enabled)),
                Some(HashMap::from([("Custom".into(), options(enabled))])),
                None,
            )
            .await
            .unwrap();
            let checked_scenery = crate::check_scenery_updates(
                root.into(),
                scenery.clone(),
                None,
                None,
                Some(options(enabled)),
                Some(HashMap::from([("Custom".into(), options(!enabled))])),
                None,
            )
            .await
            .unwrap();
            for item in checked_plugins {
                assert_eq!(
                    item.latest_version.as_deref(),
                    Some("1"),
                    "plugin {}",
                    item.folder_name
                );
                assert_eq!(item.has_update, (item.folder_name == "Custom") == enabled);
            }
            for item in checked_scenery {
                assert_eq!(
                    item.latest_version.as_deref(),
                    Some("1"),
                    "scenery {}",
                    item.folder_name
                );
                assert_eq!(item.has_update, (item.folder_name == "Custom") != enabled);
            }
        }
    }

    #[tokio::test]
    async fn patch_preservation_applies_to_checks_repairs_fresh_installs_and_blacklist() {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let downloads = requests.clone();
        let content = "official";
        let crc = crc32fast::hash(content.as_bytes());
        let server = TestHttpServer::start(Arc::new(move |req| {
            let url = req.split_whitespace().nth(1)?.split('?').next()?;
            Some(match url {
                "/skunkcrafts_updater.cfg" => depot_config(req, "", "version|1\nprotocol|2"),
                "/skunkcrafts_updater_manifest.txt" => test_response(200, format!(
                    "objects/model|{crc}|8\nmissing.dat|-1|8\nplane.acf|{crc}|8\nordinary|{crc}|8\n_xfast_patch_backups/fake.json|0|999"
                )),
                "/skunkcrafts_updater_blacklist.txt" => test_response(200, "obsolete\nmy-ignore"),
                "/ordinary" | "/objects/model" | "/missing.dat" | "/plane.acf" => {
                    downloads.lock().unwrap().push(url.to_owned());
                    test_response(200, content)
                }
                _ => test_response(404, ""),
            })
        }));
        let xp = tempfile::tempdir().unwrap();
        let root = xp.path();
        let folder = "Vendor/Demo";
        let target = root.join("Aircraft").join(folder);
        write_fixture(
            &target,
            LOCAL_CFG_FILE,
            &format!("name|Demo\nmodule|{}\nversion|1", server.base_url),
        );
        write_fixture(&target, LOCAL_IGNORE_FILE, "my-ignore");
        write_fixture(&target, "plane.xfma", "disabled aircraft");
        write_fixture(&target, "objects/model", "original model");
        write_fixture(&target, "my-ignore", "personal");
        let id = install_test_patch(
            root,
            folder,
            &[
                ("objects/model", "patch model"),
                ("missing.dat", "added"),
                ("obsolete", "added"),
                ("plane.acf", "patched aircraft"),
            ],
        );
        fs::remove_file(target.join("missing.dat")).unwrap();
        let mut options = update_options();
        options.full_check = true;
        options.fresh_install = true;
        let check = |options| build_update_plan(root, "aircraft", folder, options);
        let plan = check(options.clone()).await.unwrap();
        assert_eq!(plan.add_files, ["ordinary"]);
        assert!(plan.replace_files.is_empty() && plan.delete_files.is_empty());
        assert_eq!(plan.estimated_download_bytes, 8);
        assert_eq!(
            plan.ignored_files,
            [
                "missing.dat",
                "my-ignore",
                "objects/model",
                "obsolete",
                "plane.acf"
            ]
        );
        execute_update(root, "aircraft", folder, options.clone(), None, None)
            .await
            .unwrap();
        assert_eq!(*requests.lock().unwrap(), ["/ordinary"]);
        assert_eq!(
            fs::read(target.join("ordinary")).unwrap(),
            content.as_bytes()
        );
        assert_eq!(
            fs::read(target.join("objects/model")).unwrap(),
            b"patch model"
        );
        assert_eq!(fs::read(target.join("obsolete")).unwrap(), b"added");
        assert_eq!(
            fs::read(target.join("plane.xfma")).unwrap(),
            b"patched aircraft"
        );
        assert!(!target.join("plane.acf").exists() && !target.join("missing.dat").exists());
        assert!(!target.join("_xfast_patch_backups/fake.json").exists());
        options.fresh_install = false;
        assert!(!check(options.clone()).await.unwrap().has_update);
        let client = update_client(Duration::from_secs(3)).unwrap();
        let background =
            |prefs| check_local_version(&client, root, &target, "aircraft", None, prefs);
        assert!(
            !background(CheckOptions::default())
                .await
                .unwrap()
                .unwrap()
                .has_update
        );
        assert!(
            background(CheckOptions {
                preserve_installed_patches: false,
                ..Default::default()
            })
            .await
            .unwrap()
            .unwrap()
            .has_update
        );
        options.preserve_installed_patches = Some(false);
        let unprotected = check(options.clone()).await.unwrap();
        assert_eq!(unprotected.add_files, ["missing.dat", "plane.acf"]);
        assert_eq!(unprotected.replace_files, ["objects/model"]);
        assert_eq!(unprotected.delete_files, ["obsolete"]);
        assert_eq!(unprotected.ignored_files, ["my-ignore"]);
        crate::patch::set_patch_preservation(root.to_str().unwrap(), folder, &id, false).unwrap();
        options.preserve_installed_patches = Some(true);
        let opted_out = check(options.clone()).await.unwrap();
        assert_eq!(opted_out.replace_files, unprotected.replace_files);
        assert_eq!(opted_out.delete_files, unprotected.delete_files);
        execute_update(root, "aircraft", folder, options.clone(), None, None)
            .await
            .unwrap();
        assert_eq!(
            fs::read(target.join("objects/model")).unwrap(),
            content.as_bytes()
        );
        assert!(!target.join("obsolete").exists());
        assert_eq!(fs::read(target.join("my-ignore")).unwrap(), b"personal");

        crate::patch::set_patch_preservation(root.to_str().unwrap(), folder, &id, true).unwrap();
        write_fixture(
            &target,
            &format!("_xfast_patch_backups/{id}/installed.json"),
            "{",
        );
        let error = check(options.clone()).await.unwrap_err().to_string();
        assert!(
            error.contains("Cannot read aircraft patch records"),
            "{error}"
        );
        options.preserve_installed_patches = Some(false);
        let plan = check(options).await.unwrap();
        assert_eq!(plan.ignored_files, ["my-ignore"]);
        assert!(!plan
            .add_files
            .iter()
            .any(|path| path.contains("_xfast_patch_backups")));
    }

    #[tokio::test]
    async fn collection_and_nested_depots_share_patch_protection_with_the_aircraft() {
        let server = TestHttpServer::start(Arc::new(|req| {
            let path = req.split_whitespace().nth(1)?.split('?').next()?;
            Some(match path {
                "/skunkcrafts_updater.cfg" => depot_config(req, "", "version|1"),
                "/skunkcrafts_updater_whitelist.txt" => test_response(
                    200,
                    "Demo/objects/paint|0\npaint|0\nDemoTwo/objects/paint|0",
                ),
                _ => test_response(404, ""),
            })
        }));
        let xp = tempfile::tempdir().unwrap();
        let root = xp.path();
        let collection = root.join("Aircraft/Vendor");
        let cfg = format!("name|Collection\nmodule|{}\nversion|1", server.base_url);
        write_fixture(&collection, LOCAL_CFG_FILE, &cfg);
        write_fixture(&collection, "Demo/objects/skunkcrafts_updater.cfg", &cfg);
        write_fixture(&collection, "Demo/plane.acf", "aircraft");
        install_test_patch(root, "Vendor/Demo", &[("objects/paint", "custom paint")]);
        let check = |folder| build_update_plan(root, "aircraft", folder, update_options());
        let pack = check("Vendor").await.unwrap();
        assert_eq!(pack.ignored_files, ["Demo/objects/paint"]);
        assert_eq!(pack.add_files, ["DemoTwo/objects/paint", "paint"]);
        let nested = check("Vendor/Demo/objects").await.unwrap();
        assert_eq!(nested.ignored_files, ["paint"]);
    }

    #[test]
    fn only_aircraft_root_models_share_protection_across_enabled_and_disabled_names() {
        let xp = tempfile::tempdir().unwrap();
        let root = xp.path();
        let folder = "Vendor/Demo";
        let aircraft = root.join("Aircraft").join(folder);
        write_fixture(&aircraft, "plane.xfma", "disabled");
        install_test_patch(
            root,
            folder,
            &[("plane.acf", "model"), ("parts/part.xfma", "asset")],
        );

        let protection = patches::Protection::at_target(&aircraft, true).unwrap();
        assert!(protection.contains("plane.acf") && protection.contains("plane.xfma"));
        assert!(protection.contains("parts/part.xfma"));
        assert!(!protection.contains("parts/part.acf"));

        let parts = patches::Protection::at_target(&aircraft.join("parts"), true).unwrap();
        assert!(parts.contains("part.xfma"));
        assert!(!parts.contains("part.acf"));

        let mut collection = patches::Protection::default();
        collection
            .include_members(
                aircraft.parent().unwrap(),
                &RemoteManifest {
                    blacklist: HashSet::from([
                        "Demo/plane.xfma".into(),
                        "Demo/parts/part.xfma".into(),
                    ]),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(collection.contains("Demo/plane.acf") && collection.contains("Demo/plane.xfma"));
        assert!(collection.contains("Demo/parts/part.xfma"));
        assert!(!collection.contains("Demo/parts/part.acf"));
    }

    #[tokio::test]
    async fn patched_updater_config_keeps_its_bytes_while_other_content_is_repaired() {
        let server = TestHttpServer::start(Arc::new(|req| {
            let path = req.split_whitespace().nth(1)?.split('?').next()?;
            Some(match path {
                "/skunkcrafts_updater.cfg" => depot_config(req, "", "version|2\nname|New Name"),
                "/skunkcrafts_updater_whitelist.txt" => test_response(200, "missing|-1"),
                "/missing" => test_response(200, "repaired"),
                _ => test_response(404, ""),
            })
        }));
        let xp = tempfile::tempdir().unwrap();
        let target = xp.path().join("Aircraft/Demo");
        let cfg = format!(
            "name|Patched Name\nmodule|{}\nversion|1\n# keep",
            server.base_url
        );
        write_fixture(&target, "plane.acf", "aircraft");
        install_test_patch(xp.path(), "Demo", &[(LOCAL_CFG_FILE, &cfg)]);
        execute_update(xp.path(), "aircraft", "Demo", update_options(), None, None)
            .await
            .unwrap();
        assert_eq!(
            fs::read_to_string(target.join(LOCAL_CFG_FILE)).unwrap(),
            cfg
        );
        assert_eq!(fs::read(target.join("missing")).unwrap(), b"repaired");
        let plan = build_update_plan(xp.path(), "aircraft", "Demo", update_options())
            .await
            .unwrap();
        assert!(!plan.has_update);
        assert!(plan.warnings.iter().any(|w| w.contains("recorded version")));
    }
    #[tokio::test]
    async fn aircraft_livery_choice_uses_the_official_cfg_until_an_item_override_is_supplied() {
        let server = TestHttpServer::start(Arc::new(|request| {
            let path = request
                .split_whitespace()
                .nth(1)
                .unwrap()
                .split('?')
                .next()
                .unwrap();
            Some(match path {
                "/skunkcrafts_updater.cfg" => depot_config(request, "", "version|1"),
                "/skunkcrafts_updater_whitelist.txt" => test_response(
                    200,
                    format!("liveries/new/paint.dat|{}", crc32fast::hash(b"paint")),
                ),
                "/skunkcrafts_updater_blacklist.txt" => {
                    test_response(200, "liveries/old/paint.dat")
                }
                "/liveries/new/paint.dat" => test_response(200, "paint"),
                _ => test_response(404, ""),
            })
        }));
        let xp = tempfile::tempdir().unwrap();
        let target = xp.path().join("Aircraft/Demo");
        write_fixture(
            &target,
            LOCAL_CFG_FILE,
            &format!(
                "name|Demo\nmodule|{}\nversion|1\nfuture|keep",
                server.base_url
            ),
        );
        write_fixture(&target, "liveries/old/paint.dat", "old");
        let mut previous_default = update_options();
        previous_default.include_liveries = false;
        let before = build_update_plan(xp.path(), "aircraft", "Demo", previous_default.clone())
            .await
            .unwrap();
        assert_eq!(before.livery_updates, Some(false));
        assert!(before.add_files.is_empty());
        set_liveries(xp.path(), "Demo", false).unwrap();
        let client = update_client(Duration::from_secs(3)).unwrap();
        let check = || {
            check_local_version(
                &client,
                xp.path(),
                &target,
                "aircraft",
                None,
                Default::default(),
            )
        };
        assert!(!check().await.unwrap().unwrap().has_update);
        let plan = || build_update_plan(xp.path(), "aircraft", "Demo", update_options());
        assert_eq!(plan().await.unwrap().livery_updates, Some(false));
        let cfg = fs::read_to_string(target.join(LOCAL_CFG_FILE)).unwrap();
        assert!(cfg.contains("liveries|false") && cfg.contains("future|keep"));
        set_liveries(xp.path(), "Demo", true).unwrap();
        let explicit = build_update_plan(xp.path(), "aircraft", "Demo", previous_default)
            .await
            .unwrap();
        assert_eq!(explicit.livery_updates, Some(true));
        assert_eq!(explicit.add_files, ["liveries/new/paint.dat"]);
        assert!(check().await.unwrap().unwrap().has_update);
        let plan = plan().await.unwrap();
        assert_eq!(plan.add_files, ["liveries/new/paint.dat"]);
        assert_eq!(plan.delete_files, ["liveries/old/paint.dat"]);

        for saved in [false, true] {
            set_liveries(xp.path(), "Demo", !saved).unwrap();
            let cfg_file = target.join(LOCAL_CFG_FILE);
            let original_cfg = fs::read(&cfg_file).unwrap();
            let mut options = update_options();
            options.include_liveries = !saved;
            options.item_liveries = Some(saved);
            let plan = build_update_plan(xp.path(), "aircraft", "Demo", options.clone())
                .await
                .unwrap();
            assert_eq!(plan.livery_updates, Some(saved));
            assert_eq!(plan.has_update, saved);
            execute_update(xp.path(), "aircraft", "Demo", options, None, None)
                .await
                .unwrap();
            assert_eq!(target.join("liveries/new/paint.dat").is_file(), saved);
            assert_eq!(target.join("liveries/old/paint.dat").is_file(), !saved);
            assert_eq!(fs::read(cfg_file).unwrap(), original_cfg);
        }
    }

    #[test]
    fn thranda_previous_host_preserves_the_depot_path() {
        assert_eq!(
            resolve_module_url(Some("custom"), "http://72.2.11.34:8080/Thranda_V35_Bonanza")
                .unwrap(),
            "http://updates.thranda.org/Thranda_V35_Bonanza"
        );
        assert_eq!(
            resolve_module_url(None, "http://example.test:8080/Thranda_V35_Bonanza").unwrap(),
            "http://example.test:8080/Thranda_V35_Bonanza"
        );
    }

    #[tokio::test]
    async fn livery_exclusion_applies_only_at_the_aircraft_root() {
        let server = TestHttpServer::start(Arc::new(|request| {
            Some(
                match request.split_whitespace().nth(1)?.split('?').next()? {
                    "/skunkcrafts_updater.cfg" => depot_config(request, "", "version|001002"),
                    "/skunkcrafts_updater_whitelist.txt" => {
                        test_response(200, "Liveries/A|0\nObjects/Liveries/B|0")
                    }
                    _ => test_response(404, ""),
                },
            )
        }));
        let xp = tempfile::tempdir().unwrap();
        for (kind, parent) in [
            ("aircraft", "Aircraft"),
            ("plugin", "Resources/plugins"),
            ("scenery", "Custom Scenery"),
        ] {
            let path = xp.path().join(parent).join("Demo");
            write_fixture(
                &path,
                LOCAL_CFG_FILE,
                &format!(
                    "name|Test\nmodule|{}\nversion|001002\nliveries|false",
                    server.base_url
                ),
            );
            let plan = build_update_plan(xp.path(), kind, "Demo", update_options())
                .await
                .unwrap();
            assert_eq!(plan.local_version.as_deref(), Some("001002"));
            assert!(plan.add_files.contains(&"Objects/Liveries/B".into()));
            assert_eq!(
                plan.add_files.contains(&"Liveries/A".into()),
                kind != "aircraft"
            );
        }
    }

    #[tokio::test]
    async fn malformed_remote_config_stops_before_lists_and_saves_diagnostic() {
        let requests = Arc::new(AtomicUsize::new(0));
        let non_config = requests.clone();
        let server = TestHttpServer::start(Arc::new(move |request| {
            if !request.contains("/skunkcrafts_updater.cfg") {
                non_config.fetch_add(1, Ordering::SeqCst);
            }
            Some(test_response(200, "name|Broken\nversion|abc"))
        }));
        let xp = tempfile::tempdir().unwrap();
        let target = xp.path().join("Custom Scenery/Broken");
        write_fixture(
            &target,
            LOCAL_CFG_FILE,
            &format!("name|Broken\nmodule|{}\nversion|", server.base_url),
        );
        let error = build_update_plan(xp.path(), "scenery", "Broken", update_options())
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("module|"));
        assert_eq!(requests.load(Ordering::SeqCst), 0);
        let report = report::report_path(xp.path(), &target).unwrap();
        assert!(fs::read_to_string(report).unwrap().contains("module|"));
    }

    #[test]
    fn installed_notes_load_available_documents_independently_of_the_last_report() {
        let xp = tempfile::tempdir().unwrap();
        let target = xp.path().join("Aircraft/Demo");
        write_fixture(&target, LOCAL_CFG_FILE, "name|Demo\nreadme|docs/guide.txt");
        write_fixture(&target, "docs/guide.txt", "Installed instructions");
        write_fixture(&target, "CHANGELOG.TXT", " \n ");
        fs::create_dir_all(report::report_path(xp.path(), &target).unwrap()).unwrap();

        let notes = installed_notes(xp.path(), "aircraft", "Demo").unwrap();
        assert_eq!(notes.readme.as_deref(), Some("Installed instructions"));
        assert!(notes.changelog.is_none());

        fs::remove_file(target.join("docs/guide.txt")).unwrap();
        write_fixture(&target, "CHANGELOG.TXT", "Version 2");
        let notes = installed_notes(xp.path(), "aircraft", "Demo").unwrap();
        assert!(notes.readme.is_none());
        assert_eq!(notes.changelog.as_deref(), Some("Version 2"));
    }

    #[tokio::test]
    async fn plans_refresh_the_selected_depots_notes_and_revalidate_its_lists() {
        let hits = Arc::new(AtomicUsize::new(0));
        let conditional = hits.clone();
        let server = TestHttpServer::start(Arc::new(move |request| {
            let url = request.split_whitespace().nth(1).unwrap();
            let path = url.split('?').next().unwrap();
            Some(match path {
                "/main/skunkcrafts_updater.cfg" => {
                    depot_config(request, "/main", "version|2\nreadme|docs/info.txt")
                }
                "/beta/skunkcrafts_updater.cfg" => depot_config(request, "/main", "version|2b"),
                "/main/skunkcrafts_updater_whitelist.txt"
                | "/beta/skunkcrafts_updater_whitelist.txt" => {
                    if request_header(request, "If-None-Match").as_deref() == Some("\"v1\"") {
                        conditional.fetch_add(1, Ordering::Relaxed);
                        return Some(test_response(304, ""));
                    }
                    let mut response = test_response(
                        200,
                        if path.starts_with("/beta/") {
                            "README.txt|-1"
                        } else {
                            "Changelog.TXT|-1"
                        },
                    );
                    response.headers.push(("ETag".into(), "\"v1\"".into()));
                    response
                }
                "/main/docs/info.txt" if url.ends_with("?v=2") => {
                    test_response(200, "stable instructions")
                }
                "/main/Changelog.TXT" if url.ends_with("?v=2") => {
                    test_response(200, "2\n- fixed\n\n1\n- first")
                }
                "/beta/README.txt" if url.ends_with("?v=2b") => {
                    test_response(200, "beta instructions")
                }
                _ => test_response(404, ""),
            })
        }));
        let xp = tempfile::tempdir().unwrap();
        let target = xp.path().join("Aircraft/Demo");
        write_fixture(
            &target,
            LOCAL_CFG_FILE,
            &format!("name|Demo\nmodule|{}/main\nversion|1", server.base_url),
        );
        write_fixture(
            &target,
            "skunkcrafts/channels/preview.cfg",
            &format!("channel|Preview\nmodule|{}/beta", server.base_url),
        );
        let plan = || build_update_plan(xp.path(), "aircraft", "Demo", update_options());
        for _ in 0..2 {
            let notes = plan().await.unwrap().notes.unwrap();
            assert_eq!(notes.readme.as_deref(), Some("stable instructions"));
            assert!(notes.changelog.as_deref().unwrap().contains("fixed"));
        }
        assert_eq!(hits.load(Ordering::Relaxed), 1);
        select_channel(xp.path(), "aircraft", "Demo", "Preview")
            .await
            .unwrap();
        let notes = plan().await.unwrap().notes.unwrap();
        assert_eq!(notes.readme.as_deref(), Some("beta instructions"));
        assert!(notes.changelog.is_none());
    }

    #[tokio::test]
    async fn verified_files_survive_interruption_or_roll_back_by_preference() {
        for rollback in [false, true] {
            let first_count = Arc::new(AtomicUsize::new(0));
            let corrupt_count = Arc::new(AtomicUsize::new(0));
            let repair = Arc::new(AtomicBool::new(false));
            let (first, last, good) = (first_count.clone(), corrupt_count.clone(), repair.clone());
            let server = TestHttpServer::start(Arc::new(move |request| {
                let path = request
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .split('?')
                    .next()
                    .unwrap();
                Some(match path {
                    "/skunkcrafts_updater.cfg" => depot_config(request, "", "version|2"),
                    "/skunkcrafts_updater_whitelist.txt" => test_response(
                        200,
                        format!(
                            "a|{}\nb|{}",
                            crc32fast::hash(b"one"),
                            crc32fast::hash(b"two")
                        ),
                    ),
                    "/a" => {
                        first.fetch_add(1, Ordering::Relaxed);
                        test_response(200, "one")
                    }
                    "/b" => {
                        last.fetch_add(1, Ordering::Relaxed);
                        test_response(
                            200,
                            if good.load(Ordering::Relaxed) {
                                "two"
                            } else {
                                "bad"
                            },
                        )
                    }
                    _ => test_response(404, ""),
                })
            }));
            let xp = tempfile::tempdir().unwrap();
            let target = xp.path().join("Resources/plugins/Demo");
            write_fixture(
                &target,
                LOCAL_CFG_FILE,
                &format!("name|Demo\nmodule|{}\nversion|1", server.base_url),
            );
            write_fixture(&target, "b", "original");
            let mut opts = update_options();
            opts.rollback_on_failure = rollback;
            opts.parallel_downloads = Some(1);
            opts.chunked_download_enabled = Some(false);
            let apply = || execute_update(xp.path(), "plugin", "Demo", opts.clone(), None, None);
            assert!(apply()
                .await
                .unwrap_err()
                .to_string()
                .contains("CRC mismatch"));
            assert_eq!(corrupt_count.load(Ordering::Relaxed), 3);
            assert_eq!(target.join("a").is_file(), !rollback);
            assert_eq!(fs::read(target.join("b")).unwrap(), b"original");
            assert_eq!(
                read_local_config(&target, None).unwrap().version.as_deref(),
                Some("1")
            );
            repair.store(true, Ordering::Relaxed);
            assert!(apply().await.unwrap().success);
            assert_eq!(
                first_count.load(Ordering::Relaxed),
                if rollback { 2 } else { 1 }
            );
            assert_eq!(fs::read(target.join("b")).unwrap(), b"two");
            assert_eq!(
                read_local_config(&target, None).unwrap().version.as_deref(),
                Some("2")
            );
        }
    }

    #[tokio::test]
    async fn aircraft_plan_checks_multichunk_files_on_small_worker_stacks() {
        let mut contents = vec![42; 100_000];
        let crc = crc32fast::hash(&contents);
        let server = TestHttpServer::start(Arc::new(move |request| {
            let url = request.split_whitespace().nth(1).unwrap();
            Some(match url.split('?').next().unwrap() {
                "/skunkcrafts_updater.cfg" => depot_config(request, "", "version|1.0\nprotocol|2"),
                "/skunkcrafts_updater_manifest.txt" => test_response(
                    200,
                    format!("good.bin|{crc}|100000\nchanged.bin|{crc}|100000"),
                ),
                _ => test_response(404, ""),
            })
        }));
        let aircraft = tempfile::tempdir().unwrap();
        write_fixture(
            aircraft.path(),
            LOCAL_CFG_FILE,
            &format!("name|Demo\nversion|1\nmodule|{}", server.base_url),
        );
        fs::write(aircraft.path().join("good.bin"), &contents).unwrap();
        *contents.last_mut().unwrap() ^= 1;
        fs::write(aircraft.path().join("changed.bin"), &contents).unwrap();
        let prepared = prepare_update_context(aircraft.path(), None, None, true)
            .await
            .unwrap();
        let options = update_options();

        // Leave only the stack headroom that can remain inside a nested Rayon job.
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .stack_size(64 * 1024)
            .build()
            .unwrap();
        let plan = pool
            .install(|| build_plan_internal(&prepared, "aircraft", "Demo", &options, None))
            .unwrap();
        assert_eq!(plan.skip_files, ["good.bin"]);
        assert_eq!(plan.replace_files, ["changed.bin"]);
    }

    #[tokio::test]
    async fn published_files_take_priority_over_blacklist_deletes() {
        const README: &str = "plugins/SASL_ERJ/data/modules/Custom Module/readme.txt";
        let content = "x".repeat(41);
        let crc = crc32fast::hash(content.as_bytes());
        let server = TestHttpServer::start(Arc::new(move |request| {
            let path = request.split_whitespace().nth(1)?.split('?').next()?;
            Some(match path {
                "/skunkcrafts_updater.cfg" => depot_config(request, "", "version|v2.1.0"),
                "/skunkcrafts_updater_whitelist.txt" => {
                    test_response(200, format!("{README}|{crc}"))
                }
                "/skunkcrafts_updater_sizeslist.txt" => test_response(200, format!("{README}|41")),
                "/skunkcrafts_updater_blacklist.txt" => test_response(
                    200,
                    format!("./{README}\n{}\nretired.txt", README.to_uppercase()),
                ),
                "/plugins/SASL_ERJ/data/modules/Custom%20Module/readme.txt" => {
                    test_response(200, content.clone())
                }
                _ => test_response(404, ""),
            })
        }));
        let xp = tempfile::tempdir().unwrap();
        let target = xp.path().join("Aircraft/EJets");
        write_fixture(
            &target,
            LOCAL_CFG_FILE,
            &format!("name|EJets\nmodule|{}\nversion|v2.1.0", server.base_url),
        );
        write_fixture(&target, "retired.txt", "old");
        let check = |options| build_update_plan(xp.path(), "aircraft", "EJets", options);
        let update =
            || execute_update(xp.path(), "aircraft", "EJets", update_options(), None, None);

        for apply_blacklist in [true, false] {
            let plan = check(SkunkUpdateOptions {
                apply_blacklist,
                ..update_options()
            })
            .await
            .unwrap();
            assert_eq!(plan.local_version, plan.remote_version);
            assert!(plan.has_update);
            assert_eq!(plan.add_files, [README]);
            assert_eq!(plan.estimated_download_bytes, 41);
            assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
            if apply_blacklist {
                assert_eq!(plan.delete_files, ["retired.txt"]);
            } else {
                assert!(plan.delete_files.is_empty());
            }
        }

        let installed = update().await.unwrap();
        assert_eq!((installed.updated_files, installed.deleted_files), (1, 1));
        assert_eq!(
            crc32fast::hash(&fs::read(target.join(README)).unwrap()),
            crc
        );
        assert!(!check(update_options()).await.unwrap().has_update);

        write_fixture(&target, README, "damaged");
        let repair = check(update_options()).await.unwrap();
        assert_eq!(repair.replace_files, [README]);
        assert!(repair.add_files.is_empty() && repair.delete_files.is_empty());
        let repaired = update().await.unwrap();
        assert_eq!((repaired.updated_files, repaired.deleted_files), (1, 0));
        let current = check(update_options()).await.unwrap();
        assert!(!current.has_update);
        assert_eq!(current.estimated_download_bytes, 0);
        assert!(current.warnings.is_empty());
    }

    #[tokio::test]
    async fn classic_depot_repairs_from_published_lists_only() {
        let content = "repaired model";
        let unexpected = Arc::new(Mutex::new(Vec::new()));
        let unexpected_requests = Arc::clone(&unexpected);
        let server = TestHttpServer::start(Arc::new(move |request| {
            if !request_header(request, "User-Agent")
                .is_some_and(|ua| ua.starts_with("Mozilla/5.0"))
            {
                return Some(test_response(403, ""));
            }
            let url = request.split_whitespace().nth(1).unwrap();
            let path = url.split('?').next().unwrap();
            let response = match path {
                "/skunkcrafts_updater.cfg" => depot_config(request, "", "version|3.53"),
                "/skunkcrafts_updater_whitelist.txt" => test_response(
                    200,
                    format!(
                        "model.bin|{}\nexisting.ini|-1\nnew.ini|-1\nlocal.ini|0\n",
                        crc32fast::hash(content.as_bytes())
                    ),
                ),
                "/skunkcrafts_updater_sizeslist.txt" => {
                    test_response(200, format!("model.bin|{}\nnew.ini|7", content.len()))
                }
                "/skunkcrafts_updater_blacklist.txt" => test_response(200, ""),
                "/model.bin" => test_response(200, content),
                "/new.ini" => test_response(200, "default"),
                _ => {
                    unexpected_requests.lock().unwrap().push(path.to_owned());
                    test_response(403, "")
                }
            };
            Some(response)
        }));
        let xp = tempfile::tempdir().unwrap();
        let path = xp.path().join("Aircraft/Concorde");
        write_fixture(
            &path,
            LOCAL_CFG_FILE,
            &format!("name|Demo\nmodule|{}\nversion|3.53", server.base_url),
        );
        write_fixture(&path, "model.bin", "damaged");
        write_fixture(&path, "existing.ini", "user preference");
        write_fixture(&path, "local.ini", "user exception");
        write_fixture(&path, LOCAL_IGNORE_FILE, "local.ini");
        write_fixture(&path, "README.TXT", "installed guidance");
        let notes = installed_notes(xp.path(), "aircraft", "Concorde").unwrap();
        assert_eq!(notes.readme.as_deref(), Some("installed guidance"));
        assert!(notes.changelog.is_none());
        let report_path = report::report_path(xp.path(), &path).unwrap();
        assert!(!report_path.exists());

        let options = update_options();
        let plan = build_update_plan(xp.path(), "aircraft", "Concorde", options.clone())
            .await
            .unwrap();
        assert_eq!(plan.remote_version.as_deref(), Some("3.53"));
        assert_eq!(plan.local_version, plan.remote_version);
        assert_eq!(plan.add_files, ["new.ini"]);
        assert_eq!(plan.replace_files, ["model.bin"]);
        assert_eq!(plan.skip_files, ["existing.ini", "local.ini"]);
        assert_eq!(plan.ignored_files, ["local.ini"]);
        let report = fs::read_to_string(&report_path).unwrap();
        for line in [
            "new\tnew.ini",
            "changed\tmodel.bin",
            "ignored\tlocal.ini",
            "kept\texisting.ini",
        ] {
            assert!(report.contains(line), "Missing report entry {line}");
        }
        assert_eq!(plan.estimated_download_bytes, (content.len() + 7) as u64);

        execute_update(xp.path(), "aircraft", "Concorde", options, None, None)
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(path.join("model.bin")).unwrap(), content);
        assert!(fs::read_to_string(&report_path)
            .unwrap()
            .contains("Completed: 2 updated"));
        assert_eq!(fs::read_to_string(path.join("new.ini")).unwrap(), "default");
        assert_eq!(
            fs::read_to_string(path.join("existing.ini")).unwrap(),
            "user preference"
        );
        assert_eq!(
            fs::read_to_string(path.join("local.ini")).unwrap(),
            "user exception"
        );
        let unexpected = unexpected.lock().unwrap();
        assert!(
            unexpected.is_empty(),
            "Unexpected depot requests: {unexpected:?}"
        );
    }

    #[tokio::test]
    async fn metadata_check_skips_manifest_and_preserves_manual_file_verification() {
        let paths = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&paths);
        let server = TestHttpServer::start(Arc::new(move |request| {
            let path = request
                .split_whitespace()
                .nth(1)
                .unwrap()
                .split('?')
                .next()
                .unwrap();
            seen.lock().unwrap().push(path.to_owned());
            Some(match path {
                "/skunkcrafts_updater.cfg" => depot_config(request, "", "version|2"),
                "/skunkcrafts_updater_whitelist.txt" => test_response(200, "missing.bin|-1"),
                _ => test_response(404, ""),
            })
        }));
        let xp = tempfile::tempdir().unwrap();
        let target = xp.path().join("Custom Scenery/Demo");
        let client = update_client(Duration::from_secs(3)).unwrap();
        let cfg = |version| format!("name|Demo\nmodule|{}\nversion|{version}\n", server.base_url);
        let options = CheckOptions {
            metadata_only: true,
            ..Default::default()
        };
        write_fixture(&target, LOCAL_CFG_FILE, &cfg("1"));
        let result = check_local_version(&client, xp.path(), &target, "scenery", None, options)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.remote, "2");
        assert!(result.has_update);
        write_fixture(&target, LOCAL_CFG_FILE, &cfg("2"));
        let result = check_local_version(&client, xp.path(), &target, "scenery", None, options)
            .await
            .unwrap()
            .unwrap();
        assert!(!result.has_update);
        assert!(paths.lock().unwrap().iter().all(|p| p == "/skunkcrafts_updater.cfg"));
        assert!(!target.join("skunkcrafts/crc_cache.txt").exists());

        let verified = check_local_version(
            &client,
            xp.path(),
            &target,
            "scenery",
            None,
            CheckOptions::default(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(verified.has_update);
        assert!(paths.lock().unwrap().iter().any(|p| p == "/skunkcrafts_updater_whitelist.txt"));
    }

    #[tokio::test]
    async fn disabled_checks_and_updates_make_no_requests_and_disk_preflight_skips_payloads() {
        let paths = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&paths);
        let server = TestHttpServer::start(Arc::new(move |request| {
            let url = request
                .split_whitespace()
                .nth(1)
                .unwrap()
                .split('?')
                .next()
                .unwrap();
            seen.lock().unwrap().push(url.to_owned());
            Some(match url {
                "/skunkcrafts_updater.cfg" => depot_config(request, "", "version|2"),
                "/skunkcrafts_updater_whitelist.txt" => test_response(200, "part.bin|-1"),
                "/skunkcrafts_updater_sizeslist.txt" => {
                    test_response(200, format!("part.bin|{}", u64::MAX))
                }
                _ => test_response(404, ""),
            })
        }));
        let xp = tempfile::tempdir().unwrap();
        let folder = xp.path().join("Aircraft/Demo");
        let cfg = format!("name|Demo\nmodule|{}\nversion|1\n", server.base_url);
        write_fixture(&folder, LOCAL_CFG_FILE, &format!("{cfg}disabled|true\n"));
        let client = update_client(Duration::from_secs(3)).unwrap();
        assert!(check_local_version(
            &client,
            folder.parent().unwrap(),
            &folder,
            "aircraft",
            None,
            CheckOptions::default()
        )
        .await
        .is_err());
        assert!(
            build_update_plan(xp.path(), "aircraft", "Demo", update_options())
                .await
                .is_err()
        );
        assert!(
            execute_update(xp.path(), "aircraft", "Demo", update_options(), None, None)
                .await
                .is_err()
        );
        assert!(paths.lock().unwrap().is_empty());
        write_fixture(&folder, LOCAL_CFG_FILE, &cfg);
        let error = execute_update(xp.path(), "aircraft", "Demo", update_options(), None, None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("disk space"), "{error}");
        assert!(!paths.lock().unwrap().iter().any(|path| path == "/part.bin"));
        assert!(!folder.join("part.bin").exists());
        assert_eq!(
            fs::read_to_string(folder.join(LOCAL_CFG_FILE)).unwrap(),
            cfg
        );
    }

    #[tokio::test]
    async fn classic_depot_reports_a_forbidden_whitelist() {
        let server = TestHttpServer::start(Arc::new(|request| {
            let url = request.split_whitespace().nth(1).unwrap();
            Some(match url.split('?').next() {
                Some("/skunkcrafts_updater.cfg") => depot_config(request, "", "version|3.53"),
                _ => test_response(403, ""),
            })
        }));
        let xp = tempfile::tempdir().unwrap();
        let path = xp.path().join("Aircraft/Concorde");
        write_fixture(
            &path,
            LOCAL_CFG_FILE,
            &format!("name|Demo\nversion|1\nmodule|{}", server.base_url),
        );
        let error = build_update_plan(xp.path(), "aircraft", "Concorde", update_options())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(REMOTE_WHITELIST_FILE) && error.contains("HTTP 403"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn migrated_v3_beta_keeps_its_depot_and_can_still_update_and_repair() {
        let beta_revision = Arc::new(AtomicUsize::new(1));
        let current_revision = Arc::clone(&beta_revision);
        let server = TestHttpServer::start(Arc::new(move |request| {
            let url = request.split_whitespace().nth(1).unwrap();
            let (path, query) = url.split_once('?').unwrap_or((url, ""));
            let revision = current_revision.load(Ordering::SeqCst);
            let beta = format!("beta build {revision}");
            let response = match path {
                "/main/skunkcrafts_updater.cfg" => depot_config(request, "/main", "version|2.8.22"),
                "/main/skunkcrafts_updater_whitelist.txt" => test_response(200, ""),
                "/beta/skunkcrafts_updater.cfg" => {
                    assert!(query.starts_with("t="));
                    depot_config(request, "/main", format!("version|2.8.23.{revision}"))
                }
                "/beta/skunkcrafts_updater_whitelist.txt" => {
                    assert_eq!(query, format!("v=2.8.23.{revision}"));
                    test_response(
                        200,
                        format!("plugin.xpl|{}\n", crc32fast::hash(beta.as_bytes())),
                    )
                }
                "/beta/plugin.xpl" => test_response(200, beta),
                _ => test_response(404, ""),
            };
            Some(response)
        }));
        let xp = tempfile::tempdir().unwrap();
        let path = xp.path().join("Resources/plugins/FlyWithLua");
        let main = format!(
            "name|Demo\nmodule|{}/main\nversion|2.8.23.1\n",
            server.base_url
        );
        let legacy_file = "skunkcrafts_updater_beta.cfg";
        write_fixture(&path, LOCAL_CFG_FILE, &main);
        write_fixture(
            &path,
            legacy_file,
            &format!("module|{}/beta\n", server.base_url),
        );
        write_fixture(&path, "plugin.xpl", "beta build 1");
        let client = update_client(Duration::from_secs(5)).unwrap();
        let check_version = |use_beta| {
            check_local_version(
                &client,
                path.parent().unwrap(),
                &path,
                "aircraft",
                use_beta,
                CheckOptions::default(),
            )
        };
        assert_eq!(
            check_version(None).await.unwrap().map(remote_version),
            Some(("2.8.23.1".into(), false))
        );
        // Import is a one-time migration. Later legacy toggles cannot override the chosen depot.
        assert!(!path.join(legacy_file).exists());
        assert_eq!(
            check_version(Some(false))
                .await
                .unwrap()
                .map(remote_version),
            Some(("2.8.23.1".into(), false))
        );
        select_channel(xp.path(), "plugin", "FlyWithLua", "stable")
            .await
            .unwrap();
        assert_eq!(
            check_version(None).await.unwrap().map(remote_version),
            Some(("2.8.22".into(), false))
        );
        write_fixture(
            &path,
            legacy_file,
            &format!(
                "module|{}/beta\nenabled|true\nchannel|Beta candidate / test?\n",
                server.base_url
            ),
        );
        assert!(read_local_config(&path, None).unwrap().selected.is_none());
        select_channel(xp.path(), "plugin", "FlyWithLua", "Beta candidate / test?")
            .await
            .unwrap();
        let selected = "channel|Beta candidate / test?\n";
        write_fixture(&path, "skunkcrafts/channel.cfg", selected);
        let mut options = update_options();
        options.use_beta = Some(false);
        let preview = build_update_plan(xp.path(), "plugin", "FlyWithLua", options.clone())
            .await
            .unwrap();
        assert_eq!(
            preview.active_channel.as_deref(),
            Some("Beta candidate / test?")
        );
        assert_eq!(preview.remote_version.as_deref(), Some("2.8.23.1"));
        assert!(!preview.has_update);
        assert!(!preview.has_beta_config);
        assert_eq!(
            serde_json::to_value(&preview).unwrap()["skunkChannels"],
            serde_json::json!({
                "selected": "Beta candidate / test?",
                "mainLabel": "Main",
                "channels": ["Beta candidate / test?"]
            })
        );

        beta_revision.store(2, Ordering::SeqCst);
        let preview = build_update_plan(xp.path(), "plugin", "FlyWithLua", options.clone())
            .await
            .unwrap();
        assert_eq!(preview.replace_files, ["plugin.xpl"]);
        options.expected_skunk_module = preview.remote_module;
        let result = execute_update(
            xp.path(),
            "plugin",
            "FlyWithLua",
            options.clone(),
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(result.remote_version.as_deref(), Some("2.8.23.2"));
        assert_eq!(
            fs::read_to_string(path.join("plugin.xpl")).unwrap(),
            "beta build 2"
        );
        assert_eq!(
            fs::read_to_string(path.join("skunkcrafts/channel.cfg")).unwrap(),
            selected
        );
        let cfg = fs::read_to_string(path.join(LOCAL_CFG_FILE)).unwrap();
        assert!(cfg.contains("version|2.8.23.2"));
        assert!(cfg.contains(&format!("module|{}/main", server.base_url)));

        // An equal-version repair also uses the beta manifest.
        write_fixture(&path, "plugin.xpl", "damaged");
        let repair = build_update_plan(xp.path(), "plugin", "FlyWithLua", options)
            .await
            .unwrap();
        assert_eq!(repair.local_version, repair.remote_version);
        assert_eq!(repair.replace_files, ["plugin.xpl"]);
    }

    #[test]
    fn early_v4_configs_and_explicit_main_survive_mixed_layouts() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path();
        let main = "name|Demo\nmodule|https://example.test/main\nversion|1.0\n";
        let inline = format!(
            "{main}channel|RC\nchannel.RC.module|https://example.test/rc\nchannel.RC.zone|custom\n"
        );
        write_fixture(path, "skunkcrafts/updater.cfg", &inline);
        let local = read_local_config(path, Some(false)).unwrap();
        assert_eq!(local.cfg_path, path.join(LOCAL_CFG_FILE));
        assert!(!path.join("skunkcrafts/updater.cfg").exists());
        assert_eq!(local.selected.unwrap().url, "https://example.test/rc");

        write_fixture(path, LOCAL_CFG_FILE, &inline);
        write_fixture(
            path,
            "skunkcrafts_updater_beta.cfg",
            "module|https://example.test/rc\n",
        );
        write_fixture(path, "skunkcrafts/channel.cfg", "channel|stable\n");
        let local = read_local_config(path, Some(true)).unwrap();
        assert!(local.cfg_path.ends_with(LOCAL_CFG_FILE));
        assert!(local.selected.is_none());
        assert!(!path.join("skunkcrafts_updater_beta.cfg").exists());

        write_fixture(path, "skunkcrafts/channel.cfg", "channel|removed\n");
        write_fixture(
            path,
            "skunkcrafts/channels/removed.cfg.removed",
            "channel|removed\nmodule|https://example.test/removed\n",
        );
        assert!(read_local_config(path, None)
            .unwrap_err()
            .to_string()
            .contains("no longer available"));
    }

    #[tokio::test]
    async fn switching_an_up_to_date_v4_aircraft_persists_the_choice_and_invalidates_its_plan() {
        let server = TestHttpServer::start(Arc::new(|request| {
            let url = request.split_whitespace().nth(1).unwrap();
            Some(match url.split('?').next().unwrap() {
                "/main/skunkcrafts_updater.cfg" => depot_config(request, "/main", "version|1.0"),
                "/beta/skunkcrafts_updater.cfg" => depot_config(request, "/main", "version|2.0"),
                path if path.ends_with(REMOTE_WHITELIST_FILE) => test_response(200, "prefs.ini|-1"),
                _ => test_response(404, ""),
            })
        }));
        let xp = tempfile::tempdir().unwrap();
        let root = xp.path();
        let target = root.join("Aircraft/Felis");
        let base = &server.base_url;
        let cfg = format!("name|Demo\nmodule|{base}/main\nmain_name|Release\nversion|2.0\n");
        write_fixture(&target, LOCAL_CFG_FILE, &cfg);
        write_fixture(
            &target,
            "skunkcrafts/channel.cfg",
            "channel|beta\nextra|keep\n",
        );
        write_fixture(
            &target,
            "skunkcrafts/channels/beta.cfg",
            &format!("channel|beta\nmodule|{base}/beta"),
        );
        write_fixture(&target, "prefs.ini", "pilot preference");

        let options = update_options();
        let plan = || build_update_plan(root, "aircraft", "Felis", options.clone());
        let select = |name| select_channel(root, "aircraft", "Felis", name);
        let beta = plan().await.unwrap();
        assert!(!beta.has_update);
        let choices = beta.skunk_channels.unwrap();
        assert_eq!(choices.channels, ["beta"]);
        assert_eq!(choices.main_label, "Release");
        assert_eq!(choices.selected.as_deref(), Some("beta"));

        select("stable").await.unwrap();
        let main = plan().await.unwrap();
        assert_eq!(main.remote_version.as_deref(), Some("1.0"));
        assert_eq!(
            main.skunk_channels.unwrap().selected.as_deref(),
            Some("stable")
        );
        assert!(main.has_update);
        let mut stale = options.clone();
        stale.expected_skunk_module = beta.remote_module;
        assert_eq!(
            execute_update(root, "aircraft", "Felis", stale, None, None)
                .await
                .unwrap_err()
                .to_string(),
            CHANNEL_CHANGED
        );
        assert_eq!(
            parse_cfg_lines(&fs::read_to_string(target.join(LOCAL_CFG_FILE)).unwrap()),
            parse_cfg_lines(&cfg.replace("main_name|Release\n", ""))
        );
        assert_eq!(
            fs::read_to_string(target.join("prefs.ini")).unwrap(),
            "pilot preference"
        );
        assert!(fs::read_to_string(target.join("skunkcrafts/channel.cfg"))
            .unwrap()
            .contains("extra|keep"));

        select("beta").await.unwrap();
        assert_eq!(plan().await.unwrap().remote_version.as_deref(), Some("2.0"));
    }

    #[tokio::test]
    async fn remote_public_choices_survive_reopening_and_local_recovery_needs_no_depot() {
        let server = TestHttpServer::start(Arc::new(|request| {
            let host = request_header(request, "host").unwrap();
            let url = request.split_whitespace().nth(1).unwrap();
            Some(match url.split('?').next().unwrap() {
                "/main/skunkcrafts_updater.cfg" => depot_config(request, "/main", format!(
                    "version|1\nchannel.Release candidate|http://{host}/rc\nchannel.Retired|http://{host}/old"
                )),
                path if path.ends_with(REMOTE_WHITELIST_FILE) => test_response(200, "file|-1"),
                _ => test_response(404, ""),
            })
        }));
        let xp = tempfile::tempdir().unwrap();
        let root = xp.path();
        let target = root.join("Aircraft/Demo");
        write_fixture(
            &target,
            LOCAL_CFG_FILE,
            &format!("name|Demo\nmodule|{}/main\nversion|1", server.base_url),
        );
        write_fixture(
            &target,
            "skunkcrafts/channels/old.cfg.removed",
            "channel|Retired",
        );
        let choices = build_update_plan(root, "aircraft", "Demo", update_options())
            .await
            .unwrap()
            .skunk_channels
            .unwrap();
        assert_eq!(choices.channels, ["Release candidate"]);
        assert_eq!(choices.selected.as_deref(), Some("stable"));
        let select = |name| select_channel(root, "aircraft", "Demo", name);
        assert!(select("Retired").await.is_err());
        assert!(select("Unknown").await.is_err());
        assert!(target.join("skunkcrafts/channel.cfg").is_file());
        select("Release candidate").await.unwrap();
        drop(server);
        let choices = local_channel_choices(root, "aircraft", "Demo")
            .unwrap()
            .unwrap();
        assert_eq!(choices.selected.as_deref(), Some("Release candidate"));
        assert_eq!(choices.channels, ["Release candidate"]);
        write_fixture(&target, "skunkcrafts/channel.cfg", "channel|Retired");
        assert!(local_channel_choices(root, "aircraft", "Demo")
            .unwrap()
            .unwrap()
            .selected
            .is_none());
        select("stable").await.unwrap();
        assert!(read_local_config(&target, None).unwrap().selected.is_none());
    }

    #[tokio::test]
    async fn public_channels_rename_withdraw_return_and_stay_removed_across_checks() {
        let declaration = Arc::new(Mutex::new(String::from("Preview")));
        let published = Arc::clone(&declaration);
        let server = TestHttpServer::start(Arc::new(move |request| {
            let path = request
                .split_whitespace()
                .nth(1)
                .unwrap()
                .split('?')
                .next()
                .unwrap();
            let host = request_header(request, "host").unwrap();
            let name = published.lock().unwrap().clone();
            Some(if path.ends_with(REMOTE_CFG_FILE) {
                let mut cfg = String::from("version|1\n");
                if !name.is_empty() {
                    cfg.push_str(&format!("channel.{name}|http://{host}/beta"));
                }
                depot_config(request, "/main", cfg)
            } else if path.ends_with(REMOTE_WHITELIST_FILE) {
                test_response(200, "")
            } else {
                test_response(404, "")
            })
        }));
        let xp = tempfile::tempdir().unwrap();
        let root = xp.path();
        let target = root.join("Aircraft/Demo");
        write_fixture(
            &target,
            LOCAL_CFG_FILE,
            &format!(
                "name|Demo\nmodule|{}/main\nversion|1\nfuture|keep",
                server.base_url
            ),
        );
        let check = || build_update_plan(root, "aircraft", "Demo", update_options());
        assert_eq!(
            check().await.unwrap().skunk_channels.unwrap().channels,
            ["Preview"]
        );
        select_channel(root, "aircraft", "Demo", "Preview")
            .await
            .unwrap();
        *declaration.lock().unwrap() = "Testing".into();
        assert_eq!(
            check()
                .await
                .unwrap()
                .skunk_channels
                .unwrap()
                .selected
                .as_deref(),
            Some("Testing")
        );
        assert_eq!(
            local_channel_choices(root, "aircraft", "Demo")
                .unwrap()
                .unwrap()
                .channels,
            ["Testing"]
        );
        declaration.lock().unwrap().clear();
        assert_eq!(
            check().await.unwrap().skunk_channels.unwrap().channels,
            ["Testing"]
        );
        select_channel(root, "aircraft", "Demo", "stable")
            .await
            .unwrap();
        assert!(check().await.unwrap().skunk_channels.is_none());
        *declaration.lock().unwrap() = "Testing".into();
        assert_eq!(
            check().await.unwrap().skunk_channels.unwrap().channels,
            ["Testing"]
        );
        remove_channel(root, "aircraft", "Demo", "Testing").unwrap();
        assert!(check().await.unwrap().skunk_channels.is_none());
        write_fixture(
            &target,
            "skunkcrafts_updater_beta.cfg",
            &format!("module|{}/beta\nchannel|Testing", server.base_url),
        );
        assert_eq!(
            check()
                .await
                .unwrap()
                .skunk_channels
                .unwrap()
                .selected
                .as_deref(),
            Some("Testing")
        );
        assert!(fs::read_to_string(target.join(LOCAL_CFG_FILE))
            .unwrap()
            .contains("future|keep"));
    }

    #[test]
    fn historical_zone_and_encoded_depot_paths_resolve() {
        assert_eq!(
            resolve_module_url(Some("aerobask"), "products/Aircraft").unwrap(),
            "http://aerobask-ccd.kxcdn.com/products/Aircraft"
        );
        assert!(resolve_module_url(Some("custom"), "relative").is_err());
        assert!(resolve_module_url(Some("invalid.zone"), "relative").is_err());
        assert_eq!(
            join_url(
                "https://example.test/My%20folder/?token=example",
                "file name.txt"
            )
            .unwrap(),
            "https://example.test/My%20folder/file%20name.txt?token=example"
        );
    }

    #[tokio::test]
    async fn native_v4_public_fallback_requires_main_404_and_follows_named_selection() {
        let main_status = Arc::new(AtomicUsize::new(404));
        let status = Arc::clone(&main_status);
        let server = TestHttpServer::start(Arc::new(move |request| {
            let url = request.split_whitespace().nth(1).unwrap();
            let (path, query) = url.split_once('?').unwrap_or((url, ""));
            let response = match path {
                "/main/skunkcrafts_updater.cfg" => {
                    let status = status.load(Ordering::SeqCst) as u16;
                    if status == 200 {
                        depot_config(request, "/main", "version|1.0")
                    } else {
                        test_response(status, "")
                    }
                }
                "/a/skunkcrafts_updater.cfg" if !query.is_empty() => test_response(403, ""),
                "/a/skunkcrafts_updater.cfg" => depot_config(request, "/main", "version|2.0"),
                "/z/skunkcrafts_updater.cfg" => depot_config(request, "/main", "version|3.0"),
                path if path.ends_with(REMOTE_WHITELIST_FILE) => test_response(200, ""),
                _ => test_response(404, ""),
            };
            Some(response)
        }));
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path();
        let cfg = format!(
            "name|Demo\nmodule|{url}/main\nversion|1.0\nchannel.Z beta|{url}/z\nchannel.A beta|{url}/a\n",
            url = server.base_url
        );
        write_fixture(path, LOCAL_CFG_FILE, &cfg);
        let client = update_client(Duration::from_secs(5)).unwrap();
        assert_eq!(
            check_local_version(
                &client,
                path.parent().unwrap(),
                path,
                "aircraft",
                None,
                CheckOptions::default()
            )
            .await
            .unwrap()
            .map(remote_version),
            Some(("2.0".into(), false))
        );
        let legacy_beta = "skunkcrafts_updater_beta.cfg";
        write_fixture(path, legacy_beta, &format!("module|{}/z", server.base_url));
        assert_eq!(
            check_local_version(
                &client,
                path.parent().unwrap(),
                path,
                "aircraft",
                Some(false),
                CheckOptions::default()
            )
            .await
            .unwrap()
            .map(remote_version),
            Some(("2.0".into(), false))
        );
        assert!(!path.join(legacy_beta).exists());

        main_status.store(503, Ordering::SeqCst);
        assert!(check_local_version(
            &client,
            path.parent().unwrap(),
            path,
            "aircraft",
            None,
            CheckOptions::default()
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("503"));
        write_fixture(path, "skunkcrafts/channel.cfg", "channel|Z beta\n");
        assert_eq!(
            check_local_version(
                &client,
                path.parent().unwrap(),
                path,
                "aircraft",
                None,
                CheckOptions::default()
            )
            .await
            .unwrap()
            .map(remote_version),
            Some(("3.0".into(), false))
        );
    }

    #[tokio::test]
    async fn combined_manifest_keeps_updater_state_and_local_ignores_in_updates() {
        let content = b"new files";
        let server = TestHttpServer::start(Arc::new(move |request| {
            let url = request.split_whitespace().nth(1).unwrap();
            let (path, query) = url.split_once('?').unwrap_or((url, ""));
            let response = match path {
                "/skunkcrafts_updater.cfg" => depot_config(request, "", "version|2.0\nprotocol|2"),
                "/skunkcrafts_updater_manifest.txt" => {
                    assert_eq!(query, "v=2.0");
                    test_response(200, format!(
                        "files/new/data.bin|{}|{}\nprefs.ini|-1|100\nskunkcrafts/channel.cfg|0|0\nuser/profile/whitelisted.ini|0|0\n",
                        crc32fast::hash(content), content.len()
                    ))
                }
                "/skunkcrafts_updater_blacklist.txt" => test_response(200,
                    "files\nfiles/retired/old.bin\n*.ini\nskunkcrafts\nskunkcrafts_updater.cfg\nuser\nuser/remove.ini\nskunkcrafts_updater_ignore.txt\n"),
                "/files/new/data.bin" => test_response(200, content.to_vec()),
                _ => test_response(404, ""),
            };
            Some(response)
        }));
        let xp = tempfile::tempdir().unwrap();
        let path = xp.path().join("Custom Scenery/Package");
        write_fixture(
            &path,
            LOCAL_CFG_FILE,
            &format!("name|Demo\nmodule|{}\nversion|1.0", server.base_url),
        );
        write_fixture(
            &path,
            LOCAL_IGNORE_FILE,
            "user/keep.ini\nuser/profile/whitelisted.ini\n",
        );
        write_fixture(&path, "user/keep.ini", "user file");
        write_fixture(&path, "user/profile/whitelisted.ini", "modified profile");
        write_fixture(&path, "user/profile/local.ini", "other profile");
        write_fixture(&path, "user/remove.ini", "retired");
        write_fixture(&path, "files/retired/old.bin", "retired");
        write_fixture(&path, "prefs.ini", "modified preferences");
        write_fixture(&path, "skunkcrafts/channel.cfg", "channel|stable\n");
        let mut options = update_options();
        options.fresh_install = true;
        let plan = build_update_plan(xp.path(), "scenery", "Package", options.clone())
            .await
            .unwrap();
        assert_eq!(plan.add_files, ["files/new/data.bin"]);
        assert_eq!(
            plan.delete_files,
            ["files/retired/old.bin", "user/remove.ini"]
        );
        assert_eq!(plan.estimated_download_bytes, content.len() as u64);

        options.expected_skunk_module = Some(format!("{}/other-channel", server.base_url));
        let error = execute_update(xp.path(), "scenery", "Package", options.clone(), None, None)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), CHANNEL_CHANGED);
        assert!(!path.join("files/new/data.bin").exists());
        assert!(path.join("user/remove.ini").exists());

        options.expected_skunk_module = plan.remote_module;
        execute_update(xp.path(), "scenery", "Package", options, None, None)
            .await
            .unwrap();
        assert_eq!(fs::read(path.join("files/new/data.bin")).unwrap(), content);
        assert!(path.join("files/retired").is_dir());
        assert!(!path.join("files/retired/old.bin").exists());
        assert_eq!(
            fs::read_to_string(path.join("prefs.ini")).unwrap(),
            "modified preferences"
        );
        assert_eq!(
            fs::read_to_string(path.join("user/keep.ini")).unwrap(),
            "user file"
        );
        assert_eq!(
            fs::read_to_string(path.join("user/profile/whitelisted.ini")).unwrap(),
            "modified profile"
        );
        assert_eq!(
            fs::read_to_string(path.join("user/profile/local.ini")).unwrap(),
            "other profile"
        );
        assert!(path.join("skunkcrafts/channel.cfg").exists());
        assert!(path.join(LOCAL_IGNORE_FILE).exists());
        assert!(!path.join("user/remove.ini").exists());
    }

    #[test]
    fn content_download_retry_policy_only_retries_temporary_http_failures() {
        for status in [408, 425, 429, 500, 502, 503, 504] {
            assert!(
                content_download_status_is_retryable(
                    reqwest::StatusCode::from_u16(status).expect("valid HTTP status")
                ),
                "HTTP {status} should be retried"
            );
        }

        for status in [400, 401, 403, 404, 416] {
            assert!(
                !content_download_status_is_retryable(
                    reqwest::StatusCode::from_u16(status).expect("valid HTTP status")
                ),
                "HTTP {status} should fail without retrying"
            );
        }
    }

    #[test]
    fn content_download_retry_delay_uses_a_bounded_exponential_backoff() {
        assert_eq!(content_download_retry_delay(1), Duration::from_millis(350));
        assert_eq!(content_download_retry_delay(2), Duration::from_millis(700));
        assert_eq!(
            content_download_retry_delay(3),
            Duration::from_millis(1_400)
        );
        assert_eq!(
            content_download_retry_delay(4),
            Duration::from_millis(2_000)
        );
        assert_eq!(
            content_download_retry_delay(10),
            Duration::from_millis(2_000)
        );
    }

    #[tokio::test]
    async fn chunked_download_retries_a_transient_connection_failure() {
        let payload = Arc::new(b"abcdefghijkl".to_vec());
        let failed_range_attempts = Arc::new(AtomicUsize::new(0));
        let payload_for_server = Arc::clone(&payload);
        let attempts_for_server = Arc::clone(&failed_range_attempts);
        let server = TestHttpServer::start(Arc::new(move |request| {
            let range = request_header(request, "range").expect("range request header");
            if range == "bytes=4-7" && attempts_for_server.fetch_add(1, Ordering::SeqCst) == 0 {
                return None;
            }

            let bounds = range
                .strip_prefix("bytes=")
                .and_then(|value| value.split_once('-'))
                .expect("valid byte range");
            let start = bounds.0.parse::<usize>().expect("valid range start");
            let end = bounds.1.parse::<usize>().expect("valid range end");
            Some(TestResponse {
                status: 206,
                headers: vec![(
                    "Content-Range".to_string(),
                    format!("bytes {start}-{end}/{}", payload_for_server.len()),
                )],
                body: payload_for_server[start..=end].to_vec(),
            })
        }));

        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .expect("build test HTTP client");
        let semaphore = Arc::new(Semaphore::new(3));
        let processed = Arc::new(AtomicU64::new(0));
        let processed_for_callback = Arc::clone(&processed);
        let progress_callback: Option<Arc<dyn Fn(String, u64) + Send + Sync>> =
            Some(Arc::new(move |_, bytes| {
                processed_for_callback.fetch_add(bytes, Ordering::SeqCst);
            }));

        let downloaded = download_file_chunked(
            &client,
            &format!("{}/content.bin", server.base_url),
            payload.len() as u64,
            3,
            &semaphore,
            &None,
            &progress_callback,
            "content.bin",
        )
        .await
        .expect("transient chunk failure should recover");

        assert_eq!(downloaded, *payload);
        assert_eq!(failed_range_attempts.load(Ordering::SeqCst), 2);
        assert_eq!(processed.load(Ordering::SeqCst), payload.len() as u64);
    }

    #[tokio::test]
    async fn single_download_retries_a_temporary_server_failure() {
        let payload = Arc::new(b"temporary failure recovered".to_vec());
        let attempts = Arc::new(AtomicUsize::new(0));
        let payload_for_server = Arc::clone(&payload);
        let attempts_for_server = Arc::clone(&attempts);
        let server = TestHttpServer::start(Arc::new(move |_| {
            let attempt = attempts_for_server.fetch_add(1, Ordering::SeqCst) + 1;
            if attempt == 1 {
                return Some(TestResponse {
                    status: 503,
                    headers: Vec::new(),
                    body: Vec::new(),
                });
            }
            Some(TestResponse {
                status: 200,
                headers: Vec::new(),
                body: payload_for_server.as_ref().clone(),
            })
        }));

        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .expect("build test HTTP client");
        let semaphore = Arc::new(Semaphore::new(1));
        let processed = Arc::new(AtomicU64::new(0));
        let processed_for_callback = Arc::clone(&processed);
        let progress_callback: Option<Arc<dyn Fn(String, u64) + Send + Sync>> =
            Some(Arc::new(move |_, bytes| {
                processed_for_callback.fetch_add(bytes, Ordering::SeqCst);
            }));

        let url = format!("{}/content.bin", server.base_url);
        let downloaded = download_file_single_with_retry(ContentDownloadContext {
            client: &client,
            url: &url,
            expected_file_bytes: Some(payload.len() as u64),
            semaphore: &semaphore,
            task_control: None,
            progress_callback: &progress_callback,
            rel_path: "content.bin",
        })
        .await
        .expect("temporary server failure should recover");

        assert_eq!(downloaded, *payload);
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert_eq!(processed.load(Ordering::SeqCst), payload.len() as u64);
    }

    #[tokio::test]
    async fn single_download_does_not_retry_a_permanent_client_failure() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_for_server = Arc::clone(&attempts);
        let server = TestHttpServer::start(Arc::new(move |_| {
            attempts_for_server.fetch_add(1, Ordering::SeqCst);
            Some(TestResponse {
                status: 404,
                headers: Vec::new(),
                body: Vec::new(),
            })
        }));

        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .expect("build test HTTP client");
        let url = format!("{}/missing.bin", server.base_url);
        let semaphore = Arc::new(Semaphore::new(1));
        let progress_callback = None;
        let error = download_file_single_with_retry(ContentDownloadContext {
            client: &client,
            url: &url,
            expected_file_bytes: None,
            semaphore: &semaphore,
            task_control: None,
            progress_callback: &progress_callback,
            rel_path: "missing.bin",
        })
        .await
        .expect_err("permanent client failure should be returned");

        assert!(error.to_string().contains("HTTP 404"));
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }
}
