<script setup lang="ts">
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import type { PatchBackupSession } from '@/types'

defineProps<{
  title: string
  files: PatchBackupSession['files'] | string[]
  initiallyOpen?: boolean
}>()
const { t, locale } = useI18n()
const pageSize = 60
const limit = ref(pageSize)
const numbers = computed(() => new Intl.NumberFormat(locale.value, { maximumFractionDigits: 1 }))

function formatSize(bytes: number) {
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB']
  let unit = 0
  while (bytes >= 1024 && unit < units.length - 1) {
    bytes /= 1024
    unit++
  }
  return numbers.value.format(bytes) + ' ' + units[unit]
}
</script>

<template>
  <details :open="initiallyOpen" class="patch-files">
    <summary
      class="flex cursor-pointer list-none items-center gap-2.5 rounded-md px-3.5 py-2.5 text-sm font-semibold hover:bg-slate-50 dark:hover:bg-slate-800"
    >
      <span aria-hidden="true" class="disclosure"></span>
      {{ title }}
    </summary>
    <ul
      class="divide-y divide-slate-200/65 border-t border-slate-200/80 dark:divide-slate-700/50 dark:border-slate-700"
    >
      <li
        v-for="file in files.slice(0, limit)"
        :key="typeof file === 'string' ? file : file.path"
        class="flex items-baseline justify-between gap-3 px-3.5 py-1.5"
      >
        <span
          dir="ltr"
          class="min-w-0 wrap-anywhere font-mono text-xs leading-relaxed text-slate-700 select-text dark:text-slate-300"
          >{{ typeof file === 'string' ? file : file.path }}</span
        >
        <span
          v-if="typeof file !== 'string'"
          class="shrink-0 text-xs tabular-nums text-slate-500 dark:text-slate-400"
        >
          {{ formatSize(file.sizeBytes) }}
        </span>
      </li>
    </ul>
    <button
      v-if="limit < files.length"
      type="button"
      class="w-full rounded-b-md border-t border-slate-200 px-3 py-2 text-sm font-medium text-blue-700 hover:bg-blue-50 dark:border-slate-700 dark:text-blue-300 dark:hover:bg-blue-400/10"
      @click="limit += pageSize"
    >
      {{ t('activityLog.loadMore') }}
    </button>
  </details>
</template>

<style scoped>
summary::-webkit-details-marker {
  display: none;
}
.disclosure {
  inline-size: 0.45rem;
  block-size: 0.45rem;
  flex: none;
  border-inline-end: 1.5px solid currentColor;
  border-block-end: 1.5px solid currentColor;
  transform: rotate(-45deg);
}
:dir(rtl) > summary .disclosure {
  transform: rotate(45deg);
}
.patch-files[open] > summary .disclosure {
  transform: rotate(45deg);
}
.patch-files:dir(rtl)[open] > summary .disclosure {
  transform: rotate(-45deg);
}
summary:focus-visible,
button:focus-visible {
  outline: 2px solid var(--color-blue-500);
  outline-offset: -2px;
}
</style>
