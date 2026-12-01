<script setup lang="ts">
import { computed, nextTick, ref, useId, watch, type CSSProperties } from 'vue'
import { onClickOutside, useEventListener } from '@vueuse/core'

interface Option {
  value: string | number
  label: string
}

const props = withDefaults(
  defineProps<{
    modelValue: string | number
    options: Option[]
    disabled?: boolean
    ariaLabel?: string
    popupTarget?: HTMLElement | null
  }>(),
  {
    disabled: false,
    ariaLabel: '',
  },
)

const emit = defineEmits<{
  'update:modelValue': [value: string | number]
}>()

const open = ref(false)
const dropdownRef = ref<HTMLElement | null>(null)
const trigger = ref<HTMLButtonElement | null>(null)
const menu = ref<HTMLUListElement | null>(null)
const menuId = useId()
const active = ref(-1)
const position = ref<CSSProperties>({})
let search = ''
let lastTyped = 0

onClickOutside(dropdownRef, () => (open.value = false), { ignore: [menu] })
watch(
  () => props.disabled,
  (disabled) => {
    if (disabled) open.value = false
  },
)

const selectedLabel = computed(
  () => props.options.find((o) => o.value === props.modelValue)?.label ?? '',
)

function select(value: string | number) {
  if (props.disabled) return
  emit('update:modelValue', value)
  open.value = false
  trigger.value?.focus({ preventScroll: true })
}

function placeMenu() {
  if (!props.popupTarget || !open.value || !trigger.value) return
  const rect = trigger.value.getBoundingClientRect()
  const margin = 8
  const gap = 4
  const width = Math.min(Math.max(rect.width, 156), window.innerWidth - margin * 2)
  const below = window.innerHeight - rect.bottom - gap - margin
  const above = rect.top - gap - margin
  const height = Math.min(240, menu.value?.scrollHeight || props.options.length * 36 + 10)
  const opensUp = below < height && above > below
  position.value = {
    position: 'fixed',
    width: `${width}px`,
    left: `${Math.max(margin, Math.min(rect.left, window.innerWidth - margin - width))}px`,
    ...(opensUp
      ? { bottom: `${window.innerHeight - rect.top + gap}px` }
      : { top: `${rect.bottom + gap}px` }),
    maxHeight: `${Math.max(0, Math.min(240, opensUp ? above : below))}px`,
  }
}

useEventListener(window, 'resize', placeMenu)
useEventListener(window, 'scroll', placeMenu, { capture: true, passive: true })

function revealActive() {
  void nextTick(() =>
    menu.value
      ?.querySelector(`[data-index="${active.value}"]`)
      ?.scrollIntoView?.({ block: 'nearest' }),
  )
}

function showMenu() {
  if (props.disabled || !props.options.length) return
  active.value = Math.max(
    0,
    props.options.findIndex((option) => option.value === props.modelValue),
  )
  search = ''
  open.value = true
  placeMenu()
  void nextTick(placeMenu)
  revealActive()
}

function onKeydown(event: KeyboardEvent) {
  if (props.disabled || !props.options.length) return
  if (event.key === 'Tab') {
    open.value = false
    return
  }
  if (event.key === 'Escape' && open.value) open.value = false
  else if (['Enter', ' '].includes(event.key) && open.value) {
    const option = props.options[active.value]
    if (option) select(option.value)
  } else if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
    const wasOpen = open.value
    if (!wasOpen) showMenu()
    const last = props.options.length - 1
    if (event.key === 'Home') active.value = 0
    else if (event.key === 'End') active.value = last
    else if (wasOpen)
      active.value = Math.max(
        0,
        Math.min(last, active.value + (event.key === 'ArrowDown' ? 1 : -1)),
      )
    revealActive()
  } else if (
    event.key.length === 1 &&
    event.key !== ' ' &&
    !event.ctrlKey &&
    !event.altKey &&
    !event.metaKey
  ) {
    if (!open.value) showMenu()
    search = (Date.now() - lastTyped < 600 ? search : '') + event.key.toLocaleLowerCase()
    lastTyped = Date.now()
    const match = props.options.findIndex((option) =>
      option.label.toLocaleLowerCase().startsWith(search),
    )
    if (match >= 0) active.value = match
    revealActive()
  } else return
  event.preventDefault()
  event.stopPropagation()
}
</script>

