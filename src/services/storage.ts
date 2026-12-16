import { Store } from '@tauri-apps/plugin-store'

let store: Store | null = null

/**
 * Initialize the Tauri store. Must be called before using other storage functions.
 */
export async function initStorage(): Promise<void> {
  if (store) return
  store = await Store.load('settings.json')
}

/**
 * Get a value from storage.
 *
 * @param key - The storage key to retrieve
 * @returns The stored value or null if not found
 *
 * @example
 * ```typescript
 * const xplanePath = await getItem<string>(STORAGE_KEYS.XPLANE_PATH)
 * ```
 */
export async function getItem<T>(key: string): Promise<T | null> {
  if (!store) {
    await initStorage()
  }
  const value = await store!.get<T>(key)
  return value ?? null
}

/**
 * Set a value in storage.
 *
 * @param key - The storage key
 * @param value - The value to store
 *
 * @example
 * ```typescript
 * await setItem(STORAGE_KEYS.XPLANE_PATH, '/path/to/xplane')
 * ```
 */
export async function setItem<T>(key: string, value: T): Promise<void> {
  if (!store) {
    await initStorage()
  }
  await store!.set(key, value)
}

/** Flush settings that must survive an immediate restart, restoring cached values on error. */
export async function saveSettings(values: Record<string, unknown>): Promise<void> {
  if (!store) await initStorage()
  const settings = store!
  const previous = new Map<string, unknown>()
  try {
    for (const [key, value] of Object.entries(values)) {
      previous.set(key, await settings.get(key))
      await settings.set(key, value)
    }
    await settings.save()
  } catch (error) {
    for (const [key, value] of previous) {
      if (value === undefined) await settings.delete(key)
      else await settings.set(key, value)
    }
    throw error
  }
}

/**
 * Remove a value from storage.
 *
 * @param key - The storage key to remove
 */
export async function removeItem(key: string): Promise<void> {
  if (!store) {
    await initStorage()
  }
  await store!.delete(key)
}

/**
 * Clear all storage.
 */
export async function clearStorage(): Promise<void> {
  if (!store) {
    await initStorage()
  }
  await store!.clear()
}

/**
 * Get all keys in storage.
 *
 * @returns Array of all storage keys
 */
export async function getAllKeys(): Promise<string[]> {
  if (!store) {
    await initStorage()
  }
  return await store!.keys()
}

/**
 * Check if a key exists in storage.
 *
 * @param key - The storage key to check
 * @returns true if the key exists, false otherwise
 */
export async function hasKey(key: string): Promise<boolean> {
  if (!store) {
    await initStorage()
  }
  return await store!.has(key)
}

// Storage keys constants
/**
 * Centralized storage keys to prevent typos and ensure consistency.
 * Use these constants instead of hardcoded strings.
 */
