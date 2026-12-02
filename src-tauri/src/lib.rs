// Core/shared
#[path = "core/app_dirs.rs"]
mod app_dirs;
#[path = "core/archive_input.rs"]
mod archive_input;
#[path = "core/archive_reader.rs"]
mod archive_reader;
#[path = "core/cache.rs"]
mod cache;
#[path = "core/error.rs"]
mod error;
#[path = "core/logger.rs"]
mod logger;
#[path = "core/package_artifacts.rs"]
mod package_artifacts;
#[path = "core/path_utils.rs"]
mod path_utils;
#[path = "core/performance.rs"]
mod performance;
#[path = "core/rar_stream.rs"]
mod rar_stream;
#[cfg(test)]
#[path = "core/rar_test_fixtures.rs"]
mod rar_test_fixtures;
#[path = "core/registry.rs"]
mod registry;
#[path = "core/sevenz_package.rs"]
mod sevenz_package;
#[path = "core/startup_migrations.rs"]
mod startup_migrations;
#[path = "core/task_control.rs"]
mod task_control;
#[path = "core/vercel_api.rs"]
mod vercel_api;
#[cfg(any(target_os = "windows", test))]
#[path = "core/xplane_launch.rs"]
mod xplane_launch;
#[path = "core/zip_package.rs"]
mod zip_package;

// Data
#[path = "data/database/mod.rs"]
mod database;
#[path = "data/models.rs"]
mod models;

// Analysis & scanning
#[path = "analysis/analyzer.rs"]
mod analyzer;
#[path = "analysis/crash_analysis.rs"]
mod crash_analysis;
#[path = "analysis/hash_collector.rs"]
mod hash_collector;
#[path = "analysis/livery_patterns.rs"]
mod livery_patterns;
#[path = "analysis/output_cleanup.rs"]
mod output_cleanup;
#[path = "analysis/scanner/mod.rs"]
mod scanner;

// Installation
#[path = "install/atomic_installer.rs"]
mod atomic_installer;
#[path = "install/installer/mod.rs"]
mod installer;
#[path = "install/patch.rs"]
mod patch;
#[path = "install/patch_activity.rs"]
mod patch_activity;
#[path = "install/verifier.rs"]
mod verifier;

// Management
#[path = "management/addon_updater.rs"]
mod addon_updater;
#[path = "management/airport_flatten.rs"]
mod airport_flatten;
#[path = "management/csl_index.rs"]
mod csl_index;
#[path = "management/flight_planner/mod.rs"]
mod flight_planner;
#[path = "management/flight_plans.rs"]
mod flight_plans;
#[path = "management/gateway.rs"]
mod gateway;
#[path = "management/management_index.rs"]
mod management_index;
#[path = "management/skunk_updater.rs"]
mod skunk_updater;
#[path = "management/x_updater_profile.rs"]
mod x_updater_profile;
#[path = "management/zibo_updater.rs"]
mod zibo_updater;

// Screenshot
#[path = "screenshot/mod.rs"]
mod screenshot;

// Scenery
#[path = "scenery/geo_regions.rs"]
mod geo_regions;
#[path = "scenery/scenery_classifier.rs"]
mod scenery_classifier;
#[path = "scenery/scenery_index.rs"]
mod scenery_index;
#[path = "scenery/scenery_packs_manager.rs"]
mod scenery_packs_manager;
#[path = "scenery/scenery_sort_strategy.rs"]
mod scenery_sort_strategy;
#[path = "scenery/scenery_sorting.rs"]
mod scenery_sorting;

// Services (remote/data)
#[path = "services/library_links.rs"]
mod library_links;
#[path = "services/updater.rs"]
mod updater;

// Activity log
#[path = "core/activity.rs"]
mod activity;

// Disk usage analysis
#[path = "analysis/disk_usage.rs"]
mod disk_usage;

// Doctor — aggregated health diagnostics
#[path = "analysis/doctor.rs"]
mod doctor;

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use crate::error::ToTauriError;
use analyzer::Analyzer;
use installer::Installer;
use models::{
    ActivityLogEntry, ActivityLogPage, AircraftInfo, AnalysisResult, InstallResult, InstallTask,
    LiveryInfo, LuaScriptInfo, ManagementData, NavdataBackupInfo, NavdataManagerInfo, PluginInfo,
    PresetApplyResult, PresetExportFormat, PresetLockState, PresetSnapshot, PresetSummary,
    SceneryIndexScanResult, SceneryIndexStats, SceneryIndexStatus, SceneryManagerData,
    SceneryManagerEntry, SceneryPackageInfo, GLOBAL_AIRPORTS_ENTRY_NAME,
};
use scenery_index::SceneryIndexManager;
use scenery_packs_manager::SceneryPacksManager;
use screenshot::{SaveEditedImageRequest, ScreenshotMediaItem, ScreenshotOperationResult};
use task_control::TaskControl;

use sea_orm::DatabaseConnection;
use tauri::{Emitter, Manager, State};
use walkdir::WalkDir;

use database::DatabaseState;

const XPLANE_RUNNING_STATE_NOT_RUNNING: u8 = 0;
const XPLANE_RUNNING_STATE_RUNNING: u8 = 1;
const XPLANE_RUNNING_STATE_CHECK_FAILED: u8 = 2;
const XPLANE_RUNNING_STATE_UNKNOWN: u8 = u8::MAX;

static XPLANE_RUNNING_LOG_STATE: AtomicU8 = AtomicU8::new(XPLANE_RUNNING_STATE_UNKNOWN);

fn log_xplane_running_state_once(state: u8, message: String) {
    let previous = XPLANE_RUNNING_LOG_STATE.swap(state, Ordering::Relaxed);
    if previous != state {
        logger::log_debug(&message, Some("app"), None);
    }
}

/// Cross-platform helper to open a path in the system file explorer
fn open_in_explorer<P: AsRef<std::path::Path>>(path: P) -> Result<(), String> {
    let path = path.as_ref();

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(path)
            .spawn()
            .map_err(|e| format!("Failed to open folder: {}", e))?;
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("Failed to open folder: {}", e))?;
    }

    #[cfg(target_os = "linux")]
    {
        // Try common file managers first to avoid xdg-open opening in a browser
        let opened = ["nautilus", "dolphin", "thunar", "nemo", "pcmanfm"]
            .iter()
            .any(|fm| std::process::Command::new(fm).arg(path).spawn().is_ok());
        if !opened {
            // Fallback to xdg-open
            std::process::Command::new("xdg-open")
                .arg(path)
                .spawn()
                .map_err(|e| format!("Failed to open folder: {}", e))?;
        }
    }

    Ok(())
}

// ============================================================================
// System & Utility Commands
// ============================================================================

#[tauri::command]
fn get_cli_args() -> Vec<String> {
    std::env::args().skip(1).collect()
}

#[tauri::command]
fn get_platform() -> String {
    std::env::consts::OS.to_string()
}

#[tauri::command]
fn get_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

#[tauri::command]
async fn open_url(url: String) -> Result<(), String> {
    opener::open(&url).map_err(|e| format!("Failed to open URL: {}", e))
}

#[tauri::command]
async fn create_library_link_issue(
    library_name: String,
    download_url: String,
    referenced_by: Option<String>,
) -> Result<String, String> {
    let library_name = library_name.trim();
    let download_url = download_url.trim();

    if library_name.is_empty() {
        return Err("Library name is empty".to_string());
    }

    let parsed_url =
        reqwest::Url::parse(download_url).map_err(|_| "Download URL is invalid".to_string())?;
    if parsed_url.scheme() != "http" && parsed_url.scheme() != "https" {
        return Err("Download URL must be http/https".to_string());
    }

    let api_url = crate::vercel_api::endpoint_with_override("library-link", "XFAST_LINK_API_URL");

    let client = reqwest::Client::builder()
        .user_agent("XFast Manager")
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

    let response = client
        .post(&api_url)
        .header("Content-Type", "application/json")
        .json(&serde_json::json!({
            "libraryName": library_name,
            "downloadUrl": download_url,
            "referencedBy": referenced_by
        }))
        .send()
        .await
        .map_err(|e| format!("Failed to create issue: {}", e))?;

    if !response.status().is_success() {
        let status = response.status();
        let error_text = response.text().await.unwrap_or_default();
        return Err(format!("Link API error {}: {}", status, error_text));
    }

    let response_json: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse API response: {}", e))?;

    let issue_url = response_json
        .get("issueUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    if issue_url.is_empty() {
        return Err("Issue created but response URL missing".to_string());
    }

    Ok(issue_url)
}

#[derive(serde::Serialize)]
struct BugReportResult {
    issue_url: String,
    issue_number: u64,
    deduplicated: bool,
}

#[derive(serde::Serialize)]
struct FeedbackIssueResult {
    issue_url: String,
    issue_number: u64,
    issue_title: String,
}

#[tauri::command]
async fn create_bug_report_issue(
    error_title: String,
    error_message: String,
    logs: Option<String>,
    category: Option<String>,
    error_code: Option<String>,
    error_origin: Option<String>,
    error_operation: Option<String>,
    reportable: Option<bool>,
) -> Result<BugReportResult, String> {
    let app_version = env!("CARGO_PKG_VERSION").to_string();
    let os = std::env::consts::OS.to_string();
    let arch = std::env::consts::ARCH.to_string();

    let api_url =
        crate::vercel_api::endpoint_with_override("bug-report", "XFAST_BUG_REPORT_API_URL");

    let client = reqwest::Client::builder()
        .user_agent("XFast Manager")
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

    let response = client
        .post(&api_url)
        .header("Content-Type", "application/json")
        .json(&serde_json::json!({
            "appVersion": app_version,
            "os": os,
            "arch": arch,
            "errorTitle": error_title.trim(),
            "errorMessage": error_message.trim(),
            "logs": logs.as_deref().unwrap_or(""),
            "category": category.as_deref().unwrap_or("Other"),
            "errorCode": error_code,
            "errorOrigin": error_origin,
            "errorOperation": error_operation,
            "reportable": reportable
        }))
        .send()
        .await
        .map_err(|e| format!("Failed to submit bug report: {}", e))?;

    if !response.status().is_success() {
        let status = response.status();
        let error_text = response.text().await.unwrap_or_default();
        if error_text.contains("bug_report_not_allowed") {
            return Err("BUG_REPORT_NOT_ALLOWED".to_string());
        }
        if error_text.contains("bug_report_dedup_check_failed") {
            return Err("BUG_REPORT_DEDUP_CHECK_FAILED".to_string());
        }
        return Err(format!("Bug report API error {}: {}", status, error_text));
    }

    let response_json: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse API response: {}", e))?;

    let issue_url = response_json
        .get("issueUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    if issue_url.is_empty() {
        return Err("Bug report created but response URL missing".to_string());
    }

    let issue_number = response_json
        .get("issueNumber")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let deduplicated = response_json
        .get("deduplicated")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    // Fallback: if the server didn't return issueNumber, extract it from URL query or tail.
    let issue_number = if issue_number == 0 {
        reqwest::Url::parse(&issue_url)
            .ok()
            .and_then(|url| {
                url.query_pairs()
                    .find(|(k, _)| k == "number" || k == "issueNumber")
                    .and_then(|(_, v)| v.parse::<u64>().ok())
                    .or_else(|| {
                        url.path_segments()
                            .and_then(|mut segments| segments.next_back())
                            .and_then(|s| s.parse::<u64>().ok())
                    })
            })
            .unwrap_or(0)
    } else {
        issue_number
    };

    Ok(BugReportResult {
        issue_url,
        issue_number,
        deduplicated,
    })
}

#[tauri::command]
async fn create_feedback_issue(
    feedback_title: String,
    feedback_type: String,
    feedback_content: String,
) -> Result<FeedbackIssueResult, String> {
    let feedback_title = feedback_title.trim();
    let feedback_content = feedback_content.trim();
    if feedback_title.is_empty() {
        return Err("Feedback title is required".to_string());
    }
    if feedback_content.is_empty() {
        return Err("Feedback content is required".to_string());
    }

    let app_version = env!("CARGO_PKG_VERSION").to_string();
    let os = std::env::consts::OS.to_string();
    let arch = std::env::consts::ARCH.to_string();
    let feedback_type = feedback_type.trim().to_lowercase();

    let api_url =
        crate::vercel_api::endpoint_with_override("feedback-issue", "XFAST_FEEDBACK_API_URL");

    let client = reqwest::Client::builder()
        .user_agent("XFast Manager")
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

    let response = client
        .post(&api_url)
        .header("Content-Type", "application/json")
        .json(&serde_json::json!({
            "title": feedback_title,
            "type": feedback_type,
            "content": feedback_content,
            "appVersion": app_version,
            "os": os,
            "arch": arch
        }))
        .send()
        .await
        .map_err(|e| format!("Failed to submit feedback: {}", e))?;

    if !response.status().is_success() {
        let status = response.status();
        let error_text = response.text().await.unwrap_or_default();
        return Err(format!("Feedback API error {}: {}", status, error_text));
    }

    let response_json: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse API response: {}", e))?;

    let issue_url = response_json
        .get("issueUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    if issue_url.is_empty() {
        return Err("Feedback created but response URL missing".to_string());
    }

    let issue_number = response_json
        .get("issueNumber")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let issue_number = if issue_number == 0 {
        reqwest::Url::parse(&issue_url)
            .ok()
            .and_then(|url| {
                url.query_pairs()
                    .find(|(k, _)| k == "number" || k == "issueNumber")
                    .and_then(|(_, v)| v.parse::<u64>().ok())
                    .or_else(|| {
                        url.path_segments()
                            .and_then(|mut segments| segments.next_back())
                            .and_then(|s| s.parse::<u64>().ok())
                    })
            })
            .unwrap_or(0)
    } else {
        issue_number
    };

    Ok(FeedbackIssueResult {
        issue_url,
        issue_number,
        issue_title: feedback_title.to_string(),
    })
}

#[derive(serde::Serialize)]
struct IssueCommentPostResult {
    ok: bool,
}

#[tauri::command]
async fn post_issue_comment(
    issue_number: u64,
    comment_body: String,
) -> Result<IssueCommentPostResult, String> {
    if issue_number == 0 {
        return Err("issue_number must be greater than 0".to_string());
    }

    let body = comment_body.trim();
    if body.is_empty() {
        return Err("comment_body is required".to_string());
    }

    let api_url =
        crate::vercel_api::endpoint_with_override("issue-comment", "XFAST_ISSUE_COMMENT_API_URL");

    let client = reqwest::Client::builder()
        .user_agent("XFast Manager")
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

    let response = client
        .post(&api_url)
        .header("Content-Type", "application/json")
        .json(&serde_json::json!({
            "issueNumber": issue_number,
            "commentBody": body
        }))
        .send()
        .await
        .map_err(|e| format!("Failed to submit issue comment: {}", e))?;

    if !response.status().is_success() {
        let status = response.status();
        let error_text = response.text().await.unwrap_or_default();
        return Err(format!(
            "Issue comment API error {}: {}",
            status, error_text
        ));
    }

    Ok(IssueCommentPostResult { ok: true })
}

