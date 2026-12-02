// @vitest-environment happy-dom

import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { reactive } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { AddonDownloadOptions } from '@/services/addonDownloadPreferences'
import type { AddonUpdatableItemType, AddonUpdatePlan } from '@/types'
import AddonUpdateDrawer from './AddonUpdateDrawer.vue'

const mocks = vi.hoisted(() => ({
  buildPlan: vi.fn(),
  setBeta: vi.fn(),
  setChannel: vi.fn(),
  getChannels: vi.fn(),
  execute: vi.fn(),
  getPreferences: vi.fn(),
  setPreferences: vi.fn(),
  executing: vi.fn(),
  rootPath: vi.fn(),
}))

type DownloadChange = { itemType: AddonUpdatableItemType; folderName: string }
const defaults: AddonDownloadOptions = {
  includeLiveries: true,
  applyBlacklist: true,
  preserveInstalledPatches: true,
}
const preferences = reactive<Record<string, AddonDownloadOptions>>({})
const changes = reactive<{ download?: DownloadChange }>({})

function saveOption(
  itemType: AddonUpdatableItemType,
  folderName: string,
  key: keyof AddonDownloadOptions,
  enabled: boolean,
) {
  const id = itemType + ':' + folderName
  preferences[id] = { ...defaults, ...preferences[id], [key]: enabled }
  changes.download = { itemType, folderName }
}

vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/event', () => ({ listen: async () => () => {} }))
vi.mock('@/stores/app', () => ({
  useAppStore: () => ({
    xplaneGeneration: 1,
    captureXplaneContext: () => ({ path: mocks.rootPath(), isCurrent: () => true }),
  }),
}))
vi.mock('@/stores/modal', () => ({ useModalStore: () => ({}) }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ error: vi.fn(), success: vi.fn() }) }))
vi.mock('@/stores/management', () => ({
  useManagementStore: () => ({
    buildAddonUpdatePlan: mocks.buildPlan,
    setAddonUpdateItemBetaPreference: mocks.setBeta,
    setSkunkChannel: mocks.setChannel,
    getSkunkChannelChoices: mocks.getChannels,
    getAddonDownloadOptions: mocks.getPreferences,
    setAddonDownloadOption: mocks.setPreferences,
    isExecutingAddonUpdate: mocks.executing,
    get lastAddonDownloadChange() {
      return changes.download
    },
    executeAddonUpdate: mocks.execute,
    aircraft: [],
  }),
}))

const task = { itemType: 'plugin', folderName: 'Demo', displayName: 'Demo plugin' } as const
const stablePlan: AddonUpdatePlan = {
  provider: 'manifest',
  itemType: task.itemType,
  folderName: task.folderName,
  remoteModule: 'https://example.test/stable',
  remoteLocked: false,
  hasUpdate: true,
  estimatedDownloadBytes: 10,
  addFiles: ['file'],
  replaceFiles: [],
  deleteFiles: [],
  skipFiles: [],
  warnings: [],
  hasBetaConfig: true,
  legacyBetaEnabled: false,
}

beforeEach(() => {
  vi.resetAllMocks()
  mocks.rootPath.mockReturnValue('/sim')
  for (const id of Object.keys(preferences)) delete preferences[id]
  changes.download = undefined
  mocks.getPreferences.mockImplementation(
    (itemType: string, folderName: string) => preferences[itemType + ':' + folderName] ?? defaults,
  )
  mocks.setPreferences.mockImplementation(saveOption)
  mocks.executing.mockReturnValue(false)
  mocks.getChannels.mockResolvedValue(null)
})

const felis = { itemType: 'aircraft', folderName: '747 Felis', displayName: '747 Felis' } as const
const betaPlan = {
  ...stablePlan,
  itemType: felis.itemType,
  folderName: felis.folderName,
  localVersion: 'v1.2.12.1',
  remoteVersion: 'v1.2.12.1',
  remoteModule: 'https://example.test/beta',
  hasUpdate: false,
  estimatedDownloadBytes: 0,
  addFiles: [],
  hasBetaConfig: false,
  activeChannel: 'beta',
  skunkChannels: { selected: 'beta', mainLabel: 'Main', channels: ['beta'] },
}

