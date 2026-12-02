<script lang="ts">
// A focused help button and a second hovered one must not compete for Escape.
let dismissActive: (() => void) | undefined
</script>

<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch, type CSSProperties } from 'vue'
import { useEventListener } from '@vueuse/core'

const props = defineProps<{
  id: string
  label: string
  text: string
  target?: HTMLElement | null
}>()
const trigger = ref<HTMLButtonElement>()
const panel = ref<HTMLElement>()
const visible = ref(false)
const position = ref<CSSProperties>({})
const hoverDismissed = ref(false)
const nativePopover =
  typeof HTMLElement !== 'undefined' && typeof HTMLElement.prototype.showPopover === 'function'
const activeWindow = computed(() => (visible.value ? window : null))
const dismissedWindow = computed(() => (hoverDismissed.value ? window : null))
const dialog = computed(() => (visible.value ? trigger.value?.closest('dialog') : null))
const destination = computed(() => props.target ?? trigger.value?.closest('dialog') ?? 'body')
let closeTimer: ReturnType<typeof setTimeout> | undefined
let overTrigger = false
let overPanel = false
let focused = false
let hidingPopover = false

function place() {
  if (!trigger.value || !visible.value) return
  const anchor = trigger.value.getBoundingClientRect()
  const viewport = window.visualViewport
  const x = viewport?.offsetLeft ?? 0
  const y = viewport?.offsetTop ?? 0
  const width = viewport?.width ?? window.innerWidth
  const height = viewport?.height ?? window.innerHeight
  const gap = 4
  const margin = 8
  const panelWidth = Math.max(0, Math.min(320, width - margin * 2))
  const leftAligned = anchor.left + anchor.width / 2 < x + width / 2
  const preferredLeft = leftAligned ? anchor.left : anchor.right - panelWidth
  const above = anchor.top - y - margin - gap
  const below = y + height - anchor.bottom - margin - gap
  const openAbove = above > below
  position.value = {
    width: `${panelWidth}px`,
    left: `${Math.max(x + margin, Math.min(preferredLeft, x + width - panelWidth - margin))}px`,
    top: `${openAbove ? anchor.top - gap : anchor.bottom + gap}px`,
    transform: openAbove ? 'translateY(-100%)' : undefined,
    maxHeight: `${Math.max(0, openAbove ? above : below)}px`,
  }
}

function show() {
  clearTimeout(closeTimer)
  hoverDismissed.value = false
  if (visible.value) return
  dismissActive?.()
  dismissActive = dismiss
  visible.value = true
  place()
}

function dismiss() {
  clearTimeout(closeTimer)
  if (dismissActive === dismiss) dismissActive = undefined
  overPanel = false
  visible.value = false
}

function hover(area: 'trigger' | 'panel', entered: boolean) {
  if (area === 'trigger') overTrigger = entered
  else overPanel = entered
  if (!entered) leave()
  else if (!hoverDismissed.value) show()
}

function focus(active: boolean) {
  focused = active
  if (active && !hidingPopover) show()
  else leave()
}

function leave() {
  clearTimeout(closeTimer)
  closeTimer = setTimeout(() => {
    if (!overTrigger && !overPanel && !focused) dismiss()
  }, 180)
}

function consumeEscape(event: Event) {
  if (!visible.value) return
  event.preventDefault()
  event.stopImmediatePropagation()
  // Closing a top-layer element can send pointerenter to the stationary
  // button underneath it. Wait for real pointer movement outside before
  // hover can open it again. A deliberate focus or click still works.
  hoverDismissed.value = true
  dismiss()
}

function scrollText(event: KeyboardEvent) {
  const el = panel.value
  if (!visible.value || !el || el.scrollHeight <= el.clientHeight) return
  const distances: Record<string, number> = {
    ArrowUp: -32,
    ArrowDown: 32,
    PageUp: -el.clientHeight,
    PageDown: el.clientHeight,
  }
  const distance = distances[event.key]
  if (!distance) return
  event.preventDefault()
  event.stopPropagation()
  el.scrollTop += distance
}

watch(
  [visible, destination],
  ([open], _, onCleanup) => {
    const el = panel.value
    if (!open || !el?.isConnected || !nativePopover) return
    // A top-layer popover uses viewport coordinates even inside a clipped or
    // transformed dialog. Keeping it under the dialog also respects modal focus.
    el.showPopover()
    onCleanup(() => {
      if (!el.isConnected) return
      hidingPopover = true
      try {
        el.hidePopover()
      } finally {
        hidingPopover = false
      }
    })
  },
  { flush: 'post' },
)

useEventListener(
  activeWindow,
  'keydown',
  (event) => {
    if (event instanceof KeyboardEvent && event.key === 'Escape') consumeEscape(event)
  },
  true,
)
useEventListener(dialog, 'cancel', consumeEscape, true)
useEventListener(
  dismissedWindow,
  'pointermove',
  (event) => {
    const node = event.target
    if (node instanceof Node && !trigger.value?.contains(node) && !panel.value?.contains(node))
      hoverDismissed.value = false
  },
  { capture: true, passive: true },
)
useEventListener(activeWindow, 'resize', place)
useEventListener(
  activeWindow,
  'pointerdown',
  (event) => {
    const node = event.target
    if (node instanceof Node && !trigger.value?.contains(node) && !panel.value?.contains(node))
      dismiss()
  },
  true,
)
useEventListener(
  activeWindow,
  'scroll',
  (event) => {
    if (event.target !== panel.value) dismiss()
  },
  { capture: true, passive: true },
)
onBeforeUnmount(dismiss)
</script>

<template>
  <button
    ref="trigger"
    type="button"
    :aria-label="label"
    :aria-describedby="id"
    class="grid size-6 shrink-0 cursor-help place-items-center rounded-full border border-slate-400 bg-white text-xs font-semibold leading-none text-slate-700 hover:border-emerald-600 hover:text-emerald-700 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-emerald-600 dark:border-slate-500 dark:bg-slate-800 dark:text-slate-200 dark:hover:border-emerald-400 dark:hover:text-emerald-300"
    @pointerenter="hover('trigger', true)"
    @pointerleave="hover('trigger', false)"
    @focus="focus(true)"
    @blur="focus(false)"
    @pointerdown.stop
    @click.stop.prevent="show"
    @keydown="scrollText"
  >
    ?
  </button>
  <Teleport :to="destination">
    <span
      :id="id"
      ref="panel"
      role="tooltip"
      :popover="nativePopover ? 'manual' : undefined"
      :style="position"
      :class="visible ? 'visible pointer-events-auto' : 'invisible pointer-events-none'"
      class="fixed inset-auto z-20 m-0 box-border overflow-y-auto overscroll-contain rounded-lg border border-slate-700 bg-slate-900 px-3 py-2 text-start text-xs leading-5 whitespace-normal wrap-anywhere text-white shadow-lg dark:border-slate-500"
      @pointerenter="hover('panel', true)"
      @pointerleave="hover('panel', false)"
      >{{ text }}</span
    >
  </Teleport>
</template>
