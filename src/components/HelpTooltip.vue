<script setup lang="ts">
import { onBeforeUnmount, ref, type CSSProperties } from 'vue'
import { useEventListener } from '@vueuse/core'

defineProps<{ id: string; label: string; text: string; target?: HTMLElement | null }>()
const trigger = ref<HTMLButtonElement>()
const panel = ref<HTMLElement>()
const visible = ref(false)
const position = ref<CSSProperties>({})
let closeTimer: ReturnType<typeof setTimeout> | undefined

function place() {
  if (!trigger.value || !visible.value) return
  const { top, bottom, right } = trigger.value.getBoundingClientRect()
  const gap = 6
  const margin = 8
  const width = Math.min(320, window.innerWidth - margin * 2)
  const above = top - margin - gap
  const below = window.innerHeight - bottom - margin - gap
  position.value = {
    width: `${width}px`,
    left: `${Math.max(margin, Math.min(right - width, window.innerWidth - width - margin))}px`,
    maxHeight: `${Math.max(0, above, below)}px`,
    ...(above > below
      ? { bottom: `${window.innerHeight - top + gap}px` }
      : { top: `${bottom + gap}px` }),
  }
}

function show() {
  clearTimeout(closeTimer)
  visible.value = true
  place()
}

function dismiss() {
  clearTimeout(closeTimer)
  visible.value = false
}

function leave() {
  clearTimeout(closeTimer)
  closeTimer = setTimeout(() => {
    const onTrigger = trigger.value?.matches(':hover, :focus')
    if (!onTrigger && !panel.value?.matches(':hover')) dismiss()
  }, 120)
}

useEventListener(window, 'resize', place)
useEventListener(
  window,
  'scroll',
  (event) => {
    if (event.target !== panel.value) dismiss()
  },
  { capture: true, passive: true },
)
useEventListener(window, 'keydown', (event) => {
  if (event.key === 'Escape' && visible.value) dismiss()
})
onBeforeUnmount(() => clearTimeout(closeTimer))
</script>

<template>
  <button
    ref="trigger"
    type="button"
    :aria-label="label"
    :aria-describedby="id"
    class="grid size-5 shrink-0 place-items-center rounded-full border border-slate-400 text-xs font-semibold text-slate-600 hover:border-emerald-500 focus-visible:outline-2 focus-visible:outline-emerald-500 dark:text-slate-200"
    @pointerenter="show"
    @pointerleave="leave"
    @focus="show"
    @blur="leave"
    @click="show"
  >
    ?
  </button>
  <Teleport :to="target ?? 'body'">
    <span
      :id="id"
      ref="panel"
      role="tooltip"
      :style="position"
      :class="visible ? 'visible pointer-events-auto' : 'invisible pointer-events-none'"
      class="fixed z-20 overflow-y-auto overscroll-contain rounded-lg border border-slate-700 bg-slate-900 px-3 py-2 text-start text-xs leading-5 text-white shadow-lg dark:border-slate-600"
      @pointerenter="show"
      @pointerleave="leave"
      >{{ text }}</span
    >
  </Teleport>
</template>
