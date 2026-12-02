<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, useId } from 'vue'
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
import HelpTooltip from './HelpTooltip.vue'

const props = defineProps<{
  xplanePath: string
  aircraftFolder: string
  aircraftName: string
  aircraftProtectionEnabled: boolean
}>()
type Action = 'restore' | 'forget'
const emit = defineEmits<{ close: []; changed: [action: Action | 'protection' | 'cleanup'] }>()
const { t, locale } = useI18n()
const dialog = ref<HTMLDialogElement>()
const cancelButton = ref<HTMLButtonElement>()
const forgetButton = ref<HTMLButtonElement>()
const restoreButton = ref<HTMLButtonElement>()
const feedback = ref<HTMLElement>()
const errorFeedback = ref<HTMLElement>()
const sessions = ref<PatchBackupSession[]>([])
const selectedId = ref('')
const selected = computed(() => sessions.value.find((patch) => patch.id === selectedId.value))
const removeHelpId = useId()
const removeAddedHelpId = useId()
const removeLabel = computed(() =>
  t(selected.value?.cleanupOnly ? 'patch.cleanupButton' : 'patch.forgetPatch'),
)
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
const hasRemovalChoice = computed(() => {
  const patch = selected.value
  return (
    patch && !patch.cleanupOnly && !patch.error && !patch.blockedBy && !!patch.addedFiles?.length
  )
})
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

