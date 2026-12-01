<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { useI18n } from 'vue-i18n'
import { useManagementStore } from '@/stores/management'
import { useAppStore } from '@/stores/app'
import { useModalStore } from '@/stores/modal'
import { useToastStore } from '@/stores/toast'
import SelectDropdown from './SelectDropdown.vue'
import SkunkLocalDetails from './SkunkLocalDetails.vue'
import type {
  AddonUpdateDrawerTask,
  AddonUpdatePlan,
  AddonUpdateOptions,
  SkunkChannelChoices,
} from '@/types'

interface AddonUpdateProgressEvent {
  xplanePath: string
  rootGeneration?: number
  itemType: string
  folderName: string
  stage: string
  status: string
  percentage: number
  processedBytes: number
  totalBytes: number
  speedBytesPerSec: number
  message?: string | null
}

interface TaskUiState {
  plan: AddonUpdatePlan | null
  legacyBetaEnabled?: boolean
  skunkChannels?: SkunkChannelChoices
  loadingPlan: boolean
  planError: string
  progress: number
  speedBytes: number
  status: 'idle' | 'planning' | 'installing' | 'completed' | 'failed' | 'cancelled'
  runningPrompt: boolean
  waitingForSimulator: boolean
  installing: boolean
  message: string
  ziboPreserveLiveries: boolean
  ziboPreserveConfigFiles: boolean
}

const props = defineProps<{
  show: boolean
  tasks: AddonUpdateDrawerTask[]
  activeTaskKey?: string
}>()

const emit = defineEmits<{
  (e: 'update:show', value: boolean): void
  (e: 'updated'): void
  (e: 'select-task', key: string): void
}>()

const { t } = useI18n()
const managementStore = useManagementStore()
const appStore = useAppStore()
const generation = appStore.xplaneGeneration
const installation = appStore.captureXplaneContext()
let disposed = false
const isCurrent = () => !disposed && installation.isCurrent()
const modalStore = useModalStore()
const toast = useToastStore()

const minSheetHeight = 200
const collapsedSheetHeight = 78
const collapseSnapThreshold = 160
const maxSheetHeight = ref(560)
const sheetHeight = ref(500)
const isResizing = ref(false)
const isCollapsed = ref(false)
const drawerOverlay = ref<HTMLElement | null>(null)
let dragStartY = 0
let dragStartHeight = 0
let dragStartedCollapsed = false
let preDragExpandedHeight = 500

const expandedTaskKey = ref('')
const taskStateMap = ref<Record<string, TaskUiState>>({})
type RunningChoice = AddonUpdateOptions['runningAction']
const runningChoices = new Map<string, (choice: RunningChoice) => void>()
const preferenceSaving = ref(false)
const preferenceRefreshPending = ref(false)
const freshInstallDialogTask = ref<AddonUpdateDrawerTask | null>(null)
const freshInstallPreserveLiveries = ref(true)
const freshInstallPreserveConfigFiles = ref(true)
let preferenceMutationToken = 0
let preferenceRefreshTimer: ReturnType<typeof setTimeout> | null = null
let unlistenAddonUpdateProgress: UnlistenFn | null = null

function taskKeyOf(task: Pick<AddonUpdateDrawerTask, 'itemType' | 'folderName'>): string {
  return `${task.itemType}:${task.folderName}`
}

const taskCards = computed(() => props.tasks || [])
const taskKeySet = computed(() => new Set(taskCards.value.map((task) => taskKeyOf(task))))

const effectiveSheetHeight = computed(() => {
  if (isResizing.value) return Math.round(sheetHeight.value)
  return isCollapsed.value ? collapsedSheetHeight : sheetHeight.value
})

function createTaskState(): TaskUiState {
  return {
    plan: null,
    loadingPlan: false,
    planError: '',
    progress: 0,
    speedBytes: 0,
    status: 'idle',
    runningPrompt: false,
    waitingForSimulator: false,
    installing: false,
    message: '',
    ziboPreserveLiveries: true,
    ziboPreserveConfigFiles: true,
  }
}

function ensureTaskState(key: string): TaskUiState {
  if (!taskStateMap.value[key]) {
    taskStateMap.value[key] = createTaskState()
  }
  return taskStateMap.value[key]
}

function stateFor(task: AddonUpdateDrawerTask): TaskUiState {
  return ensureTaskState(taskKeyOf(task))
}

function syncTaskStates() {
  const next: Record<string, TaskUiState> = {}
  for (const task of taskCards.value) {
    const key = taskKeyOf(task)
    next[key] = taskStateMap.value[key] || createTaskState()
  }
  for (const key of runningChoices.keys()) if (!next[key]) resolveRunningChoice(key)
  taskStateMap.value = next

  if (!taskCards.value.length) {
    expandedTaskKey.value = ''
    return
  }

  if (props.activeTaskKey && next[props.activeTaskKey]) {
    expandedTaskKey.value = props.activeTaskKey
    return
  }

  if (!expandedTaskKey.value || !next[expandedTaskKey.value]) {
    expandedTaskKey.value = taskKeyOf(taskCards.value[0])
  }
}

function primePlansForVisibleTasks() {
  if (!props.show) return
  for (const task of taskCards.value) {
    const state = stateFor(task)
    if (state.plan || state.loadingPlan || state.installing) continue
    void loadPlanForTask(task, false)
  }
}

function updateMaxSheetHeight() {
  maxSheetHeight.value = Math.max(minSheetHeight, Math.floor(window.innerHeight * 0.92))
  sheetHeight.value = Math.max(minSheetHeight, Math.min(sheetHeight.value, maxSheetHeight.value))
}

function resetSheetHeight() {
  updateMaxSheetHeight()
  sheetHeight.value = Math.max(
    minSheetHeight,
    Math.min(Math.round(window.innerHeight * 0.62), maxSheetHeight.value),
  )
}

function onResizeMove(event: PointerEvent) {
  if (!isResizing.value) return
  const delta = dragStartY - event.clientY
  const next = dragStartHeight + delta
  sheetHeight.value = Math.max(collapsedSheetHeight, Math.min(next, maxSheetHeight.value))
}

function stopResize() {
  if (!isResizing.value) return
  isResizing.value = false
  window.removeEventListener('pointermove', onResizeMove)
  window.removeEventListener('pointerup', stopResize)

  const finalHeight = sheetHeight.value
  if (finalHeight <= collapseSnapThreshold) {
    isCollapsed.value = true
    if (!dragStartedCollapsed) {
      sheetHeight.value = Math.max(
        minSheetHeight,
        Math.min(preDragExpandedHeight, maxSheetHeight.value),
      )
    }
    return
  }

  isCollapsed.value = false
  sheetHeight.value = Math.max(minSheetHeight, Math.min(finalHeight, maxSheetHeight.value))
}

function onResizeStart(event: PointerEvent) {
  if (!props.show) return
  isResizing.value = true
  dragStartedCollapsed = isCollapsed.value
  preDragExpandedHeight = sheetHeight.value
  dragStartY = event.clientY
  dragStartHeight = isCollapsed.value ? collapsedSheetHeight : sheetHeight.value
  sheetHeight.value = dragStartHeight
  window.addEventListener('pointermove', onResizeMove)
  window.addEventListener('pointerup', stopResize)
}

function hasInstallingTasks(): boolean {
  return taskCards.value.some((task) => stateFor(task).installing)
}

async function requestCancelAndClose() {
  if (!isCurrent()) return
  for (const key of runningChoices.keys()) resolveRunningChoice(key)
  try {
    await invoke('cancel_installation')
  } catch {
    // Ignore cancellation errors when closing the drawer.
  } finally {
    if (isCurrent()) emit('update:show', false)
  }
}

function closeDrawer() {
  if (!hasInstallingTasks()) {
    emit('update:show', false)
    return
  }

  modalStore.showConfirm({
    title: t('management.updateCloseRunningTitle'),
    message: t('management.updateCloseRunningMessage'),
    warning: t('management.updateCloseRunningWarning'),
    confirmText: t('management.updateCloseRunningConfirm'),
    cancelText: t('management.updateCloseRunningCancel'),
    type: 'warning',
    onConfirm: () => {
      void requestCancelAndClose()
    },
    onCancel: () => {},
  })
}