#[derive(serde::Serialize, serde::Deserialize)]
struct IssueCommentInfo {
    author: String,
    body: String,
    created_at: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct IssueDetailInfo {
    number: u64,
    title: String,
    state: String,
    html_url: String,
    comments: u64,
    created_at: String,
    updated_at: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct IssueDetailCommentInfo {
    id: u64,
    author: String,
    body: String,
    created_at: String,
    updated_at: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct IssueDetailResult {
    issue: IssueDetailInfo,
    comments: Vec<IssueDetailCommentInfo>,
    page: u32,
    per_page: u32,
    has_more: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct IssueUpdateResult {
    state: String,
    total_comments: u64,
    new_comments: Vec<IssueCommentInfo>,
}

fn issue_updates_api_url() -> String {
    crate::vercel_api::endpoint_with_override("issue-updates", "XFAST_ISSUE_UPDATES_API_URL")
}

fn issue_detail_api_url() -> String {
    crate::vercel_api::endpoint_with_override("issue-detail", "XFAST_ISSUE_DETAIL_API_URL")
}

#[tauri::command]
async fn check_issue_updates(
    issue_number: u64,
    since: String,
) -> Result<IssueUpdateResult, String> {
    if issue_number == 0 {
        return Err("issue_number must be greater than 0".to_string());
    }

    let client = reqwest::Client::builder()
        .user_agent("XFast Manager")
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

    let api_url = issue_updates_api_url();
    let response = client
        .get(&api_url)
        .query(&[
            ("issueNumber", issue_number.to_string()),
            ("since", since.clone()),
        ])
        .send()
        .await
        .map_err(|e| format!("Failed to fetch issue updates: {}", e))?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(format!("Issue updates API error {}: {}", status, body));
    }

    response
        .json::<IssueUpdateResult>()
        .await
        .map_err(|e| format!("Failed to parse issue updates response: {}", e))
}

#[tauri::command]
async fn get_issue_detail(
    issue_number: u64,
    page: Option<u32>,
    per_page: Option<u32>,
) -> Result<IssueDetailResult, String> {
    if issue_number == 0 {
        return Err("issue_number must be greater than 0".to_string());
    }

    let page = page.unwrap_or(1).max(1);
    let per_page = per_page.unwrap_or(30).clamp(1, 100);

    let client = reqwest::Client::builder()
        .user_agent("XFast Manager")
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

    let api_url = issue_detail_api_url();
    let response = client
        .get(&api_url)
        .query(&[
            ("issueNumber", issue_number.to_string()),
            ("page", page.to_string()),
            ("perPage", per_page.to_string()),
        ])
        .send()
        .await
        .map_err(|e| format!("Failed to fetch issue detail: {}", e))?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(format!("Issue detail API error {}: {}", status, body));
    }

    response
        .json::<IssueDetailResult>()
        .await
        .map_err(|e| format!("Failed to parse issue detail response: {}", e))
}

// ============================================================================
// Installation Commands
// ============================================================================

#[tauri::command]
async fn analyze_addons(
    paths: Vec<String>,
    xplane_path: String,
    passwords: Option<HashMap<String, String>>,
    verification_preferences: Option<HashMap<String, bool>>,
) -> Result<AnalysisResult, String> {
    livery_patterns::ensure_patterns_loaded().await;

    // Run the analysis in a blocking thread pool to avoid blocking the async runtime
    tokio::task::spawn_blocking(move || {
        log_debug!(&format!("Analyzing paths: {:?}", paths), "analysis");
        log_debug!(
            &format!("Starting analysis with X-Plane path: {}", xplane_path),
            "analysis"
        );

        let analyzer = Analyzer::new();
        Ok(analyzer.analyze(paths, &xplane_path, passwords, verification_preferences))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri exposes these installation options as command fields.
async fn install_addons(
    app_handle: tauri::AppHandle,
    db: State<'_, DatabaseState>,
    tasks: Vec<InstallTask>,
    atomic_install_enabled: Option<bool>,
    xplane_path: String,
    delete_source_after_install: Option<bool>,
    auto_sort_scenery: Option<bool>,
    locked_scenery_folder_names: Option<Vec<String>>,
    parallel_enabled: Option<bool>,
    max_parallel: Option<usize>,
) -> Result<InstallResult, String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    log_debug!(
        &format!(
            "Installing {} tasks: {}",
            tasks.len(),
            tasks
                .iter()
                .map(|t| &t.display_name)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ),
        "installation"
    );

    // Capture task names for activity logging
    let task_info: Vec<(String, String)> = tasks
        .iter()
        .map(|t| {
            (
                t.display_name.clone(),
                format!("{:?}", t.addon_type).to_lowercase(),
            )
        })
        .collect();

    let installer = Installer::new(app_handle, scoped_db.clone());

    let result = if parallel_enabled.unwrap_or(false) && tasks.len() > 1 {
        installer
            .install_parallel(
                tasks,
                max_parallel.unwrap_or(3),
                atomic_install_enabled.unwrap_or(false),
                xplane_path,
                delete_source_after_install.unwrap_or(false),
                auto_sort_scenery.unwrap_or(false),
                locked_scenery_folder_names.unwrap_or_default(),
            )
            .await
            .map_err(|e| format!("Installation failed: {}", e))
    } else {
        installer
            .install(
                tasks,
                atomic_install_enabled.unwrap_or(false),
                xplane_path,
                delete_source_after_install.unwrap_or(false),
                auto_sort_scenery.unwrap_or(false),
                locked_scenery_folder_names.unwrap_or_default(),
            )
            .await
            .map_err(|e| format!("Installation failed: {}", e))
    };

    // Log each task result
    if let Ok(ref install_result) = result {
        let conn = scoped_db.clone();
        for (i, tr) in install_result.task_results.iter().enumerate() {
            let item_type = task_info
                .get(i)
                .map(|(_, t)| t.as_str())
                .unwrap_or("unknown");
            activity::log_activity(
                &conn,
                "install",
                item_type,
                &tr.task_name,
                tr.error_message.clone(),
                tr.success,
            )
            .await;
        }
    }

    result
}

// ============================================================================
// Patch Install Commands
// ============================================================================

/// Level 1 — align a patch archive against every installed aircraft and
/// recommend the best-matching one as the install target.
#[tauri::command]
async fn detect_patch_target_aircraft(
    archive_path: String,
    xplane_path: String,
) -> Result<patch::TargetDetection, String> {
    tokio::task::spawn_blocking(move || {
        patch::detect_target_aircraft(std::path::Path::new(&archive_path), &xplane_path)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .map_err(|e| format!("Patch target detection failed: {}", e))
}

/// Level 2 — for a chosen aircraft, infer the archive → aircraft subpath mappings.
#[tauri::command]
async fn infer_patch_mappings(
    archive_path: String,
    xplane_path: String,
    aircraft_folder: String,
) -> Result<patch::PatchPlan, String> {
    tokio::task::spawn_blocking(move || {
        patch::infer_mappings(
            std::path::Path::new(&archive_path),
            &xplane_path,
            &aircraft_folder,
        )
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .map_err(|e| format!("Patch mapping inference failed: {}", e))
}

/// Read-only preview of what a patch install will do (total files written and
/// how many existing files get overwritten) for the chosen aircraft + mappings.
#[tauri::command]
async fn summarize_patch_install(
    archive_path: String,
    xplane_path: String,
    aircraft_folder: String,
    mappings: Vec<patch::PatchMappingInput>,
) -> Result<patch::PatchInstallSummary, String> {
    tokio::task::spawn_blocking(move || {
        patch::summarize_install(
            std::path::Path::new(&archive_path),
            &xplane_path,
            &aircraft_folder,
            &mappings,
        )
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .map_err(|e| format!("Patch summary failed: {}", e))
}

/// Build overlay install tasks from user-confirmed patch mappings. The returned
/// tasks are fed to `install_addons` like any other install.
#[tauri::command]
async fn build_patch_install_tasks(
    archive_path: String,
    password: Option<String>,
    xplane_path: String,
    aircraft_folder: String,
    mappings: Vec<patch::PatchMappingInput>,
    backup_overwritten: bool,
    expected_plan_id: String,
) -> Result<Vec<InstallTask>, String> {
    tokio::task::spawn_blocking(move || {
        patch::build_install_tasks(
            &archive_path,
            password,
            &xplane_path,
            &aircraft_folder,
            mappings,
            backup_overwritten,
            Some(&expected_plan_id),
        )
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .map_err(|e| format!("Failed to build patch tasks: {}", e))
}

/// List installed patches and legacy backups belonging to the selected aircraft.
#[tauri::command]
async fn list_patch_backups(
    xplane_path: String,
    aircraft_folder: String,
) -> Result<Vec<patch::PatchBackupSession>, String> {
    tokio::task::spawn_blocking(move || {
        patch::list_aircraft_backups(&xplane_path, &aircraft_folder)
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
    .map_err(|e| format!("Failed to list aircraft patches: {e:#}"))
}

#[tauri::command]
async fn set_patch_preservation(
    xplane_path: String,
    aircraft_folder: String,
    session_id: String,
    enabled: bool,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        patch::set_patch_preservation(&xplane_path, &aircraft_folder, &session_id, enabled)
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
    .map_err(|e| format!("Failed to save patch preference: {e:#}"))
}

#[tauri::command]
async fn forget_aircraft_patch(
    xplane_path: String,
    aircraft_folder: String,
    session_id: String,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        patch::forget_aircraft_patch(&xplane_path, &aircraft_folder, &session_id)
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
    .map_err(|e| format!("Failed to forget aircraft patch: {e:#}"))
}

/// Restore the overwritten files from a session listed for this aircraft.
#[tauri::command]
async fn revert_patch(
    xplane_path: String,
    aircraft_folder: String,
    session_id: String,
    remove_added_files: Option<bool>,
) -> Result<patch::PatchRestoreResult, String> {
    tokio::task::spawn_blocking(move || {
        patch::restore_aircraft_backup(
            &xplane_path,
            &aircraft_folder,
            &session_id,
            remove_added_files.unwrap_or(false),
        )
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
    .map_err(|e| format!("Failed to revert patch: {e:#}"))
}

// ============================================================================
// Task Control Commands
// ============================================================================

#[tauri::command]
async fn cancel_installation(task_control: State<'_, TaskControl>) -> Result<(), String> {
    task_control.request_cancel_all();
    logger::log_info("Installation cancellation requested", Some("task_control"));
    Ok(())
}

#[tauri::command]
async fn skip_current_task(task_control: State<'_, TaskControl>) -> Result<(), String> {
    task_control.request_skip_current();
    logger::log_info("Current task skip requested", Some("task_control"));
    Ok(())
}

// ============================================================================
// Windows Registry Commands (Context Menu)
// ============================================================================

#[tauri::command]
fn register_context_menu() -> Result<(), String> {
    registry::register_context_menu().map_err(|e| format!("Failed to register context menu: {}", e))
}

#[tauri::command]
fn unregister_context_menu() -> Result<(), String> {
    registry::unregister_context_menu()
        .map_err(|e| format!("Failed to unregister context menu: {}", e))
}

#[tauri::command]
fn is_context_menu_registered() -> bool {
    registry::is_context_menu_registered()
}

#[tauri::command]
fn sync_context_menu_paths() -> Result<bool, String> {
    registry::sync_registry_paths().map_err(|e| format!("Failed to sync context menu paths: {}", e))
}

// ============================================================================
// Logging Commands
// ============================================================================

#[tauri::command]
fn log_from_frontend(level: String, message: String, context: Option<String>) {
    let ctx = context.as_deref();
    match level.to_lowercase().as_str() {
        "error" => logger::log_error(&message, ctx),
        "debug" => {
            // For frontend debug logs, we don't have file/line info, so pass None
            logger::log_debug(&message, ctx, Some("frontend"))
        }
        _ => logger::log_info(&message, ctx),
    }
}

#[tauri::command]
fn get_recent_logs(lines: Option<usize>) -> Vec<String> {
    logger::get_recent_logs(lines.unwrap_or(50))
}

#[tauri::command]
fn get_log_path() -> String {
    logger::get_log_path().to_string_lossy().to_string()
}

#[tauri::command]
fn get_all_logs() -> String {
    logger::get_all_logs()
}

#[tauri::command]
fn open_log_folder() -> Result<(), String> {
    open_in_explorer(logger::get_log_folder())
}

// ========== X-Plane Log Analysis ==========

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct LogIssue {
    /// i18n category key, e.g. "crash", "plugin_error"
    category: String,
    /// "high" | "medium" | "low"
    severity: String,
    /// Up to 5 matching line numbers
    line_numbers: Vec<usize>,
    /// For E/ lines: all consecutive E/ lines in the same block (multi-line).
    /// For other lines: the single matching line.
    sample_line: String,
}

#[derive(serde::Serialize, Default)]
struct SystemInfo {
    xplane_version: Option<String>,
    gpu_model: Option<String>,
    gpu_driver: Option<String>,
}

#[derive(serde::Serialize)]
struct XPlaneLogAnalysis {
    log_path: String,
    is_xplane_log: bool,
    crash_detected: bool,
    session_end: String,
    log_tail: String,
    crash_info: Option<String>,
    issues: Vec<LogIssue>,
    system_info: SystemInfo,
    total_high: usize,
    total_medium: usize,
    total_low: usize,
}

type MatcherFn = Box<dyn Fn(&str, &str) -> bool>;

struct Pattern {
    category: &'static str,
    severity: &'static str,
    matcher: MatcherFn,
}

fn build_patterns() -> Vec<Pattern> {
    vec![
        // ===== HIGH =====
        Pattern {
            category: "crash",
            severity: "high",
            matcher: Box::new(|l, _| is_xplane_crash_marker(l)),
        },
        Pattern {
            category: "plugin_manager_error",
            severity: "high",
            matcher: Box::new(|l, _| {
                l.contains("MACIBM_alert") && l.contains("plugin manager internal error")
            }),
        },
        Pattern {
            category: "scenery_load_failed",
            severity: "high",
            matcher: Box::new(|l, _| {
                l.contains("MACIBM_alert: \u{4ee5}\u{4e0b}\u{5730}\u{666f}\u{5305}\u{6709}\u{95ee}\u{9898}")
            }),
        },
        Pattern {
            category: "aircraft_incompatible",
            severity: "high",
            matcher: Box::new(|l, _| {
                l.contains("MACIBM_alert: The aircraft") && l.contains("has unusable")
            }),
        },
        Pattern {
            category: "vulkan_device_error",
            severity: "high",
            matcher: Box::new(|l, _| l.contains("MACIBM_alert: Vulkan")),
        },
        Pattern {
            category: "system_alert",
            severity: "high",
            matcher: Box::new(|l, _| l.contains("E/SYS: MACIBM_alert")),
        },
        Pattern {
            category: "plugin_assert",
            severity: "high",
            matcher: Box::new(|l, _| l.contains("E/PLG: Plugin assert:")),
        },
        Pattern {
            category: "plugin_error",
            severity: "high",
            matcher: Box::new(|l, ll| {
                l.contains(" E/PLG:")
                    && (ll.contains("error") || ll.contains("fail") || ll.contains("crash"))
            }),
        },
        Pattern {
            category: "vulkan_gfx_error",
            severity: "high",
            matcher: Box::new(|l, _| l.contains(" E/GFX/VK:") && l.contains("VK_ERROR")),
        },
        Pattern {
            category: "gfx_error",
            severity: "high",
            matcher: Box::new(|l, ll| {
                l.contains(" E/GFX:")
                    && (ll.contains("error") || ll.contains("fail") || ll.contains("crash"))
            }),
        },
        Pattern {
            category: "aircraft_model_error",
            severity: "high",
            matcher: Box::new(|l, _| l.contains(" E/ACF:")),
        },
        Pattern {
            category: "heavy_memory_pressure",
            severity: "high",
            matcher: Box::new(|l, _| {
                l.contains("W/MEM: Entered heavy memory pressure state")
                    || l.contains("I/MEM: Entered heavy memory pressure state")
                    || (l.contains("E/MEM:") && l.contains("Physical memory usage"))
            }),
        },
        Pattern {
            category: "missing_plugin_support",
            severity: "high",
            matcher: Box::new(|_, ll| {
                ll.contains("you are missing a required plugin support file")
            }),
        },
        Pattern {
            category: "out_of_memory",
            severity: "high",
            matcher: Box::new(|l, ll| {
                // English patterns
                ll.contains("out of memory")
                    || ll.contains("memory allocation failed")
                    || ll.contains("cannot allocate")
                    // Chinese patterns
                    || l.contains("内存已满")
                    || l.contains("内存不足")
                    // System fatal assert about memory
                    || (l.contains("E/SYS: THREAD FATAL ASSERT") && l.contains("内存"))
            }),
        },
        Pattern {
            category: "memory_status_critical",
            severity: "high",
            matcher: Box::new(|l, _| {
                l.contains(" E/MEM:")
                    && (l.contains("Memory status information")
                        || l.contains("Physical memory usage")
                        || l.contains("Virtual memory usage"))
            }),
        },
        Pattern {
            category: "memory_access_error",
            severity: "high",
            matcher: Box::new(|_, ll| {
                ll.contains("access violation")
                    || ll.contains("segmentation fault")
                    || ll.contains("sigsegv")
            }),
        },
        // ===== MEDIUM =====
        Pattern {
            category: "dsf_error",
            severity: "medium",
            matcher: Box::new(|l, _| l.contains(" E/DSF:")),
        },
        Pattern {
            category: "scenery_error",
            severity: "medium",
            matcher: Box::new(|l, _| l.contains(" E/SCN:")),
        },
        Pattern {
            category: "network_error",
            severity: "medium",
            matcher: Box::new(|l, _| l.contains(" E/NET:")),
        },
        Pattern {
            category: "weather_error",
            severity: "medium",
            matcher: Box::new(|l, _| l.contains(" E/WXR:")),
        },
        Pattern {
            category: "audio_error",
            severity: "medium",
            matcher: Box::new(|l, ll| {
                l.contains(" E/FMOD:") || (l.contains("FMOD") && ll.contains("error"))
            }),
        },
        Pattern {
            category: "negative_memory_pressure",
            severity: "medium",
            matcher: Box::new(|l, _| l.contains("I/MEM: Entered negative memory pressure state")),
        },
        Pattern {
            category: "severe_texture_downscale",
            severity: "medium",
            matcher: Box::new(|l, _| l.contains("I/TEX: Target scale moved to 0.0625")),
        },
        Pattern {
            category: "runloop_backlog",
            severity: "medium",
            matcher: Box::new(|l, _| l.contains("W/RLP: Runloop is backed up")),
        },
        Pattern {
            category: "nvidia_permission",
            severity: "medium",
            matcher: Box::new(|l, _| {
                l.contains(" E/NVAPI:") || l.contains("NVAPI_INVALID_USER_PRIVILEGE")
            }),
        },
        Pattern {
            category: "third_party_blocked",
            severity: "medium",
            matcher: Box::new(|l, _| {
                l.contains("I/GFX/VK: Disabled") && (l.contains("ReShade") || l.contains("GamePP"))
            }),
        },
        Pattern {
            category: "duplicate_plugin",
            severity: "medium",
            matcher: Box::new(|_, ll| ll.contains("a version of this plugin is already loaded")),
        },
        Pattern {
            category: "ssl_failed",
            severity: "medium",
            matcher: Box::new(|l, ll| {
                l.contains("SSL/TLS connection failed")
                    || (ll.contains("schannel") && ll.contains("failed"))
            }),
        },
        // ===== LOW =====
        Pattern {
            category: "regular_memory_pressure",
            severity: "low",
            matcher: Box::new(|l, _| l.contains("I/MEM: Entered regular memory pressure state")),
        },
        Pattern {
            category: "deprecated_dataref",
            severity: "low",
            matcher: Box::new(|l, _| l.contains("Dataref '") && l.contains("has been replaced")),
        },
        Pattern {
            category: "better_pushback_warning",
            severity: "low",
            matcher: Box::new(|l, _| l.contains("BetterPushback") && l.contains("WARN:")),
        },
        Pattern {
            category: "art_controls_modified",
            severity: "low",
            matcher: Box::new(|l, _| l.contains("(Art controls are modified.)")),
        },
    ]
}

/// Collect all consecutive `E/` or `W/`-prefixed lines that form a single block around `idx`.
/// Lines may have timestamp prefixes like "0:00:06.262 E/SYS: ..."
/// If the matched line itself doesn't contain `E/` or `W/`, return just that line.
/// Caps the block at 30 lines to avoid unreasonably large output.
fn extract_consecutive_e_lines(lines: &[String], idx: usize) -> String {
    let is_error_or_warning = |s: &str| s.contains(" E/") || s.contains(" W/");

    if !is_error_or_warning(&lines[idx]) {
        return lines[idx].clone();
    }

    // Extend upward
    let mut start = idx;
    while start > 0 && is_error_or_warning(&lines[start - 1]) {
        start -= 1;
    }
    // Extend downward
    let mut end = idx;
    while end + 1 < lines.len() && is_error_or_warning(&lines[end + 1]) {
        end += 1;
    }
    // Cap to 30 lines
    let end = end.min(start + 29);
    lines[start..=end].join("\n")
}

/// Like extract_consecutive_e_lines but anchored on the crash marker line.
/// Captures consecutive E/ lines immediately above and below the crash line,
/// so the user sees the full error context surrounding the crash.
fn extract_crash_context(lines: &[String], crash_idx: usize) -> String {
    let is_error_line = |s: &str| s.contains(" E/");

    // Extend upward to capture consecutive E/ lines before the crash marker
    let mut start = crash_idx;
    while start > 0 && is_error_line(&lines[start - 1]) {
        start -= 1;
    }
    // Extend downward to capture consecutive E/ lines after the crash marker
    let mut end = crash_idx;
    while end + 1 < lines.len() && is_error_line(&lines[end + 1]) {
        end += 1;
    }
    // Cap to 30 lines
    let end = end.min(start + 29);
    lines[start..=end].join("\n")
}

fn is_xplane_crash_marker(line: &str) -> bool {
    line.contains("This application has crashed")
}

fn is_xplane_normal_shutdown_marker(line: &str) -> bool {
    line.trim()
        .to_ascii_lowercase()
        .contains("x-plane has shut down")
}

fn has_normal_shutdown_ending(lines: &[String]) -> bool {
    lines
        .iter()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(20)
        .any(|line| is_xplane_normal_shutdown_marker(line))
}

fn last_non_empty_line_index(lines: &[String]) -> Option<usize> {
    lines.iter().rposition(|line| !line.trim().is_empty())
}

fn extract_log_tail_context(lines: &[String]) -> String {
    let Some(end) = last_non_empty_line_index(lines) else {
        return String::new();
    };
    let start = (end + 1).saturating_sub(30);
    lines[start..=end].join("\n")
}

fn extract_system_info(lines: &[String]) -> SystemInfo {
    let mut info = SystemInfo::default();

    for line in lines.iter().take(150) {
        // X-Plane version: "Log.txt for X-Plane 12.4.0-..."
        if info.xplane_version.is_none() {
            if let Some(pos) = line.find("Log.txt for X-Plane ") {
                let rest = &line[pos + "Log.txt for X-Plane ".len()..];
                let v: String = rest.split_whitespace().next().unwrap_or("").to_string();
                if !v.is_empty() {
                    info.xplane_version = Some(v);
                }
            } else if let Some(pos) = line.find("Log.txt for ") {
                let rest = &line[pos + "Log.txt for ".len()..];
                let v: String = rest.split_whitespace().next().unwrap_or("").to_string();
                if !v.is_empty() {
                    info.xplane_version = Some(v);
                }
            }
        }

        // GPU model — Vulkan first, then OpenGL
        if info.gpu_model.is_none() {
            for prefix in &["Vulkan Device", "OpenGL Render"] {
                if let Some(pos) = line.find(prefix) {
                    if let Some(colon) = line[pos..].find(':') {
                        let rest = line[pos + colon + 1..].trim();
                        let model = if let Some(p) = rest.rfind(" (") {
                            rest[..p].trim()
                        } else {
                            rest
                        };
                        if !model.is_empty() {
                            info.gpu_model = Some(model.to_string());
                            break;
                        }
                    }
                }
            }
        }

        // GPU driver — Vulkan first, then OpenGL
        if info.gpu_driver.is_none() {
            if let Some(pos) = line.find("Vulkan Driver") {
                if let Some(colon) = line[pos..].find(':') {
                    let driver = line[pos + colon + 1..].trim().to_string();
                    if !driver.is_empty() {
                        info.gpu_driver = Some(driver);
                    }
                }
            } else if let Some(pos) = line.find("OpenGL Version") {
                if let Some(colon) = line[pos..].find(':') {
                    // Format: "4.6.0 NVIDIA 515.76 (2022/07/19)"
                    let rest = line[pos + colon + 1..].trim();
                    let words: Vec<&str> = rest.split_whitespace().collect();
                    if words.len() > 1 {
                        let driver_raw = words[1..].join(" ");
                        let driver = if let Some(p) = driver_raw.rfind(" (") {
                            driver_raw[..p].to_string()
                        } else {
                            driver_raw
                        };
                        if !driver.is_empty() {
                            info.gpu_driver = Some(driver);
                        }
                    }
                }
            }
        }
    }

    info
}

fn has_simulator_log_header(text: &str) -> bool {
    text.lines().take(100).any(|line| {
        let line = line.trim_start_matches('\u{feff}').trim_start();
        line.strip_prefix("Log.txt for X-Plane ")
            .and_then(|tail| tail.bytes().next())
            .is_some_and(|byte| byte.is_ascii_digit())
    })
}

fn analyze_xplane_log_file(xplane_path: &str) -> Result<XPlaneLogAnalysis, String> {
    use std::fs::File;
    use std::io::Read;

    const MAX_LOG_BYTES: u64 = 64 * 1024 * 1024;
    let log_path = std::path::Path::new(xplane_path).join("Log.txt");
    let log_path_str = log_path.to_string_lossy().to_string();
    let file = File::open(&log_path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "Log.txt not found".to_string()
        } else {
            format!("Cannot open Log.txt: {error}")
        }
    })?;
    let mut bytes = Vec::new();
    file.take(MAX_LOG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Cannot read Log.txt: {error}"))?;
    if bytes.len() as u64 > MAX_LOG_BYTES {
        return Err("Log.txt exceeds the 64 MiB diagnostic read limit".into());
    }
    let text = String::from_utf8_lossy(&bytes);
    let is_xplane_log = has_simulator_log_header(&text);
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();

    let system_info = extract_system_info(&lines);

    let patterns = build_patterns();

    // category -> (severity, line_numbers, sample_line)
    let mut issue_map: std::collections::HashMap<&'static str, (&'static str, Vec<usize>, String)> =
        std::collections::HashMap::new();

    let mut first_crash_marker_idx: Option<usize> = None;

    for (idx, line) in lines.iter().enumerate() {
        let line_lower = line.to_lowercase();

        if is_xplane_crash_marker(line) && first_crash_marker_idx.is_none() {
            first_crash_marker_idx = Some(idx);
        }

        for pat in &patterns {
            if (pat.matcher)(line, &line_lower) {
                let entry = issue_map.entry(pat.category).or_insert((
                    pat.severity,
                    Vec::new(),
                    String::new(),
                ));
                if entry.1.len() < 5 {
                    entry.1.push(idx + 1);
                    // Keep the largest consecutive E/ block found so far
                    let block = extract_consecutive_e_lines(&lines, idx);
                    if block.len() > entry.2.len() {
                        entry.2 = block;
                    }
                }
            }
        }
    }

    // Absence of a shutdown marker cannot distinguish a live, truncated or
    // interrupted log. Only an explicit X-Plane crash marker confirms a crash.
    let crash_detected = first_crash_marker_idx.is_some();
    let session_end = if crash_detected {
        "crash"
    } else if has_normal_shutdown_ending(&lines) {
        "normal"
    } else {
        "unknown"
    }
    .to_string();
    let log_tail = extract_log_tail_context(&lines);
    let crash_info = first_crash_marker_idx.map(|idx| extract_crash_context(&lines, idx));

    let sev_order = |s: &str| match s {
        "high" => 0u8,
        "medium" => 1,
        _ => 2,
    };
    let mut issues: Vec<LogIssue> = issue_map
        .into_iter()
        .map(|(cat, (sev, nums, sample))| LogIssue {
            category: cat.to_string(),
            severity: sev.to_string(),
            line_numbers: nums,
            sample_line: sample,
        })
        .collect();
    issues.sort_by_key(|i| sev_order(&i.severity));

    let total_high = issues.iter().filter(|i| i.severity == "high").count();
    let total_medium = issues.iter().filter(|i| i.severity == "medium").count();
    let total_low = issues.iter().filter(|i| i.severity == "low").count();

    Ok(XPlaneLogAnalysis {
        log_path: log_path_str,
        is_xplane_log,
        crash_detected,
        session_end,
        log_tail,
        crash_info,
        issues,
        system_info,
        total_high,
        total_medium,
        total_low,
    })
}

#[tauri::command]
async fn analyze_xplane_log(xplane_path: String) -> Result<XPlaneLogAnalysis, String> {
    tokio::task::spawn_blocking(move || analyze_xplane_log_file(&xplane_path))
        .await
        .map_err(|error| format!("Log inspection task failed: {error}"))?
}

#[tauri::command]
async fn analyze_crash_report(
    xplane_path: String,
    log_issues: Vec<LogIssue>,
    skip_date_check: bool,
) -> Result<Option<crash_analysis::DeepCrashAnalysis>, String> {
    crash_analysis::analyze_crash_report(&xplane_path, &log_issues, skip_date_check).await
}

#[cfg(test)]
mod log_analysis_tests {
    use super::*;

    fn analyze_log_lines(lines: &[&str]) -> XPlaneLogAnalysis {
        let temp = tempfile::tempdir().expect("failed to create tempdir");
        std::fs::write(temp.path().join("Log.txt"), lines.join("\n"))
            .expect("failed to write Log.txt");

        analyze_xplane_log_file(&temp.path().to_string_lossy()).expect("failed to analyze Log.txt")
    }

    #[test]
    fn identifies_the_simulator_header_without_accepting_an_installer_log() {
        assert!(has_simulator_log_header(
            "\u{feff}Log.txt for X-Plane 12.4.4\n"
        ));
        assert!(!has_simulator_log_header(
            "Installer Log.txt for X-Plane Installer 5.10\nX-Plane"
        ));
    }

    #[test]
    fn unfinished_xplane_log_is_inconclusive() {
        let result = analyze_log_lines(&[
            "Log.txt for X-Plane 12.4.0",
            "[NSC] [INFO] UiService initialized",
        ]);
        assert!(result.is_xplane_log);
        assert!(!result.crash_detected);
        assert_eq!(result.session_end, "unknown");
        assert!(result.crash_info.is_none());
        assert!(result.log_tail.contains("UiService initialized"));
        assert!(result.issues.iter().all(|issue| issue.category != "crash"));
    }

    #[test]
    fn normal_xplane_shutdown_marker_is_not_detected_as_crash() {
        let result = analyze_log_lines(&[
            "Log.txt for X-Plane 12.4.0",
            "X-System folder:'C:\\X-Plane 12', case sensitive=0",
            "Plugin unload complete.",
            "Clean exit from threads.",
            "----- X-Plane has shut down -----",
        ]);

        assert!(result.is_xplane_log);
        assert!(!result.crash_detected);
        assert!(result.issues.iter().all(|issue| issue.category != "crash"));
    }

    #[test]
    fn explicit_xplane_crash_marker_is_detected_as_crash() {
        let result = analyze_log_lines(&[
            "Log.txt for X-Plane 12.4.0",
            "X-System folder:'C:\\X-Plane 12', case sensitive=0",
            "0:00:02.000 E/GFX: VK_ERROR_DEVICE_LOST",
            "--=={This application has crashed!}==--",
        ]);

        assert!(result.is_xplane_log);
        assert!(result.crash_detected);
        assert!(result
            .crash_info
            .as_deref()
            .unwrap_or("")
            .contains("This application has crashed"));
    }
}

// ========== Scenery Folder Commands ==========

fn validate_scenery_folder_name(folder_name: &str) -> error::ApiResult<()> {
    if folder_name.is_empty()
        || folder_name.contains("..")
        || folder_name.contains('/')
        || folder_name.contains('\\')
    {
        return Err(error::ApiError::security_violation(
            "Invalid folder name: path traversal not allowed",
        ));
    }
    Ok(())
}

fn resolve_scenery_entry_path(
    xplane_path: &str,
    folder_name: &str,
) -> error::ApiResult<(PathBuf, PathBuf)> {
    validate_scenery_folder_name(folder_name)?;

    let base_path = PathBuf::from(xplane_path).join("Custom Scenery");
    let candidate = base_path.join(folder_name);
    if candidate.exists() {
        return Ok((candidate, base_path));
    }

    #[cfg(target_os = "windows")]
    {
        let lnk_path = base_path.join(format!("{}.lnk", folder_name));
        if lnk_path.exists() {
            return Ok((lnk_path, base_path));
        }
    }

    Err(error::ApiError::with_details(
        error::ApiErrorCode::NotFound,
        "Scenery folder not found",
        folder_name,
    ))
}

#[cfg(target_os = "windows")]
#[allow(clippy::permissions_set_readonly_false)]
fn clear_scenery_readonly_attribute(path: &Path) -> std::io::Result<()> {
    let metadata = fs::metadata(path)?;
    let mut permissions = metadata.permissions();
    if permissions.readonly() {
        permissions.set_readonly(false);
        fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn clear_scenery_readonly_attribute(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn add_scenery_write_permission(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = fs::metadata(path)?;
    let mut permissions = metadata.permissions();
    let mut mode = permissions.mode();
    mode |= 0o200;
    if metadata.is_dir() {
        mode |= 0o100;
    }
    permissions.set_mode(mode);
    fs::set_permissions(path, permissions)?;
    Ok(())
}

#[cfg(not(unix))]
fn add_scenery_write_permission(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

fn relax_scenery_delete_permissions_recursive(path: &Path) {
    for entry in WalkDir::new(path).follow_links(false).into_iter().flatten() {
        if entry.file_type().is_symlink() {
            continue;
        }

        let entry_path = entry.path();
        let _ = clear_scenery_readonly_attribute(entry_path);
        let _ = add_scenery_write_permission(entry_path);
    }
}

fn is_scenery_delete_access_error(cause: &std::io::Error) -> bool {
    cause.kind() == ErrorKind::PermissionDenied || error::is_windows_file_lock(cause)
}

fn scenery_delete_error(folder_name: &str, cause: std::io::Error) -> error::ApiError {
    let message = if error::is_windows_file_lock(&cause) {
        format!(
            "Could not delete {folder_name} because a file is in use. Close X-Plane and any other program using the folder, then try again. Last error: {cause}"
        )
    } else if cause.kind() == ErrorKind::PermissionDenied {
        format!(
            "Could not delete {folder_name}. Close any program using the folder, check that you have permission to modify it, then try again. Last error: {cause}"
        )
    } else {
        format!("Could not delete {folder_name}: {cause}")
    };

    let mut api_error = error::ApiError::from(cause);
    api_error.message = message;
    api_error
}

fn remove_scenery_file_with_permission_fix(path: &Path, folder_name: &str) -> error::ApiResult<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            let _ = clear_scenery_readonly_attribute(path);
            let _ = add_scenery_write_permission(path);
            fs::remove_file(path)
        }
        result => result,
    }
    .map_err(|cause| scenery_delete_error(folder_name, cause))
}

fn remove_scenery_dir_all_with_permission_fix(
    path: &Path,
    folder_name: &str,
) -> error::ApiResult<()> {
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            relax_scenery_delete_permissions_recursive(path);
            fs::remove_dir_all(path)
        }
        result => result,
    }
    .map_err(|cause| scenery_delete_error(folder_name, cause))
}

fn remove_scenery_symlink_with_permission_hint(
    path: &Path,
    folder_name: &str,
) -> error::ApiResult<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(file_error) => match fs::remove_dir(path) {
            Ok(()) => Ok(()),
            Err(dir_error) => {
                if is_scenery_delete_access_error(&dir_error) {
                    return Err(scenery_delete_error(folder_name, dir_error));
                }
                if is_scenery_delete_access_error(&file_error) {
                    return Err(scenery_delete_error(folder_name, file_error));
                }
                Err(error::ApiError::internal(format!(
                    "Failed to delete scenery link: {} ({}; {})",
                    folder_name, file_error, dir_error
                )))
            }
        },
    }
}

#[cfg(all(test, windows))]
mod scenery_delete_tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn locked_scenery_folder_can_be_retried_without_reporting_a_bug() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Test Scenery");
        let scenery_file = folder.join("library.txt");
        fs::create_dir(&folder).unwrap();
        fs::write(&scenery_file, b"test scenery").unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&scenery_file)
            .unwrap();

        let error =
            remove_scenery_dir_all_with_permission_fix(&folder, "Test Scenery").unwrap_err();
        assert_eq!(error.code, error::ApiErrorCode::EnvironmentError);
        assert!(!error.reportable);
        assert!(error.message.contains("Close X-Plane"));
        assert!(scenery_file.is_file());

        drop(lock);
        remove_scenery_dir_all_with_permission_fix(&folder, "Test Scenery").unwrap();
        assert!(!folder.exists());
    }
}

#[tauri::command]
fn open_scenery_folder(xplane_path: String, folder_name: String) -> error::ApiResult<()> {
    let (entry_path, base_path) = resolve_scenery_entry_path(&xplane_path, &folder_name)?;
    let metadata = fs::symlink_metadata(&entry_path)
        .map_err(|e| error::ApiError::validation(format!("Invalid path: {}", e)))?;

    // If it's a symlink, open the link itself to allow external targets
    if metadata.file_type().is_symlink() {
        return open_in_explorer(&entry_path).map_err(error::ApiError::internal);
    }

    // For regular directories/files, enforce canonical base containment
    let canonical_path = path_utils::validate_child_path(&base_path, &entry_path)
        .map_err(|e| error::ApiError::validation(format!("Invalid path: {}", e)))?;

    open_in_explorer(&canonical_path).map_err(error::ApiError::internal)
}

#[tauri::command]
async fn delete_scenery_folder(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    folder_name: String,
) -> error::ApiResult<()> {
    let scoped_db = db.get_for_root(&xplane_path).await?;

    let (entry_path, base_path) = resolve_scenery_entry_path(&xplane_path, &folder_name)?;
    let metadata = fs::symlink_metadata(&entry_path)
        .map_err(|e| error::ApiError::validation(format!("Invalid path: {}", e)))?;

    if metadata.file_type().is_symlink() {
        // Remove the symlink itself without following it
        remove_scenery_symlink_with_permission_hint(&entry_path, &folder_name)?;
    } else if metadata.is_file() {
        // Handle Windows .lnk shortcuts or other file entries
        remove_scenery_file_with_permission_fix(&entry_path, &folder_name)?;
    } else {
        // Security: Use validate_child_path for strict path validation to prevent path traversal attacks
        let canonical_path = path_utils::validate_child_path(&base_path, &entry_path)
            .map_err(|e| error::ApiError::validation(format!("Invalid path: {}", e)))?;

        // Delete the folder using the canonical path for safety
        remove_scenery_dir_all_with_permission_fix(&canonical_path, &folder_name)?;
    }

    // Remove only this registration; deleting a package must not reorder other entries.
    let packs_manager = scenery_packs_manager::SceneryPacksManager::new(
        std::path::Path::new(&xplane_path),
        scoped_db.clone(),
    );
    if let Err(e) = packs_manager.remove_entry_from_ini(&folder_name).await {
        logger::log_error(
            &format!("Failed to remove scenery registration: {}", e),
            Some("scenery"),
        );
    }

    // Remove from scenery index if it exists
    if let Err(e) =
        scenery_index::remove_scenery_entry(&scoped_db.clone(), &xplane_path, &folder_name).await
    {
        logger::log_error(
            &format!("Failed to remove scenery from index: {}", e),
            Some("scenery"),
        );
    }

    logger::log_info(
        &format!("Deleted scenery folder: {}", folder_name),
        Some("scenery"),
    );

    Ok(())
}

#[tauri::command]
fn set_log_locale(locale: String) {
    logger::set_locale(&locale);
}

#[tauri::command]
fn set_log_level(level: String) {
    let log_level = match level.to_lowercase().as_str() {
        "debug" => logger::LogLevel::Debug,
        "info" => logger::LogLevel::Info,
        "error" => logger::LogLevel::Error,
        _ => logger::LogLevel::Info, // Default to Info
    };
    logger::set_log_level(log_level);
}

// ========== Path Validation Commands ==========

#[tauri::command]
fn check_path_exists(path: String) -> bool {
    std::path::Path::new(&path).exists()
}

fn is_xplane_simulator_name(name: &std::ffi::OsStr) -> bool {
    let lower = name.to_string_lossy().to_ascii_lowercase();
    #[cfg(windows)]
    let Some(name) = lower.strip_suffix(".exe") else {
        return false;
    };
    #[cfg(not(windows))]
    let name = lower.as_str();
    let Some(suffix) = name.strip_prefix("x-plane") else {
        return false;
    };
    if suffix.is_empty() || matches!(suffix, "-x86_64" | "-aarch64") {
        return true;
    }
    // Accept versioned simulator filenames such as X-Plane12.exe. Installers,
    // updaters and auxiliary executables have no simulator version suffix.
    suffix
        .trim_start_matches([' ', '-', '_'])
        .bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_digit())
        && !suffix.contains("installer")
        && !suffix.contains("updater")
}

#[cfg(target_os = "windows")]
fn find_xplane_executable_in_root(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let exact = path.join("X-Plane.exe");
    if exact.is_file() {
        return Some(exact);
    }

    let mut candidates: Vec<std::path::PathBuf> = std::fs::read_dir(path)
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|entry_path| {
            entry_path.is_file() && entry_path.file_name().is_some_and(is_xplane_simulator_name)
        })
        .collect();

    candidates.sort();
    candidates.into_iter().next()
}

#[cfg(target_os = "macos")]
fn find_xplane_executable_in_root(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let app_path = path.join("X-Plane.app");
    app_path.exists().then_some(app_path)
}

#[cfg(target_os = "linux")]
fn find_xplane_executable_in_root(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut candidates: Vec<std::path::PathBuf> = std::fs::read_dir(path)
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|entry_path| {
            entry_path.is_file() && entry_path.file_name().is_some_and(is_xplane_simulator_name)
        })
        .collect();

    candidates.sort();
    candidates.into_iter().next()
}

#[tauri::command]
fn launch_xplane(xplane_path: String, args: Option<Vec<String>>) -> Result<(), String> {
    let path = std::path::Path::new(&xplane_path);
    let extra_args = args.unwrap_or_default();

    validate_xplane_root_path(path)?;

    #[cfg(target_os = "windows")]
    {
        let exe_path = find_xplane_executable_in_root(path)
            .ok_or_else(|| "X-Plane executable not found (expected X-Plane*.exe)".to_string())?;

        // Try to launch without elevation first
        std::process::Command::new(&exe_path)
            .args(&extra_args)
            .spawn()
            .map_err(|error| xplane_launch::windows_launch_error(&exe_path, error))?;
        logger::log_info("X-Plane launched successfully", Some("app"));
    }

    #[cfg(target_os = "macos")]
    {
        // macOS uses 'open' command for .app bundles
        let app_path = find_xplane_executable_in_root(path)
            .ok_or_else(|| "X-Plane.app not found in selected folder".to_string())?;
        let mut cmd = std::process::Command::new("open");
        cmd.arg(&app_path);
        if !extra_args.is_empty() {
            cmd.arg("--args");
            cmd.args(&extra_args);
        }
        cmd.spawn()
            .map_err(|e| format!("Failed to launch X-Plane: {}", e))?;
    }

    #[cfg(target_os = "linux")]
    {
        let exe_path = find_xplane_executable_in_root(path)
            .ok_or_else(|| "X-Plane executable not found (expected X-Plane*)".to_string())?;
        std::process::Command::new(exe_path)
            .args(&extra_args)
            .spawn()
            .map_err(|e| {
                if e.raw_os_error() == Some(8) {
                    "Selected X-Plane executable is not runnable on this system (Exec format error). Check that the X-Plane path points to the correct executable for your platform and that the file has execute permission."
                        .to_string()
                } else {
                    format!("Failed to launch X-Plane: {}", e)
                }
            })?;
    }

    logger::log_info("X-Plane launched", Some("app"));
    Ok(())
}

/// Run a command in a blocking task and check if the process was found
#[tauri::command]
async fn is_xplane_running() -> Result<bool, String> {
    let state = tokio::task::spawn_blocking(|| {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
        let mut system = System::new();
        if system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing(),
        ) == 0
        {
            return Err("Could not enumerate processes".to_string());
        }
        Ok(system
            .processes()
            .values()
            .any(|process| is_xplane_simulator_name(process.name())))
    })
    .await
    .map_err(|error| format!("Process inspection task failed: {error}"))
    .and_then(|state| state);
    match &state {
        Ok(running) => log_xplane_running_state_once(
            if *running {
                XPLANE_RUNNING_STATE_RUNNING
            } else {
                XPLANE_RUNNING_STATE_NOT_RUNNING
            },
            format!("X-Plane running check: {running}"),
        ),
        Err(error) => {
            log_xplane_running_state_once(XPLANE_RUNNING_STATE_CHECK_FAILED, error.clone())
        }
    }
    state
}

#[tauri::command]
fn validate_xplane_path(path: String) -> Result<bool, String> {
    let path_obj = std::path::Path::new(&path);

    // Check if path exists
    if !path_obj.exists() {
        return Ok(false);
    }

    // Check if it's a directory
    if !path_obj.is_dir() {
        return Ok(false);
    }

    Ok(find_xplane_executable_in_root(path_obj).is_some())
}

fn validate_xplane_root_path(path: &std::path::Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("X-Plane path must be absolute: {}", path.display()));
    }

    if !path.exists() {
        return Err(format!("X-Plane path does not exist: {}", path.display()));
    }

    if !path.is_dir() {
        return Err(format!(
            "X-Plane path is not a directory: {}",
            path.display()
        ));
    }

    if find_xplane_executable_in_root(path).is_none() {
        return Err(format!(
            "X-Plane executable not found in path: {}",
            path.display()
        ));
    }

    Ok(())
}

#[cfg(test)]
mod launch_tests {
    #[cfg(target_os = "windows")]
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn validate_xplane_path_accepts_prefixed_windows_executable() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("X-Plane12.exe"), b"").unwrap();

        assert_eq!(
            validate_xplane_path(temp.path().display().to_string()).unwrap(),
            true
        );
        assert!(find_xplane_executable_in_root(temp.path()).is_some());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn validate_xplane_root_path_rejects_missing_executable() {
        let temp = tempfile::tempdir().unwrap();

        let error = validate_xplane_root_path(temp.path()).unwrap_err();
        assert!(error.contains("X-Plane executable not found"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn installer_executables_do_not_satisfy_the_simulator_check() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["X-Plane Installer.exe", "X-Plane 12 Installer.exe"] {
            std::fs::write(temp.path().join(name), b"").unwrap();
        }
        assert!(find_xplane_executable_in_root(temp.path()).is_none());
    }
}

// ========== Update Commands ==========

#[tauri::command]
async fn check_for_updates(
    manual: bool,
    include_pre_release: bool,
) -> Result<updater::UpdateInfo, String> {
    let checker = updater::UpdateChecker::new();
    checker.check_for_updates(manual, include_pre_release).await
}

#[tauri::command]
fn get_last_check_time() -> Option<i64> {
    updater::get_last_check_time()
}

// ========== Library Download Links Commands ==========

#[tauri::command]
async fn lookup_library_links(
    library_names: Vec<String>,
) -> Result<std::collections::HashMap<String, Option<String>>, String> {
    Ok(library_links::lookup_library_links_local(library_names).await)
}

#[tauri::command]
async fn lookup_library_links_remote(
    library_names: Vec<String>,
    force_refresh: Option<bool>,
) -> Result<std::collections::HashMap<String, Option<String>>, String> {
    library_links::lookup_library_links_remote(library_names, force_refresh.unwrap_or(false)).await
}

// ========== Scenery Auto-Sorting Commands ==========

#[tauri::command]
fn set_scenery_auto_sort(enabled: bool) {
    scenery_sorting::set_auto_sort_enabled(enabled);
}

#[tauri::command]
async fn get_scenery_classification(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    folder_name: String,
) -> error::ApiResult<SceneryPackageInfo> {
    let scoped_db = db.get_for_root(&xplane_path).await?;

    let db = scoped_db.clone();
    let xplane_path = std::path::Path::new(&xplane_path);
    let scenery_path = xplane_path.join("Custom Scenery").join(&folder_name);

    if !scenery_path.exists() {
        return Err(error::ApiError::not_found(format!(
            "Scenery folder not found: {}",
            folder_name
        )));
    }

    let index_manager = SceneryIndexManager::new(xplane_path, db);
    index_manager
        .get_or_classify(&scenery_path)
        .await
        .map_err(|e| error::ApiError::internal(format!("Classification failed: {}", e)))
}

#[tauri::command]
async fn sort_scenery_packs(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    locked_folder_names: Option<Vec<String>>,
) -> Result<bool, String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    if !scenery_sorting::auto_sort_enabled() {
        return Err("Scenery auto-sorting is disabled in Settings".to_string());
    }
    let db = scoped_db.clone();
    let db_for_log = db.clone();
    let xplane_path = std::path::Path::new(&xplane_path);
    let index_manager = SceneryIndexManager::new(xplane_path, db);
    let packs_manager = SceneryPacksManager::new(xplane_path, db_for_log.clone());

    logger::log_info("Resetting scenery index sort order", Some("scenery"));

    let has_changes = if let Some(locked_folder_names) = locked_folder_names {
        index_manager
            .reset_sort_order_with_locked_entries(locked_folder_names)
            .await
            .map_err(|e| format!("Failed to reset sort order: {}", e))?
    } else {
        index_manager
            .reset_sort_order()
            .await
            .map_err(|e| format!("Failed to reset sort order: {}", e))?
    };

    logger::log_info(
        "Scenery index sort order reset successfully",
        Some("scenery"),
    );

    packs_manager
        .reset_global_airports_position_to_default()
        .await
        .map_err(|e| format!("Failed to reset Global Airports position: {}", e))?;

    if has_changes {
        activity::log_activity(
            &db_for_log,
            "scenery_sort",
            "scenery",
            "scenery_packs.ini",
            None,
            true,
        )
        .await;
    }

    Ok(has_changes)
}

#[tauri::command]
async fn rebuild_scenery_index(
    db: State<'_, DatabaseState>,
    xplane_path: String,
) -> Result<SceneryIndexStats, String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    // Rebuild replaces all data, so an incompatible schema can be silently fixed first.
    // Use reset_for_root() (not reset_schema) so the pool is replaced with a fresh one,
    // clearing any stale sqlx prepared-statement caches.
    if !database::is_schema_compatible(&scoped_db.clone())
        .await
        .map_err(|e| e.to_string())?
    {
        logger::log_info(
            "Incompatible schema detected before rebuild — resetting",
            Some("database"),
        );
        db.reset_for_root(&xplane_path)
            .await
            .map_err(|e| e.to_string())?;
    }

    let db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;
    let xplane_path = std::path::Path::new(&xplane_path);
    let index_manager = SceneryIndexManager::new(xplane_path, db);

    logger::log_info("Rebuilding scenery index", Some("scenery"));

    let index = index_manager
        .rebuild_index()
        .await
        .map_err(|e| format!("Failed to rebuild index: {}", e))?;

    // Compute stats from the in-memory index directly to avoid a second DB read.
    // A SELECT on all columns can fail due to sqlx prepared-statement cache staleness
    // after a DROP + CREATE TABLE schema reset on the same connection pool.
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

/// Reset the scenery database by deleting it entirely
/// This is useful when the database schema version is incompatible
#[tauri::command]
async fn reset_scenery_database(
    db: State<'_, DatabaseState>,
    xplane_path: String,
) -> Result<bool, String> {
    db.reset_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;
    Ok(true)
}

#[tauri::command]
async fn check_database_compatibility(
    db: State<'_, DatabaseState>,
    xplane_path: String,
) -> Result<bool, String> {
    database::is_schema_compatible(
        &db.get_for_root(&xplane_path)
            .await
            .map_err(|e| e.to_string())?,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn reset_and_reinitialize(
    db: State<'_, DatabaseState>,
    xplane_path: String,
) -> Result<(), String> {
    db.reset_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_scenery_index_stats(
    db: State<'_, DatabaseState>,
    xplane_path: String,
) -> Result<SceneryIndexStats, String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let db = scoped_db.clone();
    let xplane_path = std::path::Path::new(&xplane_path);
    let index_manager = SceneryIndexManager::new(xplane_path, db);

    index_manager
        .get_stats()
        .await
        .map_err(|e| format!("Failed to get stats: {}", e))
}

#[tauri::command]
async fn get_scenery_index_status(
    db: State<'_, DatabaseState>,
    xplane_path: String,
) -> Result<SceneryIndexStatus, String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let db = scoped_db.clone();
    let xplane_path = std::path::Path::new(&xplane_path);
    let index_manager = SceneryIndexManager::new(xplane_path, db);

    index_manager
        .index_status()
        .await
        .map_err(|e| format!("Failed to get index status: {}", e))
}

#[tauri::command]
async fn quick_scan_scenery_index(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    locked_folder_names: Option<Vec<String>>,
) -> Result<SceneryIndexScanResult, String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let db = scoped_db.clone();
    let xplane_path = std::path::Path::new(&xplane_path);
    let index_manager = SceneryIndexManager::new(xplane_path, db);

    let result = if let Some(locked_folder_names) = locked_folder_names {
        index_manager
            .quick_scan_and_update_with_locked_entries(locked_folder_names)
            .await
            .map_err(|e| format!("Failed to quick scan scenery index: {}", e))?
    } else {
        index_manager
            .quick_scan_and_update()
            .await
            .map_err(|e| format!("Failed to quick scan scenery index: {}", e))?
    };

    Ok(result)
}

#[tauri::command]
async fn sync_scenery_packs_with_folder(
    db: State<'_, DatabaseState>,
    xplane_path: String,
) -> Result<usize, String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let db = scoped_db.clone();
    let xplane_path = std::path::Path::new(&xplane_path);
    let manager = SceneryPacksManager::new(xplane_path, db);

    manager
        .sync_with_folder()
        .await
        .map_err(|e| format!("Failed to sync scenery packs: {}", e))
}

#[tauri::command]
async fn get_scenery_manager_data(
    db: State<'_, DatabaseState>,
    xplane_path: String,
) -> Result<SceneryManagerData, String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let db = scoped_db.clone();
    let xplane_path = std::path::Path::new(&xplane_path);
    let index_manager = SceneryIndexManager::new(xplane_path, db);

