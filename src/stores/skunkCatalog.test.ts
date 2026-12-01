import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { reactive } from 'vue'
import type { SkunkProduct } from '@/types'
import { useSkunkCatalogStore } from './skunkCatalog'

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  check: vi.fn(),
  install: vi.fn(),
  get: vi.fn(),
  save: vi.fn(),
  locked: vi.fn(),
}))
let app: {
  xplaneGeneration: number
  path: string
  captureXplaneContext: () => { path: string; isCurrent: () => boolean }
}
let manager: {
  lastAircraftPatchChange?: { folderName?: string }
  lastAddonDownloadChange?: { itemType: SkunkProduct['itemType']; folderName: string }
  lastSkunkOperation?: {
    itemType: SkunkProduct['itemType']
    folderName: string
    result: { status: 'updated' }
  }
}
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }))
vi.mock('./app', () => ({ useAppStore: () => app }))
vi.mock('./lock', () => ({ useLockStore: () => ({ isLocked: mocks.locked }) }))
vi.mock('./management', () => ({
  useManagementStore: () =>
    Object.assign(manager, {
      buildAddonUpdatePlan: mocks.check,
      executeAddonUpdate: mocks.install,
    }),
}))
vi.mock('@/services/storage', () => ({ getItem: mocks.get, saveSettings: mocks.save }))

function addon(name: string): SkunkProduct {
  return {
    itemType: 'plugin',
    folderName: name,
    displayName: name,
    version: '1',
    disabled: false,
    channel: 'Main',
    pack: null,
    member: null,
  }
}
const products = ['A', 'B', 'C', 'D', 'E'].map(addon)
const inventory = { addons: products, packs: [], customFolders: [], warnings: [] }

beforeEach(() => {
  setActivePinia(createPinia())
  manager = reactive({})
  vi.resetAllMocks()
  app = reactive({
    xplaneGeneration: 1,
    path: 'XP-A',
    captureXplaneContext() {
      const generation = app.xplaneGeneration
      return { path: app.path, isCurrent: () => app.xplaneGeneration === generation }
    },
  })
  mocks.invoke.mockResolvedValue(inventory)
  mocks.check.mockResolvedValue({ hasUpdate: true, remoteModule: 'https://example.test/p' })
})