function collapseDrawerFromOutside() {
  if (!props.show || isCollapsed.value) return
  isCollapsed.value = true
}

function onGlobalPointerDown(event: PointerEvent) {
  if (!props.show || isCollapsed.value) return
  const target = event.target as Node | null
  if (!target) return
  if (!drawerOverlay.value || drawerOverlay.value.contains(target)) return
  collapseDrawerFromOutside()
}

function formatBytes(bytes: number): string {
  if (!bytes || bytes <= 0) return '0 B'
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  let value = bytes
  let idx = 0
  while (value >= 1024 && idx < units.length - 1) {
    value /= 1024
    idx++
  }
  return `${value.toFixed(value >= 10 || idx === 0 ? 0 : 1)} ${units[idx]}`
}

function prettyVersion(value?: string | null, skunk = false): string {
  const raw = String(value || '').trim()
  if (!raw) return '-'
  if (!skunk && /^\d{6}$/.test(raw)) {
    const major = String(Number(raw.slice(0, 2)))
    const minor = String(Number(raw.slice(2, 4)))
    const patch = String(Number(raw.slice(4, 6)))
    return `${major}.${minor}.${patch}`
  }
  return raw
}

function localVersion(task: AddonUpdateDrawerTask, state: TaskUiState): string {
  return prettyVersion(
    state.plan?.localVersion || task.initialLocalVersion,
    state.plan?.provider === 'manifest',
  )
}

function remoteVersion(task: AddonUpdateDrawerTask, state: TaskUiState): string {
  return prettyVersion(
    state.plan?.remoteVersion || task.initialTargetVersion,
    state.plan?.provider === 'manifest',
  )
}

function planNeedsAction(plan: AddonUpdatePlan | null | undefined): boolean {
  if (!plan) return false
  if (plan.manualDownloadUrl) return true
  if (plan.hasUpdate) return true
  if ((plan.estimatedDownloadBytes || 0) > 0) return true
  if ((plan.addFiles?.length || 0) > 0) return true
  if ((plan.replaceFiles?.length || 0) > 0) return true
  if ((plan.deleteFiles?.length || 0) > 0) return true
  return false
}

function isZiboMajorCleanPlan(plan: AddonUpdatePlan | null | undefined): boolean {
  return plan?.provider === 'zibo' && plan?.ziboInstallMode === 'major-clean'
}

function manualDownloadButtonText(plan: AddonUpdatePlan | null | undefined): string {
  if (plan?.manualDownloadReason === 'drive-limit') {
    return t('management.openAlternativeDownloads')
  }
  if (plan?.manualDownloadReason === 'release-page') {
    return t('management.goToReleasePage')
  }
  return t('management.downloadMajorVersion')
}

function manualDownloadHint(plan: AddonUpdatePlan | null | undefined): string {
  if (plan?.manualDownloadReason === 'drive-limit') {
    return t('management.ziboDriveLimitHint')
  }
  if (plan?.manualDownloadReason === 'release-page') {
    return t('management.ziboDriveFileNotUpdatedHint')
  }
  return t('management.ziboManualDownloadHint')
}

function taskHasUpdate(task: AddonUpdateDrawerTask, state: TaskUiState): boolean {
  if (state.plan) return planNeedsAction(state.plan)
  const local = String(task.initialLocalVersion || '').trim()
  const remote = String(task.initialTargetVersion || '').trim()
  if (!remote) return false
  if (!local) return true
  return local !== remote
}

function localVersionTextClass(task: AddonUpdateDrawerTask, state: TaskUiState): string {
  if (taskHasUpdate(task, state)) return 'text-amber-600 dark:text-amber-400 font-medium'
  return 'text-emerald-600 dark:text-emerald-400 font-medium'
}

function targetVersionTextClass(_task: AddonUpdateDrawerTask, _state: TaskUiState): string {
  return 'text-emerald-600 dark:text-emerald-400 font-semibold'
}

async function openManualDownload(url?: string | null) {
  const target = String(url || '').trim()
  if (!target) return
  try {
    await invoke('open_url', { url: target })
  } catch (e) {
    toast.error(String(e))
  }
}

function clearPreferenceRefreshTimer() {
  if (!preferenceRefreshTimer) return
  clearTimeout(preferenceRefreshTimer)
  preferenceRefreshTimer = null
}

async function refreshAllTaskPlansAfterPreferenceChange() {
  const targets = [...taskCards.value]
  if (!targets.length) {
    preferenceRefreshPending.value = false
    return
  }

  await Promise.allSettled(
    targets.map(async (task) => {
      const state = stateFor(task)
      if (state.installing) return
      state.planError = ''
      await loadPlanForTask(task, true)
    }),
  )
  preferenceRefreshPending.value = false
}

async function refreshTaskPlanAfterPreferenceChange(task: AddonUpdateDrawerTask) {
  const state = stateFor(task)
  if (state.installing) {
    preferenceRefreshPending.value = false
    return
  }

  state.planError = ''
  await loadPlanForTask(task, true)
  preferenceRefreshPending.value = false
}

async function setTaskBetaPreference(task: AddonUpdateDrawerTask, event: Event) {
  if (!isCurrent()) return
  const input = event.target as HTMLInputElement
  const state = stateFor(task)
  const enabled = input.checked
  const token = ++preferenceMutationToken
  preferenceSaving.value = true
  clearPreferenceRefreshTimer()
  preferenceRefreshPending.value = true
  try {
    await managementStore.setAddonUpdateItemBetaPreference(task.itemType, task.folderName, enabled)
    if (isCurrent() && token === preferenceMutationToken) {
      state.legacyBetaEnabled = enabled
      await refreshTaskPlanAfterPreferenceChange(task)
    }
  } catch (error) {
    if (isCurrent() && token === preferenceMutationToken) {
      input.checked = state.legacyBetaEnabled ?? false
      preferenceRefreshPending.value = false
      toast.error(t('management.updateFailed') + ': ' + String(error))
    }
  } finally {
    if (token === preferenceMutationToken) {
      preferenceSaving.value = false
    }
  }
}

async function setTaskChannel(task: AddonUpdateDrawerTask, channel: string | number) {
  const state = stateFor(task)
  const choices = state.skunkChannels
  if (
    typeof channel !== 'string' ||
    !choices ||
    channel === choices.selected ||
    !isCurrent() ||
    taskUpdateOptionsDisabled(task)
  )
    return
  preferenceSaving.value = true
  try {
    await managementStore.setSkunkChannel(task.itemType, task.folderName, channel)
    if (!isCurrent()) return
    state.skunkChannels = { ...choices, selected: channel }
    state.plan = null
    state.progress = 0
    state.message = ''
    await loadPlanForTask(task, true)
  } catch (error) {
    if (isCurrent()) {
      toast.error(t('management.updateFailed') + ': ' + String(error))
    }
  } finally {
    preferenceSaving.value = false
  }
}

function confirmRemoveChannel(task: AddonUpdateDrawerTask) {
  const state = stateFor(task)
  const channel = state.skunkChannels?.selected
  if (!channel || channel === 'stable' || !isCurrent() || taskUpdateOptionsDisabled(task)) return
  modalStore.showConfirm({
    title: t('management.removeChannel'),
    message: t('management.removeChannelPrompt', { channel }),
    confirmText: t('common.confirm'),
    cancelText: t('common.cancel'),
    type: 'warning',
    onCancel: () => {},
    onConfirm: async () => {
      if (!isCurrent() || !props.show || state.skunkChannels?.selected !== channel) return
      preferenceSaving.value = true
      try {
        await managementStore.removeSkunkChannel(task.itemType, task.folderName, channel)
        if (!isCurrent()) return
        state.plan = null
        state.skunkChannels = undefined
        await loadPlanForTask(task, true)
      } catch (error) {
        if (isCurrent()) toast.error(String(error))
      } finally {
        preferenceSaving.value = false
      }
    },
  })
}

