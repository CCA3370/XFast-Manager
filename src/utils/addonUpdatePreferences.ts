import type { AddonUpdatableItemType } from '@/types'

export type AddonUpdateItemBetaPreferences = Partial<Record<string, boolean>>

export function addonUpdateItemKey(itemType: AddonUpdatableItemType, folderName: string): string {
  return `${itemType}:${folderName}`
}

export function addonDownloadItemKey(
  root: string,
  itemType: AddonUpdatableItemType,
  folderName: string,
): string {
  const folder = folderName.replaceAll('\\', '/').replace(/\/+$/, '')
  const windowsRoot = /^[a-z]:|^[/\\]{2}/i.test(root)
  return addonUpdateItemKey(itemType, windowsRoot ? folder.toLowerCase() : folder)
}

export function patchChangeAffectsProduct(
  itemType: AddonUpdatableItemType,
  folderName: string,
  changedAircraftFolder?: string,
): boolean {
  // Registered custom targets can resolve to an aircraft through a filesystem alias.
  if (itemType === 'custom') return true
  if (itemType !== 'aircraft' && itemType !== 'livery') return false
  if (!changedAircraftFolder) return true
  const folder = folderName.replaceAll('\\', '/').toLowerCase()
  const changed = changedAircraftFolder.replaceAll('\\', '/').toLowerCase()
  return folder === changed || folder.startsWith(changed + '/') || changed.startsWith(folder + '/')
}

export function normalizeAddonUpdateItemBetaPreferences(
  value: unknown,
): AddonUpdateItemBetaPreferences {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return {}

  return Object.fromEntries(
    Object.entries(value).filter(([, enabled]) => typeof enabled === 'boolean'),
  )
}

export function getAddonUpdateBetaPreference(
  preferences: AddonUpdateItemBetaPreferences,
  itemType: AddonUpdatableItemType,
  folderName: string,
): boolean | undefined {
  return preferences[addonUpdateItemKey(itemType, folderName)]
}

export function getAddonUpdateChannelOverrides(
  preferences: AddonUpdateItemBetaPreferences,
  itemType: AddonUpdatableItemType,
  items: readonly { folderName: string }[],
): { betaFolders: string[]; stableFolders: string[] } {
  const betaFolders: string[] = []
  const stableFolders: string[] = []
  for (const { folderName } of items) {
    const preference = getAddonUpdateBetaPreference(preferences, itemType, folderName)
    if (preference === true) betaFolders.push(folderName)
    if (preference === false) stableFolders.push(folderName)
  }
  return { betaFolders, stableFolders }
}

function isXUpdaterTaggedUrl(url: string): boolean {
  return url.trim().toLowerCase().startsWith('x-updater:')
}

export function getUpdateProvider(item: {
  updateProvider?: string
  updateUrl?: string
}): string | null {
  const provider = item.updateProvider?.trim()
  if (provider) return provider

  const updateUrl = item.updateUrl?.trim()
  if (!updateUrl) return null
  return isXUpdaterTaggedUrl(updateUrl) ? 'x-updater' : 'skunkcrafts'
}

export function usesRemoteUpdateCheck(item: {
  updateProvider?: string
  updateUrl?: string
}): boolean {
  const provider = getUpdateProvider(item)
  return provider === 'skunkcrafts' || provider === 'zibo'
}