describe('SkunkCrafts catalog', () => {
  it('invalidates only the selected update item when a download option changes', async () => {
    const products = [
      { ...addon('Fleet/A'), itemType: 'aircraft' as const },
      { ...addon('Fleet/A/Extra'), itemType: 'aircraft' as const },
      addon('Fleet/A'),
      addon('/custom'),
    ]
    mocks.invoke.mockResolvedValue({ ...inventory, addons: products })
    mocks.check.mockResolvedValue({ hasUpdate: false })
    const store = useSkunkCatalogStore()
    await store.reload()
    await store.run(products, false)
    manager.lastAddonDownloadChange = { itemType: 'aircraft', folderName: 'Fleet\\A' }
    expect(products.map(store.status)).toEqual(['unchecked', 'current', 'current', 'current'])
    manager.lastSkunkOperation = {
      itemType: 'aircraft',
      folderName: 'Fleet\\A',
      result: { status: 'updated' },
    }
    expect(products.map(store.status)).toEqual(['updated', 'current', 'current', 'current'])
  })

  it('makes affected products eligible for a new check after patch protection changes', async () => {
    const fleet = { ...addon('Fleet'), itemType: 'aircraft' as const }
    const plane = { ...fleet, folderName: 'Fleet/A' }
    const sibling = { ...fleet, folderName: 'Fleet/AB' }
    const nested = { ...fleet, folderName: 'Fleet/A/Systems' }
    const custom = { ...addon('/registered'), itemType: 'custom' as const }
    const candidates = [fleet, plane, nested, custom, sibling, products[0]]
    mocks.invoke.mockResolvedValue({ ...inventory, addons: candidates })
    mocks.check.mockResolvedValue({ hasUpdate: false })
    const store = useSkunkCatalogStore()
    await store.reload()
    await store.run(candidates, false)
    expect(candidates.map(store.status)).toEqual(Array(6).fill('current'))
    manager.lastAircraftPatchChange = { folderName: 'fleet\\A' }
    expect(candidates.map(store.status)).toEqual([
      'unchecked',
      'unchecked',
      'unchecked',
      'unchecked',
      'current',
      'current',
    ])
    manager.lastAircraftPatchChange = {}
    expect(candidates.map(store.eligible)).toEqual([true, true, true, true, true, false])
  })
  it('checks the selected products and updates only eligible reachable members', async () => {
    const store = useSkunkCatalogStore()
    await store.reload()
    mocks.locked.mockImplementation((_type, name) => name === 'E')
    mocks.check
      .mockResolvedValueOnce({ hasUpdate: true })
      .mockResolvedValueOnce({ hasUpdate: false })
      .mockResolvedValueOnce({ remoteLocked: true })
      .mockRejectedValueOnce(Error('offline'))
    await store.run(products, false)
    expect(products.map((p) => store.status(p))).toEqual([
      'ready',
      'current',
      'locked',
      'failed',
      'disabled',
    ])
    await store.run(products, true)
    expect(mocks.install.mock.calls).toEqual([
      [
        'plugin',
        'A',
        { expectedSkunkModule: 'https://example.test/p', runningAction: undefined },
        false,
      ],
    ])
    expect(store.status(products[0])).toBe('updated')
  })

  it('asks once for a running installation and applies the choice to the remaining members', async () => {
    const store = useSkunkCatalogStore()
    await store.reload()
    mocks.install.mockRejectedValueOnce('SKUNK_XPLANE_RUNNING').mockResolvedValue({})
    const run = store.run(products.slice(0, 2), true)
    await vi.waitFor(() => expect(store.runningCount).toBe(2))
    store.choose('wait')
    await run
    expect(mocks.install.mock.calls.map(([_, name, opts]) => [name, opts.runningAction])).toEqual([
      ['A', undefined],
      ['A', 'wait'],
      ['B', 'wait'],
    ])
  })

  it('keeps version-only, deletion-only and download plans distinct and skips invalid configurations', async () => {
    const store = useSkunkCatalogStore()
    const broken = { ...products[3], configError: "missing 'version|'" }
    mocks.invoke.mockResolvedValue({ ...inventory, addons: [...products.slice(0, 3), broken] })
    await store.reload()
    mocks.check
      .mockResolvedValueOnce({
        hasUpdate: true,
        remoteVersion: '001002',
        localVersion: '1',
        addFiles: [],
        replaceFiles: [],
        deleteFiles: [],
      })
      .mockResolvedValueOnce({
        hasUpdate: true,
        remoteVersion: '1',
        localVersion: '1',
        deleteFiles: ['retired'],
        addFiles: [],
        replaceFiles: [],
      })
      .mockResolvedValueOnce({
        hasUpdate: true,
        remoteVersion: '2',
        localVersion: '1',
        replaceFiles: ['a', 'b'],
        estimatedDownloadBytes: 123,
      })
    await store.run(store.inventory.addons, false)
    expect(store.inventory.addons.map(store.status)).toEqual([
      'versionOnly',
      'deleteOnly',
      'available',
      'failed',
    ])
    expect(mocks.check).toHaveBeenCalledTimes(3)
    expect(store.results['plugin:C']).toMatchObject({ version: '2', downloads: 2, bytes: 123 })
    expect(store.eligible(broken)).toBe(false)
  })

  it('cancels only the active product and does not start queued work on another installation', async () => {
    const store = useSkunkCatalogStore()
    await store.reload()
    let finish!: (value: unknown) => void
    mocks.check.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve
        }),
    )
    const run = store.run(products, true)
    app.path = 'XP-B'
    app.xplaneGeneration++
    finish({ hasUpdate: true })
    await run
    expect(mocks.invoke).toHaveBeenCalledWith('cancel_skunk_operation', {
      xplanePath: 'XP-A',
      itemType: 'plugin',
      folderName: 'A',
    })
    expect(mocks.check).toHaveBeenCalledTimes(1)
    expect(mocks.install).not.toHaveBeenCalled()
    expect(store.inventory.addons).toEqual([])
  })

  it('performs startup updates only for an installation that opted in', async () => {
    const store = useSkunkCatalogStore()
    await store.onStartup()
    expect(mocks.invoke).not.toHaveBeenCalled()
    mocks.get.mockResolvedValueOnce('check')
    await store.onStartup()
    expect(mocks.check).toHaveBeenCalledTimes(5)
    expect(mocks.install).not.toHaveBeenCalled()
    mocks.get.mockResolvedValueOnce('update')
    await store.onStartup()
    expect(mocks.install).toHaveBeenCalledTimes(5)
  })
})