async function chooseChannel(drawer: VueWrapper, label: string) {
  await drawer.get('[role="combobox"]').trigger('click')
  const option = drawer.findAll('[role="option"]').find((option) => option.text() === label)
  expect(option).toBeDefined()
  await option!.trigger('click')
  await flushPromises()
}

describe('SkunkCrafts v4 channel selection', () => {
  it('shows the plan’s effective livery value and saves the choice for this update item', async () => {
    mocks.buildPlan
      .mockResolvedValueOnce({ ...betaPlan, liveryUpdates: false })
      .mockResolvedValue({ ...betaPlan, liveryUpdates: true })
    const drawer = mount(AddonUpdateDrawer, {
      props: { show: true, tasks: [felis] },
      global: { stubs: { Teleport: true } },
    })
    try {
      await flushPromises()
      const switches = drawer.findAll('[role="switch"]')
      expect(switches.map((s) => s.element.closest('label')?.textContent?.trim())).toEqual([
        'management.includeLiveries',
        'management.applyBlacklist',
        'skunk.preserveInstalledPatches',
      ])
      expect(switches[0].attributes('aria-checked')).toBe('false')
      expect(switches[1].attributes('aria-checked')).toBe('true')
      expect(drawer.text()).not.toContain('management.removeChannel')
      await switches[0].trigger('click')
      await flushPromises()
      expect(mocks.setPreferences).toHaveBeenCalledWith(
        'aircraft',
        felis.folderName,
        'includeLiveries',
        true,
      )
      expect(drawer.findAll('[role="switch"]')[0].attributes('aria-checked')).toBe('true')
      await drawer.findAll('[role="switch"]')[1].trigger('click')
      expect(mocks.setPreferences).toHaveBeenCalledWith(
        'aircraft',
        felis.folderName,
        'applyBlacklist',
        false,
      )
    } finally {
      drawer.unmount()
    }
  })

  it('switches an up-to-date aircraft from beta to Main and previews the new depot', async () => {
    mocks.buildPlan.mockResolvedValueOnce(betaPlan).mockResolvedValueOnce({
      ...betaPlan,
      activeChannel: 'Main',
      skunkChannels: { ...betaPlan.skunkChannels, selected: 'stable' },
      remoteModule: stablePlan.remoteModule,
      remoteVersion: 'v1.2.11.0',
      hasUpdate: true,
    })
    const drawer = mount(AddonUpdateDrawer, {
      props: { show: true, tasks: [felis] },
      global: { stubs: { Teleport: true } },
    })
    try {
      await flushPromises()
      const select = drawer.get('[role="combobox"]')
      expect(select.text()).toBe('beta')
      await select.trigger('keydown', { key: 'ArrowDown' })
      expect(drawer.findAll('[role="option"]').map((option) => option.text())).toEqual([
        'Main',
        'beta',
      ])
      expect(drawer.get('[aria-selected="true"]').text()).toBe('beta')
      await select.trigger('keydown', { key: 'Home' })
      await select.trigger('keydown', { key: 'Enter' })
      await flushPromises()
      expect(mocks.setChannel).toHaveBeenCalledWith('aircraft', '747 Felis', 'stable')
      expect(drawer.get('[role="combobox"]').text()).toBe('Main')
      expect(drawer.text()).toContain('v1.2.11.0')
      expect(mocks.execute).not.toHaveBeenCalled()
    } finally {
      drawer.unmount()
    }
  })

  it('can recover from an unavailable depot on opening and after a channel switch', async () => {
    mocks.buildPlan
      .mockRejectedValueOnce(new Error('Beta server unavailable'))
      .mockRejectedValueOnce(new Error('Main server unavailable'))
      .mockResolvedValueOnce(betaPlan)
    mocks.getChannels.mockResolvedValue(betaPlan.skunkChannels)
    const drawer = mount(AddonUpdateDrawer, {
      props: { show: true, tasks: [felis] },
      global: { stubs: { Teleport: true } },
    })
    try {
      await flushPromises()
      expect(drawer.text()).toContain('Beta server unavailable')
      expect(drawer.get('[role="combobox"]').text()).toBe('beta')
      await chooseChannel(drawer, 'Main')
      expect(drawer.text()).toContain('Main server unavailable')
      expect(drawer.get('[role="combobox"]').text()).toBe('Main')
      expect(drawer.text()).not.toContain('management.freshInstallToggle')
      await chooseChannel(drawer, 'beta')
      expect(drawer.text()).toContain('management.updateUpToDate')
      expect(mocks.execute).not.toHaveBeenCalled()
    } finally {
      drawer.unmount()
    }
  })

  it('keeps the previous preview and selection when saving the new channel fails', async () => {
    mocks.buildPlan.mockResolvedValue(betaPlan)
    mocks.setChannel.mockRejectedValue(new Error('Cannot save channel'))
    const drawer = mount(AddonUpdateDrawer, {
      props: { show: true, tasks: [felis] },
      global: { stubs: { Teleport: true } },
    })
    try {
      await flushPromises()
      await chooseChannel(drawer, 'Main')
      expect(drawer.get('[role="combobox"]').text()).toBe('beta')
      expect(mocks.buildPlan).toHaveBeenCalledTimes(1)
      expect(drawer.text()).toContain('v1.2.12.1')
    } finally {
      drawer.unmount()
    }
  })

  it('keeps the drawer open when a pointer selects an option outside the scrollable card', async () => {
    mocks.buildPlan.mockResolvedValue(betaPlan)
    const drawer = mount(AddonUpdateDrawer, {
      attachTo: document.body,
      props: { show: true, tasks: [felis] },
    })
    try {
      await flushPromises()
      document.querySelector<HTMLButtonElement>('.drawer-shell [role="combobox"]')!.click()
      await flushPromises()
      const option = document.querySelector<HTMLButtonElement>('[role="listbox"] [role="option"]')!
      expect(option.closest('.drawer-shell')).toBeNull()
      option.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }))
      await flushPromises()
      expect(option.isConnected).toBe(true)
      option.click()
      await flushPromises()
      expect(mocks.setChannel).toHaveBeenCalledWith('aircraft', '747 Felis', 'stable')
      expect(document.querySelector('.drawer-shell [role="combobox"]')).toBeTruthy()
    } finally {
      drawer.unmount()
    }
  })
})

