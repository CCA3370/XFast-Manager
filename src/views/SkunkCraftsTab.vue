<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { invoke } from '@tauri-apps/api/core'
import { open } from '@tauri-apps/plugin-dialog'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { useXplaneViewRoot } from '@/composables/useXplaneViewRoot'
import { useAddonUpdateDrawerStore } from '@/stores/addonUpdateDrawer'
import { useSkunkCatalogStore, productKey, type SkunkStatus } from '@/stores/skunkCatalog'
import { useModalStore } from '@/stores/modal'
import { useToastStore } from '@/stores/toast'
import { useLockStore } from '@/stores/lock'
import { useAppStore } from '@/stores/app'
import SkunkInstalledNotes from '@/components/SkunkInstalledNotes.vue'
import type { AddonUpdateProgressEvent, SkunkMember, SkunkPack, SkunkProduct } from '@/types'

const { t, locale } = useI18n()
const catalog = useSkunkCatalogStore()
const drawer = useAddonUpdateDrawerStore()
const modal = useModalStore()
const toast = useToastStore()
const locks = useLockStore()
const { xplanePath, isCurrentRoot } = useXplaneViewRoot()
const generation = useAppStore().xplaneGeneration
const search = ref('')
const kind = ref('')
const updatesOnly = ref(false)
const sort = ref('name')
const expanded = ref(new Set<string>())
const mutating = ref(false)
const busy = computed(() => catalog.busy || catalog.loading || mutating.value)
const priority: SkunkStatus[] = [
  'failed',
  'updating',
  'waiting',
  'checking',
  'available',
  'ready',
  'deleteOnly',
  'versionOnly',
  'unchecked',
  'cancelled',
  'locked',
  'disabled',
  'updated',
  'current',
]
const labels: Record<SkunkStatus, string> = {
  failed: 'management.checkFailed',
  updating: 'management.updating',
  waiting: 'management.skunkWaiting',
  checking: 'management.checkingUpdates',
  available: 'management.updateAvailablePanel',
  ready: 'management.repairRequired',
  deleteOnly: 'management.filesToDelete',
  versionOnly: 'management.versionChanges',
  unchecked: 'skunk.unchecked',
  cancelled: 'management.taskStatusCancelled',
  locked: 'management.remoteLocked',
  disabled: 'scripts.disabled',
  updated: 'management.taskStatusCompleted',
  current: 'management.updateUpToDate',
}
const category = (p: SkunkProduct) => (p.itemType === 'custom' ? 'other' : p.itemType)
const categoryLabel = (value: string) =>
  value === 'other' ? t('sceneryManager.categoryOther') : t('management.' + value)
interface Row {
  key: string
  name: string
  pack?: SkunkPack
  members: SkunkProduct[]
}
const rows = computed(() => {
  const query = search.value.trim().toLowerCase()
  const packs = new Map(catalog.inventory.packs.map((p) => [p.id, p]))
  const grouped = new Map<string, Row>()
  for (const p of catalog.inventory.addons) {
    const pack = p.pack ? packs.get(p.pack) : undefined
    const key = pack ? 'pack:' + pack.id : productKey(p)
    const row = grouped.get(key) ?? { key, name: pack?.name ?? p.displayName, pack, members: [] }
    row.members.push(p)
    grouped.set(key, row)
  }
  return [...grouped.values()]
    .filter(
      (row) =>
        (!kind.value || row.members.some((p) => category(p) === kind.value)) &&
        (!query ||
          [row.name, ...row.members.flatMap((p) => [p.displayName, p.folderName, p.member])].some(
            (s) => s?.toLowerCase().includes(query),
          )),
    )
    .sort((a, b) => {
      if (sort.value === 'status') {
        const diff = priority.indexOf(rowStatus(a)) - priority.indexOf(rowStatus(b))
        if (diff) return diff
      }
      if (sort.value === 'type') {
        const diff = rowType(a).localeCompare(rowType(b))
        if (diff) return diff
      }
      return a.name.localeCompare(b.name)
    })
})
const visible = computed(() =>
  updatesOnly.value
    ? rows.value.filter(
        (r) =>
          r.pack?.missing.length ||
          r.members.some((p) =>
            [
              'ready',
              'available',
              'deleteOnly',
              'versionOnly',
              'checking',
              'updating',
              'waiting',
              'updated',
            ].includes(catalog.status(p)),
          ),
      )
    : rows.value,
)
const checkTargets = computed(() => rows.value.flatMap((r) => r.members).filter(catalog.canCheck))
const updateTargets = computed(() =>
  visible.value.flatMap((r) => r.members).filter(catalog.eligible),
)