async function setAircraftLiveries(task: AddonUpdateDrawerTask, event: Event) {
  const input = event.target as HTMLInputElement
  preferenceSaving.value = true
  try {
    await managementStore.setSkunkLiveries(task.folderName, input.checked)
    if (isCurrent()) await loadPlanForTask(task, true)
  } catch (error) {
    input.checked = stateFor(task).plan?.liveryUpdates ?? true
    toast.error(String(error))
  } finally {
    preferenceSaving.value = false
  }
}

async function setPreference(key: 'includeLiveries' | 'applyBlacklist', value: boolean) {
  const token = ++preferenceMutationToken
  preferenceSaving.value = true
  clearPreferenceRefreshTimer()
  preferenceRefreshPending.value = true
  try {
    await managementStore.setAddonUpdateOptions({ [key]: value } as Partial<AddonUpdateOptions>)
  } catch {
    if (token === preferenceMutationToken) {
      preferenceRefreshPending.value = false
      preferenceSaving.value = false
    }
    return
  } finally {
    if (token === preferenceMutationToken) {
      preferenceSaving.value = false
    }
  }

  preferenceRefreshTimer = setTimeout(() => {
    if (token !== preferenceMutationToken) return
    preferenceRefreshTimer = null
    void refreshAllTaskPlansAfterPreferenceChange()
  }, 1000)
}

function taskUpdateOptionsDisabled(
  task: AddonUpdateDrawerTask,
  includePreferenceState = true,
): boolean {
  const state = stateFor(task)
  return (
    state.loadingPlan ||
    state.installing ||
    (includePreferenceState && (preferenceSaving.value || preferenceRefreshPending.value))
  )
}

function skunkChannelOptions(state: TaskUiState) {
  const choices = state.skunkChannels
  if (!choices) return []
  const source = state.plan?.activeChannel
  // When Main has no depot yet, SkunkCrafts can serve a public channel while still following Main.
  const mainLabel =
    choices.selected === 'stable' && source && choices.channels.includes(source)
      ? `${choices.mainLabel} (${source})`
      : choices.mainLabel
  return [
    { value: 'stable', label: mainLabel },
    ...choices.channels.map((name) => ({ value: name, label: name })),
  ]
}

function changelogSections(plan: AddonUpdatePlan | null) {
  const blocks = plan?.notes?.changelog?.trim().split(/\r?\n\s*\r?\n/) ?? []
  const installed = blocks.findIndex(
    (block) => block.split(/\r?\n/, 1)[0]?.trim() === plan?.localVersion,
  )
  return blocks.map((text, index) => ({
    text:
      index === installed
        ? text.replace(/^[^\r\n]+/, (version) => version + ' (' + t('home.installed') + ')')
        : text,
    newer: installed > index,
  }))
}

function isCancelledError(error: unknown): boolean {
  return String(error || '')
    .toLowerCase()
    .includes('cancelled')
}

async function loadPlanForTask(task: AddonUpdateDrawerTask, force = false, fullCheck = false) {
  if (!isCurrent()) return
  const key = taskKeyOf(task)
  const state = ensureTaskState(key)
  if (state.loadingPlan) return
  if (state.plan && !force) return

  state.loadingPlan = true
  state.planError = ''
  state.status = state.status === 'installing' ? 'installing' : 'planning'

  try {
    const plan = await managementStore.buildAddonUpdatePlan(
      task.itemType,
      task.folderName,
      fullCheck ? { fullCheck: true } : undefined,
    )
    state.plan = plan
    state.skunkChannels = plan.skunkChannels
    state.legacyBetaEnabled = plan.hasBetaConfig ? !!plan.legacyBetaEnabled : undefined
    if (!planNeedsAction(plan) && !plan.remoteLocked) {
      state.progress = 100
      state.status = 'completed'
    } else if (state.status !== 'installing') {
      state.status = 'idle'
    }
  } catch (e) {
    state.plan = null
    state.planError = String(e)
    state.status = 'failed'
    if (isCurrent() && !state.skunkChannels && state.legacyBetaEnabled === undefined) {
      // Local choices are still available when the current depot cannot build a plan.
      state.skunkChannels =
        (await managementStore
          .getSkunkChannelChoices(task.itemType, task.folderName)
          .catch(() => null)) ?? undefined
    }
  } finally {
    state.loadingPlan = false
  }
}

function toggleTaskDetails(task: AddonUpdateDrawerTask) {
  const key = taskKeyOf(task)
  if (expandedTaskKey.value === key) {
    expandedTaskKey.value = ''
    return
  }
  expandedTaskKey.value = key
  emit('select-task', key)
  const state = ensureTaskState(key)
  if (!state.plan && !state.loadingPlan && !state.planError) {
    void loadPlanForTask(task, false)
  }
}

async function handleInstallError(task: AddonUpdateDrawerTask, state: TaskUiState, error: unknown) {
  state.installing = false
  state.speedBytes = 0
  if (isCancelledError(error)) {
    state.status = 'cancelled'
    return
  }
  state.status = 'failed'
  const message = String(error)
  const channelChanged =
    message === 'SkunkCrafts update channel changed. Review the new plan before updating.'
  state.planError = channelChanged ? t('management.skunkChannelChanged') : message
  if (!isCurrent()) return
  toast.error(t('management.updateFailed') + ': ' + state.planError)
  if (channelChanged) await loadPlanForTask(task, true)
}

function resolveRunningChoice(key: string, choice?: RunningChoice) {
  const resolve = runningChoices.get(key)
  runningChoices.delete(key)
  resolve?.(choice)
}

async function executeWithRunningChoice(
  task: AddonUpdateDrawerTask,
  options: Partial<AddonUpdateOptions>,
) {
  try {
    return await managementStore.executeAddonUpdate(task.itemType, task.folderName, options)
  } catch (error) {
    if (!String(error).includes('SKUNK_XPLANE_RUNNING')) throw error
  }
  const key = taskKeyOf(task)
  if (!isCurrent() || !props.show || !taskKeySet.value.has(key)) throw new Error('Update cancelled')
  const state = stateFor(task)
  state.runningPrompt = true
  state.installing = true
  state.status = 'installing'
  const action = await new Promise<RunningChoice>((resolve) => runningChoices.set(key, resolve))
  state.runningPrompt = false
  if (!action || !isCurrent() || !taskKeySet.value.has(key)) throw new Error('Update cancelled')
  state.waitingForSimulator = action === 'wait'
  try {
    return await managementStore.executeAddonUpdate(task.itemType, task.folderName, {
      ...options,
      runningAction: action,
    })
  } finally {
    state.waitingForSimulator = false
  }
}

async function startUpdate(task: AddonUpdateDrawerTask) {
  if (!isCurrent()) return
  const key = taskKeyOf(task)
  const state = ensureTaskState(key)
  if (taskUpdateOptionsDisabled(task)) return

  if (!state.plan) {
    await loadPlanForTask(task, false)
  }

  if (!isCurrent() || !state.plan) return
  if (state.plan.remoteLocked) {
    toast.warning(t('management.remoteLocked'))
    return
  }

  if (state.plan.manualDownloadUrl) {
    await openManualDownload(state.plan.manualDownloadUrl)
    return
  }

  if (!planNeedsAction(state.plan)) {
    state.progress = 100
    state.status = 'completed'
    toast.info(t('management.updateUpToDate'))
    return
  }

  state.installing = true
  state.status = 'installing'
  state.planError = ''
  state.progress = 0
  state.speedBytes = 0
  state.message = ''

  try {
    const result = await executeWithRunningChoice(task, {
      expectedSkunkModule: state.plan.provider === 'manifest' ? state.plan.remoteModule : undefined,
      ...(isZiboMajorCleanPlan(state.plan) && {
        freshInstall: true,
        preserveLiveries: state.ziboPreserveLiveries,
        preserveConfigFiles: state.ziboPreserveConfigFiles,
      }),
    })
    if (!isCurrent()) return
    state.progress = 100
    state.installing = false
    state.status = 'completed'
    state.speedBytes = 0
    toast.success(
      t('management.updateSuccessSummary', {
        updated: result.updatedFiles,
        deleted: result.deletedFiles,
      }),
    )
    emit('updated')
    await loadPlanForTask(task, true)
  } catch (e) {
    await handleInstallError(task, state, e)
  }
}

