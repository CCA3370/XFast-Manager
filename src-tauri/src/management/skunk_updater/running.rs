use super::ensure_not_cancelled;
use crate::task_control::TaskControl;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunningAction {
    Wait,
    Force,
}

fn in_installation(executable: &Path, root: &Path) -> bool {
    if executable.parent() == Some(root) {
        return true;
    }
    let Ok(relative) = executable.strip_prefix(root) else {
        return false;
    };
    let mut components = relative.iter();
    matches!((components.next(), components.next(), components.next(), components.next(), components.next()),
        (Some(bundle), Some(contents), Some(macos), Some(_), None)
            if Path::new(bundle).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("app")) && contents == "Contents" && macos == "MacOS")
}

async fn is_running(root: &Path) -> Result<bool> {
    let root = root
        .canonicalize()
        .context("Cannot locate the selected X-Plane installation")?;
    tokio::task::spawn_blocking(move || {
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
        );
        system
            .processes()
            .values()
            .filter(|process| crate::is_xplane_simulator_name(process.name()))
            .any(|process| {
                process
                    .exe()
                    .and_then(|p| p.canonicalize().ok())
                    .is_some_and(|exe| in_installation(&exe, &root))
            })
    })
    .await
    .context("Cannot check running X-Plane installations")
}

// A wait that crossed simulator shutdown invalidates the original plan.
pub(super) async fn wait_if_needed(
    root: &Path,
    action: Option<RunningAction>,
    control: Option<&TaskControl>,
) -> Result<bool> {
    if action == Some(RunningAction::Force) || !is_running(root).await? {
        return Ok(false);
    }
    if action.is_none() {
        anyhow::bail!("SKUNK_XPLANE_RUNNING");
    }
    loop {
        ensure_not_cancelled(control, "install")?;
        tokio::time::sleep(Duration::from_millis(350)).await;
        if !is_running(root).await? {
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn running_process_must_belong_to_selected_installation() {
        let root = Path::new("/sim/XP12");
        for name in ["X-Plane.exe", "X-Plane.app/Contents/MacOS/X-Plane"] {
            assert!(in_installation(&root.join(name), root));
        }
        for name in [
            "/sim/XP11/X-Plane.exe",
            "/sim/XP12/Other/X-Plane.exe",
            "/sim/XP12/Other/X-Plane.app/Contents/MacOS/X-Plane",
        ] {
            assert!(!in_installation(Path::new(name), root));
        }
    }
}
