<script setup lang="ts">
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import type { PatchBackupSession } from '@/types'

defineProps<{ title: string; files: PatchBackupSession['files'] | string[] }>()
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
  <details class="rounded-lg border border-gray-300/70 dark:border-gray-700">
    <summary class="cursor-pointer px-3 py-2 text-sm font-medium">{{ title }}</summary>
    <ul class="max-h-52 divide-y divide-gray-400/15 overflow-auto border-t border-gray-400/20">
      <li
        v-for="file in files.slice(0, limit)"
        :key="typeof file === 'string' ? file : file.path"
        class="flex items-baseline justify-between gap-2 px-3 py-1.5"
      >
        <span class="min-w-0 break-all font-mono text-xs select-text">{{
          typeof file === 'string' ? file : file.path
        }}</span>
        <span
          v-if="typeof file !== 'string'"
          class="shrink-0 text-xs text-gray-500 dark:text-gray-400"
        >
          {{ formatSize(file.sizeBytes) }}
        </span>
      </li>
    </ul>
    <button
      v-if="limit < files.length"
      type="button"
      class="w-full border-t border-gray-400/20 px-3 py-1.5 text-sm text-blue-700 hover:bg-blue-500/5 dark:text-blue-300"
      @click="limit += pageSize"
    >
      {{ t('activityLog.loadMore') }}
    </button>
  </details>
</template>
