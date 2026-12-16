import { defineStore } from 'pinia'
import { ref, computed, watch, type Ref } from 'vue'
import { invoke as tauriInvoke } from '@tauri-apps/api/core'
import { useI18n } from 'vue-i18n'
import {
  getErrorMessage,
  type AircraftInfo,
  type PluginInfo,
  type NavdataManagerInfo,
  type NavdataBackupInfo,
  type ManagementData,
  type ManagementTab,
  type ManagementItemType,
  type AddonUpdateOptions,
  type AddonUpdatePreview,
  type AddonUpdatePlan,
  type SkunkChannelChoices,
  type AddonUpdateResult,
  type AddonUpdaterCredentials,
  type AddonDiskSpaceInfo,
  type AddonUpdatableItemType,
} from '@/types'
import { useAppStore } from './app'
import { useToastStore } from './toast'
import { useLockStore } from './lock'
import { getNavdataCycleStatus } from '@/utils/airac'
import { summarizeSkunkPlan } from '@/utils/skunkPlan'
import { logError } from '@/services/logger'
import { validateXPlanePath } from '@/utils/validation'
import { rootStorageKey, xplanePathKey } from '@/utils/xplaneStorage'
import { getItem, saveSettings, setItem, STORAGE_KEYS } from '@/services/storage'
import {
  addonDownloadStorageKey,
  batchDownloadOptions,
  defaultAddonDownloads,
  itemDownloadPlanOptions,
  readAddonDownloadPreferences,
  type AddonDownloadOptions,
  type AddonDownloadPreferences,
} from '@/services/addonDownloadPreferences'
import {
  addonDownloadItemKey,
  addonUpdateItemKey,
  getAddonUpdateBetaPreference,
  getAddonUpdateChannelOverrides,
  getUpdateProvider,
  usesRemoteUpdateCheck,
  normalizeAddonUpdateItemBetaPreferences,
  patchChangeAffectsProduct,
  type AddonUpdateItemBetaPreferences,
} from '@/utils/addonUpdatePreferences'

// Cache duration: 1 hour in milliseconds
const UPDATE_CACHE_DURATION = 60 * 60 * 1000

// Maximum number of entries in update cache to prevent unbounded memory growth
const MAX_UPDATE_CACHE_SIZE = 500

type SharedUpdateOptions = Omit<AddonUpdateOptions, keyof AddonDownloadOptions | 'itemLiveries'>

const DEFAULT_ADDON_UPDATE_OPTIONS: SharedUpdateOptions = {
  rollbackOnFailure: false,
  parallelDownloads: 4,
  channel: 'stable',
  freshInstall: false,
  chunkedDownloadEnabled: true,
  threadsPerTask: 6,
  totalThreads: 32,
}

const ADDON_UPDATE_STORAGE_KEYS = {
  rollbackOnFailure: STORAGE_KEYS.ADDON_UPDATE_ROLLBACK_ON_FAILURE,
  parallelDownloads: STORAGE_KEYS.ADDON_UPDATE_PARALLEL_DOWNLOADS,
  crcWorkers: STORAGE_KEYS.ADDON_UPDATE_CRC_WORKERS,
  channel: STORAGE_KEYS.ADDON_UPDATE_CHANNEL,
  freshInstall: STORAGE_KEYS.ADDON_UPDATE_FRESH_INSTALL,
  chunkedDownloadEnabled: STORAGE_KEYS.ADDON_UPDATE_CHUNKED_DOWNLOAD_ENABLED,
  threadsPerTask: STORAGE_KEYS.ADDON_UPDATE_THREADS_PER_TASK,
  totalThreads: STORAGE_KEYS.ADDON_UPDATE_TOTAL_THREADS,
} satisfies Partial<Record<keyof AddonUpdateOptions, string>>

// Default X-Plane aircraft required for simulator startup — cannot be disabled
const PROTECTED_AIRCRAFT_NAMES = new Set([
  'cessna 172 sp',
  'cirrus sr22',
  'sikorsky s-76',
  'stinson l-5 sentinel',
])

export function isProtectedAircraft(folderName: string): boolean {
  return PROTECTED_AIRCRAFT_NAMES.has(folderName.split(/[\\/]/).pop()?.toLowerCase() ?? '')
}

// Cache structure for update check results
// Only cache latestVersion, hasUpdate should be recalculated based on current local version
interface UpdateCacheEntry {
  latestVersion: string | null
  timestamp: number
}

interface BatchDeleteFailure {
  folderName: string
  error: string
}

interface BatchDeleteResult {
  deleted: string[]
  failed: BatchDeleteFailure[]
}

// SkunkCrafts channels can change independently of the installed version and Main URL.
// Cache only Zibo metadata, which is shared across installations of that aircraft.
const updateCache = new Map<string, UpdateCacheEntry>()

function getUpdateCacheKey(item: { updateUrl?: string; updateProvider?: string }): string | null {
  const updateUrl = item.updateUrl?.trim()
  return updateUrl && getUpdateProvider(item) === 'zibo' ? updateUrl : null
}

// Evict expired entries and oldest entries if cache is too large
// Uses batch eviction for O(1) amortized complexity
function evictUpdateCacheIfNeeded() {
  const now = Date.now()

  // First, remove expired entries
  for (const [key, entry] of updateCache.entries()) {
    if (now - entry.timestamp >= UPDATE_CACHE_DURATION) {
      updateCache.delete(key)
    }
  }

  // If still over capacity, batch remove oldest entries (10% or at least 10)
  if (updateCache.size >= MAX_UPDATE_CACHE_SIZE) {
    const entriesToRemove = Math.max(Math.floor(MAX_UPDATE_CACHE_SIZE / 10), 10)
    const targetAge = UPDATE_CACHE_DURATION / 2

    // Collect keys to remove (prioritize older entries)
    const keysToRemove: string[] = []
    for (const [key, entry] of updateCache.entries()) {
      if (now - entry.timestamp > targetAge || keysToRemove.length < entriesToRemove) {
        keysToRemove.push(key)
        if (keysToRemove.length >= entriesToRemove) break
      }
    }

    for (const key of keysToRemove) {
      updateCache.delete(key)
    }
  }
}

// Helper function to set cache entry with eviction
function setCacheEntry(url: string, entry: UpdateCacheEntry) {
  evictUpdateCacheIfNeeded()
  updateCache.set(url, entry)
}

// Type for items that can have update info
interface UpdatableItem {
  displayName?: string
  manualUpdateUrl?: string
  updateUrl?: string
  updateProvider?: string
  version?: string
  latestVersion?: string
  hasUpdate: boolean
  folderName: string
}

// Item kinds that can participate in update checks (lock store supports all three)
type CheckableItemType = 'aircraft' | 'plugin' | 'scenery'

// Base type for any loadable management item
interface LoadableItem {
  folderName: string
}

function normalizeManagementFolderKey(folderName: string): string {
  return folderName
    .replace(/[\\/]+/g, '\\')
    .trim()
    .toLowerCase()
}

