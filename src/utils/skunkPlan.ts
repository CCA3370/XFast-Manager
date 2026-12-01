import type { AddonUpdatePlan } from '@/types'

export type SkunkPlanStatus =
  | 'locked'
  | 'current'
  | 'available'
  | 'ready'
  | 'versionOnly'
  | 'deleteOnly'

export function summarizeSkunkPlan(plan: AddonUpdatePlan) {
  const downloads = (plan.addFiles?.length ?? 0) + (plan.replaceFiles?.length ?? 0)
  const deletions = plan.deleteFiles?.length ?? 0
  let status: SkunkPlanStatus = 'ready'
  if (plan.remoteLocked) status = 'locked'
  else if (!plan.hasUpdate) status = 'current'
  else if (plan.remoteVersion !== plan.localVersion)
    status = downloads || deletions ? 'available' : 'versionOnly'
  else if (!downloads && deletions) status = 'deleteOnly'
  return {
    status,
    downloads,
    deletions,
    bytes: plan.estimatedDownloadBytes,
    version: plan.remoteVersion,
  }
}
