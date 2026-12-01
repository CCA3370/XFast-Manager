// @vitest-environment happy-dom

import { mount, type VueWrapper } from '@vue/test-utils'
import { nextTick } from 'vue'
import { afterEach, expect, it, vi } from 'vitest'
import HelpTooltip from './HelpTooltip.vue'

const wrappers: VueWrapper[] = []
const containers: HTMLElement[] = []

function renderHelp(id: string, useDialog = false) {
  const container = document.createElement(useDialog ? 'dialog' : 'div')
  const host = document.createElement('div')
  container.append(host)
  document.body.append(container)
  containers.push(container)
  const wrapper = mount(HelpTooltip, {
    attachTo: host,
    props: { id, label: 'Patch help', text: 'A detailed explanation', target: container },
  })
  wrappers.push(wrapper)
  const button = wrapper.get('button')
  const tip = () => document.getElementById(id) as HTMLElement
  return { container, wrapper, button, tip }
}

function escape(target: EventTarget) {
  const event = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true })
  target.dispatchEvent(event)
  return event
}

afterEach(() => {
  wrappers.splice(0).forEach((w) => w.unmount())
  containers.splice(0).forEach((c) => c.remove())
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

it('teleports help into its dialog and clamps viewport coordinates for a long explanation', async () => {
  const { container, button, tip } = renderHelp('dialog-help', true)
  vi.stubGlobal('visualViewport', { width: 280, height: 200, offsetLeft: 4, offsetTop: 6 })
  vi.spyOn(container, 'getBoundingClientRect').mockReturnValue(new DOMRect(40, 30, 210, 150))
  vi.spyOn(button.element, 'getBoundingClientRect').mockReturnValue(new DOMRect(235, 156, 24, 24))
  await button.trigger('focus')

  expect(tip().parentElement).toBe(container)
  expect(button.attributes('aria-describedby')).toBe(tip().id)
  expect(tip().style.width).toBe('264px')
  expect(tip().style.left).toBe('12px')
  expect(tip().style.top).toBe('152px')
  expect(tip().style.transform).toBe('translateY(-100%)')
  expect(tip().style.maxHeight).toBe('138px')
})

it('lets the pointer cross the gap to the tooltip and keeps focused help available', async () => {
  vi.useFakeTimers()
  const { button, tip } = renderHelp('hover-help')
  await button.trigger('pointerenter')
  await button.trigger('pointerleave')
  vi.advanceTimersByTime(90)
  tip().dispatchEvent(new Event('pointerenter'))
  vi.advanceTimersByTime(300)
  expect(tip().classList.contains('visible')).toBe(true)
  tip().dispatchEvent(new Event('pointerleave'))
  vi.advanceTimersByTime(200)
  await nextTick()
  expect(tip().classList.contains('invisible')).toBe(true)

  await button.trigger('focus')
  await button.trigger('pointerenter')
  await button.trigger('pointerleave')
  vi.advanceTimersByTime(200)
  expect(tip().classList.contains('visible')).toBe(true)
  await button.trigger('blur')
  vi.advanceTimersByTime(200)
  await nextTick()
  expect(tip().classList.contains('invisible')).toBe(true)
})

it('opens toward the middle of the viewport from either side', async () => {
  const { button, tip } = renderHelp('side-help')
  vi.stubGlobal('visualViewport', { width: 1000, height: 700, offsetLeft: 0, offsetTop: 0 })
  const bounds = vi.spyOn(button.element, 'getBoundingClientRect')
  bounds.mockReturnValue(new DOMRect(180, 210, 24, 24))
  await button.trigger('pointerenter')
  expect(tip().style.left).toBe('180px')
  bounds.mockReturnValue(new DOMRect(760, 210, 24, 24))
  window.dispatchEvent(new Event('resize'))
  await nextTick()
  expect(tip().style.left).toBe('464px')
})

it('consumes the first Escape before dialog or drawer shortcuts, with only one help active', async () => {
  const first = renderHelp('drawer-help')
  const second = renderHelp('modal-help', true)
  const shortcut = vi.fn()
  second.container.addEventListener('keydown', shortcut, true)
  const clicked = vi.fn()
  second.container.addEventListener('click', clicked)
  await first.button.trigger('focus')
  await second.button.trigger('click')
  expect(clicked).not.toHaveBeenCalled()
  expect(first.tip().classList.contains('invisible')).toBe(true)
  expect(second.tip().classList.contains('visible')).toBe(true)
  expect(escape(second.button.element).defaultPrevented).toBe(true)
  await nextTick()
  expect(shortcut).not.toHaveBeenCalled()
  expect(second.tip().classList.contains('invisible')).toBe(true)
  expect(escape(second.button.element).defaultPrevented).toBe(false)
  expect(shortcut).toHaveBeenCalledOnce()
})

it('consumes a native dialog close request while help is visible', async () => {
  const { container, button, tip } = renderHelp('cancel-help', true)
  const cancel = vi.fn()
  container.addEventListener('cancel', cancel)
  await button.trigger('pointerenter')
  const request = () => container.dispatchEvent(new Event('cancel', { cancelable: true }))
  expect(request()).toBe(false)
  await nextTick()
  expect(tip().classList.contains('invisible')).toBe(true)
  expect(cancel).not.toHaveBeenCalled()
  expect(request()).toBe(true)
  expect(cancel).toHaveBeenCalledOnce()
})

it('stays dismissed across the stationary pointer re-entry sent when the native popover closes', async () => {
  const { container, button, tip } = renderHelp('stationary-help', true)
  const summary = document.createElement('summary')
  container.append(summary)
  summary.tabIndex = 0
  summary.focus()
  const point = { clientX: 253, clientY: 660, relatedTarget: null }

  await button.trigger('pointerenter', point)
  await button.trigger('pointerleave', point)
  expect(escape(summary).defaultPrevented).toBe(true)
  await nextTick()
  await button.trigger('pointerenter', point)
  expect(tip().classList.contains('invisible')).toBe(true)

  await button.trigger('pointerleave', { ...point, relatedTarget: summary })
  summary.dispatchEvent(
    new PointerEvent('pointermove', { clientX: 220, clientY: 560, bubbles: true }),
  )
  await button.trigger('pointerenter', { ...point, relatedTarget: summary })
  expect(tip().classList.contains('visible')).toBe(true)
})