async function cancelTask(task: AddonUpdateDrawerTask) {
  if (!isCurrent()) return
  const key = taskKeyOf(task)
  const state = ensureTaskState(key)
  if (runningChoices.has(key)) {
    resolveRunningChoice(key)
    return
  }
  try {
    await invoke('cancel_installation')
  } catch {
    // ignore
  }
  state.installing = false
  state.status = 'cancelled'
  state.speedBytes = 0
}

function showFreshInstallDialog(task: AddonUpdateDrawerTask) {
  freshInstallDialogTask.value = task
  freshInstallPreserveLiveries.value = true
  freshInstallPreserveConfigFiles.value = true
}

function cancelFreshInstall() {
  freshInstallDialogTask.value = null
}

async function confirmFreshInstall() {
  if (!isCurrent() || !props.show) return
  const task = freshInstallDialogTask.value
  if (!task) return
  freshInstallDialogTask.value = null

  const key = taskKeyOf(task)
  const state = ensureTaskState(key)
  const plan = state.plan
  if (!plan || taskUpdateOptionsDisabled(task) || plan.remoteLocked) return

  state.installing = true
  state.status = 'installing'
  state.planError = ''
  state.progress = 0
  state.speedBytes = 0
  state.message = ''

  try {
    const isAircraft = task.itemType === 'aircraft'
    const result = await executeWithRunningChoice(task, {
      freshInstall: true,
      expectedSkunkModule: plan.provider === 'manifest' ? plan.remoteModule : undefined,
      ...(isAircraft && {
        preserveLiveries: freshInstallPreserveLiveries.value,
        preserveConfigFiles: freshInstallPreserveConfigFiles.value,
      }),
    })
    if (!isCurrent()) return
    state.progress = 100
    state.installing = false
    state.status = 'completed'
    state.speedBytes = 0
    toast.success(
      t('management.updateSuccessSummary', {
        updated: result.updatedFiles,
        deleted: result.deletedFiles,
      }),
    )
    emit('updated')
    await loadPlanForTask(task, true)
  } catch (e) {
    await handleInstallError(task, state, e)
  }
}

function applyAddonProgressEvent(event: AddonUpdateProgressEvent) {
  const key = `${event.itemType}:${event.folderName}`
  if (!taskKeySet.value.has(key)) return
  const state = ensureTaskState(key)
  const stage = String(event.stage || '').toLowerCase()
  const status = String(event.status || '').toLowerCase()
  const percent = Math.max(0, Math.min(100, Number(event.percentage || 0)))

  state.message = String(event.message || '')

  if (stage === 'scan') {
    if (status === 'started' || status === 'in_progress') {
      state.status = 'planning'
    } else if (status === 'completed') {
      state.status = state.installing ? 'installing' : 'idle'
    } else if (status === 'failed') {
      state.status = 'failed'
    } else if (status === 'cancelled') {
      state.status = 'cancelled'
    }
    return
  }

  if (stage === 'install') {
    const processedBytes = Math.max(0, Number(event.processedBytes || 0))
    const totalBytes = Math.max(0, Number(event.totalBytes || 0))
    if (status === 'started' || status === 'in_progress' || status === 'running') {
      state.installing = true
      state.status = 'installing'
      state.waitingForSimulator = false
      state.progress = Math.max(state.progress, totalBytes > 0 && processedBytes <= 0 ? 0 : percent)
      const nextSpeed = Math.max(0, Number(event.speedBytesPerSec || 0))
      state.speedBytes =
        nextSpeed > 0
          ? state.speedBytes > 0
            ? state.speedBytes * 0.7 + nextSpeed * 0.3
            : nextSpeed
          : 0
    } else if (status === 'completed') {
      state.installing = false
      state.status = 'completed'
      state.progress = 100
      state.speedBytes = 0
    } else if (status === 'failed') {
      state.installing = false
      state.status = 'failed'
      state.speedBytes = 0
    } else if (status === 'cancelled') {
      state.installing = false
      state.status = 'cancelled'
      state.speedBytes = 0
    }
  }
}

onMounted(async () => {
  updateMaxSheetHeight()
  window.addEventListener('resize', updateMaxSheetHeight)
  window.addEventListener('pointerdown', onGlobalPointerDown, true)
  unlistenAddonUpdateProgress = await listen<AddonUpdateProgressEvent>(
    'addon-update-progress',
    (event) => {
      const progress = event.payload
      if (!isCurrent() || !props.show || !progress || progress.xplanePath !== installation.path)
        return
      if (progress.rootGeneration !== generation) return
      applyAddonProgressEvent(progress)
    },
  )
  if (!isCurrent()) {
    unlistenAddonUpdateProgress?.()
    unlistenAddonUpdateProgress = null
  }
})

onBeforeUnmount(() => {
  disposed = true
  for (const key of runningChoices.keys()) resolveRunningChoice(key)
  stopResize()
  clearPreferenceRefreshTimer()
  if (unlistenAddonUpdateProgress) {
    unlistenAddonUpdateProgress()
    unlistenAddonUpdateProgress = null
  }
  window.removeEventListener('resize', updateMaxSheetHeight)
  window.removeEventListener('pointerdown', onGlobalPointerDown, true)
})

watch(
  taskCards,
  () => {
    syncTaskStates()
    primePlansForVisibleTasks()
  },
  { immediate: true },
)

watch(
  () => props.activeTaskKey,
  (key) => {
    if (!key) return
    if (taskStateMap.value[key]) {
      expandedTaskKey.value = key
    }
  },
)

watch(
  () => props.show,
  (open) => {
    if (!open) {
      for (const key of runningChoices.keys()) resolveRunningChoice(key)
      stopResize()
      cancelFreshInstall()
      preferenceRefreshPending.value = false
      clearPreferenceRefreshTimer()
      return
    }
    resetSheetHeight()
    syncTaskStates()
    primePlansForVisibleTasks()
  },
)
</script>

