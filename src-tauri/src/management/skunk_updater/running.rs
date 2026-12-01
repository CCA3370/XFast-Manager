use super::ensure_not_cancelled;
use crate::task_control::TaskControl;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunningAction {
    Wait,
    Force,
}

#[derive(Default)]
struct Queue {
    gate: Arc<AsyncMutex<()>>,
    controls: HashMap<Uuid, TaskControl>,
}

static ACTIVE: LazyLock<Mutex<HashMap<PathBuf, Queue>>> = LazyLock::new(Mutex::default);

pub(super) struct Operation {
    target: PathBuf,
    id: Uuid,
    permit: Option<OwnedMutexGuard<()>>,
}

impl Operation {
    pub(super) async fn begin(target: &Path, control: &TaskControl) -> Result<Self> {
        let id = Uuid::new_v4();
        let gate = {
            let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
            let queue = active.entry(target.into()).or_default();
            queue.controls.insert(id, control.clone());
            queue.gate.clone()
        };
        let mut operation = Self {
            target: target.into(),
            id,
            permit: None,
        };
        tokio::select! {
            permit = gate.lock_owned() => operation.permit = Some(permit),
            _ = cancelled(control) => anyhow::bail!("Addon operation cancelled by user"),
        }
        ensure_not_cancelled(Some(control), "check")?;
        Ok(operation)
    }
}

impl Drop for Operation {
    fn drop(&mut self) {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(queue) = active.get_mut(&self.target) {
            queue.controls.remove(&self.id);
            if queue.controls.is_empty() {
                active.remove(&self.target);
            }
        }
    }
}

pub(crate) fn cancel_operation(root: &Path, kind: &str, folder: &str) -> Result<()> {
    let target = super::resolve_target_path(root, kind, folder)?;
    let active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(queue) = active.get(&target) {
        for control in queue.controls.values() {
            control.request_cancel_all();
        }
    }
    Ok(())
}

pub(super) async fn cancelled(control: &TaskControl) {
    while !control.is_cancelled() {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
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
    before_wait: impl FnOnce(),
) -> Result<bool> {
    if action == Some(RunningAction::Force) || !is_running(root).await? {
        return Ok(false);
    }
    if action.is_none() {
        anyhow::bail!(super::XPLANE_RUNNING);
    }
    before_wait();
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
    #[tokio::test]
    async fn overlapping_operations_queue_and_cancellation_stays_in_the_selected_folder() {
        let root = tempfile::tempdir().unwrap();
        for name in ["First", "Second"] {
            std::fs::create_dir(root.path().join(name)).unwrap();
        }
        let first = root.path().join("First").canonicalize().unwrap();
        let second = root.path().join("Second").canonicalize().unwrap();
        let active = TaskControl::new();
        let queued = TaskControl::new();
        let other = TaskControl::new();
        let permit = Operation::begin(&first, &active).await.unwrap();
        let queued_op = Operation::begin(&first, &queued);
        tokio::pin!(queued_op);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut queued_op)
                .await
                .is_err()
        );
        let _other_op = Operation::begin(&second, &other).await.unwrap();
        cancel_operation(root.path(), "other", "First").unwrap();
        assert!(active.is_cancelled() && queued.is_cancelled() && !other.is_cancelled());
        drop(permit);
        assert!(queued_op.await.is_err());
        assert!(Operation::begin(&first, &TaskControl::new()).await.is_ok());
    }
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