function chooseRecord(patch: PatchBackupSession) {
  if (selectedId.value === patch.id) return
  outcome.value = undefined
  select(patch)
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

async function cancel() {
  if (saving.value) return
  const action = confirming.value
  if (!action) return close()
  confirming.value = undefined
  await nextTick()
  const origin = action === 'forget' ? forgetButton.value : restoreButton.value
  origin?.focus({ preventScroll: true })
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
  cancelButton.value?.focus({ preventScroll: true })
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
    if (!disposed) {
      error.value = getErrorMessage(cause)
      await nextTick()
      errorFeedback.value?.focus()
    }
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
      class="patch-manager m-auto rounded-2xl border border-slate-200 bg-white p-0 text-slate-900 shadow-2xl dark:border-slate-700 dark:bg-slate-900 dark:text-slate-100"
      @keydown.esc.stop.prevent="!$event.repeat && cancel()"
      @cancel.prevent="cancel"
    >
      <div class="patch-frame">
        <header class="manager-header">
          <span class="header-mark" aria-hidden="true">
            <svg
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="1.65"
              stroke-linejoin="round"
              stroke-linecap="round"
            >
              <path d="m3 7 9-4 9 4-9 4-9-4Zm0 5 9 4 9-4M3 17l9 4 9-4" />
            </svg>
          </span>
          <div class="min-w-0 flex-1">
            <h2 id="patch-manager-title" class="text-lg font-semibold leading-tight">
              {{ t('patch.managePatches') }}
            </h2>
            <p
              id="patch-manager-aircraft"
              :title="aircraftFolder"
              class="mt-1 truncate text-sm text-slate-600 dark:text-slate-400"
            >
              {{ aircraftName
              }}<span v-if="aircraftFolder !== aircraftName"> · {{ aircraftFolder }}</span>
            </p>
          </div>
          <button
            type="button"
            class="close-button"
            :title="t('common.close')"
            :disabled="saving"
            @click="close"
          >
            <span class="close-mark" aria-hidden="true"></span>
            <span class="sr-only">{{ t('common.close') }}</span>
          </button>
        </header>

        <div class="patch-workspace" :class="{ 'with-records': selected && !loading }">
          <nav
            v-if="selected && !loading"
            :aria-label="t('patch.managePatches')"
            class="patch-library"
          >
            <section v-for="group in groups" :key="group.label" class="patch-group">
              <h3 class="group-title">
                <span>{{ group.label }}</span>
                <span class="tabular-nums">{{ group.records.length.toLocaleString(locale) }}</span>
              </h3>
              <ul class="record-list">
                <li v-for="patch in group.records" :key="patch.id">
                  <button
                    type="button"
                    class="record-choice"
                    :aria-pressed="selectedId === patch.id"
                    :title="patch.name"
                    :disabled="busy"
                    @click="chooseRecord(patch)"
                  >
                    <span class="line-clamp-2 wrap-anywhere text-sm font-semibold">{{
                      patch.name
                    }}</span>
                    <span class="record-date">{{ dateLabel(patch.timestamp) }}</span>
                  </button>
                </li>
              </ul>
            </section>
          </nav>

          <div :key="selected?.id" class="detail-column">
            <div class="patch-content">
              <p
                v-if="outcomeMessage"
                ref="feedback"
                tabindex="-1"
                role="status"
                class="result-note"
              >
                {{ outcomeMessage }}
              </p>
              <div v-if="error" class="error-note">
                <p
                  ref="errorFeedback"
                  role="alert"
                  tabindex="-1"
                  class="min-w-0 flex-1 wrap-anywhere select-text"
                >
                  {{ error }}
                </p>
                <button
                  type="button"
                  class="action action-neutral"
                  :disabled="busy"
                  @click="reload"
                >
                  {{ t('patch.refreshRecords') }}
                </button>
              </div>
              <p v-if="loading" class="empty-state" role="status">{{ t('common.loading') }}</p>
              <section
                v-else-if="selected"
                aria-labelledby="selected-patch-title"
                class="patch-details"
              >
                <h3
                  id="selected-patch-title"
                  class="wrap-anywhere text-lg font-semibold leading-snug"
                >
                  {{ selected.name }}
                </h3>
                <div v-if="selected.cleanupOnly" class="space-y-3 text-sm leading-relaxed">
                  <p>{{ t('patch.recoveryHint') }}</p>
                  <details v-if="selected.error" class="recovery-details">
                    <summary class="cursor-pointer font-medium">
                      {{ t('activityLog.showDetails') }}
                    </summary>
                    <p class="mt-2 wrap-anywhere select-text">{{ selected.error }}</p>
                  </details>
                </div>
                <div v-else-if="selected.error" class="notice" role="status">
                  <strong>{{ t('patch.recordUnavailable') }}</strong>
                  <p class="mt-1 wrap-anywhere select-text">{{ selected.error }}</p>
                </div>
                <template v-else>
                  <p v-if="selected.interrupted" class="notice">{{ t('patch.interrupted') }}</p>
                  <div class="protection-setting">
                    <div class="flex items-center justify-between gap-3">
                      <label for="patch-preserve" class="cursor-pointer text-sm font-semibold">
                        {{ t('patch.protectPatch') }}
                      </label>
                      <ToggleSwitch
                        id="patch-preserve"
                        :model-value="selected.preserveEnabled"
                        :aria-label="t('patch.protectPatch')"
                        aria-describedby="patch-preserve-hint"
                        :disabled="busy || !!confirming || selected.interrupted"
                        @update:model-value="setPreserve"
                      />
                    </div>
                    <p
                      id="patch-preserve-hint"
                      class="mt-1.5 text-xs leading-relaxed text-slate-600 dark:text-slate-400"
                    >
                      {{
                        aircraftProtectionEnabled
                          ? t('patch.preserveHint')
                          : t('patch.protectionOff', {
                              option: t('skunk.preserveInstalledPatches'),
                            })
                      }}
                    </p>
                  </div>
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
                  <p v-if="!selected.hasBackup && selected.files.length" class="notice">
                    {{ t('patch.noOriginals') }}
                  </p>
                  <div
                    v-if="selected.files.length || selected.addedFiles?.length"
                    class="file-groups"
                  >
                    <PatchFileList
                      v-if="selected.files.length"
                      :title="t('patch.overwrittenFiles', { count: selected.files.length })"
                      :files="selected.files"
                      :initially-open="selected.files.length <= 5"
                    />
                    <PatchFileList
                      v-if="selected.addedFiles?.length"
                      :title="t('patch.addedFiles', selected.addedFiles.length)"
                      :files="selected.addedFiles"
                      :initially-open="!selected.files.length && selected.addedFiles.length <= 5"
                    />
                  </div>
                  <p
                    v-if="selected.addedFiles === null"
                    class="text-xs text-slate-600 dark:text-slate-400"
                  >
                    {{ t('patch.addedFilesNotRecorded') }}
                  </p>
                </template>
              </section>
              <p v-else-if="!error" class="empty-state" role="status">{{ t('patch.noPatches') }}</p>
            </div>
            <div v-if="hasRemovalChoice && !loading && !confirming" class="restore-choice">
              <div class="restore-option">
                <label class="restore-option-label">
                  <input
                    v-model="removeAdded"
                    type="checkbox"
                    class="restore-checkbox"
                    :disabled="busy || selected?.interrupted"
                    :aria-describedby="removeAddedHelpId"
                  />
                  <span class="min-w-0 wrap-anywhere">{{ t('patch.removeAddedFiles') }}</span>
                </label>
                <HelpTooltip
                  :id="removeAddedHelpId"
                  :label="t('patch.actionHelpLabel', { action: t('patch.removeAddedFiles') })"
                  :text="t('patch.removeAddedFilesHelp')"
                />
              </div>
            </div>
          </div>
        </div>

        <p
          v-if="confirming && selected && !loading"
          id="patch-confirm-description"
          role="status"
          class="confirm-note"
          :class="{ 'confirm-removal': confirming === 'forget' }"
        >
          {{ confirmationText }}
        </p>
        <footer v-if="selected && !loading" class="patch-actions">
          <template v-if="confirming">
            <button
              ref="cancelButton"
              type="button"
              class="action action-neutral ms-auto"
              :disabled="busy"
              @click="cancel"
            >
              {{ t('common.cancel') }}
            </button>
            <button
              type="button"
              class="action"
              :class="confirming === 'forget' ? 'action-destructive' : 'action-primary'"
              :disabled="busy"
              aria-describedby="patch-confirm-description"
              @click="confirm"
            >
              {{ t('common.confirm') }}
            </button>
          </template>
          <template v-else>
            <div class="remove-tools">
              <button
                ref="forgetButton"
                type="button"
                class="action action-remove"
                :disabled="busy"
                :aria-describedby="removeHelpId"
                @click="ask('forget')"
              >
                <svg
                  aria-hidden="true"
                  class="size-4 shrink-0"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="1.65"
                  stroke-linecap="round"
                  stroke-linejoin="round"
                >
                  <path
                    d="M19 7l-.867 12.142A2 2 0 0116.138 21H7.862a2 2 0 01-1.995-1.858L5 7m5 4v6m4-6v6m1-10V4a1 1 0 00-1-1h-4a1 1 0 00-1 1v3M4 7h16"
                  />
                </svg>
                {{ removeLabel }}
              </button>
              <HelpTooltip
                :id="removeHelpId"
                :key="selected.id"
                :label="t('patch.actionHelpLabel', { action: removeLabel })"
                :text="t(selected.cleanupOnly ? 'patch.cleanupHelp' : 'patch.forgetHelp')"
              />
            </div>
            <button
              v-if="!selected.error && !selected.cleanupOnly"
              ref="restoreButton"
              type="button"
              class="action action-primary"
              :disabled="busy || !canRestore"
              @click="ask('restore')"
            >
              {{ t('patch.restorePatch') }}
            </button>
          </template>
        </footer>
      </div>
    </dialog>
  </Teleport>
</template>

<style scoped>
@reference "../style.css";

.patch-manager {
  inline-size: min(52rem, calc(100vw - 2rem));
  block-size: min(37rem, calc(100dvh - 2rem));
  max-inline-size: none;
  max-block-size: none;
  overflow: visible;
}
.patch-manager::backdrop {
  background: rgb(8 16 32 / 48%);
  backdrop-filter: blur(4px);
}
.patch-frame {
  display: flex;
  flex-direction: column;
  block-size: 100%;
  overflow: hidden;
  border-radius: inherit;
}
.manager-header {
  @apply flex shrink-0 items-center gap-3 border-b border-slate-200 px-5 py-3.5 dark:border-slate-700;
}
.header-mark {
  @apply grid size-9 shrink-0 place-items-center rounded-lg bg-blue-50 text-blue-700 ring-1 ring-inset ring-blue-200/80 dark:bg-blue-500/10 dark:text-blue-300 dark:ring-blue-400/25;
}
.header-mark svg {
  @apply size-5;
}
.close-button {
  @apply grid size-8 shrink-0 place-items-center rounded-md text-slate-500 hover:bg-slate-100 hover:text-slate-900 dark:text-slate-400 dark:hover:bg-slate-800 dark:hover:text-white;
}
.close-mark {
  position: relative;
  width: 1rem;
  height: 1rem;
}
.close-mark::before,
.close-mark::after {
  content: '';
  position: absolute;
  inset: 45% 0 auto;
  height: 1.5px;
  border-radius: 1px;
  background: currentColor;
  transform: rotate(45deg);
}
.close-mark::after {
  transform: rotate(-45deg);
}
.patch-workspace {
  display: grid;
  grid-template-rows: minmax(0, 1fr);
  flex: 1 1 0;
  min-block-size: 0;
}
.with-records {
  grid-template-columns: clamp(11rem, 29%, 15rem) minmax(0, 1fr);
}
.patch-library,
.patch-content {
  min-inline-size: 0;
  min-block-size: 0;
  overflow: auto;
  overscroll-behavior: contain;
}
.patch-library {
  @apply border-e border-slate-200 bg-slate-50 px-2.5 py-4 dark:border-slate-700 dark:bg-slate-950/35;
}
.patch-group + .patch-group {
  margin-block-start: 1.25rem;
}
.group-title {
  @apply mb-2 flex items-baseline justify-between gap-2 px-2.5 text-xs font-semibold text-slate-600 dark:text-slate-400;
}
.record-list {
  @apply space-y-1;
}
.record-choice {
  @apply relative w-full rounded-lg border border-transparent px-2.5 py-2 text-start text-slate-700 hover:bg-slate-200/60 dark:text-slate-200 dark:hover:bg-slate-800;
}
.record-choice[aria-pressed='true'] {
  @apply border-blue-200 bg-blue-50 text-blue-900 dark:border-blue-400/30 dark:bg-blue-400/10 dark:text-blue-100;
}
.record-date {
  @apply mt-1 block truncate text-xs tabular-nums text-slate-500 dark:text-slate-400;
}
.detail-column {
  @apply flex min-h-0 min-w-0 flex-col;
}
.patch-content {
  @apply flex flex-1 flex-col gap-3 px-5 py-4;
  scrollbar-gutter: stable;
}
.patch-details {
  @apply grid shrink-0 gap-3;
}
.protection-setting {
  @apply rounded-lg border border-slate-200 bg-slate-50 px-3.5 py-3 dark:border-slate-700 dark:bg-slate-800/65;
}
.file-groups {
  @apply divide-y divide-slate-200 rounded-lg border border-slate-200 dark:divide-slate-700 dark:border-slate-700;
}
.restore-choice {
  @apply shrink-0 overflow-auto border-t border-slate-200 px-5 py-2 dark:border-slate-700;
  max-block-size: min(100%, max(4.5rem, 30%));
}
.restore-option {
  @apply flex min-w-0 items-center gap-2 rounded-lg border border-slate-200 bg-slate-50 pe-2.5 text-slate-700 dark:border-slate-700 dark:bg-slate-800/65 dark:text-slate-200;
}
.restore-option:has(.restore-checkbox:checked:enabled) {
  @apply border-blue-300 bg-blue-50 dark:border-blue-400/45 dark:bg-blue-500/10;
}
.restore-option-label {
  @apply flex min-h-10 min-w-0 flex-1 cursor-pointer items-center gap-2.5 rounded-md py-2 ps-3 text-sm font-medium leading-snug;
}
.restore-checkbox {
  @apply m-0 grid size-[1.125rem] shrink-0 cursor-pointer appearance-none place-content-center rounded-[0.3rem] border-[1.5px] border-slate-500 bg-white text-white dark:border-slate-400 dark:bg-slate-900;
}
.restore-checkbox:checked {
  @apply border-blue-600 bg-blue-600 dark:border-blue-500 dark:bg-blue-600;
}
.restore-checkbox:checked::after {
  content: '';
  width: 0.62rem;
  height: 0.37rem;
  border-bottom: 2px solid currentColor;
  border-left: 2px solid currentColor;
  transform: translateY(-1px) rotate(-45deg);
}
.restore-option-label:hover .restore-checkbox:enabled {
  @apply border-blue-700 ring-2 ring-blue-200 dark:border-blue-300 dark:ring-blue-400/35;
}
.restore-option-label:has(.restore-checkbox:disabled),
.restore-checkbox:disabled {
  @apply cursor-not-allowed;
}
.restore-option-label:has(.restore-checkbox:disabled) {
  @apply text-slate-500 dark:text-slate-400;
}
.restore-checkbox:disabled {
  @apply border-slate-300 bg-slate-100 dark:border-slate-600 dark:bg-slate-800;
}
.restore-checkbox:checked:disabled {
  @apply border-slate-500 bg-slate-500;
}
.recovery-details {
  @apply rounded-lg border border-slate-200 px-3 py-2 dark:border-slate-700;
}
.empty-state {
  @apply m-auto max-w-md px-4 py-3 text-center text-sm text-slate-600 dark:text-slate-400;
}
.notice,
.result-note,
.error-note {
  @apply shrink-0 rounded-lg border px-3 py-2 text-sm leading-relaxed wrap-anywhere;
}
.notice {
  @apply border-amber-200 bg-amber-50 text-amber-900 dark:border-amber-400/25 dark:bg-amber-500/10 dark:text-amber-200;
}
.result-note {
  @apply border-blue-200 bg-blue-50 text-blue-900 dark:border-blue-400/25 dark:bg-blue-500/10 dark:text-blue-200;
}
.error-note {
  @apply flex flex-wrap items-center gap-2 border-red-200 bg-red-50 text-red-800 dark:border-red-400/30 dark:bg-red-500/10 dark:text-red-200;
}
.confirm-note {
  @apply shrink-0 overflow-auto border-t border-amber-200 bg-amber-50 px-5 py-2 text-sm leading-relaxed text-amber-950 dark:border-amber-400/30 dark:bg-amber-400/10 dark:text-amber-100;
  max-block-size: 26%;
  overflow-wrap: anywhere;
}
.confirm-removal {
  @apply border-red-200 bg-red-50 text-red-900 dark:border-red-400/30 dark:bg-red-500/10 dark:text-red-200;
}
.patch-actions {
  @apply flex shrink-0 flex-wrap items-center justify-end gap-2 border-t border-slate-200 px-5 py-3 dark:border-slate-700;
}
.remove-tools {
  @apply me-auto flex min-w-0 items-center gap-2;
}
.action {
  @apply inline-flex min-h-9 max-w-full items-center justify-center rounded-lg border px-3.5 py-1.5 text-sm font-semibold leading-snug transition-colors disabled:cursor-not-allowed disabled:opacity-45;
  overflow-wrap: anywhere;
}
.action-remove {
  @apply gap-2 border-red-200 bg-red-50/70 text-red-700 enabled:hover:border-red-400 enabled:hover:bg-red-100 dark:border-red-400/35 dark:bg-red-400/8 dark:text-red-300 dark:enabled:hover:border-red-400/70 dark:enabled:hover:bg-red-400/15;
}
.action-neutral {
  @apply border-slate-300 bg-white text-slate-700 enabled:hover:bg-slate-100 dark:border-slate-600 dark:bg-slate-800 dark:text-slate-200 dark:enabled:hover:bg-slate-700;
}
.action-primary {
  @apply border-transparent bg-blue-600 text-white enabled:hover:bg-blue-700 dark:bg-blue-600 dark:enabled:hover:bg-blue-500;
}
.action-destructive {
  @apply border-transparent bg-red-700 text-white enabled:hover:bg-red-800 dark:bg-red-700 dark:enabled:hover:bg-red-600;
}
.patch-manager :where(button, summary, input):focus-visible {
  outline: 2px solid var(--color-blue-500);
  outline-offset: 2px;
}
.action-remove:focus-visible,
.action-destructive:focus-visible {
  outline-color: var(--color-red-500);
}
@media (forced-colors: active) {
  .restore-checkbox {
    appearance: auto;
  }
  .restore-checkbox:checked::after {
    content: none;
  }
}

@media (max-width: 36rem) {
  .with-records {
    grid-template: auto minmax(0, 1fr) / minmax(0, 1fr);
  }
  .patch-library {
    @apply flex gap-5 border-e-0 border-b px-3 py-2;
    overflow-x: auto;
    overflow-y: hidden;
  }
  .patch-group {
    min-inline-size: max-content;
  }
  .patch-group + .patch-group {
    margin-block-start: 0;
  }
  .group-title {
    @apply mb-1 justify-start px-1;
  }
  .record-list {
    @apply flex gap-1.5 space-y-0;
  }
  .record-choice {
    inline-size: 10rem;
  }
  .record-choice > :first-child {
    @apply line-clamp-1;
  }
  .patch-content {
    @apply px-3.5 py-3;
  }
  .restore-choice,
  .manager-header,
  .patch-actions {
    @apply px-3.5;
  }
}
@media (max-height: 26rem) {
  .manager-header,
  .patch-actions {
    @apply py-2;
  }
  .patch-library {
    @apply py-1.5;
  }
}
</style>
