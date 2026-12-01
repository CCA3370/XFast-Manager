<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import {
  forgetAircraftPatch,
  listPatchBackups,
  revertPatch,
  setPatchPreservation,
} from '@/services/patch-api'
import { getErrorMessage, type PatchBackupSession, type PatchRestoreResult } from '@/types'
import ToggleSwitch from './ToggleSwitch.vue'
import PatchFileList from './PatchFileList.vue'

const props = defineProps<{
  xplanePath: string
  aircraftFolder: string
  aircraftName: string
  masterEnabled: boolean
}>()
type Action = 'restore' | 'forget'
const emit = defineEmits<{ close: []; changed: [action: Action | 'protection' | 'cleanup'] }>()
const { t, locale } = useI18n()
const dialog = ref<HTMLDialogElement>()
const cancelButton = ref<HTMLButtonElement>()
const feedback = ref<HTMLElement>()
const sessions = ref<PatchBackupSession[]>([])
const selectedId = ref('')
const selected = computed(() => sessions.value.find((patch) => patch.id === selectedId.value))
const hasUnreadableRecord = computed(() =>
  sessions.value.some((patch) => !!patch.error && !patch.cleanupOnly),
)
const groups = computed(() =>
  [
    {
      label: t('patch.installedPatches'),
      records: sessions.value.filter((patch) => !patch.cleanupOnly),
    },
    {
      label: t('patch.recoveryFiles'),
      records: sessions.value.filter((patch) => patch.cleanupOnly),
    },
  ].filter((group) => group.records.length),
)
const removeAdded = ref(false)
const confirming = ref<Action>()
const loading = ref(true)
const saving = ref(false)
const busy = computed(() => loading.value || saving.value)
const error = ref('')
const outcome = ref<{ name: string; cleanupOnly: boolean; result?: PatchRestoreResult }>()
const canRestore = computed(() => {
  const patch = selected.value
  return (
    patch &&
    !patch.cleanupOnly &&
    !patch.error &&
    !patch.blockedBy &&
    ((patch.hasBackup && patch.files.length > 0) ||
      (removeAdded.value && !!patch.addedFiles?.length))
  )
})
const dateFormat = computed(
  () => new Intl.DateTimeFormat(locale.value, { dateStyle: 'medium', timeStyle: 'medium' }),
)
const confirmationText = computed(() => {
  const patch = selected.value
  if (!patch || !confirming.value) return ''
  if (confirming.value === 'forget') {
    return t(patch.cleanupOnly ? 'patch.cleanupConfirm' : 'patch.forgetConfirm', {
      name: patch.name,
    })
  }
  const question = t(removeAdded.value ? 'patch.restoreRemoveConfirm' : 'patch.restoreConfirm', {
    aircraft: props.aircraftName,
    backup: patch.name,
  })
  return question + ' ' + t('patch.afterRestore')
})
const outcomeMessage = computed(() => {
  if (!outcome.value) return ''
  const { name, cleanupOnly, result } = outcome.value
  if (cleanupOnly) return t('patch.recoveryCleared', { name })
  const messages = []
  if (result?.restoredCount) messages.push(t('patch.restoreSuccess', result.restoredCount))
  if (result?.removedCount) messages.push(t('patch.removedAddedFiles', result.removedCount))
  if (result?.skippedCount) messages.push(t('patch.skippedFiles', result.skippedCount))
  if (result?.backupCleanupError) {
    messages.push(t('patch.backupCleanupFailed', { reason: result.backupCleanupError }))
  } else {
    messages.push(t('patch.recordRemoved', { name }))
  }
  return messages.join(' · ')
})
let disposed = false

function dateLabel(timestamp: number | null) {
  if (timestamp === null || !Number.isFinite(new Date(timestamp).getTime()))
    return t('common.unknown')
  return dateFormat.value.format(timestamp)
}

function select(patch?: PatchBackupSession) {
  selectedId.value = patch?.id ?? ''
  removeAdded.value =
    !!patch?.addedFiles?.length && (patch.interrupted || !patch.hasBackup || !patch.files.length)
  confirming.value = undefined
  error.value = ''
}

