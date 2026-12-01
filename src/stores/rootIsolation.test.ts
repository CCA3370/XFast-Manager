import { createPinia, setActivePinia } from 'pinia'
import { reactive, ref, watch } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  getItem: vi.fn(),
  setItem: vi.fn(),
  saveSettings: vi.fn(),
  isLocked: vi.fn(),
  setLocked: vi.fn(),
  locks: vi.fn(),
}))
const app = reactive({ xplanePath: '/A' })
let generation = 0
watch(
  () => app.xplanePath,
  () => {
    generation += 1
  },
  { flush: 'sync' },
)
vi.mock('./app', () => ({
  useAppStore: () =>
    Object.assign(app, {
      get xplaneGeneration() {
        return generation
      },
      captureXplaneContext: () => {
        const captured = generation
        return { path: app.xplanePath, isCurrent: () => captured === generation }
      },
    }),
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ save: vi.fn(), open: vi.fn() }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('./toast', () => ({ useToastStore: () => ({ error: vi.fn(), info: vi.fn() }) }))
vi.mock('./lock', () => ({
  useLockStore: () => ({
    isLocked: mocks.isLocked,
    setLocked: mocks.setLocked,
    applyLockState: mocks.locks,
    exportLockState: () => ({ aircraft: [], plugin: [], scenery: [], lua: [], navdata: [] }),
    initStore: vi.fn().mockResolvedValue(undefined),
  }),
}))
vi.mock('@/services/logger', () => ({ logError: vi.fn() }))
vi.mock('@/utils/validation', () => ({ validateXPlanePath: () => !!app.xplanePath }))
vi.mock('@/services/storage', () => ({
  getItem: mocks.getItem,
  setItem: mocks.setItem,
  saveSettings: mocks.saveSettings,
  STORAGE_KEYS: {
    ADDON_UPDATE_ITEM_BETA_PREFERENCES: 'betaItems',
    ADDON_UPDATE_ITEM_DOWNLOAD_PREFERENCES: 'downloadItems',
    ADDON_UPDATE_INCLUDE_LIVERIES: 'includeLiveries',
    ADDON_UPDATE_APPLY_BLACKLIST: 'applyBlacklist',
    ADDON_UPDATE_PRESERVE_INSTALLED_PATCHES: 'preservePatches',
  },
}))

import { useDiskUsageStore } from './diskUsage'
import { useManagementStore } from './management'
import { usePresetsStore } from './presets'
import { useActivityLogStore } from './activityLog'

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((done) => {
    resolve = done
  })
  return { promise, resolve }
}

beforeEach(() => {
  setActivePinia(createPinia())
  app.xplanePath = '/A'
  vi.clearAllMocks()
  mocks.getItem.mockResolvedValue(null)
  mocks.setItem.mockResolvedValue(undefined)
  mocks.saveSettings.mockReset().mockResolvedValue(undefined)
  mocks.isLocked.mockReturnValue(false)
  mocks.setLocked.mockResolvedValue(undefined)
})

describe('installation-bound store operations', () => {
  it('discards a disk scan after A → B → A', async () => {
    const pending = deferred<unknown>()
    mocks.invoke.mockReturnValue(pending.promise)
    const store = useDiskUsageStore()
    const scan = store.scan()
    app.xplanePath = '/B'
    app.xplanePath = '/A'
    pending.resolve({ totalBytes: 123, categories: [], scanDurationMs: 1 })
    await scan
    expect(store.report).toBeNull()
    expect(store.error).toBeNull()
    expect(store.isScanning).toBe(false)
  })

  it('does not start an update for B after waiting for A settings', async () => {
    const pending = deferred<null>()
    mocks.getItem.mockReturnValue(pending.promise)
    const store = useManagementStore()
    const operation = store.executeAddonUpdate('aircraft', 'same')
    const rejected = expect(operation).rejects.toThrow('directory changed')
    app.xplanePath = '/B'
    pending.resolve(null)
    await rejected
    expect(mocks.invoke).not.toHaveBeenCalled()
  })

  it('discards an aircraft update check whose settings load outlives the selected root', async () => {
    const pending = deferred<null>()
    mocks.getItem.mockReturnValue(pending.promise)
    mocks.invoke.mockResolvedValueOnce({
      entries: [{ folderName: 'same', updateUrl: 'https://example.test/main', hasUpdate: false }],
      totalCount: 1,
      enabledCount: 1,
    })
    const store = useManagementStore()
    const check = store.checkAircraftUpdates(true, true)
    const finished = expect(check).resolves.toBeUndefined()
    await vi.waitFor(() => expect(mocks.getItem).toHaveBeenCalled())
    app.xplanePath = '/B'
    pending.resolve(null)
    await finished
    expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith('scan_aircraft', { xplanePath: '/A' })
    expect(store.isCheckingUpdates).toBe(false)
  })

  it('keeps a manual plugin lock in B when its same-named copy was auto-locked in A', async () => {
    const store = useManagementStore()
    mocks.invoke.mockImplementation(
      async (command: string, args: { xplanePath: string }) =>
        command === 'toggle_management_item' && args.xplanePath === '/B',
    )
    await store.toggleEnabled('plugin', 'same')
    expect(mocks.setLocked).toHaveBeenCalledExactlyOnceWith('plugin', 'same', true, '/A')

    app.xplanePath = '/B'
    mocks.isLocked.mockReturnValue(true)
    await store.toggleEnabled('plugin', 'same')
    expect(mocks.setLocked).toHaveBeenCalledTimes(1)

    app.xplanePath = '/A'
    mocks.invoke.mockResolvedValue(true)
    await store.toggleEnabled('plugin', 'same')
    expect(mocks.setLocked).toHaveBeenLastCalledWith('plugin', 'same', false, '/A')
  })

  it('isolates per-item beta preferences without changing global update options', async () => {
    mocks.invoke.mockResolvedValue({})
    const store = useManagementStore()
    await store.setAddonUpdateItemBetaPreference('aircraft', 'same', true)
    await store.buildAddonUpdatePlan('aircraft', 'same')
    expect(mocks.invoke).toHaveBeenLastCalledWith(
      'build_addon_update_plan',
      expect.objectContaining({
        options: expect.objectContaining({ useBeta: true }),
      }),
    )
    app.xplanePath = '/B'
    await store.buildAddonUpdatePlan('aircraft', 'same')
    expect(mocks.invoke.mock.lastCall?.[1].options.useBeta).toBeUndefined()
    await store.setAddonUpdateItemBetaPreference('aircraft', 'same', false)
    await store.buildAddonUpdatePlan('aircraft', 'same')
    expect(mocks.invoke).toHaveBeenLastCalledWith(
      'build_addon_update_plan',
      expect.objectContaining({
        options: expect.objectContaining({ useBeta: false }),
      }),
    )
    const scopedKeys = mocks.getItem.mock.calls
      .map(([key]) => key)
      .filter((key) => typeof key === 'string' && key.includes('betaItems'))
    expect(new Set(scopedKeys).size).toBe(2)
  })

  it('preserves both legacy channel choices when preferences are saved concurrently', async () => {
    const store = useManagementStore()
    const pending = deferred<undefined>()
    mocks.setItem.mockReturnValueOnce(pending.promise)
    const first = store.setAddonUpdateItemBetaPreference('aircraft', 'first', true)
    const second = store.setAddonUpdateItemBetaPreference('plugin', 'second', false)
    await vi.waitFor(() => expect(mocks.setItem).toHaveBeenCalled())
    expect(mocks.setItem).toHaveBeenCalledTimes(1)

    pending.resolve(undefined)
    await Promise.all([first, second])
    expect(mocks.setItem.mock.lastCall?.[1]).toEqual({
      'aircraft:first': true,
      'plugin:second': false,
    })
  })

  it('keeps download choices across restarts separately for each root, type and full folder', async () => {
    const disk = new Map<string, unknown>([['applyBlacklist', false]])
    mocks.getItem.mockImplementation(async (key) => disk.get(key) ?? null)
    mocks.saveSettings.mockImplementation(async (values) => {
      for (const [key, value] of Object.entries(values)) disk.set(key, value)
    })
    mocks.invoke.mockResolvedValue({})
    const store = useManagementStore()
    await store.loadAddonUpdateOptions()
    const initial = { includeLiveries: true, applyBlacklist: false, preserveInstalledPatches: true }
    const changed = {
      includeLiveries: false,
      applyBlacklist: true,
      preserveInstalledPatches: false,
    }
    expect(store.getAddonDownloadOptions('aircraft', 'Fleet/Demo')).toEqual(initial)
    await Promise.all([
      store.setAddonDownloadOption('aircraft', 'Fleet/Demo', 'preserveInstalledPatches', false),
      store.setAddonDownloadOption('aircraft', 'Fleet/Demo', 'applyBlacklist', true),
      store.setAddonDownloadOption('aircraft', 'Fleet/Demo', 'includeLiveries', false),
      store.setAddonDownloadOption('plugin', 'Other', 'preserveInstalledPatches', false),
    ])

    setActivePinia(createPinia())
    const restarted = useManagementStore()
    await restarted.loadAddonUpdateOptions()
    expect(restarted.getAddonDownloadOptions('aircraft', 'Fleet/Demo')).toEqual(changed)
    expect(restarted.getAddonDownloadOptions('plugin', 'Fleet/Demo')).toEqual(initial)
    expect(restarted.getAddonDownloadOptions('aircraft', 'Copy/Demo')).toEqual(initial)
    expect(restarted.getAddonDownloadOptions('plugin', 'Other').preserveInstalledPatches).toBe(
      false,
    )
    const items = ['Fleet/Demo', 'Copy/Demo'].map((folderName) => ({
      folderName,
      updateUrl: 'https://example.test/depot',
      hasUpdate: false,
    }))
    mocks.invoke.mockResolvedValueOnce(items)
    await restarted.checkItemUpdates({
      itemsRef: ref(items),
      checkCommand: 'check_aircraft_updates',
      checkParamName: 'aircraft',
      itemType: 'aircraft',
      logName: 'aircraft',
    })
    const { itemCheckOptions, checkOptions } = mocks.invoke.mock.lastCall![1]
    expect(itemCheckOptions['Fleet/Demo']).toMatchObject({ ...changed, itemLiveries: false })
    expect(itemCheckOptions['Copy/Demo'] ?? checkOptions).toMatchObject(initial)
    expect((itemCheckOptions['Copy/Demo'] ?? checkOptions).itemLiveries).toBeUndefined()
    await restarted.fetchAddonUpdatePreview('aircraft', 'Fleet/Demo')
    expect(mocks.invoke.mock.lastCall?.[1].options).toMatchObject({
      ...changed,
      itemLiveries: false,
    })
    await restarted.buildAddonUpdatePlan('aircraft', 'Copy/Demo', { fullCheck: true })
    expect(mocks.invoke.mock.lastCall?.[1].options).toMatchObject({ ...initial, fullCheck: true })
    await restarted.executeAddonUpdate('aircraft', 'Fleet/Demo', { freshInstall: true }, false)
    expect(mocks.invoke.mock.lastCall?.[1].options).toMatchObject({
      ...changed,
      freshInstall: true,
    })
    app.xplanePath = '/B'
    await restarted.loadAddonUpdateOptions()
    expect(restarted.getAddonDownloadOptions('aircraft', 'Fleet/Demo')).toEqual(initial)
    expect(disk.get('applyBlacklist')).toBe(false)
  })

  it('keeps protection on when saving fails and retries a preview superseded by a successful change', async () => {
    const store = useManagementStore()
    mocks.saveSettings.mockRejectedValueOnce(new Error('disk full'))
    await expect(
      store.setAddonDownloadOption('aircraft', 'Demo', 'preserveInstalledPatches', false),
    ).rejects.toThrow('disk full')
    expect(store.getAddonDownloadOptions('aircraft', 'Demo').preserveInstalledPatches).toBe(true)
    expect(store.lastAddonDownloadChange).toBeUndefined()

    const pending = deferred<unknown>()
    mocks.invoke
      .mockReturnValueOnce(pending.promise)
      .mockResolvedValueOnce({ provider: 'manifest', hasUpdate: true })
    const preview = store.buildAddonUpdatePlan('aircraft', 'Demo')
    await vi.waitFor(() => expect(mocks.invoke).toHaveBeenCalledTimes(1))
    expect(mocks.invoke.mock.lastCall?.[1].options.preserveInstalledPatches).toBe(true)
    await store.setAddonDownloadOption('aircraft', 'Demo', 'preserveInstalledPatches', false)
    pending.resolve({ provider: 'manifest', hasUpdate: false })
    expect((await preview).hasUpdate).toBe(true)
    expect(mocks.invoke).toHaveBeenCalledTimes(2)
    expect(mocks.invoke.mock.lastCall?.[1].options.preserveInstalledPatches).toBe(false)
    expect(store.lastSkunkOperation?.result.status).toBe('ready')
  })

  it('rechecks only the item edited during a batch and keeps the other results', async () => {
    const item = (folderName: string) => ({
      folderName,
      updateUrl: 'https://example.test/depot',
      hasUpdate: false,
    })
    const items = ref([item('A'), item('B')])
    const first = deferred<unknown>()
    mocks.invoke
      .mockReturnValueOnce(first.promise)
      .mockResolvedValueOnce([{ ...item('A'), latestVersion: '2', hasUpdate: false }])
    const store = useManagementStore()
    const check = store.checkItemUpdates({
      itemsRef: items,
      itemType: 'plugin',
      logName: 'plugins',
      checkCommand: 'check_plugins_updates',
      checkParamName: 'plugins',
    })
    await vi.waitFor(() => expect(mocks.invoke).toHaveBeenCalledTimes(1))
    await store.setAddonDownloadOption('plugin', 'A', 'applyBlacklist', false)
    first.resolve(items.value.map((entry) => ({ ...entry, hasUpdate: true, latestVersion: '2' })))
    await check
    expect(
      mocks.invoke.mock.calls[1][1].plugins.map(
        (entry: { folderName: string }) => entry.folderName,
      ),
    ).toEqual(['A'])
    expect(mocks.invoke.mock.calls[1][1].itemCheckOptions.A.applyBlacklist).toBe(false)
    expect(items.value.map((entry) => entry.hasUpdate)).toEqual([false, true])
  })

  it('lets other items change preferences while an update is running', async () => {
    const pending = deferred<unknown>()
    mocks.invoke.mockReturnValueOnce(pending.promise)
    const store = useManagementStore()
    const update = store.executeAddonUpdate('aircraft', 'Fleet/A', undefined, false)
    await vi.waitFor(() => expect(store.isExecutingAddonUpdate('aircraft', 'Fleet/A')).toBe(true))
    await store.setAddonDownloadOption('plugin', 'Fleet/A', 'applyBlacklist', false)
    await expect(
      store.setAddonDownloadOption('aircraft', 'Fleet/A', 'applyBlacklist', false),
    ).rejects.toThrow('running')
    pending.resolve({ provider: 'manifest' })
    await update
    expect(store.isExecutingUpdate).toBe(false)
    await store.setAddonDownloadOption('aircraft', 'Fleet/A', 'includeLiveries', false)
    expect(store.getAddonDownloadOptions('aircraft', 'Fleet/A').includeLiveries).toBe(false)
    expect(mocks.invoke).not.toHaveBeenCalledWith('set_skunk_liveries', expect.anything())
    expect(mocks.saveSettings).toHaveBeenCalledTimes(2)
  })

  it('does not publish a saved choice into a different installation after a root switch', async () => {
    const first = deferred<void>()
    mocks.saveSettings.mockReturnValueOnce(first.promise)
    const store = useManagementStore()
    const save = store.setAddonDownloadOption('plugin', 'Demo', 'applyBlacklist', false)
    const failed = expect(save).rejects.toThrow('directory changed')
    await vi.waitFor(() => expect(mocks.saveSettings).toHaveBeenCalledTimes(1))
    app.xplanePath = '/B'
    first.resolve()
    await failed
    await store.loadAddonUpdateOptions()
    expect(store.getAddonDownloadOptions('plugin', 'Demo').applyBlacklist).toBe(true)
    expect(store.lastAddonDownloadChange).toBeUndefined()
  })

  it('rechecks SkunkCrafts replicas that share a Main URL and follow different channels', async () => {
    const store = useManagementStore()
    const items = ref([
      {
        folderName: 'Beta copy',
        updateUrl: 'https://example.test/main',
        version: '2',
        hasUpdate: false,
      },
      {
        folderName: 'Stable copy',
        updateUrl: 'https://example.test/main',
        version: '1',
        hasUpdate: false,
      },
    ])
    const check = () =>
      store.checkItemUpdates({
        itemsRef: items,
        checkCommand: 'check_aircraft_updates',
        checkParamName: 'aircraft',
        itemType: 'aircraft',
        logName: 'aircraft',
      })
    mocks.invoke
      .mockResolvedValueOnce(
        items.value.map((item) => ({
          ...item,
          latestVersion: item.version,
        })),
      )
      .mockResolvedValueOnce(
        items.value.map((item) => ({
          ...item,
          latestVersion: item.folderName === 'Beta copy' ? '3' : '1',
          hasUpdate: item.folderName === 'Beta copy',
        })),
      )

    await check()
    await check()

    expect(mocks.invoke).toHaveBeenCalledTimes(2)
    expect(items.value.map((item) => item.hasUpdate)).toEqual([true, false])
  })

  it('discards a superseded SkunkCrafts check when the new channel is unavailable', async () => {
    const store = useManagementStore()
    const item = {
      folderName: 'Aircraft',
      updateUrl: 'https://example.test/main',
      version: '2',
      hasUpdate: false,
    }
    const items = ref([item])
    const check = () =>
      store.checkItemUpdates({
        itemsRef: items,
        checkCommand: 'check_aircraft_updates',
        checkParamName: 'aircraft',
        itemType: 'aircraft',
        logName: 'aircraft',
      })
    const pending = deferred<unknown>()
    mocks.invoke.mockReturnValueOnce(pending.promise).mockResolvedValueOnce([item])

    const oldCheck = check()
    await vi.waitFor(() => expect(mocks.invoke).toHaveBeenCalledTimes(1))
    expect(await check()).toEqual({ checked: true, updateCount: 0, failed: true })
    pending.resolve([{ ...item, latestVersion: '1', hasUpdate: true }])
    await oldCheck

    expect(items.value[0].hasUpdate).toBe(false)
  })

  it('does not populate the new root with an old aircraft scan', async () => {
    const pending = deferred<unknown>()
    mocks.invoke.mockReturnValue(pending.promise)
    const store = useManagementStore()
    const scan = store.loadAircraft()
    app.xplanePath = '/B'
    pending.resolve({
      entries: [{ folderName: 'same', displayName: 'old' }],
      totalCount: 1,
      enabledCount: 1,
    })
    await scan
    expect(store.aircraft).toEqual([])
    expect(store.aircraftTotalCount).toBe(0)
    expect(store.error).toBeNull()
  })

  it('stops a batch delete before sending remaining names to a new root', async () => {
    const pending = deferred<unknown>()
    mocks.invoke.mockReturnValue(pending.promise)
    const store = useManagementStore()
    const batch = store.batchDeleteItems('plugin', ['one', 'two'])
    const rejected = expect(batch).rejects.toThrow('directory changed')
    app.xplanePath = '/B'
    pending.resolve(undefined)
    await rejected
    expect(mocks.invoke).toHaveBeenCalledTimes(1)
    expect(mocks.invoke).toHaveBeenCalledWith(
      'delete_management_item',
      expect.objectContaining({ xplanePath: '/A', folderName: 'one' }),
    )
  })

  it('finishes a submitted preset on its starting installation after a switch', async () => {
    const pending = deferred<unknown>()
    mocks.invoke.mockReturnValue(pending.promise)
    const store = usePresetsStore()
    const applying = store.applyPreset(1)
    app.xplanePath = '/B'
    expect(store.isApplying).toBe(false)
    app.xplanePath = '/A/'
    expect(store.isApplying).toBe(true)
    await expect(store.applyPreset(2)).rejects.toThrow('already being applied')
    app.xplanePath = '/B'
    pending.resolve({
      changesMade: 1,
      errors: [],
      missingItems: [],
      lockState: { aircraft: ['same'] },
    })
    await applying
    expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith('apply_preset', {
      xplanePath: '/A',
      presetId: 1,
    })
    expect(mocks.locks).toHaveBeenCalledExactlyOnceWith({ aircraft: ['same'], navdata: [] }, '/A')
    app.xplanePath = '/A'
    expect(store.isApplying).toBe(false)
  })

  it('passes root for preset and activity queries, and does not query an empty root', async () => {
    mocks.invoke.mockImplementation(async (command: string) =>
      command === 'list_presets' ? [] : { entries: [], totalCount: 0 },
    )
    const presets = usePresetsStore()
    const activity = useActivityLogStore()
    await presets.loadPresets()
    await activity.loadRecent()
    expect(mocks.invoke).toHaveBeenCalledWith('list_presets', { xplanePath: '/A' })
    expect(mocks.invoke).toHaveBeenCalledWith(
      'get_activity_log',
      expect.objectContaining({ xplanePath: '/A' }),
    )
    mocks.invoke.mockClear()
    app.xplanePath = ''
    await presets.loadPresets()
    await activity.loadRecent()
    expect(mocks.invoke).not.toHaveBeenCalled()
  })

  it('discards results if the installation changes before their consumers resume', async () => {
    const diskResponse = deferred<unknown>()
    const presetResponse = deferred<unknown>()
    const activityResponse = deferred<unknown>()
    mocks.invoke
      .mockReturnValueOnce(diskResponse.promise)
      .mockReturnValueOnce(presetResponse.promise)
      .mockReturnValueOnce(activityResponse.promise)

    const disk = useDiskUsageStore()
    const presets = usePresetsStore()
    const activity = useActivityLogStore()
    const pending = [disk.scan(), presets.loadPresets(), activity.loadRecent()]
    diskResponse.resolve({ totalBytes: 123, categories: [], scanDurationMs: 1 })
    presetResponse.resolve([{ id: 1, name: 'Preset from A' }])
    activityResponse.resolve({ entries: [{ id: 1, itemName: 'Add-on from A' }], totalCount: 1 })
    // Let the scoped IPC requests resolve before the stores consume their results.
    await Promise.resolve()
    app.xplanePath = '/B'
    await Promise.all(pending)

    expect(disk.report).toBeNull()
    expect(presets.presets).toEqual([])
    expect(activity.entries).toEqual([])
  })
})
