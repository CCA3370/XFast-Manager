// @vitest-environment happy-dom

import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { expect, it, vi } from 'vitest'
import { invoke } from '@tauri-apps/api/core'
import { useUpdateStore } from '@/stores/update'
import UpdateChangelogModal from './UpdateChangelogModal.vue'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

it.each([
  { version: '1.3.1', widths: ['240'] },
  { version: '1.3.2', widths: ['300', '300', '300'] },
])(
  'renders bundled v$version thumbnails without inline styles blocked by Tauri',
  async ({ version, widths }) => {
    vi.mocked(invoke).mockResolvedValue(version)
    const pinia = createPinia()
    await useUpdateStore(pinia).viewCurrentVersionChangelog()
    const wrapper = mount(UpdateChangelogModal, {
      global: {
        plugins: [pinia],
        stubs: { teleport: true, AnimatedText: true },
        mocks: { $t: (key: string) => key },
      },
    })
    try {
      const notes = wrapper.get('.markdown-content')
      expect(notes.find('[style]').exists()).toBe(false)
      const images = notes.findAll('.changelog-figure img')
      expect(images.map((img) => img.attributes('width'))).toEqual(widths)
      for (const img of images) expect(img.attributes('src')).toMatch(/^\/screenshots\//)
    } finally {
      wrapper.unmount()
    }
  },
)