async function reload() {
  loading.value = true
  error.value = ''
  try {
    const records = await listPatchBackups(props.xplanePath, props.aircraftFolder)
    if (disposed) return
    sessions.value = records
    select(
      records.find((patch) => patch.id === selectedId.value) ??
        records.find((patch) => !patch.error && !patch.cleanupOnly) ??
        records.find((patch) => !patch.cleanupOnly) ??
        records[0],
    )
  } catch (cause) {
    if (!disposed) {
      sessions.value = []
      selectedId.value = ''
      error.value = getErrorMessage(cause)
    }
  } finally {
    if (!disposed) loading.value = false
  }
}

onMounted(() => {
  dialog.value?.showModal()
  void reload()
})
onBeforeUnmount(() => {
  disposed = true
  dialog.value?.close()
})

function close() {
  if (!saving.value) emit('close')
}

function cancel() {
  if (saving.value) return
  if (confirming.value) confirming.value = undefined
  else close()
}

async function setPreserve(enabled: boolean) {
  const patch = selected.value
  if (
    !patch ||
    patch.error ||
    patch.interrupted ||
    patch.cleanupOnly ||
    busy.value ||
    confirming.value
  )
    return
  saving.value = true
  error.value = ''
  try {
    await setPatchPreservation(props.xplanePath, props.aircraftFolder, patch.id, enabled)
    if (disposed) return
    patch.preserveEnabled = enabled
    emit('changed', 'protection')
  } catch (cause) {
    if (!disposed) error.value = getErrorMessage(cause)
  } finally {
    if (!disposed) saving.value = false
  }
}

async function ask(action: Action) {
  if (!selected.value || busy.value || (action === 'restore' && !canRestore.value)) return
  confirming.value = action
  error.value = ''
  outcome.value = undefined
  await nextTick()
  cancelButton.value?.focus()
}

async function confirm() {
  const action = confirming.value
  const patch = selected.value
  if (!patch || !action || busy.value || (action === 'restore' && !canRestore.value)) return
  saving.value = true
  error.value = ''
  try {
    let result: PatchRestoreResult | undefined
    if (action === 'restore') {
      result = await revertPatch(
        props.xplanePath,
        props.aircraftFolder,
        patch.id,
        removeAdded.value,
      )
    } else {
      await forgetAircraftPatch(props.xplanePath, props.aircraftFolder, patch.id)
    }
    if (disposed) return
    outcome.value = { name: patch.name, cleanupOnly: patch.cleanupOnly, result }
    emit('changed', patch.cleanupOnly ? 'cleanup' : action)
    await reload()
    await nextTick()
    feedback.value?.focus()
  } catch (cause) {
    if (!disposed) error.value = getErrorMessage(cause)
  } finally {
    if (!disposed) {
      confirming.value = undefined
      saving.value = false
    }
  }
}
</script>

