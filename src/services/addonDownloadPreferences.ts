import type { AddonUpdatableItemType, AddonUpdateOptions } from '@/types'
import { addonDownloadItemKey } from '@/utils/addonUpdatePreferences'
import { rootStorageKey, xplanePathKey } from '@/utils/xplaneStorage'
import { getItem, STORAGE_KEYS } from './storage'

export type AddonDownloadOptions = Pick<
  AddonUpdateOptions,
  'includeLiveries' | 'applyBlacklist' | 'preserveInstalledPatches'
>

export interface AddonDownloadPreferences {
  defaults: AddonDownloadOptions
  items: Record<string, Partial<AddonDownloadOptions>>
}

export const defaultAddonDownloads: AddonDownloadOptions = {
  includeLiveries: true,
  applyBlacklist: true,
  preserveInstalledPatches: true,
}

export function addonDownloadStorageKey(root: string) {
  return rootStorageKey(STORAGE_KEYS.ADDON_UPDATE_ITEM_DOWNLOAD_PREFERENCES, xplanePathKey(root))
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value)
}

function readOptions(value: unknown): Partial<AddonDownloadOptions> {
  if (!isRecord(value)) return {}
  const options: Partial<AddonDownloadOptions> = {}
  for (const key of Object.keys(defaultAddonDownloads) as (keyof AddonDownloadOptions)[]) {
    if (typeof value[key] === 'boolean') options[key] = value[key]
  }
  return options
}

export async function readAddonDownloadPreferences(
  root: string,
): Promise<AddonDownloadPreferences> {
  const saved = await getItem<unknown>(addonDownloadStorageKey(root))
  if (isRecord(saved) && isRecord(saved.items)) {
    return {
      defaults: { ...defaultAddonDownloads, ...readOptions(saved.defaults) },
      items: Object.fromEntries(
        Object.entries(saved.items).map(([key, value]) => [key, readOptions(value)]),
      ),
    }
  }
  // The previous format had one choice for every item. Use it as the starting
  // value on upgrade; subsequent changes are written only to the selected item.
  const [includeLiveries, applyBlacklist, preserveInstalledPatches] = await Promise.all([
    getItem<unknown>(STORAGE_KEYS.ADDON_UPDATE_INCLUDE_LIVERIES),
    getItem<unknown>(STORAGE_KEYS.ADDON_UPDATE_APPLY_BLACKLIST),
    getItem<unknown>(STORAGE_KEYS.ADDON_UPDATE_PRESERVE_INSTALLED_PATCHES),
  ])
  return {
    defaults: {
      ...defaultAddonDownloads,
      ...readOptions({ includeLiveries, applyBlacklist, preserveInstalledPatches }),
    },
    items: {},
  }
}

export function itemDownloadPlanOptions(preferences: AddonDownloadPreferences, key: string) {
  const saved = preferences.items[key]
  return { ...preferences.defaults, ...saved, itemLiveries: saved?.includeLiveries }
}

export function batchDownloadOptions(
  preferences: AddonDownloadPreferences,
  root: string,
  type: AddonUpdatableItemType,
  items: readonly { folderName: string }[],
  crcWorkers?: number,
) {
  const overrides = new Map<string, ReturnType<typeof itemDownloadPlanOptions>>()
  for (const { folderName } of items) {
    const key = addonDownloadItemKey(root, type, folderName)
    if (Object.hasOwn(preferences.items, key))
      overrides.set(folderName, itemDownloadPlanOptions(preferences, key))
  }
  const itemCheckOptions = Object.fromEntries(overrides)
  return { checkOptions: { ...preferences.defaults, crcWorkers }, itemCheckOptions }
}