<template>
  <Teleport to="body">
    <Transition name="drawer-overlay">
      <div v-if="show" ref="drawerOverlay" class="fixed inset-0 z-[120] pointer-events-none">
        <div class="absolute inset-x-0 bottom-0 px-2 pb-2 sm:px-4 sm:pb-4 pointer-events-none">
          <div
            class="drawer-shell mx-auto w-full max-w-5xl pointer-events-auto rounded-2xl border border-slate-200/80 dark:border-slate-700/80 bg-white/95 dark:bg-slate-900/95 shadow-2xl overflow-hidden flex flex-col transition-[height] duration-200 ease-out"
            :style="{ height: `${effectiveSheetHeight}px` }"
          >
            <div class="shrink-0">
              <div class="h-5 flex items-center justify-center">
                <button
                  class="h-2.5 w-16 rounded-full bg-slate-300/80 hover:bg-slate-400/80 dark:bg-slate-600/80 dark:hover:bg-slate-500/80 cursor-ns-resize transition-colors"
                  @pointerdown.prevent="onResizeStart"
                />
              </div>
              <div
                class="px-4 pb-3 border-b border-slate-200/70 dark:border-slate-700/70 flex items-center justify-between gap-3"
              >
                <div class="min-w-0">
                  <h3 class="text-sm font-semibold text-slate-900 dark:text-slate-100 truncate">
                    {{ t('management.updateDrawerTitle') }}
                  </h3>
                  <p class="text-xs text-slate-500 dark:text-slate-400 truncate">
                    {{ t('management.taskCountCollapsed', { count: taskCards.length }) }}
                  </p>
                </div>
                <button
                  class="px-2.5 py-1 text-xs rounded-lg bg-rose-600 hover:bg-rose-700 dark:bg-rose-500 dark:hover:bg-rose-600 text-white transition-colors"
                  @click="closeDrawer"
                >
                  {{ t('common.close') }}
                </button>
              </div>
            </div>

            <div v-if="isCollapsed" class="px-4 py-3 text-xs text-slate-500 dark:text-slate-400">
              {{ t('management.updateCollapsedHint') }}
            </div>

            <div v-else class="flex-1 overflow-y-auto px-4 py-4">
              <div
                v-if="!taskCards.length"
                class="rounded-xl border border-slate-200 dark:border-slate-700 p-4 bg-white/70 dark:bg-slate-800/40 text-xs text-slate-600 dark:text-slate-300"
              >
                {{ t('management.noTasks') }}
              </div>

              <div v-else class="space-y-3">
                <div
                  v-for="task in taskCards"
                  :key="taskKeyOf(task)"
                  class="rounded-xl border border-slate-200 dark:border-slate-700 bg-white/70 dark:bg-slate-800/40 w-full"
                >
                  <button class="w-full text-left px-3 py-3" @click="toggleTaskDetails(task)">
                    <div class="flex items-start justify-between gap-3">
                      <div class="min-w-0">
                        <p
                          class="text-sm font-semibold text-slate-900 dark:text-slate-100 truncate"
                        >
                          {{
                            stateFor(task).plan?.productName || task.displayName || task.folderName
                          }}
                        </p>
                        <p class="mt-1 text-xs text-slate-500 dark:text-slate-400 truncate">
                          {{ t('management.currentVersionLabel') }}
                          <span :class="localVersionTextClass(task, stateFor(task))">
                            {{ localVersion(task, stateFor(task)) }}
                          </span>
                          <span
                            :class="
                              taskHasUpdate(task, stateFor(task))
                                ? 'text-slate-500 dark:text-slate-400'
                                : 'text-emerald-600 dark:text-emerald-400'
                            "
                          >
                            ->
                          </span>
                          {{ t('management.targetVersionLabel') }}
                          <span :class="targetVersionTextClass(task, stateFor(task))">
                            {{ remoteVersion(task, stateFor(task)) }}
                          </span>
                        </p>
                      </div>
                      <div class="flex items-center gap-2 shrink-0">
                        <button
                          v-if="stateFor(task).installing"
                          class="px-3 py-1.5 rounded-lg text-xs text-white bg-rose-600 hover:bg-rose-700"
                          @click.stop="cancelTask(task)"
                        >
                          {{ t('common.cancel') }}
                        </button>
                        <button
                          v-if="
                            !stateFor(task).installing &&
                            stateFor(task).plan &&
                            !stateFor(task).plan?.remoteLocked &&
                            !stateFor(task).plan?.manualDownloadUrl &&
                            stateFor(task).plan?.provider !== 'zibo'
                          "
                          class="px-3 py-1.5 rounded-lg text-xs text-white bg-amber-600 hover:bg-amber-700 disabled:opacity-50"
                          :disabled="taskUpdateOptionsDisabled(task)"
                          @click.stop="showFreshInstallDialog(task)"
                        >
                          {{ t('management.freshInstallToggle') }}
                        </button>
                        <button
                          v-if="
                            !stateFor(task).loadingPlan && stateFor(task).plan?.manualDownloadUrl
                          "
                          class="px-3 py-1.5 rounded-lg text-xs text-white bg-sky-600 hover:bg-sky-700 disabled:opacity-50"
                          :disabled="stateFor(task).loadingPlan || stateFor(task).installing"
                          @click.stop="openManualDownload(stateFor(task).plan?.manualDownloadUrl)"
                        >
                          {{ manualDownloadButtonText(stateFor(task).plan) }}
                        </button>
                        <button
                          v-if="
                            !stateFor(task).loadingPlan &&
                            !stateFor(task).plan?.manualDownloadUrl &&
                            (!stateFor(task).plan || planNeedsAction(stateFor(task).plan))
                          "
                          class="px-3 py-1.5 rounded-lg text-xs text-white bg-emerald-600 hover:bg-emerald-700 disabled:opacity-50"
                          :disabled="taskUpdateOptionsDisabled(task)"
                          @click.stop="startUpdate(task)"
                        >
                          {{
                            stateFor(task).installing
                              ? t('management.updating')
                              : t('management.startUpdate')
                          }}
                        </button>
                      </div>
                    </div>

                    <div
                      class="mt-2 h-2 rounded-full bg-slate-200 dark:bg-slate-700 overflow-hidden"
                    >
                      <div
                        class="h-full bg-gradient-to-r from-sky-500 to-cyan-500 transition-[width] duration-150 ease-out"
                        :style="{
                          width: `${Math.max(0, Math.min(100, stateFor(task).progress))}%`,
                        }"
                      />
                    </div>
                    <div
                      class="mt-1 flex items-center justify-between text-[11px] text-slate-500 dark:text-slate-400"
                    >
                      <span>{{ Math.round(stateFor(task).progress) }}%</span>
                      <span v-if="stateFor(task).speedBytes > 0">
                        {{
                          t('management.downloadSpeed', {
                            speed: `${formatBytes(stateFor(task).speedBytes)}/s`,
                          })
                        }}
                      </span>
                    </div>
                  </button>

                  <div
                    v-if="stateFor(task).runningPrompt"
                    class="p-3 text-sm bg-amber-50 dark:bg-amber-950"
                    role="group"
                    :aria-label="t('management.skunkRunning')"
                  >
                    <p>{{ t('management.skunkRunning') }}</p>
                    <div class="mt-2 flex flex-wrap gap-3">
                      <button
                        class="font-semibold text-sky-700 dark:text-sky-300"
                        @click="resolveRunningChoice(taskKeyOf(task), 'wait')"
                      >
                        {{ t('management.skunkWhenClosed') }}
                      </button>
                      <button
                        class="text-amber-700 dark:text-amber-300"
                        @click="resolveRunningChoice(taskKeyOf(task), 'force')"
                      >
                        {{ t('management.skunkUpdateAnyway') }}
                      </button>
                      <button @click="resolveRunningChoice(taskKeyOf(task))">
                        {{ t('common.cancel') }}
                      </button>
                    </div>
                  </div>
                  <p
                    v-else-if="stateFor(task).waitingForSimulator"
                    role="status"
                    class="p-3 text-sm"
                  >
                    {{ t('management.skunkWaiting') }}
                  </p>

                  <Transition name="task-detail">
                    <div
                      v-if="expandedTaskKey === taskKeyOf(task)"
                      class="px-3 pb-3 border-t border-slate-200/70 dark:border-slate-700/70"
                    >
                      <div class="pt-3 flex items-center justify-between">
                        <p class="text-xs font-semibold text-slate-900 dark:text-slate-100">
                          {{ t('management.planDetails') }}
                        </p>
                      </div>

                      <div
                        v-if="stateFor(task).loadingPlan"
                        class="mt-2 flex items-center gap-2 text-xs text-slate-500 dark:text-slate-400"
                      >
                        <svg class="w-3.5 h-3.5 animate-spin" fill="none" viewBox="0 0 24 24">
                          <circle
                            class="opacity-25"
                            cx="12"
                            cy="12"
                            r="10"
                            stroke="currentColor"
                            stroke-width="4"
                          />
                          <path
                            class="opacity-75"
                            fill="currentColor"
                            d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4z"
                          />
                        </svg>
                        <span>{{ t('management.updatePlanLoading') }}</span>
                      </div>

                      <div
                        v-else-if="stateFor(task).planError"
                        class="mt-2 rounded-lg border border-rose-200 dark:border-rose-700 bg-rose-50/70 dark:bg-rose-900/20 p-2"
                      >
                        <p class="text-xs text-rose-700 dark:text-rose-300">
                          {{ stateFor(task).planError }}
                        </p>
                      </div>

                      <div
                        v-if="
                          !stateFor(task).loadingPlan &&
                          (stateFor(task).plan ||
                            stateFor(task).skunkChannels ||
                            stateFor(task).legacyBetaEnabled !== undefined)
                        "
                        class="mt-2 space-y-3"
                      >
                        <div
                          class="grid gap-2 text-xs [grid-template-columns:repeat(auto-fit,minmax(140px,1fr))]"
                        >
                          <div
                            v-if="stateFor(task).plan"
                            class="min-w-0 rounded-lg border border-slate-200 dark:border-slate-700 p-2"
                          >
                            <p class="text-[12px] font-medium text-slate-500 dark:text-slate-400">
                              {{ t('management.installInfo') }}
                            </p>
                            <p
                              class="mt-1.5 text-sm leading-5"
                              :class="
                                planNeedsAction(stateFor(task).plan)
                                  ? stateFor(task).plan?.hasUpdate
                                    ? 'text-slate-800 dark:text-slate-100'
                                    : 'text-amber-600 dark:text-amber-300 font-semibold'
                                  : 'text-emerald-600 dark:text-emerald-400 font-semibold'
                              "
                            >
                              {{
                                planNeedsAction(stateFor(task).plan)
                                  ? stateFor(task).plan?.hasUpdate
                                    ? t('management.updateAvailablePanel')
                                    : t('management.repairRequired')
                                  : t('management.updateUpToDate')
                              }}
                            </p>
                          </div>
                          <div
                            v-if="stateFor(task).plan"
                            class="min-w-0 rounded-lg border border-slate-200 dark:border-slate-700 p-2"
                          >
                            <p class="text-[12px] font-medium text-slate-500 dark:text-slate-400">
                              {{ t('management.estimatedDownload') }}
                            </p>
                            <p
                              class="mt-1.5 text-sm leading-5 font-semibold text-slate-800 dark:text-slate-100"
                            >
                              {{ formatBytes(stateFor(task).plan?.estimatedDownloadBytes || 0) }}
                            </p>
                          </div>
                          <div
                            v-if="
                              stateFor(task).skunkChannels || stateFor(task).plan?.activeChannel
                            "
                            class="min-w-0 rounded-lg border border-slate-200 dark:border-slate-700 p-2"
                          >
                            <p class="text-[12px] font-medium text-slate-500 dark:text-slate-400">
                              {{ t('management.skunkChannel') }}
                            </p>
                            <SelectDropdown
                              v-if="
                                stateFor(task).skunkChannels &&
                                (stateFor(task).skunkChannels?.channels.length ||
                                  !stateFor(task).skunkChannels?.selected)
                              "
                              :aria-label="t('management.skunkChannel')"
                              :model-value="stateFor(task).skunkChannels?.selected ?? ''"
                              :options="skunkChannelOptions(stateFor(task))"
                              :disabled="taskUpdateOptionsDisabled(task)"
                              class="mt-1.5"
                              :popup-target="drawerOverlay"
                              @update:model-value="setTaskChannel(task, $event)"
                            >
                              <template #marker="{ value }">
                                <span
                                  v-if="value"
                                  aria-hidden="true"
                                  class="ms-0.5 size-1.5 shrink-0 rounded-full ring-2"
                                  :class="
                                    value === 'stable'
                                      ? 'bg-sky-500 ring-sky-500/15 dark:bg-sky-400'
                                      : 'bg-amber-500 ring-amber-500/15 dark:bg-amber-400'
                                  "
                                />
                              </template>
                            </SelectDropdown>
                            <p
                              v-else
                              class="mt-1.5 break-words text-sm leading-5 font-semibold text-slate-800 dark:text-slate-100"
                            >
                              {{
                                stateFor(task).plan?.activeChannel ||
                                stateFor(task).skunkChannels?.mainLabel
                              }}
                            </p>
                            <button
                              v-if="
                                stateFor(task).skunkChannels?.selected &&
                                stateFor(task).skunkChannels?.selected !== 'stable'
                              "
                              type="button"
                              class="mt-2 text-xs text-rose-700 hover:underline dark:text-rose-300"
                              :disabled="taskUpdateOptionsDisabled(task)"
                              @click.stop="confirmRemoveChannel(task)"
                            >
                              {{ t('management.removeChannel') }}
                            </button>
                          </div>
                          <div
                            v-if="
                              stateFor(task).plan?.provider === 'manifest' ||
                              stateFor(task).legacyBetaEnabled !== undefined ||
                              (stateFor(task).plan &&
                                stateFor(task).plan?.provider !== 'zibo' &&
                                task.itemType === 'aircraft')
                            "
                            class="min-w-0 rounded-lg border border-slate-200 dark:border-slate-700 bg-gradient-to-br from-slate-50 to-white dark:from-slate-800/70 dark:to-slate-900/50 p-2.5 shadow-[inset_0_1px_0_rgba(255,255,255,0.45)] dark:shadow-none"
                          >
                            <p class="text-[12px] font-medium text-slate-500 dark:text-slate-400">
                              {{ t('management.updateOptions') }}
                            </p>
                            <div class="mt-2 space-y-2">
                              <label
                                v-if="stateFor(task).legacyBetaEnabled !== undefined"
                                class="group flex items-center gap-2.5 rounded-lg border border-slate-200/90 dark:border-slate-700 bg-white/85 dark:bg-slate-900/45 px-2.5 py-2 text-[12px] text-slate-700 dark:text-slate-300"
                                :class="
                                  taskUpdateOptionsDisabled(task)
                                    ? 'cursor-not-allowed opacity-60'
                                    : 'cursor-pointer transition-all hover:border-emerald-300/70 dark:hover:border-emerald-600/60'
                                "
                              >
                                <input
                                  type="checkbox"
                                  class="peer sr-only"
                                  :checked="stateFor(task).legacyBetaEnabled"
                                  :disabled="taskUpdateOptionsDisabled(task)"
                                  @change="setTaskBetaPreference(task, $event)"
                                />
                                <span
                                  class="relative h-5 w-9 shrink-0 rounded-full border border-slate-300 bg-slate-200 transition-colors duration-200 dark:border-slate-600 dark:bg-slate-700 after:absolute after:left-[2px] after:top-[2px] after:h-3.5 after:w-3.5 after:rounded-full after:bg-white after:shadow-sm after:transition-transform after:duration-200 peer-checked:border-emerald-500 peer-checked:bg-emerald-500 peer-checked:after:translate-x-4 peer-disabled:opacity-60"
                                ></span>
                                <span class="font-semibold">{{ t('management.useBeta') }}</span>
                              </label>
                              <label
                                v-if="stateFor(task).plan && task.itemType === 'aircraft'"
                                class="group flex items-center gap-2.5 rounded-lg border border-slate-200/90 dark:border-slate-700 bg-white/85 dark:bg-slate-900/45 px-2.5 py-2 text-[12px] text-slate-700 dark:text-slate-300"
                                :class="
                                  taskUpdateOptionsDisabled(task)
                                    ? 'cursor-not-allowed opacity-60'
                                    : 'cursor-pointer transition-all hover:border-emerald-300/70 dark:hover:border-emerald-600/60'
                                "
                              >
                                <input
                                  type="checkbox"
                                  class="peer sr-only"
                                  :checked="managementStore.addonUpdateOptions.includeLiveries"
                                  :disabled="taskUpdateOptionsDisabled(task)"
                                  @change="
                                    setPreference(
                                      'includeLiveries',
                                      ($event.target as HTMLInputElement).checked,
                                    )
                                  "
                                />
                                <span
                                  class="relative h-5 w-9 shrink-0 rounded-full border border-slate-300 bg-slate-200 transition-colors duration-200 dark:border-slate-600 dark:bg-slate-700 after:absolute after:left-[2px] after:top-[2px] after:h-3.5 after:w-3.5 after:rounded-full after:bg-white after:shadow-sm after:transition-transform after:duration-200 peer-checked:border-emerald-500 peer-checked:bg-emerald-500 peer-checked:after:translate-x-4 peer-disabled:opacity-60"
                                ></span>
                                <span class="font-semibold">{{
                                  t('management.includeLiveries')
                                }}</span>
                              </label>
                              <label
                                v-if="stateFor(task).plan?.liveryUpdates !== undefined"
                                class="flex items-center gap-2 px-2.5 py-1.5 text-xs"
                              >
                                <input
                                  type="checkbox"
                                  :checked="stateFor(task).plan?.liveryUpdates"
                                  :disabled="
                                    taskUpdateOptionsDisabled(task) ||
                                    !managementStore.addonUpdateOptions.includeLiveries
                                  "
                                  @change="setAircraftLiveries(task, $event)"
                                />
                                {{ t('management.skunkAircraftLiveries') }}
                              </label>
                              <label
                                v-if="stateFor(task).plan?.provider === 'manifest'"
                                class="flex items-center gap-2 px-2.5 py-1.5 text-xs"
                              >
                                <input
                                  type="checkbox"
                                  :checked="managementStore.addonUpdateOptions.applyBlacklist"
                                  :disabled="taskUpdateOptionsDisabled(task)"
                                  @change="
                                    setPreference(
                                      'applyBlacklist',
                                      ($event.target as HTMLInputElement).checked,
                                    )
                                  "
                                />
                                {{ t('management.applyBlacklist') }}
                              </label>
                            </div>
                          </div>
                          <div
                            v-if="
                              isZiboMajorCleanPlan(stateFor(task).plan) &&
                              !stateFor(task).plan?.manualDownloadUrl
                            "
                            class="min-w-0 rounded-lg border border-slate-200 dark:border-slate-700 bg-gradient-to-br from-slate-50 to-white dark:from-slate-800/70 dark:to-slate-900/50 p-2.5 shadow-[inset_0_1px_0_rgba(255,255,255,0.45)] dark:shadow-none"
                          >
                            <p class="text-[12px] font-medium text-slate-500 dark:text-slate-400">
                              {{ t('management.updateOptions') }}
                            </p>
                            <div class="mt-2 space-y-2">
                              <label
                                class="group flex items-center gap-2.5 rounded-lg border border-slate-200/90 dark:border-slate-700 bg-white/85 dark:bg-slate-900/45 px-2.5 py-2 text-[12px] text-slate-700 dark:text-slate-300"
                                :class="
                                  taskUpdateOptionsDisabled(task, false)
                                    ? 'cursor-not-allowed opacity-60'
                                    : 'cursor-pointer transition-all hover:border-emerald-300/70 dark:hover:border-emerald-600/60'
                                "
                              >
                                <input
                                  type="checkbox"
                                  class="peer sr-only"
                                  :checked="stateFor(task).ziboPreserveLiveries"
                                  :disabled="taskUpdateOptionsDisabled(task, false)"
                                  @change="
                                    stateFor(task).ziboPreserveLiveries = (
                                      $event.target as HTMLInputElement
                                    ).checked
                                  "
                                />
                                <span
                                  class="relative h-5 w-9 shrink-0 rounded-full border border-slate-300 bg-slate-200 transition-colors duration-200 dark:border-slate-600 dark:bg-slate-700 after:absolute after:left-[2px] after:top-[2px] after:h-3.5 after:w-3.5 after:rounded-full after:bg-white after:shadow-sm after:transition-transform after:duration-200 peer-checked:border-emerald-500 peer-checked:bg-emerald-500 peer-checked:after:translate-x-4 peer-disabled:opacity-60"
                                ></span>
                                <span class="font-semibold">{{
                                  t('management.preserveLiveries')
                                }}</span>
                              </label>
                              <label
                                class="group flex items-center gap-2.5 rounded-lg border border-slate-200/90 dark:border-slate-700 bg-white/85 dark:bg-slate-900/45 px-2.5 py-2 text-[12px] text-slate-700 dark:text-slate-300"
                                :class="
                                  taskUpdateOptionsDisabled(task, false)
                                    ? 'cursor-not-allowed opacity-60'
                                    : 'cursor-pointer transition-all hover:border-emerald-300/70 dark:hover:border-emerald-600/60'
                                "
                              >
                                <input
                                  type="checkbox"
                                  class="peer sr-only"
                                  :checked="stateFor(task).ziboPreserveConfigFiles"
                                  :disabled="taskUpdateOptionsDisabled(task, false)"
                                  @change="
                                    stateFor(task).ziboPreserveConfigFiles = (
                                      $event.target as HTMLInputElement
                                    ).checked
                                  "
                                />
                                <span
                                  class="relative h-5 w-9 shrink-0 rounded-full border border-slate-300 bg-slate-200 transition-colors duration-200 dark:border-slate-600 dark:bg-slate-700 after:absolute after:left-[2px] after:top-[2px] after:h-3.5 after:w-3.5 after:rounded-full after:bg-white after:shadow-sm after:transition-transform after:duration-200 peer-checked:border-emerald-500 peer-checked:bg-emerald-500 peer-checked:after:translate-x-4 peer-disabled:opacity-60"
                                ></span>
                                <span class="font-semibold">{{
                                  t('management.preserveConfigFiles')
                                }}</span>
                              </label>
                            </div>
                          </div>
                        </div>

                        <p
                          v-if="stateFor(task).plan?.remoteLocked"
                          class="text-xs text-amber-700 dark:text-amber-300"
                        >
                          {{ t('management.remoteLocked') }}
                        </p>
                        <div
                          v-if="stateFor(task).plan?.manualDownloadUrl"
                          class="rounded-lg border border-sky-200 dark:border-sky-700 bg-sky-50/70 dark:bg-sky-900/20 p-2 flex items-center justify-between gap-3"
                        >
                          <p class="text-xs text-sky-700 dark:text-sky-300">
                            {{ manualDownloadHint(stateFor(task).plan) }}
                          </p>
                          <button
                            class="px-2.5 py-1 rounded text-xs font-medium text-white bg-sky-600 hover:bg-sky-700"
                            @click.stop="openManualDownload(stateFor(task).plan?.manualDownloadUrl)"
                          >
                            {{ manualDownloadButtonText(stateFor(task).plan) }}
                          </button>
                        </div>

                        <button
                          v-if="stateFor(task).plan?.provider === 'manifest'"
                          type="button"
                          class="text-xs font-medium text-sky-700 hover:underline dark:text-sky-300"
                          :disabled="taskUpdateOptionsDisabled(task)"
                          @click.stop="loadPlanForTask(task, true, true)"
                        >
                          {{ t('management.skunkVerifyIntegrity') }}
                        </button>
                        <details
                          v-if="stateFor(task).plan?.notes?.changelog"
                          class="rounded-md border border-slate-200 p-2 dark:border-slate-700"
                        >
                          <summary class="cursor-pointer text-xs font-semibold">
                            {{ t('management.skunkChangelog') }}
                          </summary>
                          <pre
                            v-for="(section, index) in changelogSections(stateFor(task).plan)"
                            :key="index"
                            class="mt-2 whitespace-pre-wrap break-words font-mono text-xs"
                            :class="{ 'text-sky-700 dark:text-sky-300': section.newer }"
                            >{{ section.text }}</pre
                          >
                        </details>
                        <details
                          v-if="stateFor(task).plan?.notes?.readme"
                          class="rounded-md border border-slate-200 p-2 dark:border-slate-700"
                        >
                          <summary class="cursor-pointer text-xs font-semibold">
                            {{ t('management.skunkReadme') }}
                          </summary>
                          <pre class="mt-2 whitespace-pre-wrap break-words font-mono text-xs">{{
                            stateFor(task).plan?.notes?.readme
                          }}</pre>
                        </details>

                        <div class="grid grid-cols-1 lg:grid-cols-2 gap-2">
                          <details
                            v-if="stateFor(task).plan?.ignoredFiles?.length"
                            class="rounded-lg border border-slate-200 p-2 text-xs dark:border-slate-700"
                          >
                            <summary class="cursor-pointer font-semibold">
                              {{ t('management.filesToSkip') }} ({{
                                stateFor(task).plan?.ignoredFiles?.length
                              }})
                            </summary>
                            <ul class="mt-1 max-h-32 overflow-auto font-mono">
                              <li v-for="file in stateFor(task).plan?.ignoredFiles" :key="file">
                                {{ file }}
                              </li>
                            </ul>
                          </details>
                          <div
                            v-if="(stateFor(task).plan?.addFiles?.length || 0) > 0"
                            class="rounded-lg border border-slate-200 dark:border-slate-700 p-2"
                          >
                            <p class="text-xs font-semibold text-slate-800 dark:text-slate-100">
                              {{ t('management.filesToAdd') }}
                            </p>
                            <ul
                              class="mt-1 max-h-32 overflow-auto text-[11px] text-slate-600 dark:text-slate-300 space-y-1"
                            >
                              <li
                                v-for="file in stateFor(task).plan?.addFiles || []"
                                :key="`add-${file}`"
                              >
                                {{ file }}
                              </li>
                            </ul>
                          </div>

                          <div
                            v-if="(stateFor(task).plan?.replaceFiles?.length || 0) > 0"
                            class="rounded-lg border border-slate-200 dark:border-slate-700 p-2"
                          >
                            <p class="text-xs font-semibold text-slate-800 dark:text-slate-100">
                              {{ t('management.filesToReplace') }}
                            </p>
                            <ul
                              class="mt-1 max-h-32 overflow-auto text-[11px] text-slate-600 dark:text-slate-300 space-y-1"
                            >
                              <li
                                v-for="file in stateFor(task).plan?.replaceFiles || []"
                                :key="`replace-${file}`"
                              >
                                {{ file }}
                              </li>
                            </ul>
                          </div>

                          <div
                            v-if="(stateFor(task).plan?.deleteFiles?.length || 0) > 0"
                            class="rounded-lg border border-slate-200 dark:border-slate-700 p-2"
                          >
                            <p class="text-xs font-semibold text-slate-800 dark:text-slate-100">
                              {{ t('management.filesToDelete') }}
                            </p>
                            <ul
                              class="mt-1 max-h-32 overflow-auto text-[11px] text-slate-600 dark:text-slate-300 space-y-1"
                            >
                              <li
                                v-for="file in stateFor(task).plan?.deleteFiles || []"
                                :key="`delete-${file}`"
                              >
                                {{ file }}
                              </li>
                            </ul>
                          </div>
                        </div>

                        <div
                          v-if="(stateFor(task).plan?.warnings?.length || 0) > 0"
                          class="rounded-lg border border-amber-200 dark:border-amber-700 p-2"
                        >
                          <p class="text-xs font-semibold text-amber-800 dark:text-amber-200">
                            {{ t('management.warnings') }}
                          </p>
                          <ul
                            class="mt-1 max-h-28 overflow-auto text-[11px] text-amber-700 dark:text-amber-300 space-y-1"
                          >
                            <li v-for="warn in stateFor(task).plan?.warnings || []" :key="warn">
                              {{ warn }}
                            </li>
                          </ul>
                        </div>

                        <SkunkLocalDetails
                          v-if="stateFor(task).plan?.provider === 'manifest'"
                          :item-type="task.itemType"
                          :folder-name="task.folderName"
                          :revision="stateFor(task).status"
                        />
                        <p
                          v-if="
                            stateFor(task).plan &&
                            stateFor(task).plan?.provider !== 'zibo' &&
                            (stateFor(task).plan?.addFiles?.length || 0) === 0 &&
                            (stateFor(task).plan?.replaceFiles?.length || 0) === 0 &&
                            (stateFor(task).plan?.deleteFiles?.length || 0) === 0
                          "
                          class="text-xs text-slate-500 dark:text-slate-400"
                        >
                          {{ t('management.noFileChanges') }}
                        </p>
                      </div>

                      <p
                        v-if="
                          !stateFor(task).loadingPlan &&
                          !stateFor(task).planError &&
                          !stateFor(task).plan
                        "
                        class="mt-2 text-xs text-slate-500 dark:text-slate-400"
                      >
                        {{ t('management.noPlanYet') }}
                      </p>
                    </div>
                  </Transition>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>

  <Teleport to="body">
    <Transition name="drawer-overlay">
      <div
        v-if="freshInstallDialogTask"
        class="fixed inset-0 z-[200] flex items-center justify-center bg-black/50 backdrop-blur-sm"
        @click.self="cancelFreshInstall"
      >
        <div
          class="w-full max-w-sm mx-4 rounded-2xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-slate-800 shadow-2xl p-5"
        >
          <h3 class="text-base font-semibold text-slate-900 dark:text-slate-100">
            {{ t('management.freshInstallDialogTitle') }}
          </h3>
          <p class="mt-2 text-sm text-slate-600 dark:text-slate-400">
            {{
              stateFor(freshInstallDialogTask).plan?.provider === 'manifest'
                ? t('management.skunkReinstall')
                : freshInstallDialogTask?.itemType === 'aircraft'
                  ? t('management.freshInstallDialogMessage')
                  : t('management.freshInstallDialogMessageGeneric')
            }}
          </p>

          <div v-if="freshInstallDialogTask?.itemType === 'aircraft'" class="mt-4 space-y-3">
            <label
              class="group flex cursor-pointer items-center gap-2.5 rounded-lg border border-slate-200/90 dark:border-slate-700 bg-slate-50 dark:bg-slate-900/45 px-3 py-2.5 text-sm text-slate-700 dark:text-slate-300 transition-all hover:border-amber-300/70 dark:hover:border-amber-600/60"
            >
              <input v-model="freshInstallPreserveLiveries" type="checkbox" class="peer sr-only" />
              <span
                class="relative h-5 w-9 shrink-0 rounded-full border border-slate-300 bg-slate-200 transition-colors duration-200 dark:border-slate-600 dark:bg-slate-700 after:absolute after:left-[2px] after:top-[2px] after:h-3.5 after:w-3.5 after:rounded-full after:bg-white after:shadow-sm after:transition-transform after:duration-200 peer-checked:border-amber-500 peer-checked:bg-amber-500 peer-checked:after:translate-x-4"
              ></span>
              <span class="font-medium">{{ t('management.preserveLiveries') }}</span>
            </label>

            <label
              class="group flex cursor-pointer items-center gap-2.5 rounded-lg border border-slate-200/90 dark:border-slate-700 bg-slate-50 dark:bg-slate-900/45 px-3 py-2.5 text-sm text-slate-700 dark:text-slate-300 transition-all hover:border-amber-300/70 dark:hover:border-amber-600/60"
            >
              <input
                v-model="freshInstallPreserveConfigFiles"
                type="checkbox"
                class="peer sr-only"
              />
              <span
                class="relative h-5 w-9 shrink-0 rounded-full border border-slate-300 bg-slate-200 transition-colors duration-200 dark:border-slate-600 dark:bg-slate-700 after:absolute after:left-[2px] after:top-[2px] after:h-3.5 after:w-3.5 after:rounded-full after:bg-white after:shadow-sm after:transition-transform after:duration-200 peer-checked:border-amber-500 peer-checked:bg-amber-500 peer-checked:after:translate-x-4"
              ></span>
              <span class="font-medium"
                >{{ t('management.preserveConfigFiles')
                }}<template v-if="stateFor(freshInstallDialogTask).plan?.provider === 'manifest'">
                  (*_prefs.txt)</template
                ></span
              >
            </label>
          </div>

          <div class="mt-5 flex items-center justify-end gap-2">
            <button
              class="px-4 py-2 rounded-lg text-sm text-slate-700 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-slate-700 transition-colors"
              @click="cancelFreshInstall"
            >
              {{ t('common.cancel') }}
            </button>
            <button
              class="px-4 py-2 rounded-lg text-sm font-medium text-white bg-amber-600 hover:bg-amber-700 transition-colors"
              @click="confirmFreshInstall"
            >
              {{ t('management.confirmFreshInstall') }}
            </button>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>
