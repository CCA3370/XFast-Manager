// @vitest-environment happy-dom

import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { createI18n } from 'vue-i18n'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import en from '@/i18n/en'
import type { PatchBackupSession } from '@/types'
import PatchManager from './PatchManager.vue'

const api = vi.hoisted(() => ({
  listPatchBackups: vi.fn(),
  setPatchPreservation: vi.fn(),
  revertPatch: vi.fn(),
  forgetAircraftPatch: vi.fn(),
}))
vi.mock('@/services/patch-api', () => api)

function record(fields: Partial<PatchBackupSession> = {}): PatchBackupSession {
  return {
    id: 'lights-1',
    name: 'Cockpit lights',
    timestamp: 1700000000000,
    files: [{ path: 'objects/panel.obj', sizeBytes: 25 }],
    addedFiles: ['objects/lamp.obj'],
    error: null,
    hasBackup: true,
    preserveEnabled: true,
    legacy: false,
    interrupted: false,
    cleanupOnly: false,
    blockedBy: null,
    ...fields,
  }
}

let wrapper: VueWrapper
async function open(records: PatchBackupSession[], masterEnabled = true) {
  api.listPatchBackups.mockResolvedValueOnce(records)
  wrapper = mount(PatchManager, {
    props: {
      xplanePath: '/xp',
      aircraftFolder: 'Vendor/Jet',
      aircraftName: 'Jet',
      masterEnabled,
    },
    global: {
      stubs: { teleport: true },
      plugins: [createI18n({ legacy: false, locale: 'en', messages: { en } })],
    },
  })
  await flushPromises()
}

function button(label: string) {
  const found = wrapper.findAll('button').find((el) => el.text() === label)
  if (!found) throw new Error('Button not found: ' + label)
  return found
}

beforeEach(() => vi.resetAllMocks())
afterEach(() => wrapper?.unmount())