it('keeps SkunkCrafts patch controls out of a failed X-Updater aircraft check', async () => {
  mocks.buildPlan.mockRejectedValue(new Error('Update service unavailable'))
  mocks.getChannels.mockResolvedValue(null)
  const drawer = mount(AddonUpdateDrawer, {
    props: { show: true, tasks: [{ ...felis, updateProvider: 'x-updater' }] },
    global: { stubs: { Teleport: true } },
  })
  try {
    await flushPromises()
    expect(drawer.find('[aria-label="skunk.preserveInstalledPatches"]').exists()).toBe(false)
  } finally {
    drawer.unmount()
  }
})

it('shows patch protection for a registered aircraft folder with a separate depot', async () => {
  const registered = { ...felis, itemType: 'custom' as const, updateProvider: 'skunkcrafts' }
  mocks.buildPlan.mockResolvedValue({ ...stablePlan, itemType: 'custom' })
  const drawer = mount(AddonUpdateDrawer, {
    props: { show: true, tasks: [registered] },
    global: { stubs: { Teleport: true } },
  })
  try {
    await flushPromises()
    expect(
      drawer.find('[role="switch"][aria-label="skunk.preserveInstalledPatches"]').exists(),
    ).toBe(true)
  } finally {
    drawer.unmount()
  }
})