export const STORAGE_KEYS = {
  XPLANE_PATH: 'xplanePath',
  HIDDEN_STARTUP_ADS: 'hiddenStartupAds.v1',
  FLIGHT_PLAN_CONFLICT_ACTION: 'flightPlanConflictAction',
  PATCH_MAPPING_PREFIX: 'patchMappings.v1.',
  INSTALL_PREFERENCES: 'installPreferences',
  VERIFICATION_PREFERENCES: 'verificationPreferences',
  ATOMIC_INSTALL_ENABLED: 'atomicInstallEnabled',
  DELETE_SOURCE_AFTER_INSTALL: 'deleteSourceAfterInstall',
  AUTO_SORT_SCENERY: 'autoSortScenery',
  LOG_LEVEL: 'logLevel',
  CONFIG_FILE_PATTERNS: 'configFilePatterns',
  THEME: 'theme',
  LOCKED_ITEMS: 'lockedItems',
  SCENERY_GROUPS_COLLAPSED: 'sceneryGroupsCollapsed',
  SCENERY_CUSTOM_GROUPS_BY_PATH: 'sceneryCustomGroupsByPath',
  ONBOARDING_COMPLETED: 'onboardingCompleted',
  AUTO_CHECK_ENABLED: 'autoCheckEnabled',
  INCLUDE_PRE_RELEASE: 'includePreRelease',
  LAST_CHECK_TIME: 'lastCheckTime',
  LAST_SHOWN_CHANGELOG_VERSION: 'lastShownChangelogVersion',
  XPLANE_LAUNCH_ARGS: 'xplaneLaunchArgs',
  PARALLEL_INSTALL_ENABLED: 'parallelInstallEnabled',
  MAX_PARALLEL_TASKS: 'maxParallelTasks',
  STABLE_FEATURE_DEFAULTS_APPLIED: 'stableFeatureDefaultsApplied',
  REPORTED_ISSUES: 'reportedIssues',
  UNCONFIRMED_ISSUE_UPDATES: 'unconfirmedIssueUpdates',
  FEEDBACK_DRAFT: 'feedbackDraft',
  CRASH_ANALYSIS_DMP_ENABLED: 'crashAnalysisDmpEnabled',
  CRASH_ANALYSIS_IGNORE_DATE_CHECK: 'crashAnalysisIgnoreDateCheck',
  ADDON_UPDATE_USE_BETA: 'addonUpdateUseBeta',
  ADDON_UPDATE_ITEM_BETA_PREFERENCES: 'addonUpdateItemBetaPreferences',
  ADDON_UPDATE_CHECK_EXCLUSIONS: 'addonUpdateCheckExclusions',
  ADDON_UPDATE_ITEM_DOWNLOAD_PREFERENCES: 'addonUpdateItemDownloadPreferences',
  ADDON_UPDATE_ITEM_BETA_PREFERENCES_MIGRATED: 'addonUpdateItemBetaPreferencesMigrated',
  ADDON_UPDATE_INCLUDE_LIVERIES: 'addonUpdateIncludeLiveries',
  ADDON_UPDATE_APPLY_BLACKLIST: 'addonUpdateApplyBlacklist',
  ADDON_UPDATE_PRESERVE_INSTALLED_PATCHES: 'addonUpdatePreserveInstalledPatches',
  ADDON_UPDATE_ROLLBACK_ON_FAILURE: 'addonUpdateRollbackOnFailure',
  ADDON_UPDATE_PARALLEL_DOWNLOADS: 'addonUpdateParallelDownloads',
  ADDON_UPDATE_CRC_WORKERS: 'addonUpdateCrcWorkers',
  ADDON_UPDATE_CHANNEL: 'addonUpdateChannel',
  ADDON_UPDATE_FRESH_INSTALL: 'addonUpdateFreshInstall',
  ADDON_UPDATE_CHUNKED_DOWNLOAD_ENABLED: 'addonUpdateChunkedDownloadEnabled',
  ADDON_UPDATE_THREADS_PER_TASK: 'addonUpdateThreadsPerTask',
  ADDON_UPDATE_TOTAL_THREADS: 'addonUpdateTotalThreads',
  CSL_SERVER_BASE_URLS: 'cslServerBaseUrls',
  CSL_ACTIVE_SERVER_BASE_URL: 'cslActiveServerBaseUrl',
  CSL_CUSTOM_PATHS: 'cslCustomPaths',
  CSL_INSTALL_LOCATION: 'cslInstallLocation',
} as const

export type TrackedIssueSource = 'feedback' | 'auto-report' | 'library-link' | 'output-cleanup-item'
export type FeedbackType = 'bug' | 'feature-request' | 'improvement' | 'other'

export interface TrackedIssue {
  issueNumber: number
  issueTitle: string
  issueUrl: string
  state: 'open' | 'closed'
  commentCount: number
  reportedAt: string
  lastCheckedAt: string
  source?: TrackedIssueSource
  feedbackType?: FeedbackType
  feedbackContentPreview?: string
  appVersion?: string
  os?: string
  arch?: string
}
