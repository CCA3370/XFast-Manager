import { isBatchUpdateCandidate } from './addonUpdate'
import { describe, expect, it } from 'vitest'
import {
  addonUpdateItemKey,
  getAddonUpdateBetaPreference,
  getAddonUpdateChannelOverrides,
  normalizeAddonUpdateItemBetaPreferences,
} from './addonUpdatePreferences'

describe('addon update beta preferences', () => {
  it('keeps both explicit channel overrides and leaves unconfigured items unset', () => {
    const preferences = normalizeAddonUpdateItemBetaPreferences({
      'aircraft:Beta Aircraft': true,
      'plugin:Stable Plugin': false,
      invalid: 'yes',
    })

    expect(preferences).toEqual({ 'aircraft:Beta Aircraft': true, 'plugin:Stable Plugin': false })
    expect(getAddonUpdateBetaPreference(preferences, 'aircraft', 'Beta Aircraft')).toBe(true)
    expect(getAddonUpdateBetaPreference(preferences, 'plugin', 'Stable Plugin')).toBe(false)
    expect(getAddonUpdateBetaPreference(preferences, 'aircraft', 'Other')).toBeUndefined()
    expect(
      getAddonUpdateChannelOverrides(preferences, 'plugin', [
        { folderName: 'Stable Plugin' },
        { folderName: 'Beta Aircraft' },
        { folderName: 'Other' },
      ]),
    ).toEqual({ betaFolders: [], stableFolders: ['Stable Plugin'] })
  })

  it('uses the same item key contract for every update consumer', () => {
    expect(addonUpdateItemKey('scenery', 'Global Scenery')).toBe('scenery:Global Scenery')
  })
})

describe('SkunkCrafts bulk update eligibility', () => {
  it('counts unchecked and repairable items, including same-version repairs', () => {
    const item = { updateUrl: 'https://example.test/depot', hasUpdate: false }
    expect(isBatchUpdateCandidate(item, false)).toBe(true)
    expect(isBatchUpdateCandidate({ ...item, latestVersion: '1' }, false)).toBe(false)
    expect(isBatchUpdateCandidate({ ...item, latestVersion: '1', hasUpdate: true }, false)).toBe(
      true,
    )
    expect(isBatchUpdateCandidate({ ...item, updateCheckFailed: true }, false)).toBe(false)
    expect(isBatchUpdateCandidate({ ...item, cfgDisabled: true }, false)).toBe(false)
    expect(isBatchUpdateCandidate(item, true)).toBe(false)
  })
})
