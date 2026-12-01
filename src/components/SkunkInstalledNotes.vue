<script setup lang="ts">
import { ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { invoke } from '@tauri-apps/api/core'
import { useXplaneViewRoot } from '@/composables/useXplaneViewRoot'
import type { AddonUpdatableItemType, AddonUpdatePlan } from '@/types'

const props = defineProps<{
  itemType: AddonUpdatableItemType
  folderName: string
  revision: string
}>()
const { t } = useI18n()
const { xplanePath, isCurrentRoot } = useXplaneViewRoot()
type InstalledNotes = NonNullable<AddonUpdatePlan['notes']>
const notes = ref<InstalledNotes>()
const error = ref('')

watch(
  () => [props.itemType, props.folderName, props.revision] as const,
  async ([itemType, folderName], previous, onCleanup) => {
    let current = true
    onCleanup(() => {
      current = false
    })
    if (!isCurrentRoot()) return
    if (previous?.[0] !== itemType || previous?.[1] !== folderName) notes.value = undefined
    error.value = ''
    try {
      const result = await invoke<InstalledNotes>('get_skunk_installed_notes', {
        xplanePath,
        itemType,
        folderName,
      })
      if (current && isCurrentRoot()) notes.value = result
    } catch (e) {
      if (current && isCurrentRoot()) {
        notes.value = undefined
        error.value = String(e)
      }
    }
  },
  { immediate: true },
)
</script>

<template>
  <p v-if="error" role="alert" class="basis-full break-words text-xs text-red-600">{{ error }}</p>
  <div v-else-if="notes?.changelog || notes?.readme" class="basis-full space-y-2 text-xs">
    <template v-for="key in ['changelog', 'readme'] as const" :key="key">
      <details v-if="notes[key]">
        <summary class="cursor-pointer font-semibold">
          {{ t(key === 'readme' ? 'management.skunkReadme' : 'management.skunkChangelog') }}
          ({{ t('home.installed') }})
        </summary>
        <pre
          class="mt-1 max-h-52 select-text overflow-auto whitespace-pre-wrap break-words font-mono"
          >{{ notes[key] }}</pre
        >
      </details>
    </template>
  </div>
</template>