it('explains and changes this item’s patch preference after a failed aircraft check', async () => {
  mocks.buildPlan.mockRejectedValue(new Error('Unreadable patch record'))
  mocks.getChannels.mockResolvedValue(null)
  const drawer = mount(AddonUpdateDrawer, {
    props: { show: true, tasks: [{ ...felis, updateProvider: 'skunkcrafts' }] },
    global: { stubs: { Teleport: true } },
  })
  try {
    await flushPromises()
    const control = drawer.get('[role="switch"][aria-label="skunk.preserveInstalledPatches"]')
    const help = drawer.get('button[aria-describedby]:not([role="switch"])')
    expect(help.text()).toBe('?')
    const tooltip = drawer.get('[role="tooltip"]')
    expect(help.attributes('aria-describedby')).toBe(tooltip.attributes('id'))
    expect(tooltip.text()).toBe('skunk.preserveInstalledPatchesHelp')
    expect(tooltip.classes()).toContain('invisible')
    await help.trigger('pointerenter')
    expect(drawer.get('[role="tooltip"]').classes()).toContain('visible')
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    await flushPromises()
    expect(drawer.get('[role="tooltip"]').classes()).toContain('invisible')
    await drawer.get('button[aria-describedby]:not([role="switch"])').trigger('focus')
    expect(drawer.get('[role="tooltip"]').classes()).toContain('visible')
    await help.trigger('click')
    expect(mocks.setPreferences).not.toHaveBeenCalled()
    expect(control.attributes('aria-checked')).toBe('true')
    await control.trigger('click')
    expect(mocks.setPreferences).toHaveBeenCalledWith(
      'aircraft',
      felis.folderName,
      'preserveInstalledPatches',
      false,
    )
  } finally {
    drawer.unmount()
  }
})