const progress = ref<AddonUpdateProgressEvent>()
function planDetails(p: SkunkProduct) {
  const status = catalog.status(p)
  const event = progress.value
  if (
    (status === 'updating' || status === 'waiting') &&
    event?.itemType === p.itemType &&
    event.folderName === p.folderName &&
    event.totalUnits
  ) {
    return [event.processedUnits + '/' + event.totalUnits, event.currentFile]
      .filter(Boolean)
      .join(' · ')
  }
  const result = catalog.results[productKey(p)]
  if (!result || !['available', 'ready', 'versionOnly', 'deleteOnly'].includes(status)) return ''
  const parts = []
  if (result.version && result.version !== p.version) parts.push('→ ' + result.version)
  if (result.downloads) {
    parts.push(t('management.estimatedDownload') + ' (' + result.downloads + ')')
    if (result.bytes)
      parts.push(
        new Intl.NumberFormat(locale.value, { style: 'unit', unit: 'byte' }).format(result.bytes),
      )
  }
  if (result.deletions) parts.push(t('management.filesToDelete') + ' (' + result.deletions + ')')
  return parts.join(' · ')
}

function rowStatus(row: Row) {
  return priority.find((s) => row.members.some((p) => catalog.status(p) === s)) ?? 'unchecked'
}
function rowType(row: Row) {
  return row.pack ? t('skunk.pack') : categoryLabel(category(row.members[0]))
}
function rowVersion(row: Row) {
  const versions = new Set(row.members.map((p) => p.version))
  return versions.size === 1 ? row.members[0].version || '—' : t('skunk.mixed')
}
function toggle(row: Row) {
  if (expanded.value.has(row.key)) expanded.value.delete(row.key)
  else expanded.value.add(row.key)
}
function openMember(p: SkunkProduct) {
  drawer.openTask({
    itemType: p.itemType,
    folderName: p.folderName,
    displayName: p.displayName,
    initialLocalVersion: p.version ?? undefined,
    updateProvider: 'skunkcrafts',
  })
}
async function change(command: string, args: Record<string, unknown>) {
  if (!isCurrentRoot() || busy.value) return
  mutating.value = true
  try {
    await invoke(command, { xplanePath, ...args })
    if (isCurrentRoot()) await catalog.reload()
  } catch (e) {
    if (isCurrentRoot()) toast.error(String(e))
  } finally {
    mutating.value = false
  }
}
function confirmMember(pack: SkunkPack, member: SkunkMember) {
  modal.showConfirm({
    title: t('skunk.createMember'),
    message: t('skunk.confirmMember', { name: member.id, folder: member.folder }),
    confirmText: t('skunk.createMember'),
    cancelText: t('common.cancel'),
    type: 'warning',
    onConfirm: () => void change('create_skunk_pack_member', { pack: pack.id, member }),
    onCancel: () => {},
  })
}
function confirmChannelRemoval(p: SkunkProduct) {
  const channel = p.selectedChannel
  if (!channel || busy.value || !isCurrentRoot()) return
  modal.showConfirm({
    title: t('management.removeChannel'),
    message: t('management.removeChannelPrompt', { channel }),
    confirmText: t('common.confirm'),
    cancelText: t('common.cancel'),
    type: 'warning',
    onConfirm: () =>
      void change('remove_skunk_channel', {
        itemType: p.itemType,
        folderName: p.folderName,
        channel,
      }),
    onCancel: () => {},
  })
}
async function addFolder() {
  try {
    const folder = await open({ directory: true, multiple: false })
    if (folder && isCurrentRoot()) await change('set_skunk_custom_folder', { folder, add: true })
  } catch (e) {
    if (isCurrentRoot()) toast.error(String(e))
  }
}
function locallyLocked(p: SkunkProduct) {
  return (
    (p.itemType === 'aircraft' || p.itemType === 'plugin' || p.itemType === 'scenery') &&
    locks.isLocked(p.itemType, p.folderName)
  )
}
async function online(p: SkunkProduct) {
  if (busy.value || !isCurrentRoot()) return
  mutating.value = true
  const enabled = p.disabled
  try {
    await invoke('set_skunk_online', {
      xplanePath,
      itemType: p.itemType,
      folderName: p.folderName,
      enabled,
    })
    // Aircraft and native plugin locks share the official disabled flag in Management.
    if (p.itemType === 'aircraft' || p.itemType === 'plugin')
      await locks.setLocked(p.itemType, p.folderName, !enabled, xplanePath)
    if (isCurrentRoot()) {
      delete catalog.results[productKey(p)]
      await catalog.reload()
    }
  } catch (e) {
    if (isCurrentRoot()) toast.error(String(e))
  } finally {
    mutating.value = false
  }
}
watch(
  () => drawer.show,
  (shown, wasShown) => {
    if (wasShown && !shown && isCurrentRoot() && !catalog.busy) void catalog.reload()
  },
)
let stopProgress: UnlistenFn | undefined
onMounted(async () => {
  if (isCurrentRoot()) {
    void catalog.reload()
    void catalog.loadStartup().catch((e) => toast.error(String(e)))
    const stop = await listen<AddonUpdateProgressEvent>('addon-update-progress', ({ payload }) => {
      if (
        isCurrentRoot() &&
        payload.xplanePath === xplanePath &&
        payload.rootGeneration === generation &&
        payload.stage === 'install'
      )
        progress.value = payload
    })
    if (isCurrentRoot()) stopProgress = stop
    else stop()
  }
})
onBeforeUnmount(() => stopProgress?.())
</script>