    index_manager
        .get_manager_data()
        .await
        .map_err(|e| format!("Failed to get scenery manager data: {}", e))
}

#[tauri::command]
async fn update_scenery_entry(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    folder_name: String,
    enabled: Option<bool>,
    sort_order: Option<u32>,
    category: Option<models::SceneryCategory>,
) -> Result<(), String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let db = scoped_db.clone();
    let xplane_path = std::path::Path::new(&xplane_path);
    if folder_name == GLOBAL_AIRPORTS_ENTRY_NAME {
        let packs_manager = SceneryPacksManager::new(xplane_path, db);
        if let Some(enabled) = enabled {
            packs_manager
                .set_global_airports_enabled(enabled)
                .await
                .map_err(|e| format!("Failed to update Global Airports state: {}", e))?;
        }
        if let Some(sort_order) = sort_order {
            packs_manager
                .set_global_airports_sort_order(sort_order)
                .await
                .map_err(|e| format!("Failed to update Global Airports position: {}", e))?;
        }
        if let Some(category) = category {
            packs_manager
                .set_global_airports_category(&category)
                .await
                .map_err(|e| format!("Failed to update Global Airports category: {}", e))?;
        }
        return Ok(());
    }

    let index_manager = SceneryIndexManager::new(xplane_path, db);

    index_manager
        .update_entry(&folder_name, enabled, sort_order, category)
        .await
        .map_err(|e| format!("Failed to update scenery entry: {}", e))
}

