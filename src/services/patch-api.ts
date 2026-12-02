import { invokeCommand } from './api'
import type {
  InstallTask,
  PatchBackupSession,
  PatchInstallSummary,
  PatchMappingInput,
  PatchPlan,
  PatchRestoreResult,
  PatchTargetDetection,
} from '@/types'

/**
 * Typed wrappers around the backend patch-install commands.
 *
 * Patch install is a two-step judgement: detect which installed aircraft a
 * patch belongs to (by aligning its files against each aircraft), then infer
 * how the archive maps into that aircraft. The user confirms/edits, and we
 * build overlay install tasks that run through the normal install pipeline.
 */

/** Level 1 — rank installed aircraft by how well the patch aligns with each. */
export function detectPatchTargetAircraft(
  archivePath: string,
  xplanePath: string,
): Promise<PatchTargetDetection> {
  return invokeCommand<PatchTargetDetection>('detect_patch_target_aircraft', {
    archivePath,
    xplanePath,
  })
}

/** Level 2 — infer archive -> aircraft subpath mappings for the chosen aircraft. */
export function inferPatchMappings(
  archivePath: string,
  xplanePath: string,
  aircraftFolder: string,
): Promise<PatchPlan> {
  return invokeCommand<PatchPlan>('infer_patch_mappings', {
    archivePath,
    xplanePath,
    aircraftFolder,
  })
}

/** Preview how many files a patch install will write/overwrite for the chosen
 * aircraft and mappings. Read-only; used to show the confirmation summary. */
export function summarizePatchInstall(params: {
  archivePath: string
  xplanePath: string
  aircraftFolder: string
  mappings: PatchMappingInput[]
}): Promise<PatchInstallSummary> {
  return invokeCommand<PatchInstallSummary>('summarize_patch_install', {
    archivePath: params.archivePath,
    xplanePath: params.xplanePath,
    aircraftFolder: params.aircraftFolder,
    mappings: params.mappings,
  })
}

/** Build overlay install tasks from the user-confirmed mappings. */
export function buildPatchInstallTasks(params: {
  archivePath: string
  password?: string | null
  xplanePath: string
  aircraftFolder: string
  mappings: PatchMappingInput[]
  backupOverwritten: boolean
  expectedPlanId: string
}): Promise<InstallTask[]> {
  return invokeCommand<InstallTask[]>('build_patch_install_tasks', {
    archivePath: params.archivePath,
    password: params.password ?? null,
    xplanePath: params.xplanePath,
    aircraftFolder: params.aircraftFolder,
    mappings: params.mappings,
    backupOverwritten: params.backupOverwritten,
    expectedPlanId: params.expectedPlanId,
  })
}

export function listPatchBackups(
  xplanePath: string,
  aircraftFolder: string,
): Promise<PatchBackupSession[]> {
  return invokeCommand<PatchBackupSession[]>('list_patch_backups', { xplanePath, aircraftFolder })
}

export function setPatchPreservation(
  xplanePath: string,
  aircraftFolder: string,
  sessionId: string,
  enabled: boolean,
): Promise<void> {
  return invokeCommand('set_patch_preservation', { xplanePath, aircraftFolder, sessionId, enabled })
}

export function forgetAircraftPatch(
  xplanePath: string,
  aircraftFolder: string,
  sessionId: string,
): Promise<void> {
  return invokeCommand('forget_aircraft_patch', { xplanePath, aircraftFolder, sessionId })
}

/** Restore the overwritten files from a session listed for this aircraft. */
export function revertPatch(
  xplanePath: string,
  aircraftFolder: string,
  sessionId: string,
  removeAddedFiles: boolean,
): Promise<PatchRestoreResult> {
  return invokeCommand<PatchRestoreResult>('revert_patch', {
    xplanePath,
    aircraftFolder,
    sessionId,
    removeAddedFiles,
  })
}
