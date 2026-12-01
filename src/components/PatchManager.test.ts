// @vitest-environment happy-dom

import { DOMWrapper, flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { createI18n } from 'vue-i18n'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import en from '@/i18n/en'
import zh from '@/i18n/zh'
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

function temporaryCopies() {
  return record({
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
}

let wrapper: VueWrapper
let mountTarget: HTMLDivElement
let view: DOMWrapper<HTMLDialogElement>
async function open(records: PatchBackupSession[], aircraftProtectionEnabled = true) {
  api.listPatchBackups.mockResolvedValueOnce(records)
  const i18n = createI18n({ legacy: false, locale: 'en', messages: { en, zh } })
  wrapper = mount(PatchManager, {
    attachTo: mountTarget,
    props: {
      xplanePath: '/xp',
      aircraftFolder: 'Vendor/Jet',
      aircraftName: 'Jet',
      aircraftProtectionEnabled,
    },
    global: {
      plugins: [i18n],
    },
  })
  await flushPromises()
  const dialog = document.querySelector('dialog')
  if (!dialog) throw new Error('Patch management dialog did not open')
  view = new DOMWrapper(dialog)
  return i18n.global
}

function button(label: string) {
  const found = view.findAll('button').find((el) => el.text() === label)
  if (!found) throw new Error('Button not found: ' + label)
  return found
}

function helpButton(action: string, labelTemplate = en.patch.actionHelpLabel) {
  const label = labelTemplate.replace('{action}', action)
  return view.get<HTMLButtonElement>(`button[aria-label="${label}"]`)
}

function tooltipFor(control: HTMLElement) {
  const id = control.getAttribute('aria-describedby')
  if (!id) throw new Error('Missing tooltip description')
  return view.get<HTMLElement>(`[role="tooltip"][id="${id}"]`)
}

async function pressEscape() {
  const target = document.activeElement ?? view.element
  const event = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true })
  // happy-dom does not dispatch the native dialog cancel event after an unhandled Escape.
  if (target.dispatchEvent(event)) await view.trigger('cancel')
  await flushPromises()
}

beforeEach(() => {
  vi.resetAllMocks()
  mountTarget = document.createElement('div')
  document.body.append(mountTarget)
})
afterEach(() => {
  wrapper?.unmount()
  mountTarget.remove()
})

describe('aircraft patch management', () => {
  it('lists recorded files without backups and remembers a patch choice while this aircraft’s updater protection is off', async () => {
    await open([record({ hasBackup: false, addedFiles: [] })], false)
    expect(api.listPatchBackups).toHaveBeenCalledWith('/xp', 'Vendor/Jet')
    expect(view.text()).toContain('objects/panel.obj')
    expect(view.text()).toContain(
      en.patch.protectionOff.replace('{option}', en.skunk.preserveInstalledPatches),
    )
    expect(view.text()).toContain(en.patch.noOriginals)
    expect(button(en.patch.restorePatch).element.disabled).toBe(true)
    const toggle = view.get('[role=switch]')
    await toggle.trigger('click')
    await flushPromises()
    expect(api.setPatchPreservation).toHaveBeenCalledWith('/xp', 'Vendor/Jet', 'lights-1', false)
    expect(view.get('[role=switch]').attributes('aria-checked')).toBe('false')
    expect(wrapper.emitted('changed')).toEqual([['protection']])
    await wrapper.setProps({ aircraftProtectionEnabled: true })
    expect(view.text()).toContain(en.patch.preserveHint)
    expect(view.get('[role=switch]').attributes('aria-checked')).toBe('false')
    expect(api.setPatchPreservation).toHaveBeenCalledTimes(1)
  })

  it('keeps the saved switch state after a write error and prevents duplicate submissions', async () => {
    let reject!: (error: Error) => void
    api.setPatchPreservation.mockReturnValue(new Promise((_, fail) => (reject = fail)))
    await open([record()])
    const toggle = view.get('[role=switch]')
    await toggle.trigger('click')
    await toggle.trigger('click')
    expect(api.setPatchPreservation).toHaveBeenCalledTimes(1)
    reject(new Error('Aircraft is busy'))
    await flushPromises()
    expect(view.get('[role=switch]').attributes('aria-checked')).toBe('true')
    expect(view.get('[role=alert]').text()).toContain('Aircraft is busy')
    expect(wrapper.emitted('changed')).toBeUndefined()
  })

  it('requires confirmation, reports the result, then offers the newly unblocked older patch', async () => {
    const newer = record()
    const older = record({ id: 'base-2', name: 'Base textures', blockedBy: newer.name })
    await open([newer, older])
    await view.get('button[aria-pressed=false]').trigger('click')
    expect(button(en.patch.restorePatch).element.disabled).toBe(true)
    expect(view.text()).toContain(en.patch.overlap.replace('{name}', newer.name))
    await view.get('button[aria-pressed=false]').trigger('click')
    await view.get('input[type=checkbox]').setValue(true)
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
    expect(view.text()).toContain('Skipped 1 file')
    expect(view.text()).toContain(older.name)
    expect(button(en.patch.restorePatch).element.disabled).toBe(false)
    expect(wrapper.emitted('changed')).toEqual([['restore']])
    expect(wrapper.emitted('close')).toBeUndefined()
  })

  it('requires an explicit forget confirmation even when the inventory is unreadable', async () => {
    await open([record({ error: 'Damaged manifest' })])
    expect(view.text()).toContain('Damaged manifest')
    expect(view.find('[role=switch]').exists()).toBe(false)
    await button(en.patch.forgetPatch).trigger('click')
    expect(api.forgetAircraftPatch).not.toHaveBeenCalled()
    await button(en.common.cancel).trigger('click')
    await button(en.patch.forgetPatch).trigger('click')
    api.listPatchBackups.mockResolvedValueOnce([])
    await button(en.common.confirm).trigger('click')
    await flushPromises()
    expect(api.forgetAircraftPatch).toHaveBeenCalledWith('/xp', 'Vendor/Jet', 'lights-1')
    expect(view.text()).toContain(en.patch.noPatches)
    expect(wrapper.emitted('changed')).toEqual([['forget']])
  })

  it('shows the selected removal action’s help without opening its confirmation', async () => {
    const patch = record()
    const damaged = record({ id: 'damaged', name: 'Cabin textures', error: 'Damaged manifest' })
    const recovery = temporaryCopies()
    await open([patch, damaged, recovery])

    for (const [selected, action, explanation] of [
      [patch, en.patch.forgetPatch, en.patch.forgetHelp],
      [recovery, en.patch.cleanupButton, en.patch.cleanupHelp],
      [damaged, en.patch.forgetPatch, en.patch.forgetHelp],
    ] as const) {
      const entry = view
        .findAll('button[aria-pressed]')
        .find((item) => item.text().includes(selected.name))
      if (!entry) throw new Error('Patch entry not found: ' + selected.name)
      await entry.trigger('click')
      const help = helpButton(action)
      const remove = button(action)
      expect(help.element).not.toBe(remove.element)
      await help.trigger('pointerenter')
      const tooltip = tooltipFor(help.element)
      expect(help.attributes('aria-describedby')).toBeTruthy()
      expect(tooltip.attributes('id')).toBe(help.attributes('aria-describedby'))
      expect(remove.attributes('aria-describedby')).toBe(tooltip.attributes('id'))
      expect(tooltip.text()).toBe(explanation)
      expect(tooltip.classes()).toContain('visible')
      await pressEscape()
      expect(tooltip.classes()).toContain('invisible')
      await help.trigger('click')
      expect(tooltip.classes()).toContain('visible')
      expect(view.findAll('button').some((item) => item.text() === en.common.confirm)).toBe(false)
    }
    expect(api.forgetAircraftPatch).not.toHaveBeenCalled()
    expect(api.revertPatch).not.toHaveBeenCalled()
    expect(api.setPatchPreservation).not.toHaveBeenCalled()
    expect(wrapper.emitted('changed')).toBeUndefined()
    expect(wrapper.emitted('close')).toBeUndefined()
  })

  it('updates the accessible help names and descriptions in Chinese', async () => {
    const i18n = await open([record(), temporaryCopies()])
    await helpButton(en.patch.forgetPatch).trigger('click')
    i18n.locale.value = 'zh'
    await flushPromises()
    const recordHelp = helpButton('移除记录', zh.patch.actionHelpLabel)
    expect(recordHelp.attributes('aria-describedby')).toBe(
      button('移除记录').attributes('aria-describedby'),
    )
    expect(tooltipFor(recordHelp.element).text()).toBe(zh.patch.forgetHelp)
    await view.get('button[aria-pressed=false]').trigger('click')
    const recoveryHelp = helpButton(zh.patch.cleanupButton, zh.patch.actionHelpLabel)
    await recoveryHelp.trigger('click')
    expect(tooltipFor(recoveryHelp.element).text()).toBe(zh.patch.cleanupHelp)
    expect(api.forgetAircraftPatch).not.toHaveBeenCalled()
  })

  it('uses the first Escape to dismiss keyboard help and the next to close the manager', async () => {
    await open([record()])
    const help = helpButton(en.patch.forgetPatch)
    help.element.focus()
    await flushPromises()
    const tooltip = tooltipFor(help.element)
    expect(tooltip.classes()).toContain('visible')
    await pressEscape()
    expect(tooltip.classes()).toContain('invisible')
    expect(document.activeElement).toBe(help.element)
    expect(wrapper.emitted('close')).toBeUndefined()
    await pressEscape()
    expect(wrapper.emitted('close')).toEqual([[]])
    expect(api.forgetAircraftPatch).not.toHaveBeenCalled()
  })

  it('explains removal of added files without changing the checkbox or starting a restore', async () => {
    const i18n = await open([record()])
    i18n.locale.value = 'zh'
    await flushPromises()
    const checkbox = view.get<HTMLInputElement>('input[type=checkbox]')
    const label = checkbox.element.labels?.item(0)
    if (!label) throw new Error('Missing label for added-file removal')
    expect(label.textContent?.trim()).toBe(zh.patch.removeAddedFiles)
    const help = helpButton(zh.patch.removeAddedFiles, zh.patch.actionHelpLabel)
    expect(label.contains(help.element)).toBe(false)
    const tooltip = tooltipFor(help.element)
    expect(tooltip.text()).toBe(zh.patch.removeAddedFilesHelp)
    expect(tooltipFor(checkbox.element).element).toBe(tooltip.element)
    const recordHelp = helpButton(zh.patch.forgetPatch, zh.patch.actionHelpLabel)
    const recordTooltip = tooltipFor(recordHelp.element)
    expect(tooltip.attributes('id')).not.toBe(recordTooltip.attributes('id'))
    await help.trigger('pointerenter')
    expect(tooltip.classes()).toContain('visible')
    expect(checkbox.element.checked).toBe(false)
    await recordHelp.trigger('click')
    expect(recordTooltip.classes()).toContain('visible')
    expect(tooltip.classes()).toContain('invisible')
    await help.trigger('click')
    expect(tooltip.classes()).toContain('visible')
    expect(recordTooltip.classes()).toContain('invisible')
    expect(checkbox.element.checked).toBe(false)
    await pressEscape()
    expect(wrapper.emitted('close')).toBeUndefined()

    await new DOMWrapper(label).trigger('click')
    expect(checkbox.element.checked).toBe(true)
    help.element.focus()
    await flushPromises()
    expect(tooltip.classes()).toContain('visible')
    await pressEscape()
    expect(tooltip.classes()).toContain('invisible')
    expect(document.activeElement).toBe(help.element)
    expect(checkbox.element.checked).toBe(true)
    expect(view.findAll('button').some((item) => item.text() === zh.common.confirm)).toBe(false)
    expect(api.revertPatch).not.toHaveBeenCalled()
    expect(api.forgetAircraftPatch).not.toHaveBeenCalled()
  })

  it('keeps the choice reversible for a patch containing only additions', async () => {
    await open([record({ files: [], hasBackup: false })])
    const checkbox = view.get<HTMLInputElement>('input[type=checkbox]')
    expect(checkbox.element.checked).toBe(true)
    expect(button(en.patch.restorePatch).element.disabled).toBe(false)
    await checkbox.setValue(false)
    expect(button(en.patch.restorePatch).element.disabled).toBe(true)
    await helpButton(en.patch.removeAddedFiles).trigger('click')
    expect(checkbox.element.checked).toBe(false)
    await checkbox.setValue(true)
    expect(button(en.patch.restorePatch).element.disabled).toBe(false)
  })

  it.each([
    { patch: record(), action: en.patch.forgetPatch, escape: false },
    { patch: temporaryCopies(), action: en.patch.cleanupButton, escape: true },
  ])(
    'returns focus to $action after cancelling its confirmation',
    async ({ patch, action, escape }) => {
      await open([patch])
      await button(action).trigger('click')
      const cancel = button(en.common.cancel)
      expect(document.activeElement).toBe(cancel.element)
      if (escape) {
        await pressEscape()
        const held = new KeyboardEvent('keydown', {
          key: 'Escape',
          repeat: true,
          bubbles: true,
          cancelable: true,
        })
        expect(button(action).element.dispatchEvent(held)).toBe(false)
      } else {
        await cancel.trigger('click')
      }
      await flushPromises()
      expect(document.activeElement).toBe(button(action).element)
      expect(wrapper.emitted('close')).toBeUndefined()
      expect(api.forgetAircraftPatch).not.toHaveBeenCalled()
    },
  )

  it('explains an unreadable blocker without assuming that those files overlap', async () => {
    const damaged = record({ id: 'unknown', name: 'Unknown files', error: 'Damaged manifest' })
    await open([damaged, record({ blockedBy: damaged.name })])
    expect(view.text()).toContain(en.patch.unreadableBlocker.replace('{name}', damaged.name))
    expect(button(en.patch.restorePatch).element.disabled).toBe(true)
  })

  it('separates abandoned recovery files from patches and confirms deletion of just the temporary copies', async () => {
    const recovery = temporaryCopies()
    await open([recovery])
    expect(view.text()).toContain(en.patch.recoveryFiles)
    expect(view.text()).toContain(en.patch.recoveryHint)
    expect(view.text()).not.toContain(en.patch.recordUnavailable)
    expect(view.find('[role=switch]').exists()).toBe(false)
    expect(view.text()).not.toContain(en.patch.restorePatch)
    await button(en.patch.cleanupButton).trigger('click')
    expect(view.text()).toContain(en.patch.cleanupConfirm.replace('{name}', recovery.name))
    expect(api.forgetAircraftPatch).not.toHaveBeenCalled()
    await button(en.common.cancel).trigger('click')
    expect(api.forgetAircraftPatch).not.toHaveBeenCalled()
    await button(en.patch.cleanupButton).trigger('click')
    api.listPatchBackups.mockResolvedValueOnce([])
    await button(en.common.confirm).trigger('click')
    await flushPromises()
    expect(api.forgetAircraftPatch).toHaveBeenCalledWith('/xp', 'Vendor/Jet', recovery.id)
    expect(view.text()).toContain(en.patch.recoveryCleared.replace('{name}', recovery.name))
    expect(wrapper.emitted('changed')).toEqual([['cleanup']])
  })

  it('keeps a genuine overlap distinct from an unrelated temporary workspace', async () => {
    const newer = record()
    const older = record({ id: 'base', name: 'Base textures', blockedBy: newer.name })
    const cleanup = record({ id: 'temp', cleanupOnly: true, error: 'Temporary recovery copies' })
    await open([cleanup, newer, older])
    expect(button(en.patch.restorePatch).element.disabled).toBe(false)
    await view
      .findAll('button[aria-pressed]')
      .find((el) => el.text().includes(older.name))!
      .trigger('click')
    expect(view.text()).toContain(en.patch.overlap.replace('{name}', newer.name))
    expect(view.text()).not.toContain(en.patch.unreadableBlocker.replace('{name}', newer.name))
  })

  it('explains legacy backup behavior and lets the user retry after a failed restore', async () => {
    await open([record({ legacy: true, addedFiles: null })])
    expect(view.text()).toContain(en.patch.legacyRestore)
    expect(view.find('input[type=checkbox]').exists()).toBe(false)
    api.revertPatch.mockRejectedValue(new Error('File has changed'))
    await button(en.patch.restorePatch).trigger('click')
    await button(en.common.confirm).trigger('click')
    await flushPromises()
    expect(view.get('[role=alert]').text()).toContain('File has changed')
    expect(button(en.patch.restorePatch).element.disabled).toBe(false)
    expect(wrapper.emitted('changed')).toBeUndefined()
  })

  it('requires a full rollback of an interrupted installation and keeps its protection in place', async () => {
    await open([record({ interrupted: true })])
    expect(view.text()).toContain(en.patch.interrupted)
    expect(view.get('button[role=switch]').attributes('disabled')).toBeDefined()
    const removal = view.get<HTMLInputElement>('input[type=checkbox]')
    expect(removal.element.checked).toBe(true)
    expect(removal.element.disabled).toBe(true)
    const help = helpButton(en.patch.removeAddedFiles)
    await help.trigger('click')
    expect(tooltipFor(help.element).classes()).toContain('visible')
    expect(removal.element.checked).toBe(true)
    expect(api.revertPatch).not.toHaveBeenCalled()
    await pressEscape()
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
