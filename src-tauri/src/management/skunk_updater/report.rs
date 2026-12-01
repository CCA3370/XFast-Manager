use super::{resolve_entry_path, SkunkUpdatePlan};
use anyhow::{Context, Result};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub(super) fn report_path(root: &Path, target: &Path) -> Result<PathBuf> {
    // A separate filename lets both clients keep their own last operation.
    let key = target.canonicalize()?;
    let hash = crc32fast::hash(key.as_os_str().as_encoded_bytes());
    let name: String = target
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(48)
        .collect();
    resolve_entry_path(
        root,
        &format!("Output/skunkcrafts/updater/reports/XFast-{name}-{hash:08x}.txt"),
    )
}

pub(super) fn record(
    root: &Path,
    target: &Path,
    action: &str,
    plan: Option<&SkunkUpdatePlan>,
    outcome: &str,
) {
    let save = || -> Result<()> {
        let path = report_path(root, target)?;
        let parent = path.parent().context("Missing report directory")?;
        fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        writeln!(
            file,
            "XFast Manager · SkunkCrafts {action} · {}",
            chrono::Local::now().to_rfc3339()
        )?;
        writeln!(file, "Folder: {}\nStatus: {outcome}", target.display())?;
        if let Some(plan) = plan {
            writeln!(
                file,
                "Product: {}\nChannel: {}\nInstalled: {}\nRemote: {}\nDownload: {} bytes",
                plan.product_name.as_deref().unwrap_or(&plan.folder_name),
                plan.active_channel.as_deref().unwrap_or("Main"),
                plan.local_version.as_deref().unwrap_or("—"),
                plan.remote_version.as_deref().unwrap_or("—"),
                plan.estimated_download_bytes
            )?;
            if let Some(source) = &plan.remote_module {
                writeln!(file, "Source: {source}")?;
            }
            for warning in &plan.warnings {
                writeln!(file, "Warning: {warning}")?;
            }
            writeln!(file, "\nFile plan")?;
            for (label, paths) in [
                ("new", &plan.add_files),
                ("changed", &plan.replace_files),
                ("delete", &plan.delete_files),
                ("ignored", &plan.ignored_files),
            ] {
                for path in paths {
                    writeln!(file, "{label}\t{path}")?;
                }
            }
            let ignored: std::collections::HashSet<_> = plan.ignored_files.iter().collect();
            for path in plan.skip_files.iter().filter(|p| !ignored.contains(p)) {
                writeln!(file, "kept\t{path}")?;
            }
        }
        file.persist(path)?;
        Ok(())
    };
    if let Err(error) = save() {
        crate::logger::log_error(
            &format!("Could not save SkunkCrafts report: {error:#}"),
            Some("addon_updater"),
        );
    }
}

pub(super) fn checked(root: &Path, target: &Path, result: &Result<Option<SkunkUpdatePlan>>) {
    match result {
        Ok(Some(p)) => record(
            root,
            target,
            "check",
            Some(p),
            if p.remote_locked {
                "Depot locked"
            } else if p.has_update {
                "Update or repair available"
            } else {
                "Up to date"
            },
        ),
        Ok(None) => record(root, target, "check", None, "Main depot not found"),
        Err(e) => record(root, target, "check", None, &format!("{e:#}")),
    }
}