<template>
  <div ref="dropdownRef" class="relative">
    <button
      ref="trigger"
      type="button"
      role="combobox"
      aria-haspopup="listbox"
      :aria-expanded="open"
      :aria-controls="open ? menuId : undefined"
      :aria-activedescendant="open ? `${menuId}-${active}` : undefined"
      :aria-label="ariaLabel || undefined"
      :disabled="disabled"
      class="flex w-full items-center gap-2 rounded-lg border text-start text-sm transition-colors duration-150 focus:outline-none focus-visible:ring-2 disabled:cursor-not-allowed disabled:opacity-50"
      :class="
        popupTarget
          ? 'border-slate-300 bg-slate-50 px-2.5 py-1.5 font-semibold text-slate-800 hover:border-sky-400 focus-visible:ring-sky-500/50 aria-expanded:border-sky-500 dark:border-slate-600 dark:bg-slate-900 dark:text-slate-100 dark:hover:border-sky-500'
          : 'border-gray-300 bg-white px-3 py-2 text-gray-900 hover:border-gray-400 focus-visible:ring-blue-500/20 dark:border-gray-600 dark:bg-gray-800 dark:text-gray-100 dark:hover:border-gray-500'
      "
      @click="open ? (open = false) : showMenu()"
      @keydown="onKeydown"
    >
      <slot name="marker" :value="modelValue" />
      <span class="min-w-0 flex-1 truncate">{{ selectedLabel || '—' }}</span>
      <svg
        class="h-4 w-4 shrink-0 text-gray-400 transition-transform duration-200"
        :class="{ 'rotate-180': open }"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="2"
        aria-hidden="true"
      >
        <path stroke-linecap="round" stroke-linejoin="round" d="m6 9 6 6 6-6" />
      </svg>
    </button>
    <Teleport :to="popupTarget ?? 'body'" :disabled="!popupTarget">
      <Transition
        enter-active-class="transition-all duration-150 ease-out"
        enter-from-class="opacity-0 -translate-y-1"
        enter-to-class="opacity-100 translate-y-0"
        leave-active-class="transition-all duration-100 ease-in"
        leave-from-class="opacity-100 translate-y-0"
        leave-to-class="opacity-0 -translate-y-1"
      >
        <ul
          v-if="open"
          :id="menuId"
          ref="menu"
          role="listbox"
          :aria-label="ariaLabel || undefined"
          :style="popupTarget ? position : undefined"
          class="pointer-events-auto max-h-60 overflow-auto overscroll-contain border"
          :class="
            popupTarget
              ? 'z-[150] rounded-xl border-slate-300 bg-white p-1 shadow-[0_8px_24px_rgb(15_23_42/0.18)] dark:border-slate-600 dark:bg-slate-800 dark:shadow-[0_8px_24px_rgb(2_6_23/0.5)]'
              : 'absolute z-10 mt-1 w-full rounded-lg border-gray-200 bg-white py-1 shadow-lg dark:border-gray-600 dark:bg-gray-800 dark:shadow-xl'
          "
        >
          <li v-for="(opt, index) in options" :key="opt.value" role="presentation">
            <button
              :id="`${menuId}-${index}`"
              type="button"
              tabindex="-1"
              role="option"
              :aria-selected="opt.value === modelValue"
              :data-index="index"
              class="flex w-full cursor-pointer items-center gap-2 px-3 py-1.5 text-start text-sm transition-colors"
              :class="[
                opt.value === modelValue
                  ? 'font-semibold text-sky-700 dark:text-sky-300'
                  : 'text-slate-700 dark:text-slate-200',
                active === index && 'bg-sky-50 dark:bg-sky-400/10',
                popupTarget && 'min-h-8 rounded-lg',
              ]"
              @pointermove="active = index"
              @mousedown.prevent
              @click.prevent="select(opt.value)"
            >
              <slot name="marker" :value="opt.value" />
              <span class="min-w-0 flex-1 break-words">{{ opt.label }}</span>
              <svg
                v-if="opt.value === modelValue"
                class="h-4 w-4 shrink-0 text-sky-600 dark:text-sky-300"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                stroke-width="2"
                aria-hidden="true"
              >
                <path stroke-linecap="round" stroke-linejoin="round" d="m5 13 4 4L19 7" />
              </svg>
            </button>
          </li>
        </ul>
      </Transition>
    </Teleport>
  </div>
</template>