#[tauri::command]
async fn move_scenery_entry(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    folder_name: String,
    new_sort_order: u32,
) -> Result<(), String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let db = scoped_db.clone();
    let xplane_path = std::path::Path::new(&xplane_path);
    if folder_name == GLOBAL_AIRPORTS_ENTRY_NAME {
        return SceneryPacksManager::new(xplane_path, db)
            .set_global_airports_sort_order(new_sort_order)
            .await
            .map_err(|e| format!("Failed to move Global Airports entry: {}", e));
    }

    let index_manager = SceneryIndexManager::new(xplane_path, db);

    index_manager
        .move_entry(&folder_name, new_sort_order)
        .await
        .map_err(|e| format!("Failed to move scenery entry: {}", e))
}

#[tauri::command]
async fn apply_scenery_changes(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    entries: Vec<models::SceneryEntryUpdate>,
    reorder: Option<bool>,
) -> Result<(), String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let db = scoped_db.clone();
    let xplane_path = std::path::Path::new(&xplane_path);
    validate_xplane_root_path(xplane_path)?;
    let index_manager = SceneryIndexManager::new(xplane_path, db.clone());

    logger::log_info("Applying scenery changes to index and ini", Some("scenery"));

    let mut global_airports_enabled: Option<bool> = None;
    let mut global_airports_sort_order: Option<u32> = None;
    let mut global_airports_category: Option<models::SceneryCategory> = None;
    let index_updates: Vec<models::SceneryEntryUpdate> = entries
        .into_iter()
        .filter_map(|entry| {
            if entry.folder_name == GLOBAL_AIRPORTS_ENTRY_NAME {
                global_airports_enabled = Some(entry.enabled);
                global_airports_sort_order = Some(entry.sort_order);
                global_airports_category = entry.category;
                None
            } else {
                Some(entry)
            }
        })
        .collect();

    // Update index with all entry changes
    index_manager
        .batch_update_entries(&index_updates)
        .await
        .map_err(|e| format!("Failed to update index: {}", e))?;

    // Apply to ini file
    let db_for_log = db.clone();
    let packs_manager = SceneryPacksManager::new(xplane_path, db);
    if let Some(enabled) = global_airports_enabled {
        packs_manager
            .set_global_airports_enabled(enabled)
            .await
            .map_err(|e| format!("Failed to update Global Airports state: {}", e))?;
    }
    if let Some(sort_order) = global_airports_sort_order {
        packs_manager
            .set_global_airports_sort_order(sort_order)
            .await
            .map_err(|e| format!("Failed to update Global Airports position: {}", e))?;
    }
    if let Some(category) = global_airports_category {
        packs_manager
            .set_global_airports_category(&category)
            .await
            .map_err(|e| format!("Failed to update Global Airports category: {}", e))?;
    }
    let apply_result = if reorder.unwrap_or(false) {
        packs_manager.apply_order_from_index().await
    } else {
        packs_manager.apply_from_index().await
    };
    apply_result.map_err(|e| format!("Failed to apply scenery changes: {}", e))?;

    logger::log_info("Scenery changes applied successfully", Some("scenery"));

    let count = index_updates.len() + usize::from(global_airports_sort_order.is_some());
    activity::log_activity(
        &db_for_log,
        "config_change",
        "scenery",
        "scenery_packs.ini",
        Some(format!("{{\"entriesUpdated\":{}}}", count)),
        true,
    )
    .await;

    Ok(())
}