describe('per-item download options', () => {
  const aircraft = { ...felis, folderName: 'Shared', displayName: 'Aircraft' }
  const custom = { ...aircraft, itemType: 'custom' as const, displayName: 'Separate depot' }

  async function openPair() {
    const drawer = mount(AddonUpdateDrawer, {
      props: { show: true, tasks: [aircraft, custom], activeTaskKey: 'aircraft:Shared' },
      global: { stubs: { Teleport: true } },
    })
    await flushPromises()
    return drawer
  }
  function toggle(drawer: VueWrapper, label: string) {
    return drawer.get<HTMLButtonElement>(`[role="switch"][aria-label="${label}"]`)
  }

  it('identifies cards with identical product titles by their full folder and item type', async () => {
    mocks.buildPlan.mockImplementation(async (itemType, folderName) => ({
      ...stablePlan,
      itemType,
      folderName,
      productName: folderName === 'Unique' ? 'Unique plane' : 'Same model',
    }))
    const drawer = mount(AddonUpdateDrawer, {
      props: {
        show: true,
        tasks: [
          { ...aircraft, folderName: 'Fleet/One', displayName: 'One' },
          { ...aircraft, folderName: 'Fleet/Two', displayName: 'Two' },
          { ...custom, folderName: 'Fleet/Two', displayName: 'Two custom' },
          { ...aircraft, folderName: 'Unique', displayName: 'Unique plane' },
        ],
      },
      global: { stubs: { Teleport: true } },
    })
    try {
      await flushPromises()
      expect(drawer.get('[title="Fleet/One"]').text()).toBe('addonType.Aircraft · Fleet/One')
      expect(drawer.findAll('[title="Fleet/Two"]').map((path) => path.text())).toEqual([
        'addonType.Aircraft · Fleet/Two',
        'csl.custom · Fleet/Two',
      ])
      expect(drawer.find('[title="Unique"]').exists()).toBe(false)
    } finally {
      drawer.unmount()
    }
  })

  it('uses this aircraft’s saved livery choice for a non-Skunk updater', async () => {
    preferences['aircraft:Shared'] = { ...defaults, includeLiveries: false }
    mocks.buildPlan.mockResolvedValue({ ...stablePlan, provider: 'x-updater' })
    const drawer = await openPair()
    try {
      const control = toggle(drawer, 'management.includeLiveries')
      expect(control.attributes('aria-checked')).toBe('false')
      expect(drawer.find('[aria-label="skunk.preserveInstalledPatches"]').exists()).toBe(false)
      await control.trigger('click')
      await flushPromises()
      expect(mocks.setPreferences).toHaveBeenCalledWith(
        'aircraft',
        'Shared',
        'includeLiveries',
        true,
      )
      expect(toggle(drawer, 'management.includeLiveries').attributes('aria-checked')).toBe('true')
    } finally {
      drawer.unmount()
    }
  })

  it('lets another card save independently while the first item is saving', async () => {
    mocks.buildPlan.mockImplementation(async (itemType, folderName) => ({
      ...stablePlan,
      itemType,
      folderName,
    }))
    preferences['custom:Shared'] = { ...defaults, preserveInstalledPatches: false }
    let finishAircraftSave!: () => void
    mocks.setPreferences.mockImplementationOnce(
      (itemType, folderName, key, enabled) =>
        new Promise<void>((resolve) => {
          finishAircraftSave = () => {
            saveOption(itemType, folderName, key, enabled)
            resolve()
          }
        }),
    )
    const drawer = await openPair()
    try {
      await toggle(drawer, 'skunk.preserveInstalledPatches').trigger('click')
      expect(toggle(drawer, 'management.applyBlacklist').element.disabled).toBe(true)
      await drawer.setProps({ activeTaskKey: 'custom:Shared' })
      expect(toggle(drawer, 'skunk.preserveInstalledPatches').attributes('aria-checked')).toBe(
        'false',
      )
      expect(toggle(drawer, 'management.applyBlacklist').element.disabled).toBe(false)
      await toggle(drawer, 'management.applyBlacklist').trigger('click')
      await flushPromises()
      expect(mocks.setPreferences.mock.calls).toEqual([
        ['aircraft', 'Shared', 'preserveInstalledPatches', false],
        ['custom', 'Shared', 'applyBlacklist', false],
      ])
      expect(mocks.buildPlan.mock.calls.map(([type]) => type)).toEqual([
        'aircraft',
        'custom',
        'custom',
      ])
      finishAircraftSave()
      await flushPromises()
      expect(mocks.buildPlan.mock.calls.map(([type]) => type)).toEqual([
        'aircraft',
        'custom',
        'custom',
        'aircraft',
      ])
      expect(toggle(drawer, 'management.applyBlacklist').attributes('aria-checked')).toBe('false')
      await drawer.setProps({ activeTaskKey: 'aircraft:Shared' })
      expect(toggle(drawer, 'management.applyBlacklist').attributes('aria-checked')).toBe('true')
      expect(toggle(drawer, 'skunk.preserveInstalledPatches').attributes('aria-checked')).toBe(
        'false',
      )
    } finally {
      drawer.unmount()
    }
  })

  it('discards a late preview and coalesces changes without rechecking the other card', async () => {
    let oldPlan!: (plan: AddonUpdatePlan) => void
    mocks.buildPlan
      .mockImplementationOnce(() => new Promise<AddonUpdatePlan>((resolve) => (oldPlan = resolve)))
      .mockResolvedValueOnce({ ...stablePlan, itemType: 'custom' })
      .mockResolvedValue({ ...stablePlan, remoteVersion: 'latest-preview' })
    const drawer = await openPair()
    try {
      saveOption('aircraft', 'Shared', 'applyBlacklist', false)
      saveOption('aircraft', 'Shared', 'preserveInstalledPatches', false)
      expect(mocks.buildPlan).toHaveBeenCalledTimes(2)
      oldPlan({ ...stablePlan, remoteVersion: 'outdated-preview' })
      await flushPromises()
      expect(mocks.buildPlan.mock.calls.map(([type]) => type)).toEqual([
        'aircraft',
        'custom',
        'aircraft',
      ])
      expect(drawer.text()).toContain('latest-preview')
      expect(drawer.text()).not.toContain('outdated-preview')
      expect(toggle(drawer, 'management.applyBlacklist').attributes('aria-checked')).toBe('false')
      await drawer.setProps({ show: false })
      saveOption('custom', 'Shared', 'applyBlacklist', false)
      expect(mocks.buildPlan).toHaveBeenCalledTimes(3)
      await drawer.setProps({ show: true, activeTaskKey: 'custom:Shared' })
      await flushPromises()
      expect(mocks.buildPlan.mock.calls.map(([type]) => type)).toEqual([
        'aircraft',
        'custom',
        'aircraft',
        'custom',
      ])
    } finally {
      drawer.unmount()
    }
  })

  it('keeps saved choices on write failure and locks only the executing item', async () => {
    mocks.buildPlan.mockResolvedValue(stablePlan)
    mocks.executing.mockImplementation((itemType) => itemType === 'custom')
    mocks.setPreferences.mockRejectedValueOnce(new Error('Cannot save this preference'))
    const drawer = await openPair()
    try {
      await toggle(drawer, 'management.applyBlacklist').trigger('click')
      await flushPromises()
      expect(toggle(drawer, 'management.applyBlacklist').attributes('aria-checked')).toBe('true')
      expect(toggle(drawer, 'management.applyBlacklist').element.disabled).toBe(false)
      expect(mocks.buildPlan).toHaveBeenCalledTimes(2)
      await drawer.setProps({ activeTaskKey: 'custom:Shared' })
      expect(toggle(drawer, 'management.applyBlacklist').element.disabled).toBe(true)
      expect(toggle(drawer, 'skunk.preserveInstalledPatches').element.disabled).toBe(true)
    } finally {
      drawer.unmount()
    }
  })

  it.each([
    { root: 'C:/X-Plane', changedFolder: 'vendor\\demo/', expectedChecks: 2 },
    { root: '/sim', changedFolder: 'vendor\\demo/', expectedChecks: 1 },
    { root: '/sim', changedFolder: 'Vendor\\Demo/', expectedChecks: 2 },
  ])(
    'matches equivalent item paths for $root and $changedFolder',
    async ({ root, changedFolder, expectedChecks }) => {
      mocks.rootPath.mockReturnValue(root)
      mocks.buildPlan.mockResolvedValue(stablePlan)
      const drawer = mount(AddonUpdateDrawer, {
        props: { show: true, tasks: [{ ...task, folderName: 'Vendor/Demo' }] },
        global: { stubs: { Teleport: true } },
      })
      try {
        await flushPromises()
        changes.download = { itemType: 'plugin', folderName: changedFolder }
        await flushPromises()
        expect(mocks.buildPlan).toHaveBeenCalledTimes(expectedChecks)
        expect(mocks.buildPlan).toHaveBeenLastCalledWith('plugin', 'Vendor/Demo')
      } finally {
        drawer.unmount()
      }
    },
  )
})