describe('aircraft patch management', () => {
  it('lists recorded files without backups and remembers a per-patch choice while the master is off', async () => {
    await open([record({ hasBackup: false, addedFiles: [] })], false)
    expect(api.listPatchBackups).toHaveBeenCalledWith('/xp', 'Vendor/Jet')
    expect(wrapper.text()).toContain('objects/panel.obj')
    expect(wrapper.text()).toContain(
      en.patch.protectionOff.replace('{option}', en.skunk.preserveInstalledPatches),
    )
    expect(wrapper.text()).toContain(en.patch.noOriginals)
    expect(button(en.patch.restorePatch).element.disabled).toBe(true)
    const toggle = wrapper.get('[role=switch]')
    await toggle.trigger('click')
    await flushPromises()
    expect(api.setPatchPreservation).toHaveBeenCalledWith('/xp', 'Vendor/Jet', 'lights-1', false)
    expect(wrapper.get('[role=switch]').attributes('aria-checked')).toBe('false')
    expect(wrapper.emitted('changed')).toEqual([['protection']])
  })

  it('keeps the saved switch state after a write error and prevents duplicate submissions', async () => {
    let reject!: (error: Error) => void
    api.setPatchPreservation.mockReturnValue(new Promise((_, fail) => (reject = fail)))
    await open([record()])
    const toggle = wrapper.get('[role=switch]')
    await toggle.trigger('click')
    await toggle.trigger('click')
    expect(api.setPatchPreservation).toHaveBeenCalledTimes(1)
    reject(new Error('Aircraft is busy'))
    await flushPromises()
    expect(wrapper.get('[role=switch]').attributes('aria-checked')).toBe('true')
    expect(wrapper.get('[role=alert]').text()).toContain('Aircraft is busy')
    expect(wrapper.emitted('changed')).toBeUndefined()
  })

  it('requires confirmation, reports the result, then offers the newly unblocked older patch', async () => {
    const newer = record()
    const older = record({ id: 'base-2', name: 'Base textures', blockedBy: newer.name })
    await open([newer, older])
    await wrapper.get('button[aria-pressed=false]').trigger('click')
    expect(button(en.patch.restorePatch).element.disabled).toBe(true)
    expect(wrapper.text()).toContain(en.patch.overlap.replace('{name}', newer.name))
    await wrapper.get('button[aria-pressed=false]').trigger('click')
    await wrapper.get('input[type=checkbox]').setValue(true)
    await button(en.patch.restorePatch).trigger('click')
    expect(api.revertPatch).not.toHaveBeenCalled()
    api.revertPatch.mockResolvedValue({
      restoredCount: 1,
      removedCount: 0,
      skippedCount: 1,
      backupCleanupError: null,
    })
    api.listPatchBackups.mockResolvedValueOnce([{ ...older, blockedBy: null }])
    await button(en.common.confirm).trigger('click')
    await flushPromises()
    expect(api.revertPatch).toHaveBeenCalledWith('/xp', 'Vendor/Jet', 'lights-1', true)
    expect(wrapper.text()).toContain('Kept 1 file that changed or had no backup')
    expect(wrapper.text()).toContain(older.name)
    expect(button(en.patch.restorePatch).element.disabled).toBe(false)
    expect(wrapper.emitted('changed')).toEqual([['restore']])
    expect(wrapper.emitted('close')).toBeUndefined()
  })

  it('requires an explicit forget confirmation even when the inventory is unreadable', async () => {
    await open([record({ error: 'Damaged manifest' })])
    expect(wrapper.text()).toContain('Damaged manifest')
    expect(wrapper.find('[role=switch]').exists()).toBe(false)
    await button(en.patch.forgetPatch).trigger('click')
    expect(api.forgetAircraftPatch).not.toHaveBeenCalled()
    await button(en.common.cancel).trigger('click')
    await button(en.patch.forgetPatch).trigger('click')
    api.listPatchBackups.mockResolvedValueOnce([])
    await button(en.common.confirm).trigger('click')
    await flushPromises()
    expect(api.forgetAircraftPatch).toHaveBeenCalledWith('/xp', 'Vendor/Jet', 'lights-1')
    expect(wrapper.text()).toContain(en.patch.noPatches)
    expect(wrapper.emitted('changed')).toEqual([['forget']])
  })

  it('explains an unreadable blocker without assuming that those files overlap', async () => {
    const damaged = record({ id: 'unknown', name: 'Unknown files', error: 'Damaged manifest' })
    await open([damaged, record({ blockedBy: damaged.name })])
    expect(wrapper.text()).toContain(en.patch.unreadableBlocker.replace('{name}', damaged.name))
    expect(button(en.patch.restorePatch).element.disabled).toBe(true)
  })

  it('separates abandoned recovery files from patches and confirms deletion of just the temporary copies', async () => {
    const recovery = record({
      id: 'work-1',
      name: 'Night lights',
      cleanupOnly: true,
      interrupted: true,
      hasBackup: false,
      preserveEnabled: false,
      files: [],
      addedFiles: null,
      error: 'Temporary recovery copies in work-1',
    })
    await open([recovery])
    expect(wrapper.text()).toContain(en.patch.recoveryFiles)
    expect(wrapper.text()).toContain(en.patch.recoveryHint)
    expect(wrapper.text()).not.toContain(en.patch.recordUnavailable)
    expect(wrapper.find('[role=switch]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(en.patch.restorePatch)
    await button(en.patch.cleanupButton).trigger('click')
    expect(wrapper.text()).toContain(en.patch.cleanupConfirm.replace('{name}', recovery.name))
    expect(api.forgetAircraftPatch).not.toHaveBeenCalled()
    await button(en.common.cancel).trigger('click')
    expect(api.forgetAircraftPatch).not.toHaveBeenCalled()
    await button(en.patch.cleanupButton).trigger('click')
    api.listPatchBackups.mockResolvedValueOnce([])
    await button(en.common.confirm).trigger('click')
    await flushPromises()
    expect(api.forgetAircraftPatch).toHaveBeenCalledWith('/xp', 'Vendor/Jet', recovery.id)
    expect(wrapper.text()).toContain(en.patch.recoveryCleared.replace('{name}', recovery.name))
    expect(wrapper.emitted('changed')).toEqual([['cleanup']])
  })

  it('keeps a genuine overlap distinct from an unrelated temporary workspace', async () => {
    const newer = record()
    const older = record({ id: 'base', name: 'Base textures', blockedBy: newer.name })
    const cleanup = record({ id: 'temp', cleanupOnly: true, error: 'Temporary recovery copies' })
    await open([cleanup, newer, older])
    expect(button(en.patch.restorePatch).element.disabled).toBe(false)
    await wrapper
      .findAll('button[aria-pressed]')
      .find((el) => el.text().includes(older.name))!
      .trigger('click')
    expect(wrapper.text()).toContain(en.patch.overlap.replace('{name}', newer.name))
    expect(wrapper.text()).not.toContain(en.patch.unreadableBlocker.replace('{name}', newer.name))
  })

  it('explains legacy backup behavior and lets the user retry after a failed restore', async () => {
    await open([record({ legacy: true, addedFiles: null })])
    expect(wrapper.text()).toContain(en.patch.legacyRestore)
    expect(wrapper.find('input[type=checkbox]').exists()).toBe(false)
    api.revertPatch.mockRejectedValue(new Error('File has changed'))
    await button(en.patch.restorePatch).trigger('click')
    await button(en.common.confirm).trigger('click')
    await flushPromises()
    expect(wrapper.get('[role=alert]').text()).toContain('File has changed')
    expect(button(en.patch.restorePatch).element.disabled).toBe(false)
    expect(wrapper.emitted('changed')).toBeUndefined()
  })

  it('requires a full rollback of an interrupted installation and keeps its protection in place', async () => {
    await open([record({ interrupted: true })])
    expect(wrapper.text()).toContain(en.patch.interrupted)
    expect(wrapper.get('button[role=switch]').attributes('disabled')).toBeDefined()
    const removal = wrapper.get<HTMLInputElement>('input[type=checkbox]')
    expect(removal.element.checked).toBe(true)
    expect(removal.element.disabled).toBe(true)
    await button(en.patch.restorePatch).trigger('click')
    api.revertPatch.mockResolvedValue({
      restoredCount: 1,
      removedCount: 1,
      skippedCount: 0,
      backupCleanupError: null,
    })
    api.listPatchBackups.mockResolvedValueOnce([])
    await button(en.common.confirm).trigger('click')
    await flushPromises()
    expect(api.revertPatch).toHaveBeenCalledWith('/xp', 'Vendor/Jet', 'lights-1', true)
  })
})