// ========== Management Commands ==========

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedAddonUpdateProgressEvent {
    xplane_path: String,
    root_generation: Option<u64>,
    #[serde(flatten)]
    progress: addon_updater::AddonUpdateProgressEvent,
}

fn emit_scoped_addon_update_progress(
    app_handle: &tauri::AppHandle,
    xplane_path: &str,
    root_generation: Option<u64>,
    progress: addon_updater::AddonUpdateProgressEvent,
) {
    let _ = app_handle.emit(
        "addon-update-progress",
        ScopedAddonUpdateProgressEvent {
            xplane_path: xplane_path.to_owned(),
            root_generation,
            progress,
        },
    );
}

fn emit_addon_update_status(
    app_handle: &tauri::AppHandle,
    xplane_path: &str,
    root_generation: Option<u64>,
    item_type: &str,
    folder_name: &str,
    stage: &str,
    status: &str,
    message: Option<String>,
) {
    emit_scoped_addon_update_progress(
        app_handle,
        xplane_path,
        root_generation,
        addon_updater::AddonUpdateProgressEvent {
            item_type: item_type.to_string(),
            folder_name: folder_name.to_string(),
            stage: stage.to_string(),
            status: status.to_string(),
            percentage: if status.eq_ignore_ascii_case("completed") {
                100.0
            } else {
                0.0
            },
            processed_units: 0,
            total_units: 0,
            processed_bytes: 0,
            total_bytes: 0,
            speed_bytes_per_sec: 0.0,
            current_file: None,
            message,
        },
    );
}

#[cfg(test)]
mod addon_update_scope_tests {
    #[test]
    fn progress_payload_retains_request_root_and_generation() {
        let payload = super::ScopedAddonUpdateProgressEvent {
            xplane_path: "XP-A".to_owned(),
            root_generation: Some(7),
            progress: crate::addon_updater::AddonUpdateProgressEvent {
                item_type: "aircraft".to_owned(),
                folder_name: "SameName".to_owned(),
                stage: "install".to_owned(),
                status: "completed".to_owned(),
                percentage: 100.0,
                processed_units: 1,
                total_units: 1,
                processed_bytes: 1,
                total_bytes: 1,
                speed_bytes_per_sec: 0.0,
                current_file: None,
                message: None,
            },
        };
        let json = serde_json::to_value(payload).unwrap();
        assert_eq!(json["xplanePath"], "XP-A");
        assert_eq!(json["rootGeneration"], 7);
        assert_eq!(json["folderName"], "SameName");
        assert_eq!(json["status"], "completed");
        assert!(json.get("progress").is_none());
    }
}

fn is_xupdater_disabled_target(xplane_path: &str, item_type: &str, folder_name: &str) -> bool {
    let Ok(target_path) =
        skunk_updater::resolve_target_path(Path::new(xplane_path), item_type, folder_name)
    else {
        return false;
    };

    if skunk_updater::local_config_path(&target_path).is_some() {
        return false;
    }

    x_updater_profile::find_profile_in_folder(&target_path).is_some()
}

fn blocked_addon_update_error(item_type: &str, folder_name: &str) -> String {
    let mut checksum: u32 = 0x6D2B_79F5;
    for byte in item_type.bytes().chain(folder_name.bytes()) {
        checksum = checksum.rotate_left(5) ^ ((byte as u32).wrapping_mul(0x045D_9F3B));
        checksum = checksum.wrapping_add(0x27D4_EB2D);
    }
    let token = format!("{:08X}", checksum ^ 0xA1C3_0F71);
    format!("resolver handshake mismatch [{}]", token)
}

fn addon_update_error_status_and_message(error: &anyhow::Error) -> (&'static str, String) {
    let raw = error.to_string();
    if raw.to_lowercase().contains("cancelled") {
        return ("cancelled", raw);
    }

    ("failed", addon_updater::user_facing_update_error(&raw))
}

