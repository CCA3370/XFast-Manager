// @vitest-environment happy-dom

import { flushPromises, mount } from '@vue/test-utils'
import { beforeEach, expect, it, vi } from 'vitest'
import SkunkInstalledNotes from './SkunkInstalledNotes.vue'

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/composables/useXplaneViewRoot', () => ({
  useXplaneViewRoot: () => ({ xplanePath: '/sim', isCurrentRoot: () => true }),
}))

const props = { itemType: 'aircraft', folderName: 'Demo', revision: 'current' } as const
beforeEach(() => invoke.mockReset())

it('only offers documents installed for the expanded item and hides an empty section', async () => {
  invoke.mockResolvedValueOnce({ readme: 'Offline instructions' })
  invoke.mockResolvedValueOnce({ readme: null, changelog: null })
  const wrapper = mount(SkunkInstalledNotes, { props })
  try {
    await flushPromises()
    expect(invoke).toHaveBeenCalledExactlyOnceWith('get_skunk_installed_notes', {
      xplanePath: '/sim',
      itemType: 'aircraft',
      folderName: 'Demo',
    })
    expect(wrapper.findAll('summary').map((s) => s.text())).toEqual([
      'management.skunkReadme (home.installed)',
    ])
    expect(wrapper.get('pre').text()).toBe('Offline instructions')
    await wrapper.setProps({ revision: 'updated' })
    await flushPromises()
    expect(wrapper.find('details').exists()).toBe(false)
    expect(wrapper.find('div').exists()).toBe(false)
  } finally {
    wrapper.unmount()
  }
})

it('discards a late document response after switching to another item', async () => {
  let finishOld!: (notes: { readme: string }) => void
  invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finishOld = resolve
      }),
  )
  invoke.mockResolvedValueOnce({ changelog: 'Current release notes' })
  const wrapper = mount(SkunkInstalledNotes, { props })
  try {
    await wrapper.setProps({ folderName: 'Another' })
    await flushPromises()
    finishOld({ readme: 'Previous product' })
    await flushPromises()
    expect(wrapper.findAll('summary').map((s) => s.text())).toEqual([
      'management.skunkChangelog (home.installed)',
    ])
    expect(wrapper.get('pre').text()).toBe('Current release notes')
  } finally {
    wrapper.unmount()
  }
})