describe('SkunkCrafts legacy beta control', () => {
  it('allows switching back to stable after loading the beta plan fails', async () => {
    mocks.buildPlan
      .mockResolvedValueOnce(stablePlan)
      .mockRejectedValueOnce(new Error('Beta server unavailable'))
      .mockResolvedValueOnce(stablePlan)
    const drawer = mount(AddonUpdateDrawer, {
      props: { show: true, tasks: [task] },
      global: { stubs: { Teleport: true } },
    })

    try {
      await flushPromises()
      await drawer.get('input[type="checkbox"]').setValue(true)
      await flushPromises()

      expect(drawer.text()).toContain('Beta server unavailable')
      expect(drawer.get('input').element.checked).toBe(true)
      expect(drawer.text()).not.toContain('management.freshInstallToggle')
      expect(mocks.execute).not.toHaveBeenCalled()

      await drawer.get('input[type="checkbox"]').setValue(false)
      await flushPromises()

      expect(mocks.setBeta.mock.calls).toEqual([
        ['plugin', 'Demo', true],
        ['plugin', 'Demo', false],
      ])
      expect(drawer.text()).not.toContain('Beta server unavailable')
    } finally {
      drawer.unmount()
    }
  })
})

describe('update plan status', () => {
  it.each([
    ['v2.1.0', ['readme.txt'], [], [], 'management.repairRequired', 'management.startRepair'],
    ['v2.1.0', [], ['readme.txt'], [], 'management.repairRequired', 'management.startRepair'],
    ['v2.1.0', [], [], ['retired.txt'], 'management.repairRequired', 'management.startRepair'],
    ['v2.1.1', ['readme.txt'], [], [], 'management.updateAvailablePanel', 'management.startUpdate'],
    ['v2.1.1', [], [], [], 'management.updateAvailablePanel', 'management.startUpdate'],
    ['v2.1.0', [], [], [], 'management.updateUpToDate', null],
  ] as const)(
    'shows %s with files %j / %j / %j as %s',
    async (version, added, replaced, deleted, status, action) => {
      mocks.buildPlan.mockResolvedValue({
        ...stablePlan,
        localVersion: 'v2.1.0',
        remoteVersion: version,
        hasUpdate: version !== 'v2.1.0' || !!(added.length || replaced.length || deleted.length),
        addFiles: added,
        replaceFiles: replaced,
        deleteFiles: deleted,
        estimatedDownloadBytes: 0,
      })
      const drawer = mount(AddonUpdateDrawer, {
        props: { show: true, tasks: [task] },
        global: { stubs: { Teleport: true } },
      })
      try {
        await flushPromises()
        expect(drawer.text()).toContain(status)
        const buttons = drawer.findAll('button').map((button) => button.text())
        expect(
          buttons.filter((label) =>
            ['management.startRepair', 'management.startUpdate'].includes(label),
          ),
        ).toEqual(action ? [action] : [])
      } finally {
        drawer.unmount()
      }
    },
  )
})