<template>
  <Teleport to="body">
    <dialog
      ref="dialog"
      aria-labelledby="patch-manager-title"
      aria-describedby="patch-manager-aircraft"
      class="patch-manager m-auto w-[min(48rem,calc(100vw-2rem))] max-w-none overflow-hidden rounded-xl border border-gray-200 bg-white p-0 text-gray-900 shadow-xl dark:border-gray-700 dark:bg-gray-900 dark:text-gray-100"
      @cancel.prevent="cancel"
    >
      <div class="flex max-h-[88vh] flex-col">
        <header
          class="flex shrink-0 items-start justify-between gap-4 border-b border-gray-400/20 px-5 py-4"
        >
          <div class="min-w-0">
            <h2 id="patch-manager-title" class="text-lg font-semibold">
              {{ t('patch.managePatches') }}
            </h2>
            <p
              id="patch-manager-aircraft"
              class="mt-1 break-all text-sm text-gray-600 dark:text-gray-300"
            >
              {{ aircraftName
              }}<span
                v-if="aircraftFolder !== aircraftName"
                class="text-gray-500 dark:text-gray-400"
              >
                · {{ aircraftFolder }}</span
              >
            </p>
          </div>
          <button type="button" class="secondary" :disabled="saving" @click="close">
            {{ t('common.close') }}
          </button>
        </header>

        <div class="min-h-0 overflow-auto">
          <p
            v-if="outcomeMessage"
            ref="feedback"
            tabindex="-1"
            role="status"
            class="mx-5 mt-4 break-words rounded-lg bg-blue-500/10 px-3 py-2 text-sm"
          >
            {{ outcomeMessage }}
          </p>
          <p
            v-if="loading"
            class="p-8 text-center text-sm text-gray-500 dark:text-gray-400"
            role="status"
          >
            {{ t('common.loading') }}
          </p>
          <div v-else-if="selected" class="grid sm:grid-cols-[minmax(11rem,0.8fr)_minmax(0,1.7fr)]">
            <nav
              :aria-label="t('patch.managePatches')"
              class="border-b border-gray-400/20 bg-gray-50/70 p-3 sm:border-r sm:border-b-0 dark:bg-gray-800/40"
            >
              <div class="max-h-40 space-y-4 overflow-auto sm:max-h-[58vh]">
                <section v-for="group in groups" :key="group.label">
                  <h3 class="px-2 pb-2 text-xs font-semibold text-gray-600 dark:text-gray-400">
                    {{ group.label }}
                  </h3>
                  <ul class="space-y-1">
                    <li v-for="patch in group.records" :key="patch.id">
                      <button
                        type="button"
                        :aria-pressed="selectedId === patch.id"
                        :disabled="busy"
                        class="w-full rounded-md px-2.5 py-2 text-left hover:bg-gray-400/10 aria-pressed:bg-blue-500/10 aria-pressed:text-blue-800 dark:aria-pressed:text-blue-200"
                        @click="select(patch)"
                      >
                        <span class="block break-all text-sm font-medium">{{ patch.name }}</span>
                        <span class="mt-0.5 block text-xs text-gray-500 dark:text-gray-400">{{
                          dateLabel(patch.timestamp)
                        }}</span>
                      </button>
                    </li>
                  </ul>
                </section>
              </div>
            </nav>
            <section
              :key="selected.id"
              class="min-w-0 space-y-3 px-5 py-4"
              aria-labelledby="selected-patch-title"
            >
              <h3 id="selected-patch-title" class="break-all font-semibold">{{ selected.name }}</h3>
              <div v-if="selected.cleanupOnly" class="space-y-2 text-sm">
                <p>{{ t('patch.recoveryHint') }}</p>
                <details
                  v-if="selected.error"
                  class="rounded-md border border-gray-400/20 px-3 py-2"
                >
                  <summary class="cursor-pointer">{{ t('activityLog.showDetails') }}</summary>
                  <p class="mt-2 break-words select-text">{{ selected.error }}</p>
                </details>
              </div>
              <div v-else-if="selected.error" class="notice" role="status">
                <strong>{{ t('patch.recordUnavailable') }}</strong>
                <p class="mt-1 break-words select-text">{{ selected.error }}</p>
              </div>
              <template v-else>
                <p v-if="selected.interrupted" class="notice">{{ t('patch.interrupted') }}</p>
                <div
                  class="flex items-start gap-3 rounded-lg bg-gray-50 px-3 py-3 dark:bg-gray-800"
                >
                  <div class="min-w-0 flex-1">
                    <label for="patch-preserve" class="cursor-pointer text-sm font-medium">{{
                      t('patch.protectPatch')
                    }}</label>
                    <p
                      id="patch-preserve-hint"
                      class="mt-1 text-xs leading-relaxed text-gray-600 dark:text-gray-400"
                    >
                      {{
                        masterEnabled
                          ? t('patch.preserveHint')
                          : t('patch.protectionOff', {
                              option: t('skunk.preserveInstalledPatches'),
                            })
                      }}
                    </p>
                  </div>
                  <ToggleSwitch
                    id="patch-preserve"
                    :model-value="selected.preserveEnabled"
                    :aria-label="t('patch.protectPatch')"
                    aria-describedby="patch-preserve-hint"
                    :disabled="busy || !!confirming || selected.interrupted"
                    @update:model-value="setPreserve"
                  />
                </div>
                <PatchFileList
                  v-if="selected.files.length"
                  :title="t('patch.overwrittenFiles', { count: selected.files.length })"
                  :files="selected.files"
                />
                <PatchFileList
                  v-if="selected.addedFiles?.length"
                  :title="t('patch.addedFiles', selected.addedFiles.length)"
                  :files="selected.addedFiles"
                />
                <p
                  v-if="selected.addedFiles === null"
                  class="text-xs text-gray-500 dark:text-gray-400"
                >
                  {{ t('patch.addedFilesNotRecorded') }}
                </p>
                <p v-if="!selected.hasBackup && selected.files.length" class="notice">
                  {{ t('patch.noOriginals') }}
                </p>
                <p v-if="selected.blockedBy" class="notice">
                  {{
                    t(hasUnreadableRecord ? 'patch.unreadableBlocker' : 'patch.overlap', {
                      name: selected.blockedBy,
                    })
                  }}
                </p>
                <p v-else-if="selected.legacy && selected.files.length" class="notice">
                  {{ t('patch.legacyRestore') }}
                </p>
              </template>
            </section>
          </div>
          <p v-else-if="!error" class="p-8 text-center text-sm text-gray-500 dark:text-gray-400">
            {{ t('patch.noPatches') }}
          </p>
          <div
            v-if="error"
            class="mx-5 my-3 flex items-center justify-between gap-2 rounded-lg bg-red-500/10 px-3 py-2"
          >
            <p role="alert" class="min-w-0 break-words text-sm text-red-700 dark:text-red-300">
              {{ error }}
            </p>
            <button type="button" class="secondary" :disabled="busy" @click="reload">
              {{ t('patch.refreshRecords') }}
            </button>
          </div>
        </div>

        <footer
          v-if="selected && !loading"
          class="max-h-[48vh] shrink-0 space-y-3 overflow-y-auto border-t border-gray-400/20 px-5 py-4"
        >
          <label
            v-if="
              !selected.cleanupOnly &&
              !selected.error &&
              !selected.blockedBy &&
              selected.addedFiles?.length
            "
            class="flex items-start gap-2 text-sm"
          >
            <input
              v-model="removeAdded"
              :disabled="!!confirming || busy || selected.interrupted"
              type="checkbox"
              class="mt-0.5 h-4 w-4 shrink-0 accent-blue-600"
            />
            {{ t('patch.removeAddedFiles') }}
          </label>
          <template v-if="confirming">
            <p role="status" class="break-words text-sm text-amber-800 dark:text-amber-300">
              {{ confirmationText }}
            </p>
            <div class="flex justify-end gap-2">
              <button
                ref="cancelButton"
                type="button"
                class="secondary"
                :disabled="busy"
                @click="confirming = undefined"
              >
                {{ t('common.cancel') }}
              </button>
              <button
                type="button"
                class="primary bg-amber-700 hover:bg-amber-800"
                :disabled="busy"
                @click="confirm"
              >
                {{ t('common.confirm') }}
              </button>
            </div>
          </template>
          <div v-else class="flex flex-wrap items-center justify-between gap-2">
            <button type="button" class="secondary" :disabled="busy" @click="ask('forget')">
              {{ t(selected.cleanupOnly ? 'patch.cleanupButton' : 'patch.forgetPatch') }}
            </button>
            <button
              v-if="!selected.error && !selected.cleanupOnly"
              type="button"
              class="primary bg-blue-600 hover:bg-blue-700"
              :disabled="busy || !canRestore"
              @click="ask('restore')"
            >
              {{ t('patch.restorePatch') }}
            </button>
          </div>
        </footer>
      </div>
    </dialog>
  </Teleport>
</template>

<style scoped>
@reference "../style.css";

.patch-manager::backdrop {
  background: rgb(0 0 0 / 45%);
  backdrop-filter: blur(3px);
}
.secondary {
  @apply shrink-0 rounded-md border border-gray-400/30 px-3 py-1.5 text-sm hover:bg-gray-400/10 disabled:opacity-50;
}
.primary {
  @apply rounded-md px-3 py-1.5 text-sm font-medium text-white disabled:cursor-not-allowed disabled:opacity-50;
}
.notice {
  @apply rounded-lg bg-amber-500/10 px-3 py-2 text-sm text-amber-900 dark:text-amber-200;
}
</style>