<template>
  <section class="flex min-h-0 flex-1 flex-col gap-3 text-sm">
    <div class="flex flex-wrap items-center gap-2">
      <input
        v-model="search"
        type="search"
        class="field min-w-32 flex-1"
        :aria-label="t('management.searchPlaceholder')"
        :placeholder="t('management.searchPlaceholder')"
      />
      <select v-model="kind" class="field" :aria-label="t('skunk.type')">
        <option value="">{{ t('management.showAll') }}</option>
        <option v-for="k in ['aircraft', 'scenery', 'plugin', 'other']" :key="k" :value="k">
          {{ categoryLabel(k) }}
        </option>
      </select>
      <select v-model="sort" class="field" :aria-label="t('skunk.sort')">
        <option value="name">{{ t('skunk.byName') }}</option>
        <option value="status">{{ t('gatewayManager.status') }}</option>
        <option value="type">{{ t('skunk.type') }}</option>
      </select>
      <label class="flex items-center gap-1.5"
        ><input v-model="updatesOnly" type="checkbox" />{{
          t('management.filterUpdatesOnly')
        }}</label
      >
    </div>
    <div class="flex flex-wrap items-center gap-2">
      <button class="action" :disabled="busy" @click="catalog.reload">
        {{ t('gatewayManager.refresh') }}
      </button>
      <button class="action" :disabled="busy" @click="addFolder">{{ t('skunk.addFolder') }}</button>
      <button
        class="action"
        :disabled="busy || !checkTargets.length"
        @click="catalog.run(checkTargets, false)"
      >
        {{ t('management.checkUpdates') }}
      </button>
      <button
        class="primary"
        :disabled="busy || !updateTargets.length"
        @click="catalog.run(updateTargets, true)"
      >
        {{ t('management.updateAll') }} ({{ updateTargets.length }})
      </button>
      <button v-if="catalog.busy" class="action" @click="catalog.cancel">
        {{ t('common.cancel') }}
      </button>
      <label class="ms-auto flex items-center gap-2 text-xs"
        >{{ t('skunk.startup') }}
        <select
          class="field"
          :value="catalog.startup"
          @change="
            catalog
              .setStartup(($event.target as HTMLSelectElement).value as typeof catalog.startup)
              .catch((e) => toast.error(String(e)))
          "
        >
          <option value="manual">{{ t('skunk.manual') }}</option>
          <option value="check">{{ t('skunk.autoCheck') }}</option>
          <option value="update">{{ t('skunk.autoUpdate') }}</option>
        </select>
      </label>
    </div>
    <p v-if="catalog.error" role="alert" class="text-red-600">{{ catalog.error }}</p>
    <details
      v-if="catalog.inventory.customFolders.length || catalog.inventory.warnings.length"
      class="text-xs text-gray-600 dark:text-gray-300"
    >
      <summary class="cursor-pointer">{{ t('skunk.foldersAndWarnings') }}</summary>
      <div
        v-for="folder in catalog.inventory.customFolders"
        :key="folder"
        class="mt-1 flex items-center gap-2"
      >
        <span class="break-all">{{ folder }}</span
        ><button
          class="link"
          :disabled="busy"
          @click="change('set_skunk_custom_folder', { folder, add: false })"
        >
          {{ t('skunk.forget') }}
        </button>
      </div>
      <p v-for="warning in catalog.inventory.warnings" :key="warning">{{ warning }}</p>
    </details>
    <div class="min-h-0 overflow-y-auto">
      <p v-if="!visible.length" class="py-6 text-center text-gray-500">
        {{ catalog.loading ? t('common.loading') : t('management.noItems') }}
      </p>
      <article
        v-for="row in visible"
        :key="row.key"
        class="mb-2 rounded-lg border border-gray-200 bg-white dark:border-gray-700 dark:bg-gray-800"
      >
        <button
          class="flex w-full items-center gap-3 px-3 py-2 text-start"
          :aria-expanded="expanded.has(row.key)"
          @click="toggle(row)"
        >
          <span class="min-w-0 flex-1"
            ><strong class="block truncate">{{ row.name }}</strong
            ><small class="text-gray-500 dark:text-gray-400"
              >{{ rowType(row) }} ·
              {{ row.pack ? row.members.length : row.members[0].channel }}
              <template v-if="row.pack?.missing.length">
                · {{ t('skunk.missing') }} ({{ row.pack.missing.length }})</template
              ></small
            ></span
          >
          <span>{{ rowVersion(row) }}</span
          ><span class="max-w-48 text-xs">{{ t(labels[rowStatus(row)]) }}</span>
          <span aria-hidden="true">{{ expanded.has(row.key) ? '▾' : '▸' }}</span>
        </button>
        <div
          v-if="expanded.has(row.key)"
          class="space-y-2 border-t border-gray-200 p-3 dark:border-gray-700"
        >
          <div v-if="row.pack" class="flex flex-wrap gap-2">
            <button
              class="action"
              :disabled="busy || !row.members.some(catalog.canCheck)"
              @click="catalog.run(row.members, false)"
            >
              {{ t('skunk.checkPack') }}
            </button>
            <button
              class="action"
              :disabled="busy || !row.members.some(catalog.eligible)"
              @click="catalog.run(row.members, true)"
            >
              {{ t('skunk.updatePack') }}
            </button>
          </div>
          <div
            v-for="p in row.members"
            :key="productKey(p)"
            class="flex flex-wrap items-center gap-3"
          >
            <div class="min-w-32 flex-1">
              <strong v-if="row.pack">{{ p.displayName }} · {{ p.version || '—' }}</strong>
              <p class="break-all font-mono text-xs">{{ p.folderName }}</p>
              <small v-if="row.pack">{{ p.channel }} · {{ t(labels[catalog.status(p)]) }}</small>
              <p v-if="planDetails(p)" class="text-xs text-gray-600 dark:text-gray-300">
                {{ planDetails(p) }}
              </p>
              <p
                v-if="p.configError || catalog.results[productKey(p)]?.message"
                class="break-words text-xs text-red-600"
              >
                {{ p.configError || catalog.results[productKey(p)]?.message }}
              </p>
            </div>
            <label class="flex items-center gap-1.5 text-xs"
              ><input
                type="checkbox"
                :checked="!p.disabled"
                :disabled="
                  busy ||
                  !!p.configError ||
                  (locallyLocked(p) && (!p.disabled || p.itemType === 'scenery'))
                "
                @change="online(p)"
              />{{ t('skunk.online') }}</label
            >
            <button class="action" :disabled="busy || locallyLocked(p)" @click="openMember(p)">
              {{ t('gatewayManager.details') }}
            </button>
            <button
              v-if="p.selectedChannel"
              class="link text-xs"
              :disabled="busy || locallyLocked(p)"
              @click="confirmChannelRemoval(p)"
            >
              {{ t('management.removeChannel') }} · {{ p.selectedChannel }}
            </button>
            <SkunkInstalledNotes
              v-if="!p.configError"
              :item-type="p.itemType"
              :folder-name="p.folderName"
              :revision="catalog.status(p)"
            />
          </div>
          <div
            v-for="m in row.pack?.missing"
            :key="m.id"
            class="flex flex-wrap items-center justify-between gap-2"
          >
            <span
              >{{ t('skunk.missing') }} · {{ m.id }}
              <small class="font-mono">{{ m.folder }}</small></span
            >
            <button class="action" :disabled="busy" @click="row.pack && confirmMember(row.pack, m)">
              {{ t('skunk.createMember') }}
            </button>
          </div>
        </div>
      </article>
    </div>
  </section>
</template>

<style scoped>
@reference "../style.css";
.field,
.action {
  @apply rounded-md border border-gray-300 bg-white px-2.5 py-1.5 dark:border-gray-600 dark:bg-gray-800;
}
.action:hover:enabled {
  @apply border-blue-400 text-blue-600 dark:text-blue-300;
}
.primary {
  @apply rounded-md bg-blue-600 px-3 py-1.5 font-medium text-white hover:bg-blue-700;
}
.link {
  @apply text-blue-600 hover:underline dark:text-blue-300;
}
button:disabled {
  @apply cursor-not-allowed opacity-50;
}
</style>