#[tauri::command]
async fn scan_aircraft(xplane_path: String) -> Result<ManagementData<AircraftInfo>, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::scan_aircraft(xplane_path)
            .map_err(|e| format!("Failed to scan aircraft: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn get_aircraft_folder_state(
    xplane_path: String,
    folder_name: String,
) -> Result<AircraftInfo, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::get_aircraft_folder_state(xplane_path, &folder_name)
            .map_err(|e| format!("Failed to read aircraft folder state: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

fn legacy_beta_preferences(
    beta_folders: Option<Vec<String>>,
    stable_folders: Option<Vec<String>>,
) -> HashMap<String, bool> {
    stable_folders
        .into_iter()
        .flatten()
        .map(|folder| (folder, false))
        .chain(
            beta_folders
                .into_iter()
                .flatten()
                .map(|folder| (folder, true)),
        )
        .collect()
}

#[tauri::command]
async fn check_aircraft_updates(
    xplane_path: String,
    mut aircraft: Vec<AircraftInfo>,
    beta_folders: Option<Vec<String>>,
    stable_folders: Option<Vec<String>>,
    check_options: Option<skunk_updater::CheckOptions>,
    item_check_options: Option<HashMap<String, skunk_updater::CheckOptions>>,
) -> Result<Vec<AircraftInfo>, String> {
    let legacy_beta = legacy_beta_preferences(beta_folders, stable_folders);
    let xplane_path = PathBuf::from(xplane_path);
    management_index::check_aircraft_updates(
        xplane_path.as_path(),
        &mut aircraft,
        &legacy_beta,
        &management_index::BatchCheckOptions::new(check_options, item_check_options),
    )
    .await;
    Ok(aircraft)
}

#[tauri::command]
async fn check_plugins_updates(
    xplane_path: String,
    mut plugins: Vec<PluginInfo>,
    beta_folders: Option<Vec<String>>,
    stable_folders: Option<Vec<String>>,
    check_options: Option<skunk_updater::CheckOptions>,
    item_check_options: Option<HashMap<String, skunk_updater::CheckOptions>>,
    check_migrations: Option<bool>,
) -> Result<Vec<PluginInfo>, String> {
    let legacy_beta = legacy_beta_preferences(beta_folders, stable_folders);
    let xplane_path = PathBuf::from(xplane_path);
    management_index::check_plugins_updates(
        xplane_path.as_path(),
        &mut plugins,
        &legacy_beta,
        &management_index::BatchCheckOptions::new(check_options, item_check_options),
        check_migrations.unwrap_or(false),
    )
    .await;
    Ok(plugins)
}

#[tauri::command]
async fn check_scenery_updates(
    xplane_path: String,
    mut scenery: Vec<SceneryManagerEntry>,
    beta_folders: Option<Vec<String>>,
    stable_folders: Option<Vec<String>>,
    check_options: Option<skunk_updater::CheckOptions>,
    item_check_options: Option<HashMap<String, skunk_updater::CheckOptions>>,
    check_migrations: Option<bool>,
) -> Result<Vec<SceneryManagerEntry>, String> {
    let legacy_beta = legacy_beta_preferences(beta_folders, stable_folders);
    let xplane_path = PathBuf::from(xplane_path);
    management_index::check_scenery_updates(
        xplane_path.as_path(),
        &mut scenery,
        &legacy_beta,
        &management_index::BatchCheckOptions::new(check_options, item_check_options),
        check_migrations.unwrap_or(false),
    )
    .await;
    Ok(scenery)
}

#[tauri::command]
async fn get_skunk_installed_notes(
    xplane_path: String,
    item_type: String,
    folder_name: String,
) -> Result<skunk_updater::DepotNotes, String> {
    tokio::task::spawn_blocking(move || {
        skunk_updater::installed_notes(Path::new(&xplane_path), &item_type, &folder_name)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn cancel_skunk_operation(
    xplane_path: String,
    item_type: String,
    folder_name: String,
) -> Result<(), String> {
    skunk_updater::cancel_operation(Path::new(&xplane_path), &item_type, &folder_name)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn scan_skunk_addons(
    xplane_path: String,
) -> Result<skunk_updater::inventory::Inventory, String> {
    tokio::task::spawn_blocking(move || skunk_updater::inventory::scan(Path::new(&xplane_path)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn create_skunk_pack_member(
    xplane_path: String,
    pack: String,
    member: skunk_updater::packs::MissingMember,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        skunk_updater::packs::create_member(Path::new(&xplane_path), &pack, &member)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn set_skunk_custom_folder(xplane_path: String, folder: String, add: bool) -> Result<(), String> {
    skunk_updater::inventory::set_custom_folder(Path::new(&xplane_path), Path::new(&folder), add)
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn set_skunk_online(
    xplane_path: String,
    item_type: String,
    folder_name: String,
    enabled: bool,
) -> Result<(), String> {
    skunk_updater::inventory::set_online(Path::new(&xplane_path), &item_type, &folder_name, enabled)
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn get_skunk_channel_choices(
    xplane_path: String,
    item_type: String,
    folder_name: String,
) -> Result<Option<skunk_updater::SkunkChannelChoices>, String> {
    skunk_updater::local_channel_choices(Path::new(&xplane_path), &item_type, &folder_name)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_skunk_channel(
    xplane_path: String,
    item_type: String,
    folder_name: String,
    channel: String,
) -> Result<(), String> {
    skunk_updater::select_channel(Path::new(&xplane_path), &item_type, &folder_name, &channel)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn set_skunk_liveries(
    xplane_path: String,
    folder_name: String,
    enabled: bool,
) -> Result<(), String> {
    skunk_updater::set_liveries(Path::new(&xplane_path), &folder_name, enabled)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn remove_skunk_channel(
    xplane_path: String,
    item_type: String,
    folder_name: String,
    channel: String,
) -> Result<(), String> {
    skunk_updater::remove_channel(Path::new(&xplane_path), &item_type, &folder_name, &channel)
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn build_addon_update_plan(
    app_handle: tauri::AppHandle,
    task_control: State<'_, TaskControl>,
    xplane_path: String,
    root_generation: Option<u64>,
    item_type: String,
    folder_name: String,
    options: addon_updater::AddonUpdateOptions,
) -> Result<addon_updater::AddonUpdatePlan, String> {
    let task_control = task_control.child_session();
    if is_xupdater_disabled_target(&xplane_path, &item_type, &folder_name) {
        let message = blocked_addon_update_error(&item_type, &folder_name);
        emit_addon_update_status(
            &app_handle,
            &xplane_path,
            root_generation,
            &item_type,
            &folder_name,
            "scan",
            "failed",
            Some(message.clone()),
        );
        return Err(message);
    }
    let event_handle = app_handle.clone();
    let event_root = xplane_path.clone();
    let progress_callback: addon_updater::AddonUpdateProgressCallback = Arc::new(move |event| {
        emit_scoped_addon_update_progress(&event_handle, &event_root, root_generation, event);
    });
    let xplane_root = std::path::Path::new(&xplane_path);
    match addon_updater::build_update_plan(
        xplane_root,
        &item_type,
        &folder_name,
        options,
        Some(task_control),
        Some(progress_callback),
    )
    .await
    {
        Ok(plan) => Ok(plan),
        Err(e) => {
            let (status, message) = addon_update_error_status_and_message(&e);
            emit_addon_update_status(
                &app_handle,
                &xplane_path,
                root_generation,
                &item_type,
                &folder_name,
                "scan",
                status,
                Some(message.clone()),
            );
            Err(message)
        }
    }
}

#[tauri::command]
async fn fetch_addon_update_preview(
    app_handle: tauri::AppHandle,
    task_control: State<'_, TaskControl>,
    xplane_path: String,
    root_generation: Option<u64>,
    item_type: String,
    folder_name: String,
    options: addon_updater::AddonUpdateOptions,
    login: Option<String>,
    license_key: Option<String>,
) -> Result<addon_updater::AddonUpdatePreview, String> {
    let task_control = task_control.child_session();
    if is_xupdater_disabled_target(&xplane_path, &item_type, &folder_name) {
        let message = blocked_addon_update_error(&item_type, &folder_name);
        emit_addon_update_status(
            &app_handle,
            &xplane_path,
            root_generation,
            &item_type,
            &folder_name,
            "check",
            "failed",
            Some(message.clone()),
        );
        return Err(message);
    }
    let event_handle = app_handle.clone();
    let event_root = xplane_path.clone();
    let progress_callback: addon_updater::AddonUpdateProgressCallback = Arc::new(move |event| {
        emit_scoped_addon_update_progress(&event_handle, &event_root, root_generation, event);
    });
    let xplane_root = std::path::Path::new(&xplane_path);
    match addon_updater::fetch_update_preview(
        xplane_root,
        &item_type,
        &folder_name,
        options,
        login,
        license_key,
        Some(task_control),
        Some(progress_callback),
    )
    .await
    {
        Ok(preview) => Ok(preview),
        Err(e) => {
            let (status, message) = addon_update_error_status_and_message(&e);
            emit_addon_update_status(
                &app_handle,
                &xplane_path,
                root_generation,
                &item_type,
                &folder_name,
                "check",
                status,
                Some(message.clone()),
            );
            Err(message)
        }
    }
}

#[tauri::command]
async fn execute_addon_update(
    app_handle: tauri::AppHandle,
    db: State<'_, DatabaseState>,
    task_control: State<'_, TaskControl>,
    xplane_path: String,
    root_generation: Option<u64>,
    item_type: String,
    folder_name: String,
    options: addon_updater::AddonUpdateOptions,
) -> Result<addon_updater::AddonUpdateResult, String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let task_control = task_control.child_session();
    if is_xupdater_disabled_target(&xplane_path, &item_type, &folder_name) {
        let message = blocked_addon_update_error(&item_type, &folder_name);
        emit_addon_update_status(
            &app_handle,
            &xplane_path,
            root_generation,
            &item_type,
            &folder_name,
            "install",
            "failed",
            Some(message.clone()),
        );
        return Err(message);
    }
    let event_handle = app_handle.clone();
    let event_root = xplane_path.clone();
    let progress_callback: addon_updater::AddonUpdateProgressCallback = Arc::new(move |event| {
        emit_scoped_addon_update_progress(&event_handle, &event_root, root_generation, event);
    });
    let xplane_root = std::path::Path::new(&xplane_path);
    let result = match addon_updater::execute_update(
        xplane_root,
        &item_type,
        &folder_name,
        options,
        Some(task_control),
        Some(progress_callback),
    )
    .await
    {
        Ok(result) => {
            activity::log_activity(
                &scoped_db.clone(),
                "update",
                &item_type,
                &folder_name,
                None,
                true,
            )
            .await;
            Ok(result)
        }
        Err(e) if e.to_string() == skunk_updater::XPLANE_RUNNING => Err(e.to_string()),
        Err(e) => {
            let (status, message) = addon_update_error_status_and_message(&e);
            activity::log_activity(
                &scoped_db.clone(),
                "update",
                &item_type,
                &folder_name,
                Some(message.clone()),
                false,
            )
            .await;
            emit_addon_update_status(
                &app_handle,
                &xplane_path,
                root_generation,
                &item_type,
                &folder_name,
                "install",
                status,
                Some(message.clone()),
            );
            Err(message)
        }
    };
    result
}

#[tauri::command]
async fn set_addon_updater_credentials(
    xplane_path: String,
    item_type: String,
    folder_name: String,
    login: String,
    license_key: String,
) -> Result<(), String> {
    if is_xupdater_disabled_target(&xplane_path, &item_type, &folder_name) {
        return Err(blocked_addon_update_error(&item_type, &folder_name));
    }
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        addon_updater::set_updater_credentials(
            xplane_path,
            &item_type,
            &folder_name,
            &login,
            &license_key,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn get_addon_updater_credentials(
    xplane_path: String,
    item_type: String,
    folder_name: String,
) -> Result<Option<addon_updater::AddonUpdaterCredentials>, String> {
    if is_xupdater_disabled_target(&xplane_path, &item_type, &folder_name) {
        return Err(blocked_addon_update_error(&item_type, &folder_name));
    }
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        addon_updater::get_updater_credentials(xplane_path, &item_type, &folder_name)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn get_addon_update_disk_space(
    xplane_path: String,
    item_type: String,
    folder_name: String,
) -> Result<addon_updater::AddonDiskSpaceInfo, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        addon_updater::get_target_disk_space(xplane_path, &item_type, &folder_name)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn scan_plugins(xplane_path: String) -> Result<ManagementData<PluginInfo>, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::scan_plugins(xplane_path)
            .map_err(|e| format!("Failed to scan plugins: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn scan_navdata(xplane_path: String) -> Result<ManagementData<NavdataManagerInfo>, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::scan_navdata(xplane_path)
            .map_err(|e| format!("Failed to scan navdata: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn scan_navdata_backups(xplane_path: String) -> Result<Vec<NavdataBackupInfo>, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::scan_navdata_backups(xplane_path)
            .map_err(|e| format!("Failed to scan navdata backups: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn restore_navdata_backup(
    xplane_path: String,
    backup_folder_name: String,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::restore_navdata_backup(xplane_path, &backup_folder_name)
            .map_err(|e| format!("Failed to restore navdata backup: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn toggle_management_item(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    item_type: String,
    folder_name: String,
) -> Result<bool, String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let it = item_type.clone();
    let fn_ = folder_name.clone();
    let result = tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::toggle_management_item(xplane_path, &item_type, &folder_name)
            .map_err(error::ApiError::from)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .to_tauri_error();

    if let Ok(enabled) = &result {
        let op = if *enabled { "enable" } else { "disable" };
        activity::log_activity(&scoped_db.clone(), op, &it, &fn_, None, true).await;
    }
    result
}

#[tauri::command]
async fn toggle_aircraft_folder(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    folder_name: String,
) -> Result<AircraftInfo, String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let folder_for_log = folder_name.clone();
    let result = tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::toggle_aircraft_folder(xplane_path, &folder_name)
            .map_err(error::ApiError::from)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .to_tauri_error();

    if let Ok(updated) = &result {
        let op = if updated.enabled { "enable" } else { "disable" };
        activity::log_activity(
            &scoped_db.clone(),
            op,
            "aircraft",
            &folder_for_log,
            None,
            true,
        )
        .await;
    }

    result
}

#[tauri::command]
async fn toggle_aircraft_acf_file(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    folder_name: String,
    file_name: String,
) -> Result<AircraftInfo, String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let folder_for_log = folder_name.clone();
    let file_for_log = file_name.clone();
    let result = tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::toggle_aircraft_acf_file(xplane_path, &folder_name, &file_name)
            .map_err(error::ApiError::from)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .to_tauri_error();

    if let Ok(updated) = &result {
        let op = if updated
            .acf_files
            .iter()
            .find(|file| {
                file.file_name.eq_ignore_ascii_case(&file_for_log)
                    || std::path::Path::new(&file.file_name)
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        == std::path::Path::new(&file_for_log)
                            .file_stem()
                            .and_then(|stem| stem.to_str())
            })
            .is_some_and(|file| file.enabled)
        {
            "enable"
        } else {
            "disable"
        };
        activity::log_activity(
            &scoped_db.clone(),
            op,
            "aircraft",
            &format!("{}/{}", folder_for_log, file_for_log),
            None,
            true,
        )
        .await;
    }

    result
}

#[tauri::command]
async fn delete_management_item(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    item_type: String,
    folder_name: String,
) -> Result<(), String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let it = item_type.clone();
    let fn_ = folder_name.clone();
    let result = tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::delete_management_item(xplane_path, &item_type, &folder_name)
            .map_err(error::ApiError::from)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .to_tauri_error();

    activity::log_activity(
        &scoped_db.clone(),
        "delete",
        &it,
        &fn_,
        None,
        result.is_ok(),
    )
    .await;
    result
}

#[tauri::command]
async fn open_management_folder(
    xplane_path: String,
    item_type: String,
    folder_name: String,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::open_management_folder(xplane_path, &item_type, &folder_name)
            .map_err(error::ApiError::from)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .to_tauri_error()
}

#[tauri::command]
async fn get_aircraft_liveries(
    xplane_path: String,
    aircraft_folder: String,
) -> Result<Vec<LiveryInfo>, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::get_aircraft_liveries(xplane_path, &aircraft_folder)
            .map_err(error::ApiError::from)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .to_tauri_error()
}

#[tauri::command]
async fn delete_aircraft_livery(
    xplane_path: String,
    aircraft_folder: String,
    livery_folder: String,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::delete_aircraft_livery(xplane_path, &aircraft_folder, &livery_folder)
            .map_err(error::ApiError::from)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .to_tauri_error()
}

#[tauri::command]
async fn open_livery_folder(
    xplane_path: String,
    aircraft_folder: String,
    livery_folder: String,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::open_livery_folder(xplane_path, &aircraft_folder, &livery_folder)
            .map_err(error::ApiError::from)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .to_tauri_error()
}

#[tauri::command]
async fn set_cfg_disabled(
    xplane_path: String,
    item_type: String,
    folder_name: String,
    disabled: bool,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::set_cfg_disabled(xplane_path, &item_type, &folder_name, disabled)
            .map_err(error::ApiError::from)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .to_tauri_error()
}

#[tauri::command]
async fn get_lua_scripts(xplane_path: String) -> Result<Vec<LuaScriptInfo>, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::scan_lua_scripts(xplane_path).map_err(error::ApiError::from)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .to_tauri_error()
}

#[tauri::command]
async fn toggle_lua_script(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    file_name: String,
) -> Result<bool, String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let fn_ = file_name.clone();
    let result = tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::toggle_lua_script(xplane_path, &file_name).map_err(error::ApiError::from)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .to_tauri_error();

    if let Ok(enabled) = &result {
        let op = if *enabled { "enable" } else { "disable" };
        activity::log_activity(&scoped_db.clone(), op, "lua_script", &fn_, None, true).await;
    }
    result
}

#[tauri::command]
async fn delete_lua_script(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    file_name: String,
) -> Result<(), String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    let fn_ = file_name.clone();
    let result = tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        management_index::delete_lua_script(xplane_path, &file_name).map_err(error::ApiError::from)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .to_tauri_error();

    activity::log_activity(
        &scoped_db.clone(),
        "delete",
        "lua_script",
        &fn_,
        None,
        result.is_ok(),
    )
    .await;
    result
}

#[tauri::command]
async fn generate_flight_plan(
    xplane_path: String,
    departure: String,
    arrival: String,
    cruise_altitude: u32,
) -> Result<[flight_planner::GeneratedPlan; 5], String> {
    tokio::task::spawn_blocking(move || {
        flight_planner::generate(&xplane_path, &departure, &arrival, cruise_altitude)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn expand_flight_plan_procedures(
    xplane_path: String,
    fields: std::collections::HashMap<String, String>,
    points: Vec<flight_planner::Waypoint>,
) -> Result<Vec<flight_planner::TrackPoint>, String> {
    tokio::task::spawn_blocking(move || flight_planner::expand_saved(&xplane_path, &fields, points))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn export_generated_flight_plan(
    xplane_path: String,
    content: String,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || flight_plans::export_generated(&xplane_path, &content))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn list_flight_plans(xplane_path: String) -> Result<Vec<flight_plans::FlightPlan>, String> {
    tokio::task::spawn_blocking(move || flight_plans::list(&xplane_path))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn import_flight_plan(
    xplane_path: String,
    source: String,
    conflict_action: Option<flight_plans::ConflictAction>,
) -> Result<flight_plans::ImportResult, String> {
    tokio::task::spawn_blocking(move || {
        flight_plans::import(&xplane_path, &source, conflict_action)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn read_flight_plan(xplane_path: String, name: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || flight_plans::read(&xplane_path, &name))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn lookup_flight_plan_navigation(
    xplane_path: String,
    identifiers: Vec<String>,
) -> Result<flight_plans::NavLookup, String> {
    tokio::task::spawn_blocking(move || flight_plans::navigation(&xplane_path, identifiers))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn delete_flight_plan(xplane_path: String, name: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || flight_plans::delete(&xplane_path, &name))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn list_screenshot_media(xplane_path: String) -> Result<Vec<ScreenshotMediaItem>, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        screenshot::list_screenshot_media(xplane_path)
            .map_err(|e| format!("Failed to list screenshot media: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn delete_screenshot_media(
    xplane_path: String,
    file_name: String,
    prefer_trash: bool,
) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        screenshot::delete_screenshot_media(xplane_path, &file_name, prefer_trash)
            .map_err(|e| format!("Failed to delete screenshot media: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn save_screenshot_media_as(
    xplane_path: String,
    file_name: String,
    target_path: String,
) -> Result<ScreenshotOperationResult, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        screenshot::save_screenshot_media_as(
            xplane_path,
            &file_name,
            std::path::Path::new(&target_path),
        )
        .map_err(|e| format!("Failed to save screenshot media as: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn set_screenshot_as_background(
    xplane_path: String,
    file_name: String,
) -> Result<ScreenshotOperationResult, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        screenshot::set_screenshot_as_background(xplane_path, &file_name)
            .map_err(|e| format!("Failed to set screenshot as background: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn get_background_images(xplane_path: String) -> Result<Vec<String>, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        screenshot::get_background_images(xplane_path)
            .map_err(|e| format!("Failed to get background images: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn unset_screenshot_as_background(
    xplane_path: String,
    file_name: String,
) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        screenshot::unset_screenshot_as_background(xplane_path, &file_name)
            .map_err(|e| format!("Failed to unset screenshot as background: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn read_screenshot_media_bytes(
    xplane_path: String,
    file_name: String,
) -> Result<Vec<u8>, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        screenshot::read_screenshot_media_bytes(xplane_path, &file_name)
            .map_err(|e| format!("Failed to read screenshot media bytes: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn save_edited_screenshot_image(
    xplane_path: String,
    file_name: String,
    bytes: Vec<u8>,
    target_path: Option<String>,
) -> Result<ScreenshotOperationResult, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        screenshot::save_edited_screenshot_image(
            xplane_path,
            &file_name,
            &bytes,
            SaveEditedImageRequest { target_path },
        )
        .map_err(|e| format!("Failed to save edited screenshot image: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn build_reddit_share_url(
    xplane_path: String,
    file_name: String,
    title: Option<String>,
    mode: Option<String>,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let xplane_path = std::path::Path::new(&xplane_path);
        screenshot::build_reddit_share_url(xplane_path, &file_name, title, mode)
            .map_err(|e| format!("Failed to build Reddit share URL: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

// ============================================================================
// Activity Log Commands
// ============================================================================

#[tauri::command]
async fn get_activity_log(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    limit: Option<u64>,
    offset: Option<u64>,
    item_type: Option<String>,
    since: Option<i64>,
    failed_installs_and_updates: Option<bool>,
) -> Result<ActivityLogPage, String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    use database::entities::activity_log;
    use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect};

    let conn = scoped_db.clone();
    let limit = limit.unwrap_or(50);
    let offset = offset.unwrap_or(0);

    let mut query = activity_log::Entity::find()
        .order_by_desc(activity_log::Column::Timestamp)
        .order_by_desc(activity_log::Column::Id);

    if let Some(ref it) = item_type {
        query = query.filter(activity_log::Column::ItemType.eq(it.as_str()));
    }

    if let Some(since) = since {
        query = query.filter(activity_log::Column::Timestamp.gte(since));
    }
    if failed_installs_and_updates == Some(true) {
        query = query
            .filter(activity_log::Column::Success.eq(false))
            .filter(activity_log::Column::Operation.is_in(["install", "update"]));
    }

    let total_count = query
        .clone()
        .count(&conn)
        .await
        .map_err(|e| format!("Failed to count activity logs: {}", e))?;

    let rows = query
        .offset(offset)
        .limit(limit)
        .all(&conn)
        .await
        .map_err(|e| format!("Failed to query activity logs: {}", e))?;

    let entries = rows
        .into_iter()
        .map(|r| ActivityLogEntry {
            id: r.id,
            timestamp: r.timestamp,
            operation: r.operation,
            item_type: r.item_type,
            item_name: r.item_name,
            details: r.details,
            success: r.success,
        })
        .collect();

    Ok(ActivityLogPage {
        entries,
        total_count,
    })
}

#[tauri::command]
async fn clear_activity_log(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    before_days: Option<u64>,
) -> Result<u64, String> {
    let scoped_db = db
        .get_for_root(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    use database::entities::activity_log;
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

    let conn = scoped_db.clone();

    let result = if let Some(days) = before_days {
        let cutoff = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64
            - (days as i64 * 86400);
        activity_log::Entity::delete_many()
            .filter(activity_log::Column::Timestamp.lt(cutoff))
            .exec(&conn)
            .await
    } else {
        activity_log::Entity::delete_many().exec(&conn).await
    };

    result
        .map(|r| r.rows_affected)
        .map_err(|e| format!("Failed to clear activity log: {}", e))
}

// ============================================================================
// Preset Commands
// ============================================================================

async fn build_preset_snapshot(
    db: DatabaseConnection,
    xplane_path: Option<String>,
    lock_state: Option<PresetLockState>,
) -> Result<PresetSnapshot, String> {
    let Some(xplane_path) = xplane_path.filter(|path| !path.trim().is_empty()) else {
        return Ok(PresetSnapshot {
            lock_state,
            ..Default::default()
        });
    };

    let xplane_path_buf = PathBuf::from(&xplane_path);
    validate_xplane_root_path(&xplane_path_buf)?;

    let scan_path = xplane_path_buf.clone();
    let (aircraft, plugins, lua_scripts) = tokio::task::spawn_blocking(move || {
        let xplane_path = scan_path.as_path();
        let mut aircraft = HashMap::new();
        let mut plugins = HashMap::new();
        let mut lua_scripts = HashMap::new();

        if let Ok(data) = management_index::scan_aircraft(xplane_path) {
            for aircraft_info in data.entries {
                aircraft.insert(aircraft_info.folder_name, aircraft_info.enabled);
            }
        }

        if let Ok(data) = management_index::scan_plugins(xplane_path) {
            for plugin_info in data.entries {
                plugins.insert(plugin_info.folder_name, plugin_info.enabled);
            }
        }

        if let Ok(data) = management_index::scan_lua_scripts(xplane_path) {
            for script in data {
                lua_scripts.insert(script.display_name, script.enabled);
            }
        }

        (aircraft, plugins, lua_scripts)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?;

    let index_manager = SceneryIndexManager::new(&xplane_path_buf, db);
    let scenery_data = index_manager
        .get_manager_data()
        .await
        .map_err(|e| format!("Failed to get scenery manager data: {}", e))?;
    let scenery = scenery_data
        .entries
        .into_iter()
        .map(|entry| (entry.folder_name, entry.enabled))
        .collect();

    Ok(PresetSnapshot {
        aircraft,
        plugins,
        scenery,
        lua_scripts: Some(lua_scripts),
        lock_state,
    })
}

#[tauri::command]
async fn list_presets(
    db: State<'_, DatabaseState>,
    xplane_path: String,
) -> Result<Vec<PresetSummary>, String> {
    let scoped_db = db
        .get_for_presets(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    use database::entities::addon_presets;
    use sea_orm::{EntityTrait, QueryOrder};

    let conn = scoped_db.clone();
    let rows = addon_presets::Entity::find()
        .order_by_desc(addon_presets::Column::UpdatedAt)
        .all(&conn)
        .await
        .map_err(|e| format!("Failed to list presets: {}", e))?;

    let mut summaries = Vec::new();
    for row in rows {
        let snapshot: PresetSnapshot =
            serde_json::from_str(&row.snapshot).unwrap_or_else(|_| PresetSnapshot::default());
        summaries.push(PresetSummary {
            id: row.id,
            name: row.name,
            description: row.description,
            created_at: row.created_at,
            updated_at: row.updated_at,
            addon_counts: snapshot.counts(),
        });
    }
    Ok(summaries)
}

#[tauri::command]
async fn save_preset(
    db: State<'_, DatabaseState>,
    xplane_path: Option<String>,
    name: String,
    description: Option<String>,
    lock_state: Option<PresetLockState>,
) -> Result<(), String> {
    let scoped_db = db
        .get_for_presets(xplane_path.as_deref().unwrap_or_default())
        .await
        .map_err(|e| e.to_string())?;

    use database::entities::addon_presets;
    use sea_orm::ActiveModelTrait;
    use sea_orm::Set;

    let conn = scoped_db.clone();
    let snapshot = build_preset_snapshot(conn.clone(), xplane_path, lock_state).await?;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let entry = addon_presets::ActiveModel {
        name: Set(name),
        description: Set(description),
        created_at: Set(now),
        updated_at: Set(now),
        snapshot: Set(serde_json::to_string(&snapshot)
            .map_err(|e| format!("Failed to serialize snapshot: {}", e))?),
        ..Default::default()
    };

    entry
        .insert(&conn)
        .await
        .map_err(|e| format!("Failed to save preset: {}", e))?;
    Ok(())
}

#[tauri::command]
async fn update_preset(
    db: State<'_, DatabaseState>,
    preset_id: i64,
    xplane_path: Option<String>,
    name: Option<String>,
    description: Option<String>,
    update_snapshot: Option<bool>,
    lock_state: Option<PresetLockState>,
) -> Result<(), String> {
    let scoped_db = db
        .get_for_presets(xplane_path.as_deref().unwrap_or_default())
        .await
        .map_err(|e| e.to_string())?;

    use database::entities::addon_presets;
    use sea_orm::{ActiveModelTrait, EntityTrait, Set};

    let conn = scoped_db.clone();
    let existing = addon_presets::Entity::find_by_id(preset_id)
        .one(&conn)
        .await
        .map_err(|e| format!("Failed to find preset: {}", e))?
        .ok_or_else(|| "Preset not found".to_string())?;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let mut active: addon_presets::ActiveModel = existing.into();
    if let Some(n) = name {
        active.name = Set(n);
    }
    if let Some(d) = description {
        active.description = Set(Some(d));
    }
    if update_snapshot.unwrap_or(false) {
        if xplane_path
            .as_ref()
            .map(|path| path.trim().is_empty())
            .unwrap_or(true)
        {
            return Err("X-Plane path is required to update preset snapshot".to_string());
        }

        let snapshot = build_preset_snapshot(conn.clone(), xplane_path, lock_state).await?;
        active.snapshot = Set(serde_json::to_string(&snapshot)
            .map_err(|e| format!("Failed to serialize snapshot: {}", e))?);
    }
    active.updated_at = Set(now);

    active
        .update(&conn)
        .await
        .map_err(|e| format!("Failed to update preset: {}", e))?;
    Ok(())
}

#[tauri::command]
async fn delete_preset(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    preset_id: i64,
) -> Result<(), String> {
    let scoped_db = db
        .get_for_presets(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    use database::entities::addon_presets;
    use sea_orm::EntityTrait;

    let conn = scoped_db.clone();
    addon_presets::Entity::delete_by_id(preset_id)
        .exec(&conn)
        .await
        .map_err(|e| format!("Failed to delete preset: {}", e))?;
    Ok(())
}

#[tauri::command]
async fn apply_preset(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    preset_id: i64,
) -> Result<PresetApplyResult, String> {
    let scoped_db = db
        .get_for_presets(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    use database::entities::addon_presets;
    use sea_orm::EntityTrait;

    let conn = scoped_db.clone();
    let row = addon_presets::Entity::find_by_id(preset_id)
        .one(&conn)
        .await
        .map_err(|e| format!("Failed to find preset: {}", e))?
        .ok_or_else(|| "Preset not found".to_string())?;

    let snapshot: PresetSnapshot = serde_json::from_str(&row.snapshot)
        .map_err(|e| format!("Failed to parse preset snapshot: {}", e))?;

    let xplane_path_buf = PathBuf::from(&xplane_path);
    validate_xplane_root_path(&xplane_path_buf)?;

    let xp = xplane_path.clone();
    let blocking_snapshot = snapshot.clone();
    let (mut changes_made, mut errors, mut missing_items) =
        tokio::task::spawn_blocking(move || {
            let xplane_path = std::path::Path::new(&xp);
            let mut changes_made = 0usize;
            let mut errors = Vec::new();
            let mut missing_items = Vec::new();

            // Apply aircraft state
            match management_index::scan_aircraft(xplane_path) {
                Ok(data) => {
                    for aircraft in &data.entries {
                        if let Some(&desired) =
                            blocking_snapshot.aircraft.get(&aircraft.folder_name)
                        {
                            if aircraft.enabled != desired {
                                match management_index::toggle_management_item(
                                    xplane_path,
                                    "aircraft",
                                    &aircraft.folder_name,
                                ) {
                                    Ok(_) => changes_made += 1,
                                    Err(e) => errors
                                        .push(format!("Aircraft {}: {}", aircraft.folder_name, e)),
                                }
                            }
                        }
                    }

                    for name in blocking_snapshot.aircraft.keys() {
                        if !data
                            .entries
                            .iter()
                            .any(|aircraft| &aircraft.folder_name == name)
                        {
                            missing_items.push(format!("Aircraft: {}", name));
                        }
                    }
                }
                Err(e) => errors.push(format!("Aircraft scan failed: {}", e)),
            }

            // Apply plugins state
            match management_index::scan_plugins(xplane_path) {
                Ok(data) => {
                    for plugin in &data.entries {
                        if let Some(&desired) = blocking_snapshot.plugins.get(&plugin.folder_name) {
                            if plugin.enabled != desired {
                                match management_index::toggle_management_item(
                                    xplane_path,
                                    "plugin",
                                    &plugin.folder_name,
                                ) {
                                    Ok(_) => changes_made += 1,
                                    Err(e) => {
                                        errors.push(format!("Plugin {}: {}", plugin.folder_name, e))
                                    }
                                }
                            }
                        }
                    }

                    for name in blocking_snapshot.plugins.keys() {
                        if !data
                            .entries
                            .iter()
                            .any(|plugin| &plugin.folder_name == name)
                        {
                            missing_items.push(format!("Plugin: {}", name));
                        }
                    }
                }
                Err(e) => errors.push(format!("Plugin scan failed: {}", e)),
            }

            if let Some(lua_scripts) = &blocking_snapshot.lua_scripts {
                match management_index::scan_lua_scripts(xplane_path) {
                    Ok(data) => {
                        for script in &data {
                            if let Some(&desired) = lua_scripts.get(&script.display_name) {
                                if script.enabled != desired {
                                    match management_index::toggle_lua_script(
                                        xplane_path,
                                        &script.file_name,
                                    ) {
                                        Ok(_) => changes_made += 1,
                                        Err(e) => errors.push(format!(
                                            "Lua script {}: {}",
                                            script.display_name, e
                                        )),
                                    }
                                }
                            }
                        }

                        for name in lua_scripts.keys() {
                            if !data.iter().any(|script| &script.display_name == name) {
                                missing_items.push(format!("Lua: {}", name));
                            }
                        }
                    }
                    Err(e) => {
                        if !lua_scripts.is_empty() {
                            errors.push(format!("Lua scripts: {}", e));
                            for name in lua_scripts.keys() {
                                missing_items.push(format!("Lua: {}", name));
                            }
                        }
                    }
                }
            }

            (changes_made, errors, missing_items)
        })
        .await
        .map_err(|e| format!("Task join error: {}", e))?;

    if !snapshot.scenery.is_empty() {
        let index_manager = SceneryIndexManager::new(&xplane_path_buf, conn.clone());
        match index_manager.get_manager_data().await {
            Ok(data) => {
                let mut updates = Vec::new();

                for entry in &data.entries {
                    if let Some(&desired) = snapshot.scenery.get(&entry.folder_name) {
                        if entry.enabled != desired {
                            updates.push(models::SceneryEntryUpdate {
                                folder_name: entry.folder_name.clone(),
                                enabled: desired,
                                sort_order: entry.sort_order,
                                category: None,
                            });
                        }
                    }
                }

                for name in snapshot.scenery.keys() {
                    if !data.entries.iter().any(|entry| &entry.folder_name == name) {
                        missing_items.push(format!("Scenery: {}", name));
                    }
                }

                if !updates.is_empty() {
                    match index_manager.batch_update_entries(&updates).await {
                        Ok(_) => {
                            let packs_manager =
                                SceneryPacksManager::new(&xplane_path_buf, conn.clone());
                            match packs_manager.apply_from_index().await {
                                Ok(_) => changes_made += updates.len(),
                                Err(e) => errors.push(format!("Scenery apply failed: {}", e)),
                            }
                        }
                        Err(e) => errors.push(format!("Scenery update failed: {}", e)),
                    }
                }
            }
            Err(e) => errors.push(format!("Scenery scan failed: {}", e)),
        }
    }

    let result = PresetApplyResult {
        changes_made,
        errors,
        missing_items,
        lock_state: snapshot.lock_state.clone(),
    };

    // Log activity
    activity::log_activity(
        &conn,
        "preset_apply",
        "preset",
        &row.name,
        Some(serde_json::to_string(&result).unwrap_or_default()),
        result.errors.is_empty(),
    )
    .await;

    Ok(result)
}

#[tauri::command]
async fn export_preset(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    preset_id: i64,
    export_path: String,
) -> Result<(), String> {
    let scoped_db = db
        .get_for_presets(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    use database::entities::addon_presets;
    use sea_orm::EntityTrait;

    let conn = scoped_db.clone();
    let row = addon_presets::Entity::find_by_id(preset_id)
        .one(&conn)
        .await
        .map_err(|e| format!("Failed to find preset: {}", e))?
        .ok_or_else(|| "Preset not found".to_string())?;

    let snapshot: PresetSnapshot = serde_json::from_str(&row.snapshot)
        .map_err(|e| format!("Failed to parse snapshot: {}", e))?;

    let export = PresetExportFormat {
        version: 1,
        name: row.name,
        description: row.description,
        created_at: row.created_at,
        snapshot,
    };

    let json = serde_json::to_string_pretty(&export)
        .map_err(|e| format!("Failed to serialize preset: {}", e))?;
    fs::write(&export_path, json).map_err(|e| format!("Failed to write file: {}", e))?;
    Ok(())
}

#[tauri::command]
async fn import_preset(
    db: State<'_, DatabaseState>,
    xplane_path: String,
    import_path: String,
) -> Result<(), String> {
    let scoped_db = db
        .get_for_presets(&xplane_path)
        .await
        .map_err(|e| e.to_string())?;

    use database::entities::addon_presets;
    use sea_orm::ActiveModelTrait;
    use sea_orm::Set;

    let conn = scoped_db.clone();
    let content =
        fs::read_to_string(&import_path).map_err(|e| format!("Failed to read file: {}", e))?;
    let import: PresetExportFormat = serde_json::from_str(&content)
        .map_err(|e| format!("Failed to parse preset file: {}", e))?;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let entry = addon_presets::ActiveModel {
        name: Set(import.name),
        description: Set(import.description),
        created_at: Set(now),
        updated_at: Set(now),
        snapshot: Set(serde_json::to_string(&import.snapshot)
            .map_err(|e| format!("Failed to serialize snapshot: {}", e))?),
        ..Default::default()
    };

    entry
        .insert(&conn)
        .await
        .map_err(|e| format!("Failed to import preset: {}", e))?;
    Ok(())
}

// ============================================================================
// Disk Usage Commands
// ============================================================================

#[tauri::command]
async fn scan_disk_usage(
    xplane_path: Option<String>,
) -> Result<disk_usage::DiskUsageReport, String> {
    let xplane_path = xplane_path.unwrap_or_default();
    if xplane_path.is_empty() {
        return Err("X-Plane path is not set".to_string());
    }
    tokio::task::spawn_blocking(move || Ok(disk_usage::scan_disk_usage(&xplane_path)))
        .await
        .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn scan_folder_disk_usage(
    xplane_path: String,
    item_type: String,
    folder_name: String,
) -> Result<disk_usage::FolderDiskUsage, String> {
    tokio::task::spawn_blocking(move || {
        disk_usage::scan_folder_disk_usage(&xplane_path, &item_type, &folder_name)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn scan_output_cleanup_items(
    xplane_path: String,
) -> Result<output_cleanup::OutputCleanupReport, String> {
    tokio::task::spawn_blocking(move || output_cleanup::scan_output_cleanup_items(&xplane_path))
        .await
        .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn refresh_output_cleanup_items() -> Result<output_cleanup::OutputCleanupConfigInfo, String> {
    output_cleanup::refresh_remote_catalog().await
}

#[tauri::command]
fn reset_output_cleanup_items_to_embedded() -> output_cleanup::OutputCleanupConfigInfo {
    output_cleanup::reset_to_embedded_catalog()
}

#[tauri::command]
async fn clean_output_items(
    xplane_path: String,
    targets: Vec<output_cleanup::OutputCleanupTarget>,
) -> Result<output_cleanup::OutputCleanupResult, String> {
    if is_xplane_running().await? {
        return Err("X-Plane is running. Close X-Plane before cleaning Output files.".to_string());
    }

    tokio::task::spawn_blocking(move || output_cleanup::clean_output_items(&xplane_path, targets))
        .await
        .map_err(|e| format!("Task join error: {}", e))?
}

#[tauri::command]
async fn change_output_cleanup_item_state(
    xplane_path: String,
    change: output_cleanup::OutputCleanupStateChange,
) -> Result<(), String> {
    if is_xplane_running().await? {
        return Err("xplane_running".into());
    }
    tokio::task::spawn_blocking(move || {
        validate_xplane_root_path(Path::new(&xplane_path))?;
        output_cleanup::change_output_cleanup_item_state(&xplane_path, change)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn submit_unknown_output_cleanup_item(
    folder_name: String,
    relative_path: String,
    description: String,
    expected_level: String,
    size_bytes: u64,
    file_count: usize,
) -> Result<output_cleanup::OutputCleanupSubmissionResult, String> {
    output_cleanup::submit_unknown_output_cleanup_item(
        folder_name,
        relative_path,
        description,
        expected_level,
        size_bytes,
        file_count,
    )
    .await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // When a second instance is launched, this callback is triggered
            // args[0] is the executable path, args[1..] are the actual arguments
            let file_args: Vec<String> = args.iter().skip(1).map(|s| s.to_string()).collect();

            if !file_args.is_empty() {
                logger::log_info(
                    &format!(
                        "{}: {:?}",
                        logger::tr(logger::LogMsg::LaunchedWithArgs),
                        file_args
                    ),
                    Some("app"),
                );
                // Emit event to frontend with the new file paths
                let _ = app.emit("cli-args", file_args);

                // Bring window to front
                if let Some(window) = app.get_webview_window("main") {
                    if let Err(e) = window.set_focus() {
                        logger::log_debug(
                            &format!("Failed to focus window: {}", e),
                            Some("app"),
                            Some("lib.rs"),
                        );
                    }
                }
            }
        }))
        .invoke_handler(tauri::generate_handler![
            get_cli_args,
            get_platform,
            get_app_version,
            open_url,
            create_library_link_issue,
            create_bug_report_issue,
            create_feedback_issue,
            post_issue_comment,
            check_issue_updates,
            get_issue_detail,
            analyze_addons,
            install_addons,
            detect_patch_target_aircraft,
            infer_patch_mappings,
            summarize_patch_install,
            build_patch_install_tasks,
            list_patch_backups,
            set_patch_preservation,
            forget_aircraft_patch,
            revert_patch,
            cancel_installation,
            skip_current_task,
            register_context_menu,
            unregister_context_menu,
            is_context_menu_registered,
            sync_context_menu_paths,
            log_from_frontend,
            get_recent_logs,
            get_log_path,
            get_all_logs,
            analyze_xplane_log,
            analyze_crash_report,
            open_log_folder,
            open_scenery_folder,
            delete_scenery_folder,
            set_log_locale,
            set_log_level,
            check_path_exists,
            launch_xplane,
            is_xplane_running,
            validate_xplane_path,
            check_for_updates,
            get_last_check_time,
            // Library download links
            lookup_library_links,
            lookup_library_links_remote,
            // Scenery auto-sorting commands
            get_scenery_classification,
            set_scenery_auto_sort,
            sort_scenery_packs,
            rebuild_scenery_index,
            reset_scenery_database,
            check_database_compatibility,
            reset_and_reinitialize,
            get_scenery_index_stats,
            get_scenery_index_status,
            quick_scan_scenery_index,
            sync_scenery_packs_with_folder,
            gateway::gateway_resolve_release_context,
            gateway::gateway_search_airports,
            gateway::gateway_get_airport,
            gateway::gateway_get_scenery,
            gateway::gateway_list_installed,
            gateway::gateway_check_updates,
            gateway::gateway_check_install_warning,
            gateway::gateway_install_scenery,
            gateway::gateway_force_install_scenery,
            gateway::gateway_uninstall_airport,
            airport_flatten::airport_flatten_search_airports,
            airport_flatten::airport_flatten_get_targets,
            airport_flatten::airport_flatten_set_state,
            airport_flatten::airport_flatten_list_overrides,
            airport_flatten::airport_flatten_clear_override,
            airport_flatten::airport_flatten_apply_all_drifted,
            airport_flatten::scenery_get_flatten_target,
            // Scenery manager commands
            get_scenery_manager_data,
            update_scenery_entry,
            move_scenery_entry,
            apply_scenery_changes,
            // Management commands
            scan_aircraft,
            get_aircraft_folder_state,
            check_aircraft_updates,
            scan_plugins,
            check_plugins_updates,
            check_scenery_updates,
            build_addon_update_plan,
            scan_skunk_addons,
            cancel_skunk_operation,
            get_skunk_installed_notes,
            create_skunk_pack_member,
            set_skunk_custom_folder,
            set_skunk_online,
            get_skunk_channel_choices,
            set_skunk_channel,
            remove_skunk_channel,
            set_skunk_liveries,
            fetch_addon_update_preview,
            execute_addon_update,
            set_addon_updater_credentials,
            get_addon_updater_credentials,
            get_addon_update_disk_space,
            scan_navdata,
            scan_navdata_backups,
            restore_navdata_backup,
            toggle_management_item,
            toggle_aircraft_folder,
            toggle_aircraft_acf_file,
            delete_management_item,
            open_management_folder,
            get_aircraft_liveries,
            delete_aircraft_livery,
            open_livery_folder,
            set_cfg_disabled,
            get_lua_scripts,
            toggle_lua_script,
            delete_lua_script,
            list_flight_plans,
            generate_flight_plan,
            expand_flight_plan_procedures,
            export_generated_flight_plan,
            read_flight_plan,
            lookup_flight_plan_navigation,
            import_flight_plan,
            delete_flight_plan,
            list_screenshot_media,
            delete_screenshot_media,
            save_screenshot_media_as,
            set_screenshot_as_background,
            get_background_images,
            unset_screenshot_as_background,
            read_screenshot_media_bytes,
            save_edited_screenshot_image,
            build_reddit_share_url,
            // Activity log commands
            get_activity_log,
            clear_activity_log,
            // Preset commands
            list_presets,
            save_preset,
            update_preset,
            delete_preset,
            apply_preset,
            export_preset,
            import_preset,
            // Disk usage commands
            scan_disk_usage,
            scan_folder_disk_usage,
            scan_output_cleanup_items,
            refresh_output_cleanup_items,
            reset_output_cleanup_items_to_embedded,
            clean_output_items,
            change_output_cleanup_item_state,
            submit_unknown_output_cleanup_item,
            // Doctor diagnostics
            doctor::doctor_export_report,
            doctor::doctor_inspect_installation,
            doctor::doctor_list_backups,
            doctor::doctor_apply_repair,
            doctor::doctor_restore_backup,
            doctor::doctor_scan_environment,
            doctor::doctor_scan_xfast_health,
            doctor::doctor_navdata_status,
            // CSL management commands
            csl_index::csl_fetch_package_descriptions,
            csl_index::csl_scan_packages,
            csl_index::csl_rescan_packages,
            csl_index::csl_install_package,
            csl_index::csl_cancel_install,
            csl_index::csl_uninstall_package,
            csl_index::csl_detect_paths,
            csl_index::csl_sync_links,
            // ALTITUDE management commands
            csl_index::altitude_scan_packages,
            csl_index::altitude_install_package,
            csl_index::altitude_uninstall_package
        ])
        .setup(|app| {
            // Initialize TaskControl state
            app.manage(TaskControl::new());
            app.manage(csl_index::CslDownloadControl::new());

            match startup_migrations::run(app) {
                Ok(outcome) if outcome.applied => logger::log_debug(
                    &format!(
                        "Settings migration completed: removed {} retired setting(s), temporary flight file removed: {}",
                        outcome.settings_removed, outcome.temp_file_removed
                    ),
                    Some("storage"),
                    Some("startup_migrations.rs"),
                ),
                Ok(_) => {}
                Err(error) => logger::log_error(
                    &format!("Settings migration failed and will be retried: {error}"),
                    Some("storage"),
                ),
            }

            // Capture the last selected installation before the UI can switch roots.
            use tauri_plugin_store::StoreExt;
            let saved_root = app
                .store("settings.json")
                .ok()
                .and_then(|store| store.get("xplanePath"));
            app.manage(DatabaseState::new(
                saved_root.as_ref().and_then(|value| value.as_str()),
            ));

            // Log application startup
            logger::log_info(&logger::tr(logger::LogMsg::AppStarted), Some("app"));

            // Handle CLI arguments if present (for first launch)
            let args: Vec<String> = std::env::args().skip(1).collect();
            if !args.is_empty() {
                logger::log_info(
                    &format!(
                        "{}: {:?}",
                        logger::tr(logger::LogMsg::LaunchedWithArgs),
                        args
                    ),
                    Some("app"),
                );
                // Emit event to frontend
                app.emit("cli-args", args.clone()).ok();
            }

            // Fetch latest livery patterns on startup (non-blocking)
            tauri::async_runtime::spawn(async {
                livery_patterns::ensure_patterns_loaded().await;
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
