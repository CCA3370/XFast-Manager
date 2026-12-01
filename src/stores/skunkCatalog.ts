import { defineStore } from 'pinia'
import { ref, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { useAppStore } from './app'
import { useLockStore } from './lock'
import { useManagementStore } from './management'
import {
  addonDownloadItemKey,
  addonUpdateItemKey,
  patchChangeAffectsProduct,
} from '@/utils/addonUpdatePreferences'
import { summarizeSkunkPlan, type SkunkPlanStatus } from '@/utils/skunkPlan'
import { getItem, saveSettings } from '@/services/storage'
import { rootStorageKey, xplanePathKey } from '@/utils/xplaneStorage'
import type {
  AddonUpdatableItemType,
  AddonUpdateOptions,
  SkunkInventory,
  SkunkProduct,
} from '@/types'

export type SkunkStatus =
  | 'unchecked'
  | 'checking'
  | SkunkPlanStatus
  | 'updated'
  | 'disabled'
  | 'failed'
  | 'updating'
  | 'waiting'
  | 'cancelled'
type RunningChoice = AddonUpdateOptions['runningAction']
type Startup = 'manual' | 'check' | 'update'
const startupKey = (root: string) => rootStorageKey('skunkStartup', xplanePathKey(root))
const empty = (): SkunkInventory => ({ addons: [], packs: [], customFolders: [], warnings: [] })
export const productKey = (p: SkunkProduct) => addonUpdateItemKey(p.itemType, p.folderName)

export const useSkunkCatalogStore = defineStore('skunkCatalog', () => {
  const app = useAppStore()
  const locks = useLockStore()
  const manager = useManagementStore()
  const inventory = ref<SkunkInventory>(empty())
  type Result = Partial<Omit<ReturnType<typeof summarizeSkunkPlan>, 'status'>> & {
    status: SkunkStatus
    message?: string
  }
  const results = ref<Record<string, Result>>({})
  const loading = ref(false)
  const busy = ref(false)
  const error = ref('')
  const runningCount = ref(0)
  const startup = ref<Startup>('manual')
  let answer: ((choice: RunningChoice) => void) | undefined
  let scanNumber = 0
  let active: { root: string; product?: SkunkProduct; stopped: boolean } | undefined

  function idleProductKey(item: { itemType: AddonUpdatableItemType; folderName: string }) {
    const root = app.captureXplaneContext().path
    const key = addonDownloadItemKey(root, item.itemType, item.folderName)
    const running = active?.product
    if (running && addonDownloadItemKey(root, running.itemType, running.folderName) === key) return
    const product = inventory.value.addons.find(
      (p) => addonDownloadItemKey(root, p.itemType, p.folderName) === key,
    )
    return product && productKey(product)
  }

  watch(
    () => manager.lastAddonDownloadChange,
    (change) => {
      if (!change) return
      const key = idleProductKey(change)
      if (key) delete results.value[key]
    },
    { flush: 'sync' },
  )

  watch(
    () => manager.lastAircraftPatchChange,
    (change) => {
      if (!change) return
      const activeKey = active?.product && productKey(active.product)
      for (const product of inventory.value.addons) {
        if (
          productKey(product) !== activeKey &&
          patchChangeAffectsProduct(product.itemType, product.folderName, change.folderName)
        )
          delete results.value[productKey(product)]
      }
    },
    { flush: 'sync' },
  )

  watch(
    () => manager.lastSkunkOperation,
    (operation) => {
      if (!operation) return
      const key = idleProductKey(operation)
      if (key) results.value[key] = operation.result
    },
    { flush: 'sync' },
  )

  function choose(choice?: RunningChoice) {
    answer?.(choice)
    answer = undefined
    runningCount.value = 0
  }

  async function cancel() {
    const job = active
    if (!job) return
    job.stopped = true
    choose()
    if (job.product) {
      const { itemType, folderName } = job.product
      await invoke('cancel_skunk_operation', { xplanePath: job.root, itemType, folderName })
    }
  }

  watch(
    () => app.xplaneGeneration,
    () => {
      void cancel().catch(() => {})
      active = undefined
      busy.value = false
      loading.value = false
      scanNumber++
      inventory.value = empty()
      startup.value = 'manual'
      results.value = {}
      error.value = ''
    },
    { flush: 'sync' },
  )

  async function reload() {
    const root = app.captureXplaneContext()
    if (!root.path) return
    const serial = ++scanNumber
    loading.value = true
    error.value = ''
    try {
      const data = await invoke<SkunkInventory>('scan_skunk_addons', { xplanePath: root.path })
      if (!root.isCurrent() || serial !== scanNumber) return
      const previous = new Map(inventory.value.addons.map((p) => [productKey(p), p]))
      for (const p of data.addons) {
        const key = productKey(p)
        const old = previous.get(key)
        if (
          !old ||
          old.configError !== p.configError ||
          old.disabled !== p.disabled ||
          old.channel !== p.channel ||
          (old.version !== p.version && results.value[key]?.status !== 'updated')
        )
          delete results.value[key]
        previous.delete(key)
      }
      for (const key of previous.keys()) delete results.value[key]
      inventory.value = data
    } catch (e) {
      if (root.isCurrent() && serial === scanNumber) error.value = String(e)
    } finally {
      if (root.isCurrent() && serial === scanNumber) loading.value = false
    }
  }

  function status(product: SkunkProduct): SkunkStatus {
    if (product.configError) return 'failed'
    const type = product.itemType
    if (
      product.disabled ||
      ((type === 'plugin' || type === 'scenery' || type === 'aircraft') &&
        locks.isLocked(type, product.folderName))
    )
      return 'disabled'
    return results.value[productKey(product)]?.status ?? 'unchecked'
  }

  function eligible(product: SkunkProduct) {
    return ['available', 'ready', 'versionOnly', 'deleteOnly', 'unchecked', 'cancelled'].includes(
      status(product),
    )
  }

  function canCheck(product: SkunkProduct) {
    return !product.configError && status(product) !== 'disabled'
  }

  async function run(products: SkunkProduct[], update: boolean) {
    const root = app.captureXplaneContext()
    if (!root.path || busy.value) return
    const targets = products.filter(update ? eligible : canCheck)
    if (!targets.length) return
    const job: NonNullable<typeof active> = { root: root.path, stopped: false }
    active = job
    busy.value = true
    let choice: RunningChoice
    try {
      for (const [index, p] of targets.entries()) {
        if (job.stopped || !root.isCurrent()) break
        job.product = p
        const set = (value: SkunkStatus, message?: string) => {
          if (root.isCurrent()) results.value[productKey(p)] = { status: value, message }
        }
        try {
          set('checking')
          const plan = await manager.buildAddonUpdatePlan(p.itemType, p.folderName)
          if (job.stopped || !root.isCurrent()) {
            set('cancelled')
            break
          }
          results.value[productKey(p)] = summarizeSkunkPlan(plan)
          if (plan.remoteLocked || !plan.hasUpdate || !update) continue
          const install = () =>
            manager.executeAddonUpdate(
              p.itemType,
              p.folderName,
              {
                expectedSkunkModule: plan.remoteModule,
                runningAction: choice,
              },
              false,
            )
          set(choice === 'wait' ? 'waiting' : 'updating')
          try {
            await install()
          } catch (e) {
            if (!String(e).includes('SKUNK_XPLANE_RUNNING') || job.stopped || !root.isCurrent())
              throw e
            runningCount.value = targets.length - index
            choice = await new Promise<RunningChoice>((resolve) => {
              answer = resolve
            })
            if (!choice || !root.isCurrent()) {
              set('cancelled')
              break
            }
            set(choice === 'wait' ? 'waiting' : 'updating')
            await install()
          }
          set('updated')
        } catch (e) {
          set(job.stopped ? 'cancelled' : 'failed', String(e))
        }
      }
    } finally {
      if (active === job) {
        active = undefined
        choose()
        await reload()
        if (root.isCurrent()) busy.value = false
      }
    }
  }

  async function loadStartup() {
    const root = app.captureXplaneContext()
    if (!root.path) return
    const saved = await getItem<Startup>(startupKey(root.path))
    if (root.isCurrent()) startup.value = saved === 'check' || saved === 'update' ? saved : 'manual'
  }
  async function setStartup(value: Startup) {
    const root = app.captureXplaneContext()
    if (!root.path) return
    await saveSettings({ [startupKey(root.path)]: value })
    if (root.isCurrent()) startup.value = value
  }
  async function onStartup() {
    const root = app.captureXplaneContext()
    await loadStartup()
    if (!root.isCurrent() || startup.value === 'manual') return
    await reload()
    if (root.isCurrent() && !error.value)
      await run(inventory.value.addons, startup.value === 'update')
  }

  return {
    inventory,
    results,
    loading,
    busy,
    error,
    runningCount,
    status,
    eligible,
    canCheck,
    reload,
    run,
    choose,
    cancel,
    startup,
    loadStartup,
    setStartup,
    onStartup,
  }
})