export const useManagementStore = defineStore('management', () => {
  const appStore = useAppStore()
  const toast = useToastStore()
  const lockStore = useLockStore()
  const { t } = useI18n()

  // State
  const aircraft = ref<AircraftInfo[]>([])
  const plugins = ref<PluginInfo[]>([])
  const navdata = ref<NavdataManagerInfo[]>([])
  const navdataBackups = ref<NavdataBackupInfo[]>([])
  const activeTab = ref<ManagementTab>('aircraft')
  const isLoading = ref(false)
  const isCheckingUpdates = ref(false)
  const isRestoringBackup = ref(false)
  const isBuildingUpdatePlan = ref(false)
  const lastAircraftPatchChange = ref<{ folderName?: string }>()
  const lastAddonDownloadChange = ref<{ itemType: AddonUpdatableItemType; folderName: string }>()
  const downloadRevisions = new Map<string, number>()
  const lastSkunkOperation = ref<{
    itemType: AddonUpdatableItemType
    folderName: string
    result: ReturnType<typeof summarizeSkunkPlan> | { status: 'updated' }
  }>()
  const executingUpdates = ref(new Map<string, number>())
  const error = ref<string | null>(null)
  const addonUpdateOptions = ref<SharedUpdateOptions>({ ...DEFAULT_ADDON_UPDATE_OPTIONS })
  const downloadPreferences = ref<AddonDownloadPreferences>({
    defaults: defaultAddonDownloads,
    items: {},
  })
  const addonUpdateItemBetaPreferences = ref<AddonUpdateItemBetaPreferences>({})
  const updateCheckExclusions = ref<string[]>([])
  let addonUpdateOptionsLoad: Promise<void> | undefined
  let addonUpdatePreferenceWrite = Promise.resolve()

  // Counts
  const aircraftTotalCount = ref(0)
  const aircraftEnabledCount = ref(0)
  const pluginsTotalCount = ref(0)
  const pluginsEnabledCount = ref(0)
  const navdataTotalCount = ref(0)
  const navdataEnabledCount = ref(0)

  // Computed properties
  const isExecutingUpdate = computed(() => executingUpdates.value.size > 0)
  function isExecutingAddonUpdate(itemType: AddonUpdatableItemType, folderName: string) {
    return executingUpdates.value.has(
      addonDownloadItemKey(appStore.xplanePath, itemType, folderName),
    )
  }
  const sortedAircraft = computed(() => {
    return [...aircraft.value].sort((a, b) =>
      a.displayName.toLowerCase().localeCompare(b.displayName.toLowerCase()),
    )
  })

  const sortedPlugins = computed(() => {
    return [...plugins.value].sort((a, b) =>
      a.displayName.toLowerCase().localeCompare(b.displayName.toLowerCase()),
    )
  })

  const sortedNavdata = computed(() => {
    return [...navdata.value].sort((a, b) =>
      a.providerName.toLowerCase().localeCompare(b.providerName.toLowerCase()),
    )
  })

  // Update counts
  const aircraftUpdateCount = computed(() => {
    return aircraft.value.filter((a) => a.hasUpdate).length
  })

  const pluginsUpdateCount = computed(() => {
    return plugins.value.filter((p) => p.hasUpdate).length
  })

  // Navdata outdated count
  const navdataOutdatedCount = computed(() => {
    return navdata.value.filter((n) => {
      const cycleText = n.cycle || n.airac
      return getNavdataCycleStatus(cycleText) === 'outdated'
    }).length
  })

  function findAircraftEntry(folderName: string): AircraftInfo | undefined {
    const targetKey = normalizeManagementFolderKey(folderName)
    return aircraft.value.find(
      (item) => normalizeManagementFolderKey(item.folderName) === targetKey,
    )
  }

  function upsertAircraftEntry(updated: AircraftInfo): AircraftInfo {
    const targetKey = normalizeManagementFolderKey(updated.folderName)
    const duplicateIndexes: number[] = []

    aircraft.value.forEach((item, index) => {
      if (normalizeManagementFolderKey(item.folderName) === targetKey) {
        duplicateIndexes.push(index)
      }
    })

    if (duplicateIndexes.length > 0) {
      const primaryIndex = duplicateIndexes[0]
      const primary = aircraft.value[primaryIndex]
      Object.assign(primary, updated)

      for (let i = duplicateIndexes.length - 1; i >= 1; i -= 1) {
        aircraft.value.splice(duplicateIndexes[i], 1)
      }

      aircraftEnabledCount.value = aircraft.value.filter((item) => item.enabled).length
      aircraftTotalCount.value = aircraft.value.length
      return primary
    }

    aircraft.value.push(updated)
    aircraftEnabledCount.value = aircraft.value.filter((item) => item.enabled).length
    aircraftTotalCount.value = aircraft.value.length
    return updated
  }

  async function fetchAircraftFolderState(folderName: string): Promise<AircraftInfo> {
    const { operationRoot, isCurrent, invoke, assertCurrent } = captureOperation()
    if (!validateXPlanePath(error)) {
      throw new Error(error.value!)
    }

    try {
      const updated = await invoke<AircraftInfo>('get_aircraft_folder_state', {
        xplanePath: operationRoot,
        folderName,
      })
      assertCurrent()

      const existing = findAircraftEntry(folderName)
      return {
        ...updated,
        latestVersion: updated.latestVersion ?? existing?.latestVersion,
        hasUpdate: updated.hasUpdate ?? existing?.hasUpdate ?? false,
      }
    } catch (e) {
      if (isCurrent()) error.value = String(e)
      logError(`Failed to fetch aircraft folder state ${folderName}: ${e}`, 'management')
      throw e
    }
  }

  async function setAddonUpdateItemBetaPreference(
    itemType: AddonUpdatableItemType,
    folderName: string,
    enabled: boolean,
  ) {
    const { operationRoot, assertCurrent, isCurrent } = captureOperation()
    await loadAddonUpdateOptions()

    const write = addonUpdatePreferenceWrite.then(async () => {
      assertCurrent()
      const key = addonUpdateItemKey(itemType, folderName)
      const nextPreferences = { ...addonUpdateItemBetaPreferences.value, [key]: enabled }
      await setItem(
        rootStorageKey(STORAGE_KEYS.ADDON_UPDATE_ITEM_BETA_PREFERENCES, operationRoot),
        nextPreferences,
      )
      if (isCurrent()) addonUpdateItemBetaPreferences.value = nextPreferences
    })
    addonUpdatePreferenceWrite = write.catch(() => {})
    await write
    assertCurrent()
  }

  function isUpdateCheckExcluded(itemType: CheckableItemType, folderName: string): boolean {
    return updateCheckExclusions.value.includes(
      addonDownloadItemKey(appStore.xplanePath, itemType, folderName),
    )
  }

  async function setUpdateCheckExcluded(
    itemType: CheckableItemType,
    folderName: string,
    excluded: boolean,
  ) {
    const { operationRoot, assertCurrent, isCurrent } = captureOperation()
    try {
      await loadAddonUpdateOptions()
      const write = addonUpdatePreferenceWrite.then(async () => {
        assertCurrent()
        const key = addonDownloadItemKey(operationRoot, itemType, folderName)
        const next = new Set(updateCheckExclusions.value)
        if (excluded) next.add(key)
        else next.delete(key)
        const values = [...next]
        await setItem(
          rootStorageKey(STORAGE_KEYS.ADDON_UPDATE_CHECK_EXCLUSIONS, operationRoot),
          values,
        )
        if (isCurrent()) updateCheckExclusions.value = values
      })
      addonUpdatePreferenceWrite = write.catch(() => {})
      await write
    } catch (e) {
      logError(`Failed to save update check preference: ${e}`, 'management')
      if (isCurrent()) toast.error(t('management.checkFailed'))
    }
  }

  function getAddonDownloadOptions(itemType: AddonUpdatableItemType, folderName: string) {
    const key = addonDownloadItemKey(appStore.xplanePath, itemType, folderName)
    return { ...downloadPreferences.value.defaults, ...downloadPreferences.value.items[key] }
  }

  async function setAddonDownloadOption(
    itemType: AddonUpdatableItemType,
    folderName: string,
    option: keyof AddonDownloadOptions,
    enabled: boolean,
  ) {
    const { operationRoot, assertCurrent } = captureOperation()
    await loadAddonUpdateOptions()
    const key = addonDownloadItemKey(operationRoot, itemType, folderName)
    const write = addonUpdatePreferenceWrite.then(async () => {
      assertCurrent()
      if (executingUpdates.value.has(key)) throw new Error('An update is running for this item')
      const current = downloadPreferences.value
      if (current.items[key]?.[option] === enabled) return
      const next = {
        ...current,
        items: { ...current.items, [key]: { ...current.items[key], [option]: enabled } },
      }
      await saveSettings({ [addonDownloadStorageKey(operationRoot)]: next })
      assertCurrent()
      downloadPreferences.value = next
      downloadRevisions.set(key, (downloadRevisions.get(key) ?? 0) + 1)
      lastAddonDownloadChange.value = { itemType, folderName }
    })
    addonUpdatePreferenceWrite = write.catch(() => {})
    await write
  }

  function buildAddonUpdateOptionsForItem(
    itemType: AddonUpdatableItemType,
    folderName: string,
    optionsOverride?: Partial<AddonUpdateOptions>,
  ): AddonUpdateOptions {
    const useBeta =
      optionsOverride?.useBeta ??
      getAddonUpdateBetaPreference(addonUpdateItemBetaPreferences.value, itemType, folderName)
    return {
      ...addonUpdateOptions.value,
      ...itemDownloadPlanOptions(
        downloadPreferences.value,
        addonDownloadItemKey(appStore.xplanePath, itemType, folderName),
      ),
      ...optionsOverride,
      useBeta,
    }
  }

  function loadAddonUpdateOptions() {
    if (addonUpdateOptionsLoad) return addonUpdateOptionsLoad
    const load = readAddonUpdateOptions().catch((error: unknown) => {
      if (addonUpdateOptionsLoad === load) addonUpdateOptionsLoad = undefined
      throw error
    })
    addonUpdateOptionsLoad = load
    return load
  }

  async function readAddonUpdateOptions() {
    const { operationRoot, isCurrent } = captureOperation()
    await addonUpdatePreferenceWrite
    if (!isCurrent()) return

    const [
      itemBetaPreferences,
      exclusions,
      downloads,
      parallelDownloads,
      crcWorkers,
      channel,
      freshInstall,
      chunkedDownloadEnabled,
      threadsPerTask,
      totalThreads,
    ] = await Promise.all([
      getItem<AddonUpdateItemBetaPreferences>(
        rootStorageKey(STORAGE_KEYS.ADDON_UPDATE_ITEM_BETA_PREFERENCES, operationRoot),
      ),
      getItem<string[]>(rootStorageKey(STORAGE_KEYS.ADDON_UPDATE_CHECK_EXCLUSIONS, operationRoot)),
      readAddonDownloadPreferences(operationRoot),
      getItem<number>(STORAGE_KEYS.ADDON_UPDATE_PARALLEL_DOWNLOADS),
      getItem<number>(STORAGE_KEYS.ADDON_UPDATE_CRC_WORKERS),
      getItem<string>(STORAGE_KEYS.ADDON_UPDATE_CHANNEL),
      getItem<boolean>(STORAGE_KEYS.ADDON_UPDATE_FRESH_INSTALL),
      getItem<boolean>(STORAGE_KEYS.ADDON_UPDATE_CHUNKED_DOWNLOAD_ENABLED),
      getItem<number>(STORAGE_KEYS.ADDON_UPDATE_THREADS_PER_TASK),
      getItem<number>(STORAGE_KEYS.ADDON_UPDATE_TOTAL_THREADS),
    ])

    if (!isCurrent()) return
    addonUpdateItemBetaPreferences.value =
      normalizeAddonUpdateItemBetaPreferences(itemBetaPreferences)
    updateCheckExclusions.value = Array.isArray(exclusions)
      ? exclusions.filter((key): key is string => typeof key === 'string')
      : []
    downloadPreferences.value = downloads

    addonUpdateOptions.value = {
      // UI no longer exposes this toggle; keep backend capability but default to no rollback.
      rollbackOnFailure: DEFAULT_ADDON_UPDATE_OPTIONS.rollbackOnFailure,
      parallelDownloads:
        typeof parallelDownloads === 'number' && parallelDownloads > 0
          ? Math.min(Math.max(parallelDownloads, 1), 8)
          : DEFAULT_ADDON_UPDATE_OPTIONS.parallelDownloads,
      crcWorkers:
        typeof crcWorkers === 'number' && Number.isInteger(crcWorkers) && crcWorkers > 0
          ? Math.min(crcWorkers, 32)
          : undefined,
      channel:
        channel === 'stable' || channel === 'beta' || channel === 'alpha'
          ? channel
          : DEFAULT_ADDON_UPDATE_OPTIONS.channel,
      freshInstall:
        typeof freshInstall === 'boolean'
          ? freshInstall
          : DEFAULT_ADDON_UPDATE_OPTIONS.freshInstall,
      chunkedDownloadEnabled:
        typeof chunkedDownloadEnabled === 'boolean'
          ? chunkedDownloadEnabled
          : DEFAULT_ADDON_UPDATE_OPTIONS.chunkedDownloadEnabled,
      threadsPerTask:
        typeof threadsPerTask === 'number' && threadsPerTask > 0
          ? Math.min(Math.max(threadsPerTask, 1), 32)
          : DEFAULT_ADDON_UPDATE_OPTIONS.threadsPerTask,
      totalThreads:
        typeof totalThreads === 'number' && totalThreads > 0
          ? Math.min(Math.max(totalThreads, 1), 64)
          : DEFAULT_ADDON_UPDATE_OPTIONS.totalThreads,
    }
  }

  async function setAddonUpdateOptions(next: Partial<SharedUpdateOptions>) {
    const { assertCurrent } = captureOperation()
    await loadAddonUpdateOptions()
    const write = addonUpdatePreferenceWrite.then(async () => {
      assertCurrent()
      const { useBeta: _ignoredUseBeta, ...changes } = next
      const options = { ...addonUpdateOptions.value, ...changes }
      const values: Record<string, unknown> = {}
      for (const key of Object.keys(
        ADDON_UPDATE_STORAGE_KEYS,
      ) as (keyof typeof ADDON_UPDATE_STORAGE_KEYS)[]) {
        if (Object.hasOwn(changes, key)) {
          values[ADDON_UPDATE_STORAGE_KEYS[key]] =
            options[key] ?? DEFAULT_ADDON_UPDATE_OPTIONS[key] ?? 0
        }
      }
      if (Object.keys(values).length) await saveSettings(values)
      assertCurrent()
      addonUpdateOptions.value = options
    })
    addonUpdatePreferenceWrite = write.catch(() => {})
    await write
  }

  async function fetchAddonUpdatePreview(
    itemType: AddonUpdatableItemType,
    folderName: string,
    login?: string,
    licenseKey?: string,
    optionsOverride?: Partial<AddonUpdateOptions>,
  ): Promise<AddonUpdatePreview> {
    const { operationRoot, invoke, assertCurrent } = captureOperation()
    if (!validateXPlanePath(error)) {
      throw new Error(error.value!)
    }

    await loadAddonUpdateOptions()
    await addonUpdatePreferenceWrite
    assertCurrent()
    const options = buildAddonUpdateOptionsForItem(itemType, folderName, optionsOverride)

    try {
      return await invoke<AddonUpdatePreview>('fetch_addon_update_preview', {
        xplanePath: operationRoot,
        itemType,
        folderName,
        options,
        login: login?.trim() || null,
        licenseKey: licenseKey?.trim() || null,
      })
    } catch (e) {
      logError(
        `Failed to fetch addon update preview for ${itemType}:${folderName}: ${e}`,
        'management',
      )
      throw e
    }
  }

  // ========================================
  // Generic helper functions to reduce code duplication
  // ========================================

  // Sync cfg disabled state to lock store
  // Items that are disabled in cfg file should be marked as locked
  function syncCfgDisabledToLockStore(
    type: 'aircraft' | 'plugin',
    items: Array<{ folderName: string; cfgDisabled?: boolean }>,
  ) {
    for (const item of items) {
      // If item is disabled in cfg, mark it as locked
      if (item.cfgDisabled) {
        lockStore.setLocked(type, item.folderName, true)
      }
    }
  }

  // Helper function to check if cache is valid
  function getCachedUpdate(item: { updateUrl?: string; updateProvider?: string }) {
    const key = getUpdateCacheKey(item)
    const cached = key ? updateCache.get(key) : undefined
    return cached && Date.now() - cached.timestamp < UPDATE_CACHE_DURATION ? cached : undefined
  }

  // Apply cached update info to items
  // hasUpdate is recalculated based on current local version vs cached remote version
  function applyCachedUpdates<T extends UpdatableItem>(items: T[]): T[] {
    return items.map((item) => {
      const cached = getCachedUpdate(item)
      if (cached) {
        const latestVersion = cached.latestVersion ?? undefined
        // Recalculate hasUpdate based on current local version
        const hasUpdate = latestVersion != null && latestVersion !== (item.version || '')
        return {
          ...item,
          latestVersion,
          hasUpdate,
        }
      }
      return item
    })
  }

  // Get items that need update check (no valid cache, and not locked)
  function getItemsNeedingUpdateCheck<
    T extends {
      updateUrl?: string
      updateProvider?: string
      cfgDisabled?: boolean
      folderName: string
    },
  >(items: T[], itemType: CheckableItemType, forceRefresh = false): T[] {
    const lockStore = useLockStore()
    return items.filter((item) => {
      if (item.cfgDisabled || !usesRemoteUpdateCheck(item)) return false
      if (isUpdateCheckExcluded(itemType, item.folderName)) return false
      if (!forceRefresh && getCachedUpdate(item)) return false
      // Skip locked items - they shouldn't be checked for updates
      if (lockStore.isLocked(itemType, item.folderName)) return false
      return true
    })
  }

  // Generic load function for management items
  interface LoadConfig<T> {
    scanCommand: string
    itemsRef: Ref<T[]>
    totalCountRef: Ref<number>
    enabledCountRef: Ref<number>
    applyCache?: (items: T[]) => T[]
    afterLoad?: () => void
    logName: string
  }

  async function loadItems<T extends LoadableItem>(config: LoadConfig<T>) {
    const { operationRoot, isCurrent, invoke } = captureOperation()
    if (!validateXPlanePath(error)) {
      return
    }

    isLoading.value = true
    error.value = null

    try {
      const result = await invoke<ManagementData<T>>(config.scanCommand, {
        xplanePath: operationRoot,
      })
      if (!isCurrent()) return

      config.itemsRef.value = config.applyCache?.(result.entries) ?? result.entries
      config.totalCountRef.value = result.totalCount
      config.enabledCountRef.value = result.enabledCount

      // Run post-load callback (e.g., start update check)
      if (config.afterLoad) {
        config.afterLoad()
      }
    } catch (e) {
      if (isCurrent()) error.value = String(e)
      logError(`Failed to load ${config.logName}: ${e}`, 'management')
    } finally {
      if (isCurrent()) isLoading.value = false
    }
  }

  // Generic update check function
  // Returns: { checked: boolean, updateCount: number }
  // - checked: true if actual update check was performed (not just cache hit)
  // - updateCount: number of items with available updates
  interface UpdateCheckConfig<T extends UpdatableItem> {
    itemsRef: Ref<T[]>
    checkCommand: string
    checkParamName: string
    logName: string
    itemType: CheckableItemType
    extraArgs?: Record<string, unknown>
    forceRefresh?: boolean
    verifyFiles?: boolean
    filter?: (item: T) => boolean
  }

  interface UpdateCheckResult {
    checked: boolean
    updateCount: number
    failed: boolean
  }

  const activeUpdateChecks = new Map<CheckableItemType, symbol>()

  function skippedUpdateCheck(): UpdateCheckResult {
    return { checked: false, updateCount: 0, failed: false }
  }

  async function checkItemUpdates<T extends UpdatableItem>(
    config: UpdateCheckConfig<T>,
  ): Promise<UpdateCheckResult> {
    const { operationRoot, isCurrent, invoke } = captureOperation()
    if (config.itemsRef.value.length === 0) {
      return skippedUpdateCheck()
    }
    // Reloading a tab while its background check is running must not enqueue
    // another check for every product. Explicit verification can supersede it.
    if (!config.forceRefresh && !config.verifyFiles && activeUpdateChecks.has(config.itemType)) {
      return skippedUpdateCheck()
    }

    const token = Symbol()
    activeUpdateChecks.set(config.itemType, token)
    const isLatestCheck = () => isCurrent() && activeUpdateChecks.get(config.itemType) === token
    isCheckingUpdates.value = true

    try {
      await loadAddonUpdateOptions()
      await addonUpdatePreferenceWrite
      if (!isLatestCheck()) return skippedUpdateCheck()

      if (!config.forceRefresh) config.itemsRef.value = applyCachedUpdates(config.itemsRef.value)
      const itemsToCheck = getItemsNeedingUpdateCheck(
        config.filter ? config.itemsRef.value.filter(config.filter) : config.itemsRef.value,
        config.itemType,
        config.forceRefresh,
      )
      if (itemsToCheck.length === 0) {
        const updateCount = config.itemsRef.value.filter((item) => item.hasUpdate).length
        return { checked: false, updateCount, failed: false }
      }

      const updatedMap = new Map<string, T>()
      let batch = itemsToCheck
      const revision = (item: T) =>
        downloadRevisions.get(addonDownloadItemKey(operationRoot, config.itemType, item.folderName))
      while (batch.length) {
        const before = batch.map(revision)
        const batchOptions = batchDownloadOptions(
          downloadPreferences.value,
          operationRoot,
          config.itemType,
          batch,
          addonUpdateOptions.value.crcWorkers,
        )
        const updated = await invoke<T[]>(config.checkCommand, {
          ...config.extraArgs,
          ...batchOptions,
          checkOptions: {
            ...batchOptions.checkOptions,
            metadataOnly: !config.forceRefresh && !config.verifyFiles,
          },
          ...getAddonUpdateChannelOverrides(
            addonUpdateItemBetaPreferences.value,
            config.itemType,
            batch,
          ),
          [config.checkParamName]: batch,
        })
        await addonUpdatePreferenceWrite
        if (!isLatestCheck()) return skippedUpdateCheck()
        for (const item of updated) updatedMap.set(item.folderName, item)
        // Another card may have changed while this batch was checking. Only
        // recheck the affected items, retaining other results from the batch.
        batch = batch.filter(
          (item, i) =>
            revision(item) !== before[i] && !isUpdateCheckExcluded(config.itemType, item.folderName),
        )
        for (const item of batch) updatedMap.delete(item.folderName)
      }

      // Update cache with results (only store latestVersion, not hasUpdate)
      for (const item of updatedMap.values()) {
        const key = getUpdateCacheKey(item)
        if (key) {
          setCacheEntry(key, {
            latestVersion: item.latestVersion ?? null,
            timestamp: Date.now(),
          })
        }
      }

      // Merge updated items back into list
      config.itemsRef.value = config.itemsRef.value.map((item) => {
        const updatedItem = updatedMap.get(item.folderName)
        if (updatedItem) {
          return {
            ...item,
            ...(updatedItem.displayName && { displayName: updatedItem.displayName }),
            manualUpdateUrl: updatedItem.manualUpdateUrl,
            updateCheckFailed: !updatedItem.latestVersion,
            latestVersion: updatedItem.latestVersion,
            hasUpdate: updatedItem.hasUpdate,
          }
        }
        return item
      })

      // Count items with updates after merge
      const updateCount = config.itemsRef.value.filter((item) => item.hasUpdate).length
      const failed = itemsToCheck.some((item) => !updatedMap.get(item.folderName)?.latestVersion)
      return { checked: true, updateCount, failed }
    } catch (e) {
      if (!isLatestCheck()) return skippedUpdateCheck()
      logError(`Failed to check ${config.logName} updates: ${e}`, 'management')
      // Don't set error.value here as this is a background operation
      return { checked: false, updateCount: 0, failed: true }
    } finally {
      if (isLatestCheck()) {
        activeUpdateChecks.delete(config.itemType)
        isCheckingUpdates.value = activeUpdateChecks.size > 0
      }
    }
  }

  // ========================================
  // Load functions using generic helpers
  // ========================================

  // Load aircraft data
  async function loadAircraft() {
    await loadItems<AircraftInfo>({
      scanCommand: 'scan_aircraft',
      itemsRef: aircraft,
      totalCountRef: aircraftTotalCount,
      enabledCountRef: aircraftEnabledCount,
      applyCache: applyCachedUpdates,
      afterLoad: () => {
        syncCfgDisabledToLockStore('aircraft', aircraft.value)
        void checkAircraftUpdates()
      },
      logName: 'aircraft',
    })
  }

  async function refreshAircraftFolder(folderName: string): Promise<AircraftInfo> {
    const { assertCurrent } = captureOperation()
    const merged = await fetchAircraftFolderState(folderName)
    assertCurrent()
    return upsertAircraftEntry(merged)
  }

  // Check for aircraft updates
  async function checkAircraftUpdates(
    forceRefresh: boolean = false,
    showUpToDateToast: boolean = false,
    filter?: (item: AircraftInfo) => boolean,
    verifyFiles = false,
  ) {
    const { operationRoot, invoke, isCurrent } = captureOperation()

    // If force refresh, rescan to get latest cfg state first
    if (forceRefresh) {
      // Clear update cache
      for (const item of aircraft.value) {
        const key = getUpdateCacheKey(item)
        if (key) {
          updateCache.delete(key)
        }
      }
      // Rescan to get latest cfg state (without triggering another update check)
      if (operationRoot) {
        try {
          const result = await invoke<ManagementData<AircraftInfo>>('scan_aircraft', {
            xplanePath: operationRoot,
          })
          if (!isCurrent()) return
          aircraft.value = applyCachedUpdates(result.entries)
          aircraftTotalCount.value = result.totalCount
          aircraftEnabledCount.value = result.enabledCount
          syncCfgDisabledToLockStore('aircraft', aircraft.value)
        } catch (e) {
          if (isCurrent()) logError(`Failed to rescan aircraft: ${e}`, 'management')
        }
      }
    }

    if (!isCurrent()) return
    const result = await checkItemUpdates<AircraftInfo>({
      itemsRef: aircraft,
      checkCommand: 'check_aircraft_updates',
      checkParamName: 'aircraft',
      logName: 'aircraft',
      itemType: 'aircraft',
      extraArgs: { xplanePath: operationRoot },
      forceRefresh,
      verifyFiles,
      filter,
    })
    if (!isCurrent()) return
    // Show toast when check was actually performed and no updates found
    if (showUpToDateToast && result.failed) {
      toast.error(t('management.checkFailed'))
    } else if (showUpToDateToast && result.checked && result.updateCount === 0) {
      toast.info(t('management.allUpToDate'))
    }
  }

  function invalidateAircraftPatchPlans(folderName?: string) {
    lastAircraftPatchChange.value = { folderName }
    // An active fleet check will be superseded, so restart that entire check.
    const filter = activeUpdateChecks.has('aircraft')
      ? undefined
      : (item: AircraftInfo) =>
          getUpdateProvider(item) === 'skunkcrafts' &&
          patchChangeAffectsProduct('aircraft', item.folderName, folderName)
    if (aircraft.value.length) void checkAircraftUpdates(false, false, filter, true)
  }

  // Load plugins data
  async function loadPlugins() {
    await loadItems<PluginInfo>({
      scanCommand: 'scan_plugins',
      itemsRef: plugins,
      totalCountRef: pluginsTotalCount,
      enabledCountRef: pluginsEnabledCount,
      afterLoad: () => {
        syncCfgDisabledToLockStore('plugin', plugins.value)
        void checkPluginsUpdates()
      },
      logName: 'plugins',
    })
  }

  // Check for plugin updates
  async function checkPluginsUpdates(
    forceRefresh: boolean = false,
    showUpToDateToast: boolean = false,
  ) {
    const { operationRoot, invoke, isCurrent } = captureOperation()

    // If force refresh, rescan to get latest cfg state first
    if (forceRefresh) {
      // Rescan to get latest cfg state (without triggering another update check)
      if (operationRoot) {
        try {
          const result = await invoke<ManagementData<PluginInfo>>('scan_plugins', {
            xplanePath: operationRoot,
          })
          if (!isCurrent()) return
          plugins.value = result.entries
          pluginsTotalCount.value = result.totalCount
          pluginsEnabledCount.value = result.enabledCount
          syncCfgDisabledToLockStore('plugin', plugins.value)
        } catch (e) {
          if (isCurrent()) logError(`Failed to rescan plugins: ${e}`, 'management')
        }
      }
    }

    if (!isCurrent()) return
    const result = await checkItemUpdates<PluginInfo>({
      itemsRef: plugins,
      checkCommand: 'check_plugins_updates',
      checkParamName: 'plugins',
      logName: 'plugins',
      itemType: 'plugin',
      extraArgs: { xplanePath: operationRoot },
      forceRefresh,
    })
    if (!isCurrent()) return
    // Show toast when check was actually performed and no updates found
    if (showUpToDateToast && result.failed) {
      toast.error(t('management.checkFailed'))
    } else if (showUpToDateToast && result.checked && result.updateCount === 0) {
      toast.info(t('management.allUpToDate'))
    }
  }

  function getSkunkChannelChoices(itemType: AddonUpdatableItemType, folderName: string) {
    const { operationRoot, invoke } = captureOperation()
    return invoke<SkunkChannelChoices | null>('get_skunk_channel_choices', {
      xplanePath: operationRoot,
      itemType,
      folderName,
    })
  }

  function setSkunkChannel(itemType: AddonUpdatableItemType, folderName: string, channel: string) {
    const { operationRoot, invoke } = captureOperation()
    return invoke<void>('set_skunk_channel', {
      xplanePath: operationRoot,
      itemType,
      folderName,
      channel,
    })
  }

  async function buildAddonUpdatePlan(
    itemType: AddonUpdatableItemType,
    folderName: string,
    optionsOverride?: Partial<AddonUpdateOptions>,
  ): Promise<AddonUpdatePlan> {
    const { operationRoot, isCurrent, invoke, assertCurrent } = captureOperation()
    const rootGeneration = appStore.xplaneGeneration
    const itemKey = addonDownloadItemKey(operationRoot, itemType, folderName)
    if (!validateXPlanePath(error)) {
      throw new Error(error.value!)
    }

    await loadAddonUpdateOptions()
    assertCurrent()
    isBuildingUpdatePlan.value = true
    try {
      for (;;) {
        await addonUpdatePreferenceWrite
        assertCurrent()
        const change = lastAircraftPatchChange.value
        const revision = downloadRevisions.get(itemKey)
        const stale = () =>
          revision !== downloadRevisions.get(itemKey) ||
          (change !== lastAircraftPatchChange.value &&
            patchChangeAffectsProduct(itemType, folderName))
        const options = buildAddonUpdateOptionsForItem(itemType, folderName, optionsOverride)
        let plan: AddonUpdatePlan
        try {
          plan = await invoke<AddonUpdatePlan>('build_addon_update_plan', {
            xplanePath: operationRoot,
            rootGeneration,
            itemType,
            folderName,
            options,
          })
        } catch (error) {
          if (stale()) continue
          throw error
        }
        if (stale()) continue
        if (plan.provider === 'manifest' && !options.freshInstall) {
          lastSkunkOperation.value = {
            itemType,
            folderName,
            result: summarizeSkunkPlan(plan),
          }
        }
        return plan
      }
    } catch (e) {
      logError(
        `Failed to build addon update plan for ${itemType}:${folderName}: ${e}`,
        'management',
      )
      throw e
    } finally {
      if (isCurrent()) isBuildingUpdatePlan.value = false
    }
  }

  async function executeAddonUpdate(
    itemType: AddonUpdatableItemType,
    folderName: string,
    optionsOverride?: Partial<AddonUpdateOptions>,
    refreshInventory = true,
  ): Promise<AddonUpdateResult> {
    const { operationRoot, isCurrent, invoke, assertCurrent } = captureOperation()
    const rootGeneration = appStore.xplaneGeneration
    if (!validateXPlanePath(error)) {
      throw new Error(error.value!)
    }

    await loadAddonUpdateOptions()
    await addonUpdatePreferenceWrite
    assertCurrent()
    const options = buildAddonUpdateOptionsForItem(itemType, folderName, optionsOverride)

    const itemKey = addonDownloadItemKey(operationRoot, itemType, folderName)
    executingUpdates.value.set(itemKey, (executingUpdates.value.get(itemKey) ?? 0) + 1)
    try {
      const result = await invoke<AddonUpdateResult>('execute_addon_update', {
        xplanePath: operationRoot,
        rootGeneration,
        itemType,
        folderName,
        options,
      })
      assertCurrent()

      if (result.provider === 'manifest') {
        lastSkunkOperation.value = {
          itemType,
          folderName,
          result: { status: 'updated' },
        }
      }
      if (refreshInventory && itemType === 'aircraft') {
        await loadAircraft()
      } else if (refreshInventory && itemType === 'plugin') {
        await loadPlugins()
      }

      return result
    } catch (e) {
      if (!String(e).includes('SKUNK_XPLANE_RUNNING'))
        logError(`Failed to execute addon update for ${itemType}:${folderName}: ${e}`, 'management')
      throw e
    } finally {
      if (isCurrent()) {
        const remaining = (executingUpdates.value.get(itemKey) ?? 1) - 1
        if (remaining) executingUpdates.value.set(itemKey, remaining)
        else executingUpdates.value.delete(itemKey)
      }
    }
  }

  async function setAddonUpdaterCredentials(
    itemType: AddonUpdatableItemType,
    folderName: string,
    login: string,
    licenseKey: string,
  ) {
    const { operationRoot, invoke } = captureOperation()
    if (!validateXPlanePath(error)) {
      throw new Error(error.value!)
    }

    const trimmedLogin = login.trim()
    const trimmedKey = licenseKey.trim()
    if (!trimmedLogin || !trimmedKey) {
      throw new Error('Missing account or activation key')
    }

    try {
      await invoke('set_addon_updater_credentials', {
        xplanePath: operationRoot,
        itemType,
        folderName,
        login: trimmedLogin,
        licenseKey: trimmedKey,
      })
    } catch (e) {
      logError(
        `Failed to save addon updater credentials for ${itemType}:${folderName}: ${e}`,
        'management',
      )
      throw e
    }
  }

  async function getAddonUpdaterCredentials(
    itemType: AddonUpdatableItemType,
    folderName: string,
  ): Promise<AddonUpdaterCredentials | null> {
    const { operationRoot, invoke } = captureOperation()
    if (!validateXPlanePath(error)) {
      throw new Error(error.value!)
    }

    try {
      return await invoke<AddonUpdaterCredentials | null>('get_addon_updater_credentials', {
        xplanePath: operationRoot,
        itemType,
        folderName,
      })
    } catch (e) {
      logError(
        `Failed to read addon updater credentials for ${itemType}:${folderName}: ${e}`,
        'management',
      )
      throw e
    }
  }

  async function getAddonUpdateDiskSpace(
    itemType: AddonUpdatableItemType,
    folderName: string,
  ): Promise<AddonDiskSpaceInfo> {
    const { operationRoot, invoke } = captureOperation()
    if (!validateXPlanePath(error)) {
      throw new Error(error.value!)
    }

    try {
      return await invoke<AddonDiskSpaceInfo>('get_addon_update_disk_space', {
        xplanePath: operationRoot,
        itemType,
        folderName,
      })
    } catch (e) {
      logError(
        `Failed to read addon update disk space for ${itemType}:${folderName}: ${e}`,
        'management',
      )
      throw e
    }
  }

  // Load navdata (no update cache needed)
  async function loadNavdata() {
    const { isCurrent } = captureOperation()
    await loadItems<NavdataManagerInfo>({
      scanCommand: 'scan_navdata',
      itemsRef: navdata,
      totalCountRef: navdataTotalCount,
      enabledCountRef: navdataEnabledCount,
      logName: 'navdata',
    })
    // Also load backups when loading navdata
    if (isCurrent()) await loadNavdataBackups()
  }

  // Load navdata backups
  async function loadNavdataBackups() {
    const { operationRoot, invoke, isCurrent } = captureOperation()
    if (!validateXPlanePath()) return

    try {
      const backups = await invoke<NavdataBackupInfo[]>('scan_navdata_backups', {
        xplanePath: operationRoot,
      })
      if (isCurrent()) navdataBackups.value = backups
    } catch (e) {
      logError(`Failed to load navdata backups: ${e}`, 'management')
    }
  }

  // Restore navdata backup
  async function restoreNavdataBackup(backupFolderName: string) {
    const { operationRoot, isCurrent, invoke, assertCurrent } = captureOperation()
    if (!validateXPlanePath(error)) {
      throw new Error(error.value!)
    }

    isRestoringBackup.value = true
    try {
      await invoke('restore_navdata_backup', {
        xplanePath: operationRoot,
        backupFolderName,
      })
      assertCurrent()
      toast.info(t('management.restoreBackupSuccess'))
      await loadNavdata()
    } catch (e) {
      if (isCurrent()) error.value = String(e)
      logError(`Failed to restore navdata backup: ${e}`, 'management')
      throw e
    } finally {
      if (isCurrent()) isRestoringBackup.value = false
    }
  }

  // Load data for current tab
  async function loadCurrentTabData() {
    switch (activeTab.value) {
      case 'aircraft':
        await loadAircraft()
        break
      case 'plugin':
        await loadPlugins()
        break
      case 'navdata':
        await loadNavdata()
        break
      // scenery is handled by sceneryStore
    }
  }

  // Track items auto-locked by disable toggle (not manually locked by user)
  const autoLockedByDisable = new Set<string>()

  // Sync lock state and cfg file after toggling enabled state
  // Disabled → auto-lock (only if not already manually locked)
  // Enabled → auto-unlock (only if was auto-locked, preserves manual locks)
  async function syncLockAfterToggle(
    type: 'aircraft' | 'plugin',
    folderName: string,
    newEnabled: boolean,
  ) {
    const { operationRoot, invoke } = captureOperation()
    const key = rootStorageKey(
      `${type}:${folderName.trim().toLowerCase()}`,
      xplanePathKey(operationRoot),
    )

    if (!newEnabled) {
      // Disabling → auto-lock, but only track if not already manually locked
      if (!lockStore.isLocked(type, folderName, operationRoot)) {
        autoLockedByDisable.add(key)
        await lockStore.setLocked(type, folderName, true, operationRoot)
      }
    } else {
      // Enabling → auto-unlock only if we auto-locked it (preserve manual locks)
      if (autoLockedByDisable.has(key)) {
        autoLockedByDisable.delete(key)
        await lockStore.setLocked(type, folderName, false, operationRoot)
      }
    }

    // Always sync disabled state to cfg file
    if (operationRoot) {
      try {
        await invoke('set_cfg_disabled', {
          xplanePath: operationRoot,
          itemType: type,
          folderName,
          disabled: !newEnabled,
        })
      } catch (e) {
        console.warn('Failed to sync disabled state to cfg file:', e)
      }
    }
  }

  // Toggle enabled state
  async function toggleEnabled(itemType: ManagementItemType, folderName: string) {
    const { operationRoot, isCurrent, invoke, assertCurrent } = captureOperation()
    if (!validateXPlanePath(error)) {
      return
    }

    // Prevent disabling protected aircraft
    if (itemType === 'aircraft') {
      const item = findAircraftEntry(folderName)
      if (item && item.enabled && isProtectedAircraft(item.folderName)) {
        toast.warning(t('management.protectedAircraft'))
        return
      }
    }

    try {
      if (itemType === 'aircraft') {
        const updated = await invoke<AircraftInfo>('toggle_aircraft_folder', {
          xplanePath: operationRoot,
          folderName,
        })
        assertCurrent()

        const existing = findAircraftEntry(folderName)
        const merged: AircraftInfo = {
          ...updated,
          latestVersion: updated.latestVersion ?? existing?.latestVersion,
          hasUpdate: updated.hasUpdate ?? existing?.hasUpdate ?? false,
        }

        upsertAircraftEntry(merged)
        await syncLockAfterToggle('aircraft', folderName, merged.enabled)
        return
      }

      const newEnabled = await invoke<boolean>('toggle_management_item', {
        xplanePath: operationRoot,
        itemType,
        folderName,
      })
      assertCurrent()

      // Update local state
      switch (itemType) {
        case 'plugin': {
          // Plugin: folder name stays the same, only enabled state changes
          const item = plugins.value.find((p) => p.folderName === folderName)
          if (item) {
            item.enabled = newEnabled
            pluginsEnabledCount.value = plugins.value.filter((p) => p.enabled).length
          }
          // Sync lock state: disabled → locked, enabled → unlocked
          await syncLockAfterToggle('plugin', folderName, newEnabled)
          break
        }
        case 'navdata': {
          // Navdata: folder name stays the same, only enabled state changes
          const item = navdata.value.find((n) => n.folderName === folderName)
          if (item) {
            item.enabled = newEnabled
            navdataEnabledCount.value = navdata.value.filter((n) => n.enabled).length
          }
          break
        }
      }
    } catch (e) {
      if (isCurrent()) error.value = String(e)
      logError(`Failed to toggle enabled: ${e}`, 'management')
      throw e
    }
  }

  async function toggleAircraftAcfFile(
    folderName: string,
    fileName: string,
  ): Promise<AircraftInfo> {
    const { operationRoot, isCurrent, invoke, assertCurrent } = captureOperation()
    if (!validateXPlanePath(error)) {
      throw new Error(error.value!)
    }

    try {
      const updated = await invoke<AircraftInfo>('toggle_aircraft_acf_file', {
        xplanePath: operationRoot,
        folderName,
        fileName,
      })
      assertCurrent()

      const existing = findAircraftEntry(folderName)
      const merged: AircraftInfo = {
        ...updated,
        latestVersion: updated.latestVersion ?? existing?.latestVersion,
        hasUpdate: updated.hasUpdate ?? existing?.hasUpdate ?? false,
      }
      const entry = upsertAircraftEntry(merged)
      await syncLockAfterToggle('aircraft', folderName, merged.enabled)
      return entry
    } catch (e) {
      if (isCurrent()) error.value = String(e)
      logError(`Failed to toggle aircraft ACF file ${folderName}/${fileName}: ${e}`, 'management')
      throw e
    }
  }

  // Delete item
  async function deleteItem(itemType: ManagementItemType, folderName: string) {
    const { operationRoot, isCurrent, invoke, assertCurrent } = captureOperation()
    if (!validateXPlanePath(error)) {
      throw new Error(error.value!)
    }

    try {
      await invoke('delete_management_item', {
        xplanePath: operationRoot,
        itemType,
        folderName,
      })
      assertCurrent()

      // Remove from local state
      switch (itemType) {
        case 'aircraft':
          aircraft.value = aircraft.value.filter((a) => a.folderName !== folderName)
          aircraftTotalCount.value = aircraft.value.length
          aircraftEnabledCount.value = aircraft.value.filter((a) => a.enabled).length
          break
        case 'plugin':
          plugins.value = plugins.value.filter((p) => p.folderName !== folderName)
          pluginsTotalCount.value = plugins.value.length
          pluginsEnabledCount.value = plugins.value.filter((p) => p.enabled).length
          break
        case 'navdata':
          navdata.value = navdata.value.filter((n) => n.folderName !== folderName)
          navdataTotalCount.value = navdata.value.length
          navdataEnabledCount.value = navdata.value.filter((n) => n.enabled).length
          break
      }
    } catch (e) {
      if (isCurrent()) error.value = String(e)
      logError(`Failed to delete item: ${e}`, 'management')
      throw e
    }
  }

  async function batchDeleteItems(
    itemType: ManagementItemType,
    folderNames: string[],
  ): Promise<BatchDeleteResult> {
    const { assertCurrent } = captureOperation()
    if (!validateXPlanePath(error)) {
      throw new Error(error.value!)
    }

    const result: BatchDeleteResult = {
      deleted: [],
      failed: [],
    }

    const uniqueFolderNames = [...new Set(folderNames)]
    for (const folderName of uniqueFolderNames) {
      assertCurrent()
      try {
        await deleteItem(itemType, folderName)
        result.deleted.push(folderName)
      } catch (e) {
        const message = getErrorMessage(e)
        result.failed.push({ folderName, error: message })
        logError(`Failed to batch delete ${itemType} ${folderName}: ${message}`, 'management')
      }
    }

    return result
  }

  // Open folder
  async function openFolder(itemType: ManagementItemType, folderName: string) {
    const { operationRoot, isCurrent, invoke } = captureOperation()
    if (!validateXPlanePath(error)) {
      throw new Error(error.value!)
    }

    try {
      await invoke('open_management_folder', {
        xplanePath: operationRoot,
        itemType,
        folderName,
      })
    } catch (e) {
      if (isCurrent()) error.value = String(e)
      logError(`Failed to open folder: ${e}`, 'management')
      throw e
    }
  }

  // Batch set enabled state for multiple items
  async function batchSetEnabled(
    itemType: ManagementItemType,
    folderNames: string[],
    enabled: boolean,
  ) {
    const { operationRoot, invoke, isCurrent } = captureOperation()
    if (!validateXPlanePath(error)) {
      return
    }

    const itemsRef = itemType === 'aircraft' ? aircraft : itemType === 'plugin' ? plugins : navdata

    // Filter to only items that need state change
    let toChange = folderNames.filter((fn) => {
      const item = itemsRef.value.find((i) => i.folderName === fn)
      return item && item.enabled !== enabled
    })

    // Skip protected aircraft when disabling
    if (itemType === 'aircraft' && !enabled) {
      toChange = toChange.filter((fn) => {
        const item = aircraft.value.find((a) => a.folderName === fn)
        return !item || !isProtectedAircraft(item.folderName)
      })
    }

    for (const folderName of toChange) {
      if (!isCurrent()) return
      try {
        await invoke<boolean>('toggle_management_item', {
          xplanePath: operationRoot,
          itemType,
          folderName,
        })
        if (!isCurrent()) return

        // Update local state
        const item = itemsRef.value.find((i) => i.folderName === folderName)
        if (item) {
          item.enabled = enabled
        }

        // Sync lock state for aircraft/plugin
        if (itemType === 'aircraft' || itemType === 'plugin') {
          await syncLockAfterToggle(itemType, folderName, enabled)
        }
      } catch (e) {
        logError(`Failed to toggle ${folderName}: ${e}`, 'management')
        // Continue with remaining items
      }
    }

    if (!isCurrent()) return
    // Update enabled counts
    if (itemType === 'aircraft') {
      aircraftEnabledCount.value = aircraft.value.filter((a) => a.enabled).length
    } else if (itemType === 'plugin') {
      pluginsEnabledCount.value = plugins.value.filter((p) => p.enabled).length
    } else {
      navdataEnabledCount.value = navdata.value.filter((n) => n.enabled).length
    }
  }

  // Set active tab
  function setActiveTab(tab: ManagementTab) {
    activeTab.value = tab
  }

  let rootGeneration = 0
  function captureOperation() {
    const operationRoot = appStore.xplanePath
    const epoch = rootGeneration
    const isCurrent = () => epoch === rootGeneration
    const assertCurrent = () => {
      if (!isCurrent()) throw new Error('X-Plane directory changed; retry the operation')
    }
    const invoke = async <T = unknown>(
      command: string,
      args?: Record<string, unknown>,
    ): Promise<T> => {
      assertCurrent()
      const result = await tauriInvoke<T>(command, args)
      assertCurrent()
      return result
    }
    return { operationRoot, isCurrent, assertCurrent, invoke }
  }

  watch(() => appStore.xplanePath, clear, { flush: 'sync' })

  // Clear store state
  function clear() {
    rootGeneration++
    updateCache.clear()
    activeUpdateChecks.clear()
    addonUpdateOptionsLoad = undefined
    downloadPreferences.value = { defaults: defaultAddonDownloads, items: {} }
    downloadRevisions.clear()
    lastAddonDownloadChange.value = undefined
    addonUpdateItemBetaPreferences.value = {}
    updateCheckExclusions.value = []
    aircraftTotalCount.value = aircraftEnabledCount.value = 0
    pluginsTotalCount.value = pluginsEnabledCount.value = 0
    navdataTotalCount.value = navdataEnabledCount.value = 0
    isLoading.value = isCheckingUpdates.value = isRestoringBackup.value = false
    isBuildingUpdatePlan.value = false
    executingUpdates.value.clear()
    aircraft.value = []
    plugins.value = []
    navdata.value = []
    navdataBackups.value = []
    error.value = null
  }

  return {
    // State
    aircraft,
    plugins,
    navdata,
    navdataBackups,
    activeTab,
    isLoading,
    isCheckingUpdates,
    isRestoringBackup,
    isBuildingUpdatePlan,
    lastAircraftPatchChange,
    lastAddonDownloadChange,
    lastSkunkOperation,
    isExecutingUpdate,
    isExecutingAddonUpdate,
    error,
    addonUpdateOptions,

    // Counts
    aircraftTotalCount,
    aircraftEnabledCount,
    pluginsTotalCount,
    pluginsEnabledCount,
    navdataTotalCount,
    navdataEnabledCount,

    // Computed
    sortedAircraft,
    sortedPlugins,
    sortedNavdata,
    aircraftUpdateCount,
    pluginsUpdateCount,
    navdataOutdatedCount,

    // Actions
    loadAircraft,
    fetchAircraftFolderState,
    refreshAircraftFolder,
    checkAircraftUpdates,
    invalidateAircraftPatchPlans,
    loadPlugins,
    checkPluginsUpdates,
    checkItemUpdates,
    loadAddonUpdateOptions,
    setAddonUpdateOptions,
    isUpdateCheckExcluded,
    setUpdateCheckExcluded,
    getAddonDownloadOptions,
    setAddonDownloadOption,
    setAddonUpdateItemBetaPreference,
    getSkunkChannelChoices,
    setSkunkChannel,
    fetchAddonUpdatePreview,
    buildAddonUpdatePlan,
    executeAddonUpdate,
    setAddonUpdaterCredentials,
    getAddonUpdaterCredentials,
    getAddonUpdateDiskSpace,
    loadNavdata,
    loadNavdataBackups,
    restoreNavdataBackup,
    loadCurrentTabData,
    toggleEnabled,
    toggleAircraftAcfFile,
    batchSetEnabled,
    deleteItem,
    batchDeleteItems,
    openFolder,
    setActiveTab,
    clear,
  }
})