describe('SkunkCrafts update while the simulator is running', () => {
  it.each(['wait', 'force', 'cancel'] as const)('honors the %s choice', async (choice) => {
    mocks.buildPlan.mockResolvedValue(stablePlan)
    mocks.execute
      .mockRejectedValueOnce('SKUNK_XPLANE_RUNNING')
      .mockResolvedValue({ updatedFiles: 1, deletedFiles: 0 })
    const drawer = mount(AddonUpdateDrawer, {
      props: { show: true, tasks: [task] },
      global: { stubs: { Teleport: true } },
    })
    try {
      await flushPromises()
      await drawer
        .findAll('button')
        .find((b) => b.text() === 'management.startUpdate')!
        .trigger('click')
      await flushPromises()
      const label = {
        wait: 'management.skunkWhenClosed',
        force: 'management.skunkUpdateAnyway',
        cancel: 'common.cancel',
      }[choice]
      await drawer
        .get('[role="group"]')
        .findAll('button')
        .find((b) => b.text() === label)!
        .trigger('click')
      await flushPromises()
      expect(mocks.execute).toHaveBeenCalledTimes(choice === 'cancel' ? 1 : 2)
      if (choice !== 'cancel')
        expect(mocks.execute).toHaveBeenLastCalledWith('plugin', 'Demo', {
          expectedSkunkModule: stablePlan.remoteModule,
          runningAction: choice,
        })
    } finally {
      drawer.unmount()
    }
  })
})

it('shows the publisher notes and installed version without report or integrity controls', async () => {
  mocks.buildPlan.mockResolvedValue({
    ...stablePlan,
    localVersion: '1',
    notes: { changelog: '2\n- repair\n\n1\n- first', readme: 'instructions for Main' },
  })
  const drawer = mount(AddonUpdateDrawer, {
    props: { show: true, tasks: [task] },
    global: { stubs: { Teleport: true } },
  })
  try {
    await flushPromises()
    expect(drawer.text()).toContain('1 (home.installed)')
    expect(drawer.text()).toContain('instructions for Main')
    expect(drawer.findAll('summary').map((summary) => summary.text())).toEqual([
      'management.skunkChangelog',
      'management.skunkReadme',
    ])
    expect(drawer.findAll('button').map((button) => button.text())).not.toContain(
      'management.skunkVerifyIntegrity',
    )
    expect(mocks.buildPlan).toHaveBeenCalledExactlyOnceWith('plugin', 'Demo')
  } finally {
    drawer.unmount()
  }
})