<style scoped>
.drawer-overlay-enter-active,
.drawer-overlay-leave-active {
  transition: opacity 0.18s ease;
}

.drawer-overlay-enter-from,
.drawer-overlay-leave-to {
  opacity: 0;
}

.drawer-overlay-enter-active .drawer-shell,
.drawer-overlay-leave-active .drawer-shell {
  transition:
    transform 0.22s cubic-bezier(0.22, 1, 0.36, 1),
    opacity 0.18s ease;
}

.drawer-overlay-enter-from .drawer-shell,
.drawer-overlay-leave-to .drawer-shell {
  transform: translateY(36px);
  opacity: 0.94;
}

.drawer-overlay-enter-to .drawer-shell,
.drawer-overlay-leave-from .drawer-shell {
  transform: translateY(0);
  opacity: 1;
}

.task-detail-enter-active,
.task-detail-leave-active {
  transition:
    max-height 0.24s ease,
    opacity 0.2s ease,
    transform 0.2s ease;
  overflow: hidden;
}

.task-detail-enter-from,
.task-detail-leave-to {
  max-height: 0;
  opacity: 0;
  transform: translateY(-4px);
}

.task-detail-enter-to,
.task-detail-leave-from {
  max-height: 1400px;
  opacity: 1;
  transform: translateY(0);
}
</style>
