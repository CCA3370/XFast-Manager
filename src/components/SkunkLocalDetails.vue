<script setup lang="ts">
import { ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { invoke } from '@tauri-apps/api/core'
import { useXplaneViewRoot } from '@/composables/useXplaneViewRoot'
import type { AddonUpdatableItemType } from '@/types'

const props = defineProps<{
  itemType: AddonUpdatableItemType
  folderName: string
  showInstalledNotes?: boolean
  revision?: string
}>()
const { t } = useI18n()
const { xplanePath, isCurrentRoot } = useXplaneViewRoot()
const data = ref<{
  report: string | null
  reportPath: string | null
  notes: { readme: string | null; changelog: string | null }
}>()
const error = ref('')
const opened = ref(false)
let request = 0
async function read() {
  const id = ++request
  if (!opened.value || !isCurrentRoot()) return
  try {
    const result = await invoke<NonNullable<typeof data.value>>('get_skunk_local_details', {
      xplanePath,
      itemType: props.itemType,
      folderName: props.folderName,
    })
    if (isCurrentRoot() && request === id) {
      data.value = result
      error.value = ''
    }
  } catch (e) {
    if (isCurrentRoot() && request === id) {
      error.value = String(e)
      data.value = undefined
    }
  }
}
watch(() => [opened.value, props.folderName, props.itemType, props.revision], read)
</script>

<template>
  <details class="basis-full text-xs" @toggle="opened = ($event.target as HTMLDetailsElement).open">
    <summary class="cursor-pointer font-semibold">
      {{ t('skunk.report')
      }}<template v-if="showInstalledNotes"> · {{ t('management.skunkReadme') }}</template>
    </summary>
    <p v-if="error" role="alert" class="mt-1 text-red-600">{{ error }}</p>
    <template v-else-if="data">
      <p v-if="data.reportPath" class="mt-2 select-text break-all text-gray-500">
        {{ data.reportPath }}
      </p>
      <pre
        v-if="data.report"
        class="mt-1 max-h-52 select-text overflow-auto whitespace-pre-wrap break-words font-mono"
        >{{ data.report }}</pre
      >
      <p v-else class="mt-1 text-gray-500">{{ t('skunk.unchecked') }}</p>
      <template v-if="showInstalledNotes">
        <div v-for="key in ['changelog', 'readme'] as const" :key="key">
          <template v-if="data.notes[key]">
            <p class="mt-2 font-medium">
              {{ t(key === 'readme' ? 'management.skunkReadme' : 'management.skunkChangelog') }} ({{
                t('home.installed')
              }})
            </p>
            <pre
              class="max-h-52 select-text overflow-auto whitespace-pre-wrap break-words font-mono"
              >{{ data.notes[key] }}</pre
            >
          </template>
        </div>
      </template>
    </template>
  </details>
</template>
