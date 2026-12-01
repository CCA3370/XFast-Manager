<!-- Main App Component -->
<template>
  <div
    class="app-container transition-colors duration-300 text-gray-900 dark:text-gray-100 font-sans selection:bg-blue-500/30"
  >
    <!-- Navbar -->
    <nav class="fixed top-0 left-0 w-full z-50 transition-all duration-300">
      <div
        class="absolute inset-0 bg-white/70 dark:bg-gray-900/70 backdrop-blur-xl border-b border-gray-200/50 dark:border-white/5 shadow-sm dark:shadow-2xl transition-colors duration-300"
      ></div>

      <div class="relative w-full px-4 sm:px-6">
        <div class="w-full">
          <!-- Primary row -->
          <div ref="primaryNavViewport" class="flex h-10 items-center gap-3">
            <div v-if="!isOnboardingRoute" class="min-w-0 flex-1 overflow-hidden">
              <div class="flex items-center gap-1 whitespace-nowrap">
                <template v-for="item in primaryVisibleNavItems" :key="`primary-${item.id}`">
                  <div v-if="item.id === 'management'" class="relative flex items-center">
                    <router-link
                      :to="item.to"
                      class="relative px-2.5 py-1.5 rounded-lg group overflow-hidden transition-all duration-300"
                      :class="navLinkClass(item)"
                      @click="handleNavItemClick(item.id)"
                    >
                      <div
                        class="absolute inset-0 bg-blue-50 dark:bg-white/10 rounded-lg transition-all duration-300 transform origin-left"
                        :class="navLinkBackgroundClass(item)"
                      ></div>
                      <span class="relative flex items-center space-x-1 text-sm font-medium z-10">
                        <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                          <path
                            v-for="(path, index) in item.iconPaths"
                            :key="`${item.id}-icon-${index}`"
                            stroke-linecap="round"
                            stroke-linejoin="round"
                            stroke-width="2"
                            :d="path"
                          ></path>
                        </svg>
                        <AnimatedText>{{ item.label }}</AnimatedText>
                      </span>
                    </router-link>
                  </div>

                  <router-link
                    v-else
                    :to="item.to"
                    class="relative px-2.5 py-1.5 rounded-lg group overflow-hidden transition-all duration-300"
                    :class="navLinkClass(item)"
                    @click="handleNavItemClick(item.id)"
                  >
                    <div
                      class="absolute inset-0 bg-blue-50 dark:bg-white/10 rounded-lg transition-all duration-300 transform origin-left"
                      :class="navLinkBackgroundClass(item)"
                    ></div>
                    <span class="relative flex items-center space-x-1 text-sm font-medium z-10">
                      <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                        <path
                          v-for="(path, index) in item.iconPaths"
                          :key="`${item.id}-icon-${index}`"
                          stroke-linecap="round"
                          stroke-linejoin="round"
                          stroke-width="2"
                          :d="path"
                        ></path>
                      </svg>
                      <AnimatedText>{{ item.label }}</AnimatedText>
                      <span
                        v-if="item.id === 'doctor' && doctorNavBadge"
                        class="min-w-4 rounded-full px-1 py-0.5 text-center text-[9px] font-bold leading-none"
                        :class="doctorNavBadge.className"
                        :title="doctorNavBadge.label"
                      >
                        {{ doctorNavBadge.text }}
                      </span>
                    </span>
                  </router-link>
                </template>

                <button
                  v-if="hasOverflowNav"
                  class="relative px-2.5 py-1.5 rounded-lg group overflow-hidden transition-all duration-300 text-gray-600 dark:text-gray-400 hover:text-blue-600 dark:hover:text-white"
                  :title="moreNavLabel"
                  @click="navExpanded = !navExpanded"
                >
                  <div
                    class="absolute inset-0 bg-blue-50 dark:bg-white/10 rounded-lg transition-all duration-300 transform origin-left"
                    :class="
                      navExpanded
                        ? 'scale-x-100 opacity-100'
                        : 'scale-x-0 opacity-0 group-hover:scale-x-100 group-hover:opacity-50'
                    "
                  ></div>
                  <span class="relative flex items-center space-x-1 text-sm font-medium z-10">
                    <svg
                      class="w-4 h-4 transition-transform duration-300"
                      :class="navExpanded ? 'rotate-180' : ''"
                      fill="none"
                      stroke="currentColor"
                      viewBox="0 0 24 24"
                    >
                      <path
                        stroke-linecap="round"
                        stroke-linejoin="round"
                        stroke-width="2"
                        d="M19 9l-7 7-7-7"
                      />
                    </svg>
                    <AnimatedText>{{ moreNavLabel }}</AnimatedText>
                  </span>
                </button>
              </div>
            </div>

            <div ref="primaryNavActions" class="ml-auto flex flex-none items-center">
              <div
                v-if="!isOnboardingRoute"
                class="mx-[clamp(0.75rem,2vw,1.5rem)] h-5 w-px bg-gray-200 dark:bg-white/10 transition-colors"
              ></div>

              <div class="flex items-center gap-1">
                <button
                  class="relative p-1.5 rounded-lg group overflow-hidden transition-all duration-300"
                  :class="
                    $route.path === '/feedback'
                      ? 'text-blue-600 dark:text-white'
                      : 'text-gray-600 dark:text-gray-400 hover:text-blue-600 dark:hover:text-white'
                  "
                  :title="$t('feedback.navTitle')"
                  @click="handleFeedbackClick"
                >
                  <div
                    class="absolute inset-0 bg-blue-50 dark:bg-white/10 rounded-lg transition-all duration-300 transform origin-center"
                    :class="
                      $route.path === '/feedback'
                        ? 'scale-100 opacity-100'
                        : 'scale-0 opacity-0 group-hover:scale-100 group-hover:opacity-50'
                    "
                  ></div>
                  <span class="relative flex items-center z-10">
                    <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                      <path
                        stroke-linecap="round"
                        stroke-linejoin="round"
                        stroke-width="2"
                        d="M8 10h8M8 14h5M7 3h10a2 2 0 012 2v14l-4-2-4 2-4-2-4 2V5a2 2 0 012-2z"
                      />
                    </svg>
                  </span>
                </button>
                <!-- Sponsor button (always visible; zh opens modal, others open Patreon) -->
                <button
                  class="relative p-1.5 rounded-lg group overflow-hidden transition-all duration-300 text-gray-600 dark:text-gray-400 hover:text-pink-500 dark:hover:text-pink-400"
                  :title="$t('sponsor.title')"
                  @click="onSponsorClick"
                >
                  <div
                    class="absolute inset-0 bg-pink-50 dark:bg-pink-500/10 rounded-lg transition-all duration-300 transform origin-center scale-0 opacity-0 group-hover:scale-100 group-hover:opacity-50"
                  ></div>
                  <span class="relative flex items-center z-10">
                    <svg class="w-4 h-4 sponsor-heartbeat" fill="currentColor" viewBox="0 0 24 24">
                      <path
                        d="M12 21.35l-1.45-1.32C5.4 15.36 2 12.28 2 8.5 2 5.42 4.42 3 7.5 3c1.74 0 3.41.81 4.5 2.09C13.09 3.81 14.76 3 16.5 3 19.58 3 22 5.42 22 8.5c0 3.78-3.4 6.86-8.55 11.54L12 21.35z"
                      />
                    </svg>
                  </span>
                </button>
                <!-- Always on top button -->
                <button
                  class="relative p-1.5 rounded-lg group overflow-hidden transition-all duration-300"
                  :class="
                    isAlwaysOnTop
                      ? 'text-blue-600 dark:text-blue-400'
                      : 'text-gray-600 dark:text-gray-400 hover:text-blue-600 dark:hover:text-white'
                  "
                  :title="isAlwaysOnTop ? 'Unpin window' : 'Pin window on top'"
                  @click="toggleAlwaysOnTop"
                >
                  <div
                    class="absolute inset-0 bg-blue-50 dark:bg-white/10 rounded-lg transition-all duration-300 transform origin-center"
                    :class="
                      isAlwaysOnTop
                        ? 'scale-100 opacity-100'
                        : 'scale-0 opacity-0 group-hover:scale-100 group-hover:opacity-50'
                    "
                  ></div>
                  <span class="relative flex items-center z-10">
                    <!-- Pin icon -->
                    <svg
                      class="w-4 h-4"
                      fill="none"
                      stroke="currentColor"
                      viewBox="0 0 24 24"
                      stroke-width="2"
                    >
                      <path
                        v-if="isAlwaysOnTop"
                        stroke-linecap="round"
                        stroke-linejoin="round"
                        d="M5 5a2 2 0 012-2h10a2 2 0 012 2v16l-7-3.5L5 21V5z"
                        fill="currentColor"
                      />
                      <path
                        v-else
                        stroke-linecap="round"
                        stroke-linejoin="round"
                        d="M5 5a2 2 0 012-2h10a2 2 0 012 2v16l-7-3.5L5 21V5z"
                      />
                    </svg>
                  </span>
                </button>
                <ThemeSwitcher />
                <LanguageSwitcher />
              </div>
            </div>
          </div>
        </div>
        <div
          v-if="!isOnboardingRoute && hasOverflowNav"
          class="overflow-hidden transition-all duration-300 ease-in-out"
          :style="{ maxHeight: navExpanded ? `${overflowNavHeight}px` : '0px' }"
        >
          <div
            ref="overflowNavContent"
            class="flex flex-wrap items-start content-start gap-1 whitespace-nowrap py-1"
          >
            <template v-for="item in overflowNavItems" :key="`overflow-${item.id}`">
              <div v-if="item.id === 'management'" class="relative flex items-center">
                <router-link
                  :to="item.to"
                  class="relative px-2.5 py-1.5 rounded-lg group overflow-hidden transition-all duration-300"
                  :class="navLinkClass(item)"
                  @click="handleOverflowNavItemClick(item.id)"
                >
                  <div
                    class="absolute inset-0 bg-blue-50 dark:bg-white/10 rounded-lg transition-all duration-300 transform origin-left"
                    :class="navLinkBackgroundClass(item)"
                  ></div>
                  <span class="relative flex items-center space-x-1 text-sm font-medium z-10">
                    <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                      <path
                        v-for="(path, index) in item.iconPaths"
                        :key="`${item.id}-overflow-icon-${index}`"
                        stroke-linecap="round"
                        stroke-linejoin="round"
                        stroke-width="2"
                        :d="path"
                      ></path>
                    </svg>
                    <AnimatedText>{{ item.label }}</AnimatedText>
                  </span>
                </router-link>
              </div>

              <router-link
                v-else
                :to="item.to"
                class="relative px-2.5 py-1.5 rounded-lg group overflow-hidden transition-all duration-300"
                :class="navLinkClass(item)"
                @click="handleOverflowNavItemClick(item.id)"
              >
                <div
                  class="absolute inset-0 bg-blue-50 dark:bg-white/10 rounded-lg transition-all duration-300 transform origin-left"
                  :class="navLinkBackgroundClass(item)"
                ></div>
                <span class="relative flex items-center space-x-1 text-sm font-medium z-10">
                  <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path
                      v-for="(path, index) in item.iconPaths"
                      :key="`${item.id}-overflow-icon-${index}`"
                      stroke-linecap="round"
                      stroke-linejoin="round"
                      stroke-width="2"
                      :d="path"
                    ></path>
                  </svg>
                  <AnimatedText>{{ item.label }}</AnimatedText>
                  <span
                    v-if="item.id === 'doctor' && doctorNavBadge"
                    class="min-w-4 rounded-full px-1 py-0.5 text-center text-[9px] font-bold leading-none"
                    :class="doctorNavBadge.className"
                    :title="doctorNavBadge.label"
                  >
                    {{ doctorNavBadge.text }}
                  </span>
                </span>
              </router-link>
            </template>
          </div>
        </div>

        <div class="nav-measurements" aria-hidden="true">
          <div class="flex items-center gap-1 whitespace-nowrap">
            <div
              v-for="item in allNavItems"
              :key="`measure-${item.id}`"
              :ref="(el) => setNavMeasureRef(item.id, el)"
            >
              <div class="relative px-2.5 py-1.5 rounded-lg text-gray-600 dark:text-gray-400">
                <span class="relative flex items-center space-x-1 text-sm font-medium z-10">
                  <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path
                      v-for="(path, index) in item.iconPaths"
                      :key="`${item.id}-measure-icon-${index}`"
                      stroke-linecap="round"
                      stroke-linejoin="round"
                      stroke-width="2"
                      :d="path"
                    ></path>
                  </svg>
                  <span>{{ item.label }}</span>
                  <span
                    v-if="item.id === 'doctor' && doctorNavBadge"
                    class="min-w-4 rounded-full px-1 py-0.5 text-center text-[9px] font-bold leading-none"
                    :class="doctorNavBadge.className"
                  >
                    {{ doctorNavBadge.text }}
                  </span>
                </span>
              </div>
            </div>

            <div :ref="(el) => setNavMeasureRef('more', el)">
              <div class="relative px-2.5 py-1.5 rounded-lg text-gray-600 dark:text-gray-400">
                <span class="relative flex items-center space-x-1 text-sm font-medium z-10">
                  <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path
                      stroke-linecap="round"
                      stroke-linejoin="round"
                      stroke-width="2"
                      d="M19 9l-7 7-7-7"
                    />
                  </svg>
                  <span>{{ moreNavLabel }}</span>
                </span>
              </div>
            </div>
          </div>
        </div>
      </div>
    </nav>

    <!-- Main Content -->
    <main
      :class="[
        'main-content',
        'flex-1',
        'min-h-0',
        'overflow-hidden',
        { 'hide-scrollbar': $route.path === '/' },
      ]"
      :style="{ paddingTop: mainContentPaddingTop }"
    >
      <div class="h-full overflow-y-auto">
        <router-view v-slot="{ Component }">
          <transition :name="transitionName" mode="out-in">
            <component :is="Component" :key="installationViewKey" />
          </transition>
        </router-view>
      </div>
    </main>

    <!-- Global Components -->
    <ToastNotification />
    <ErrorModal />
    <ConfirmModal />
    <ContextMenu />
    <SponsorModal :show="showSponsor" @close="showSponsor = false" />
    <IssueUpdateModal />
    <UpdateChangelogModal />
    <StartupAdModal :ad="startupAd" @dismiss="dismissStartupAd" />
    <dialog
      ref="skunkPrompt"
      aria-labelledby="skunk-running-title"
      class="m-auto max-w-md rounded-xl border border-gray-300 bg-white p-5 text-gray-900 shadow-xl backdrop:bg-black/50 dark:border-gray-600 dark:bg-gray-800 dark:text-gray-100"
      @cancel.prevent="skunkCatalog.choose()"
    >
      <h2 id="skunk-running-title" class="font-semibold">{{ t('management.skunkRunning') }}</h2>
      <p class="my-3 text-sm">{{ t('management.updateAll') }} ({{ skunkCatalog.runningCount }})</p>
      <div class="flex flex-wrap gap-3 text-sm">
        <button
          class="rounded bg-blue-600 px-3 py-2 text-white"
          @click="skunkCatalog.choose('wait')"
        >
          {{ t('management.skunkWhenClosed') }}
        </button>
        <button class="px-2 py-2" @click="skunkCatalog.choose('force')">
          {{ t('management.skunkUpdateAnyway') }}
        </button>
        <button class="px-2 py-2" @click="skunkCatalog.choose()">{{ t('common.cancel') }}</button>
      </div>
    </dialog>
    <FeedbackModal
      v-model:show="feedbackStore.showSubmitModal"
      @dirty-change="handleFeedbackDirtyChange"
      @submitted="handleFeedbackSubmitted"
    />
    <AddonUpdateDrawer
      :key="store.xplaneGeneration"
      v-model:show="addonDrawerVisible"
      :tasks="addonUpdateDrawerStore.tasks"
      :active-task-key="addonUpdateDrawerStore.activeTaskKey"
      @select-task="addonUpdateDrawerStore.selectTask"
      @updated="handleGlobalAddonUpdated"
    />
    <CommandPalette ref="commandPaletteRef" />
  </div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch, type ComponentPublicInstance } from 'vue'
import { useRouter, useRoute } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { useAppStore } from '@/stores/app'
import { useUpdateStore } from '@/stores/update'
import { useSceneryStore } from '@/stores/scenery'
import { useModalStore } from '@/stores/modal'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useFeedbackStore } from '@/stores/feedback'
import { useManagementStore } from '@/stores/management'
import { useAddonUpdateDrawerStore } from '@/stores/addonUpdateDrawer'
import { useSkunkCatalogStore } from '@/stores/skunkCatalog'
import { usePatchStore } from '@/stores/patch'
import { useContextMenu } from '@/composables/useContextMenu'
import { useCslStore } from '@/stores/csl'
import { useDoctorStore } from '@/stores/doctor'
import { listen } from '@tauri-apps/api/event'
import { invoke } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { syncLocaleToBackend } from '@/i18n'
import { logBasic, logDebug, logError } from '@/services/logger'
import ToastNotification from '@/components/ToastNotification.vue'
import LanguageSwitcher from '@/components/LanguageSwitcher.vue'
import ThemeSwitcher from '@/components/ThemeSwitcher.vue'
import AnimatedText from '@/components/AnimatedText.vue'
import ErrorModal from '@/components/ErrorModal.vue'
import ConfirmModal from '@/components/ConfirmModal.vue'
import ContextMenu from '@/components/ContextMenu.vue'
import SponsorModal from '@/components/SponsorModal.vue'
import IssueUpdateModal from '@/components/IssueUpdateModal.vue'
import UpdateChangelogModal from '@/components/UpdateChangelogModal.vue'
import StartupAdModal from '@/components/StartupAdModal.vue'
import FeedbackModal from '@/components/FeedbackModal.vue'
import AddonUpdateDrawer from '@/components/AddonUpdateDrawer.vue'
import CommandPalette from '@/components/CommandPalette.vue'
import { registerShortcut, type ShortcutEntry } from '@/composables/useKeyboardShortcuts'
import { useStartupAd } from '@/composables/useStartupAd'

const { t, locale } = useI18n()
const store = useAppStore()
const updateStore = useUpdateStore()
const sceneryStore = useSceneryStore()
const modalStore = useModalStore()
const issueTrackerStore = useIssueTrackerStore()
const feedbackStore = useFeedbackStore()
const managementStore = useManagementStore()
const addonUpdateDrawerStore = useAddonUpdateDrawerStore()
const skunkCatalog = useSkunkCatalogStore()
const skunkPrompt = ref<HTMLDialogElement>()
watch(
  () => skunkCatalog.runningCount,
  (count) => {
    if (count && !skunkPrompt.value?.open) skunkPrompt.value?.showModal()
    else if (!count) skunkPrompt.value?.close()
  },
)
const patchStore = usePatchStore()
const contextMenu = useContextMenu()
const cslStore = useCslStore()
const doctorStore = useDoctorStore()
const router = useRouter()
const route = useRoute()
const installationViewKey = computed(() =>
  route.path === '/settings' || route.path === '/map' ? undefined : store.xplaneGeneration,
)
const isOnboardingRoute = computed(() => route.path === '/onboarding')
let startupUpdateCheckDue = false
watch(isOnboardingRoute, checkForStartupUpdates)

function checkForStartupUpdates() {
  if (!startupUpdateCheckDue || isOnboardingRoute.value) return
  startupUpdateCheckDue = false
  void skunkCatalog.onStartup().catch((e) => logError(String(e), 'skunkcrafts'))
  if (updateStore.autoCheckEnabled) void updateStore.checkForUpdates(false)
}

const commandPaletteRef = ref<InstanceType<typeof CommandPalette> | null>(null)
const addonDrawerVisible = computed({
  get: () => addonUpdateDrawerStore.show,
  set: (visible: boolean) => {
    if (visible) {
      addonUpdateDrawerStore.show = true
      return
    }
    addonUpdateDrawerStore.clearTasks()
  },
})

// Always on top state
const isAlwaysOnTop = ref(false)
const showSponsor = ref(false)
const startupFilesChecked = ref(false)
const startupChangelogChecked = ref(false)
const {
  ad: startupAd,
  start: startStartupAd,
  dismiss: dismissStartupAd,
} = useStartupAd({
  locale: () => locale.value,
  canLoad: () => startupFilesChecked.value && route.matched.length > 0,
  canShow: () => startupChangelogChecked.value,
  blocked: () =>
    (route.matched.length > 0 && route.path !== '/') ||
    store.isAnalyzing ||
    store.isAnalyzeInProgress ||
    store.isInstalling ||
    store.isConfirmationOpen ||
    !!store.pendingCliArgs?.length ||
    store.showCompletion ||
    updateStore.isDownloading ||
    updateStore.showPostUpdateChangelog ||
    issueTrackerStore.pendingUpdates.length > 0 ||
    modalStore.errorModal.visible ||
    modalStore.confirmModal.visible ||
    showSponsor.value ||
    feedbackStore.showSubmitModal ||
    addonDrawerVisible.value ||
    !!commandPaletteRef.value?.visible,
})

function registerAppShortcut(entry: ShortcutEntry) {
  registerShortcut({
    ...entry,
    when: () => !startupAd.value && (entry.when?.() ?? true),
  })
}

// Sponsor button: Chinese locale opens the in-app modal; other locales open the Patreon shop.
function onSponsorClick() {
  if (locale.value === 'zh') {
    showSponsor.value = true
  } else {
    invoke('open_url', { url: 'https://www.patreon.com/cw/CCA_3370/shop' })
  }
}

// Nav expand state
type NavId =
  | 'home'
  | 'management'
  | 'flight-plans'
  | 'screenshots'
  | 'doctor'
  | 'activity'
  | 'disk-usage'
  | 'presets'
  | 'gateway'
  | 'airport-flatten'
  | 'csl'
  | 'settings'
type NavMeasureId = NavId | 'more'

interface NavItem {
  id: NavId
  to: string
  label: string
  active: boolean
  iconPaths: string[]
}

type NavUsageCounts = Partial<Record<NavId, number>>

const NAV_USAGE_STORAGE_KEY = 'xfast.navUsageCounts'
const DEFAULT_NAV_ORDER: NavId[] = [
  'home',
  'management',
  'flight-plans',
  'screenshots',
  'doctor',
  'activity',
  'disk-usage',
  'presets',
  'gateway',
  'airport-flatten',
  'csl',
  'settings',
]
const DEFAULT_NAV_ORDER_INDEX: Record<NavId, number> = DEFAULT_NAV_ORDER.reduce(
  (acc, id, index) => {
    acc[id] = index
    return acc
  },
  {} as Record<NavId, number>,
)

const NAV_GAP = 4
const PRIMARY_NAV_HEIGHT_PX = 40

const NAV_ICON_PATHS: Record<NavId, string[]> = {
  home: ['M4 16v1a3 3 0 003 3h10a3 3 0 003-3v-1m-4-4l-4 4m0 0l-4-4m4 4V4'],
  management: [
    'M19 11H5m14 0a2 2 0 012 2v6a2 2 0 01-2 2H5a2 2 0 01-2-2v-6a2 2 0 012-2m14 0V9a2 2 0 00-2-2M5 11V9a2 2 0 012-2m0 0V5a2 2 0 012-2h6a2 2 0 012 2v2M7 7h10',
  ],
  'flight-plans': ['M4 4h16v16H4zM8 8h8M8 12h8M8 16h4'],
  screenshots: [
    'M3 9a2 2 0 012-2h.93a2 2 0 001.664-.89l.812-1.22A2 2 0 0110.07 4h3.86a2 2 0 011.664.89l.812 1.22A2 2 0 0018.07 7H19a2 2 0 012 2v9a2 2 0 01-2 2H5a2 2 0 01-2-2V9z',
    'M15 13a3 3 0 11-6 0 3 3 0 016 0z',
  ],
  doctor: [
    // Heart with pulse line (health/diagnostics)
    'M20.84 4.61a5.5 5.5 0 00-7.78 0L12 5.67l-1.06-1.06a5.5 5.5 0 00-7.78 7.78l1.06 1.06L12 21.23l7.78-7.78 1.06-1.06a5.5 5.5 0 000-7.78z',
    'M7 11h2l2-3 2 6 2-3h2',
  ],
  activity: ['M12 8v4l3 3m6-3a9 9 0 11-18 0 9 9 0 0118 0z'],
  'disk-usage': [
    'M4 7v10c0 2.21 3.582 4 8 4s8-1.79 8-4V7M4 7c0 2.21 3.582 4 8 4s8-1.79 8-4M4 7c0-2.21 3.582-4 8-4s8 1.79 8 4m0 5c0 2.21-3.582 4-8 4s-8-1.79-8-4',
  ],
  presets: [
    'M12 6V4m0 2a2 2 0 100 4m0-4a2 2 0 110 4m-6 8a2 2 0 100-4m0 4a2 2 0 110-4m0 4v2m0-6V4m6 6v10m6-2a2 2 0 100-4m0 4a2 2 0 110-4m0 4v2m0-6V4',
  ],
  gateway: ['M4 11l8-5 8 5v8a2 2 0 01-2 2h-3v-6H9v6H6a2 2 0 01-2-2v-8z', 'M10 11h4'],
  'airport-flatten': ['M4 21L9 3h6l5 18', 'M12 21v-4M12 13v-4M12 5V3'],
  csl: ['M12 4l7 4-7 4-7-4 7-4zm7 4v8l-7 4m7-12l-7 4m-7-4v8l7 4m-7-12l7 4'],
  settings: [
    'M10.325 4.317c.426-1.756 2.924-1.756 3.35 0a1.724 1.724 0 002.573 1.066c1.543-.94 3.31.826 2.37 2.37a1.724 1.724 0 001.065 2.572c1.756.426 1.756 2.924 0 3.35a1.724 1.724 0 00-1.066 2.573c.94 1.543-.826 3.31-2.37 2.37a1.724 1.724 0 00-2.572 1.065c-.426 1.756-2.924 1.756-3.35 0a1.724 1.724 0 00-2.573-1.066c-1.543.94-3.31-.826-2.37-2.37a1.724 1.724 0 00-1.065-2.572c-1.756-.426-1.756-2.924 0-3.35a1.724 1.724 0 001.066-2.573c-.94-1.543.826-3.31 2.37-2.37.996.608 2.296.07 2.572-1.065z',
    'M15 12a3 3 0 11-6 0 3 3 0 016 0z',
  ],
}

const navExpanded = ref(false)
const primaryNavViewport = ref<HTMLElement | null>(null)
const primaryNavActions = ref<HTMLElement | null>(null)
const overflowNavContent = ref<HTMLElement | null>(null)
const primaryVisibleNavIds = ref<NavId[]>([])
const overflowNavIds = ref<NavId[]>([])
const sessionNavOrder = ref<NavId[]>(loadStartupNavOrder())
const navMeasureRefs: Partial<Record<NavMeasureId, HTMLElement | null>> = {}
let navLayoutObserver: ResizeObserver | null = null
let navLayoutFrame = 0
let overflowNavHeightFrame = 0
const overflowNavHeight = ref(PRIMARY_NAV_HEIGHT_PX)
const moreNavLabel = computed(() =>
  navExpanded.value ? t('common.collapseNav') : t('common.expandNav'),
)
const primaryVisibleNavIdSet = computed(() => new Set(primaryVisibleNavIds.value))
const overflowNavIdSet = computed(() => new Set(overflowNavIds.value))
const hasOverflowNav = computed(() => overflowNavIds.value.length > 0)
const doctorNavBadge = computed(() => {
  if (doctorStore.isRunning) {
    return {
      text: '…',
      className: 'bg-blue-100 text-blue-700 dark:bg-blue-900 dark:text-blue-200',
      label: t('doctor.running'),
    }
  }
  const run = doctorStore.lastCompletedRun
  if (!run) return null
  if (run.summary.critical > 0) {
    return {
      text: String(run.summary.critical),
      className: 'bg-red-100 text-red-700 dark:bg-red-900 dark:text-red-200',
      label: t('doctor.center.status.critical'),
    }
  }
  if (run.summary.warning > 0) {
    return {
      text: String(run.summary.warning),
      className: 'bg-amber-100 text-amber-700 dark:bg-amber-900 dark:text-amber-200',
      label: t('doctor.center.status.attention'),
    }
  }
  if (run.summary.completeness !== 'complete') {
    return {
      text: '!',
      className: 'bg-slate-200 text-slate-700 dark:bg-slate-700 dark:text-slate-100',
      label: t('doctor.center.status.incomplete'),
    }
  }
  if (doctorStore.isStale) {
    return {
      text: '•',
      className: 'bg-slate-200 text-slate-600 dark:bg-slate-700 dark:text-slate-200',
      label: t('doctor.center.status.stale'),
    }
  }
  if (run.summary.info > 0) {
    return {
      text: String(run.summary.info),
      className: 'bg-blue-100 text-blue-700 dark:bg-blue-900 dark:text-blue-200',
      label: t('doctor.center.status.informational'),
    }
  }
  return null
})
const navItemsById = computed<Record<NavId, NavItem>>(() => ({
  home: {
    id: 'home',
    to: '/',
    label: t('common.home'),
    active: route.path === '/',
    iconPaths: NAV_ICON_PATHS.home,
  },
  management: {
    id: 'management',
    to: '/management',
    label: t('management.navTitle'),
    active: route.path.startsWith('/management'),
    iconPaths: NAV_ICON_PATHS.management,
  },
  'flight-plans': {
    id: 'flight-plans',
    to: '/flight-plans',
    label: t('flightPlans.title'),
    active: route.path === '/flight-plans',
    iconPaths: NAV_ICON_PATHS['flight-plans'],
  },
  screenshots: {
    id: 'screenshots',
    to: '/screenshots',
    label: t('screenshot.navTitle'),
    active: route.path === '/screenshots',
    iconPaths: NAV_ICON_PATHS.screenshots,
  },
  doctor: {
    id: 'doctor',
    to: '/doctor',
    label: t('doctor.navTitle'),
    active: route.path === '/doctor',
    iconPaths: NAV_ICON_PATHS.doctor,
  },
  activity: {
    id: 'activity',
    to: '/activity',
    label: t('activityLog.navTitle'),
    active: route.path === '/activity',
    iconPaths: NAV_ICON_PATHS.activity,
  },
  'disk-usage': {
    id: 'disk-usage',
    to: '/disk-usage',
    label: t('diskUsage.navTitle'),
    active: route.path.startsWith('/disk-usage'),
    iconPaths: NAV_ICON_PATHS['disk-usage'],
  },
  presets: {
    id: 'presets',
    to: '/presets',
    label: t('presets.navTitle'),
    active: route.path === '/presets',
    iconPaths: NAV_ICON_PATHS.presets,
  },
  gateway: {
    id: 'gateway',
    to: '/gateway',
    label: t('gatewayManager.navTitle'),
    active: route.path === '/gateway',
    iconPaths: NAV_ICON_PATHS.gateway,
  },
  'airport-flatten': {
    id: 'airport-flatten',
    to: '/airport-flatten',
    label: t('airportFlatten.navTitle'),
    active: route.path === '/airport-flatten',
    iconPaths: NAV_ICON_PATHS['airport-flatten'],
  },
  csl: {
    id: 'csl',
    to: '/csl',
    label: t('csl.navTitle'),
    active: route.path === '/csl',
    iconPaths: NAV_ICON_PATHS.csl,
  },
  settings: {
    id: 'settings',
    to: '/settings',
    label: t('common.settings'),
    active: route.path === '/settings',
    iconPaths: NAV_ICON_PATHS.settings,
  },
}))
const allNavItems = computed<NavItem[]>(() =>
  sessionNavOrder.value.map((id) => navItemsById.value[id]),
)
const primaryVisibleNavItems = computed(() =>
  allNavItems.value.filter((item) => primaryVisibleNavIdSet.value.has(item.id)),
)
const overflowNavItems = computed(() =>
  allNavItems.value.filter((item) => overflowNavIdSet.value.has(item.id)),
)
const mainContentPaddingTop = computed(() => {
  if (!navExpanded.value || !hasOverflowNav.value) {
    return `${PRIMARY_NAV_HEIGHT_PX}px`
  }

  return `${PRIMARY_NAV_HEIGHT_PX + overflowNavHeight.value}px`
})

function normalizeNavUsageCounts(raw: unknown): NavUsageCounts {
  if (!raw || typeof raw !== 'object') {
    return {}
  }

  const counts: NavUsageCounts = {}
  for (const id of DEFAULT_NAV_ORDER) {
    const value = (raw as Record<string, unknown>)[id]
    if (typeof value === 'number' && Number.isFinite(value) && value > 0) {
      counts[id] = Math.floor(value)
    }
  }

  return counts
}

function readNavUsageCounts(): NavUsageCounts {
  if (typeof window === 'undefined') {
    return {}
  }

  try {
    const stored = window.localStorage.getItem(NAV_USAGE_STORAGE_KEY)
    if (!stored) {
      return {}
    }

    return normalizeNavUsageCounts(JSON.parse(stored))
  } catch {
    return {}
  }
}

function writeNavUsageCounts(counts: NavUsageCounts) {
  if (typeof window === 'undefined') {
    return
  }

  try {
    window.localStorage.setItem(NAV_USAGE_STORAGE_KEY, JSON.stringify(counts))
  } catch {
    // Ignore storage write failures and keep navigation functional.
  }
}

function buildNavOrderFromCounts(counts: NavUsageCounts): NavId[] {
  const pinnedFirst: NavId = 'home'
  const orderedRest = DEFAULT_NAV_ORDER.filter((id) => id !== pinnedFirst).sort((left, right) => {
    const countDiff = (counts[right] ?? 0) - (counts[left] ?? 0)
    if (countDiff !== 0) {
      return countDiff
    }

    return DEFAULT_NAV_ORDER_INDEX[left] - DEFAULT_NAV_ORDER_INDEX[right]
  })

  return [pinnedFirst, ...orderedRest]
}

function loadStartupNavOrder(): NavId[] {
  return buildNavOrderFromCounts(readNavUsageCounts())
}

function recordNavClick(id: NavId) {
  const counts = readNavUsageCounts()
  counts[id] = (counts[id] ?? 0) + 1
  writeNavUsageCounts(counts)
}

function navLinkClass(item: NavItem) {
  return item.active
    ? 'text-blue-600 dark:text-white'
    : 'text-gray-600 dark:text-gray-400 hover:text-blue-600 dark:hover:text-white'
}

function navLinkBackgroundClass(item: NavItem) {
  return item.active
    ? 'scale-x-100 opacity-100'
    : 'scale-x-0 opacity-0 group-hover:scale-x-100 group-hover:opacity-50'
}

function setNavMeasureRef(id: NavMeasureId, target: Element | ComponentPublicInstance | null) {
  navMeasureRefs[id] = target instanceof HTMLElement ? target : null
}

function getNavMeasureWidth(id: NavMeasureId) {
  const width = navMeasureRefs[id]?.getBoundingClientRect().width ?? 0
  return Math.ceil(width)
}

function updatePrimaryNavLayout() {
  if (isOnboardingRoute.value) {
    primaryVisibleNavIds.value = []
    overflowNavIds.value = []
    return
  }

  const viewportWidth = primaryNavViewport.value?.clientWidth ?? 0
  const actionsWidth = Math.ceil(primaryNavActions.value?.getBoundingClientRect().width ?? 0)
  const moreWidth = getNavMeasureWidth('more')
  const itemWidths = sessionNavOrder.value.map((id) => ({ id, width: getNavMeasureWidth(id) }))

  if (viewportWidth <= 0 || moreWidth <= 0 || itemWidths.some((item) => item.width <= 0)) {
    return
  }

  const availableWidth = Math.max(0, viewportWidth - actionsWidth)
  let usedWidth = 0
  let visibleCount = 0

  for (let index = 0; index < itemWidths.length; index += 1) {
    const itemWidth = itemWidths[index].width
    const nextUsedWidth = usedWidth + (visibleCount > 0 ? NAV_GAP : 0) + itemWidth
    const hasRemainingItems = index < itemWidths.length - 1
    const reservedMoreWidth = hasRemainingItems ? NAV_GAP + moreWidth : 0

    if (nextUsedWidth + reservedMoreWidth > availableWidth) {
      break
    }

    usedWidth = nextUsedWidth
    visibleCount += 1
  }

  primaryVisibleNavIds.value = sessionNavOrder.value.slice(0, visibleCount)
  overflowNavIds.value = sessionNavOrder.value.slice(visibleCount)
}

function schedulePrimaryNavLayout() {
  if (navLayoutFrame) {
    cancelAnimationFrame(navLayoutFrame)
  }

  navLayoutFrame = requestAnimationFrame(() => {
    navLayoutFrame = 0
    updatePrimaryNavLayout()
    scheduleOverflowNavHeightUpdate()
  })
}

function updateOverflowNavHeight() {
  if (!hasOverflowNav.value) {
    overflowNavHeight.value = 0
    return
  }

  const height = Math.ceil(overflowNavContent.value?.getBoundingClientRect().height ?? 0)
  overflowNavHeight.value = Math.max(PRIMARY_NAV_HEIGHT_PX, height)
}

function scheduleOverflowNavHeightUpdate() {
  if (overflowNavHeightFrame) {
    cancelAnimationFrame(overflowNavHeightFrame)
  }

  overflowNavHeightFrame = requestAnimationFrame(() => {
    overflowNavHeightFrame = 0
    updateOverflowNavHeight()
  })
}

function reconnectNavLayoutObserver() {
  navLayoutObserver?.disconnect()

  if (typeof ResizeObserver === 'undefined') {
    schedulePrimaryNavLayout()
    return
  }

  navLayoutObserver = new ResizeObserver(() => {
    schedulePrimaryNavLayout()
    scheduleOverflowNavHeightUpdate()
  })
  ;[primaryNavViewport.value, primaryNavActions.value, overflowNavContent.value].forEach(
    (element) => {
      if (element) {
        navLayoutObserver?.observe(element)
      }
    },
  )
}

function handleOverflowNavClick() {
  navExpanded.value = false
}

function handleNavItemClick(id: NavId) {
  recordNavClick(id)
}

function handleOverflowNavItemClick(id: NavId) {
  handleNavItemClick(id)
  handleOverflowNavClick()
}

async function toggleAlwaysOnTop() {
  try {
    const appWindow = getCurrentWindow()
    isAlwaysOnTop.value = !isAlwaysOnTop.value
    await appWindow.setAlwaysOnTop(isAlwaysOnTop.value)
  } catch (error) {
    logError(`Failed to toggle always on top: ${error}`, 'app')
  }
}

const navOrderIndex = computed<Record<NavId, number>>(() => {
  const order = {} as Record<NavId, number>
  sessionNavOrder.value.forEach((id, index) => {
    order[id] = index
  })
  return order
})

function getRouteOrder(path: string): number {
  if (path === '/onboarding') return -1
  if (path === '/' || path === '') return navOrderIndex.value.home
  if (path.startsWith('/management')) return navOrderIndex.value.management
  if (path === '/flight-plans') return navOrderIndex.value['flight-plans']
  if (path === '/screenshots') return navOrderIndex.value.screenshots
  if (path === '/doctor') return navOrderIndex.value.doctor
  if (path === '/activity') return navOrderIndex.value.activity
  if (path === '/disk-usage') return navOrderIndex.value['disk-usage']
  if (path === '/disk-usage/output-cleanup') return navOrderIndex.value['disk-usage'] + 0.1
  if (path === '/presets') return navOrderIndex.value.presets
  if (path === '/gateway') return navOrderIndex.value.gateway
  if (path === '/airport-flatten') return navOrderIndex.value['airport-flatten']
  if (path === '/csl') return navOrderIndex.value.csl
  if (path === '/settings') return navOrderIndex.value.settings
  if (path === '/feedback') return sessionNavOrder.value.length + 0.5

  return sessionNavOrder.value.length + 1
}

// Track transition direction based on route navigation
const transitionName = ref('page-right')

// Watch route changes to determine transition direction
watch(
  () => route.path,
  (newPath, oldPath) => {
    const newOrder = getRouteOrder(newPath)
    const oldOrder = getRouteOrder(oldPath)
    // Going to higher index (right in nav) = slide left, going to lower index = slide right
    transitionName.value = newOrder > oldOrder ? 'page-left' : 'page-right'
  },
)

watch(
  () => feedbackStore.showSubmitModal,
  (visible) => {
    if (!visible) {
      feedbackStore.setModalDirty(false)
    }
  },
)

watch(
  () => store.xplanePath,
  (_path, previousPath) => {
    if (previousPath !== undefined) {
      // Pending decisions about the previous installation must not target the new one.
      modalStore.cancelAction()
      modalStore.closeError()
      contextMenu.hide()
      addonUpdateDrawerStore.clearTasks()
      patchStore.close()
      doctorStore.reset()
    }
    void doctorStore.loadHistory()
  },
  { immediate: true, flush: 'sync' },
)

watch(
  [
    () => route.fullPath,
    () => locale.value,
    () => navExpanded.value,
    () => doctorNavBadge.value?.text,
  ],
  () => {
    schedulePrimaryNavLayout()
    scheduleOverflowNavHeightUpdate()
  },
  { flush: 'post' },
)

watch(
  hasOverflowNav,
  (hasOverflow) => {
    if (!hasOverflow && navExpanded.value) {
      navExpanded.value = false
    }
    reconnectNavLayoutObserver()
    scheduleOverflowNavHeightUpdate()
  },
  { flush: 'post' },
)

function handleFeedbackDirtyChange(isDirty: boolean) {
  feedbackStore.setModalDirty(isDirty)
}

async function handleFeedbackSubmitted(issueNumber: number) {
  feedbackStore.setModalDirty(false)
  await router.push({
    path: '/feedback',
    query: {
      issue: String(issueNumber),
    },
  })
}

async function handleFeedbackClick() {
  await issueTrackerStore.initStore()
  if (issueTrackerStore.hasSubmittedFeedback) {
    await router.push('/feedback')
    return
  }

  feedbackStore.openSubmitModal()
}

async function handleGlobalAddonUpdated() {
  const refreshJobs: Promise<unknown>[] = [
    managementStore.loadAircraft(),
    managementStore.loadPlugins(),
  ]

  if (route.path.startsWith('/management') && String(route.query.tab || '') === 'scenery') {
    refreshJobs.push(sceneryStore.loadData())
  }

  await Promise.allSettled(refreshJobs)
}

onMounted(async () => {
  startStartupAd()
  reconnectNavLayoutObserver()
  schedulePrimaryNavLayout()
  scheduleOverflowNavHeightUpdate()

  // Log app startup (basic level - always logged)
  logBasic('XFast Manager started', 'app')
  logDebug('Loading app store and initializing', 'app')

  logDebug(`Log level: ${store.logLevel}`, 'app')

  // Check Explorer integration after app settings have loaded.
  try {
    // Check context menu registration status (Windows only)
    if (store.isWindows) {
      store.isContextMenuRegistered = await invoke<boolean>('is_context_menu_registered')
      logDebug(`Context menu registered: ${store.isContextMenuRegistered}`, 'app')

      // Sync context menu paths if registered (handles exe relocation)
      if (store.isContextMenuRegistered) {
        try {
          const updated = await invoke<boolean>('sync_context_menu_paths')
          if (updated) {
            logDebug('Context menu paths synced to current location', 'app')
          }
        } catch (error) {
          logError(`Failed to sync context menu paths: ${error}`, 'app')
        }
      }
    }
  } catch (error) {
    logError(`Failed to check context menu status: ${error}`, 'app')
  }

  // Non-blocking sync locale to backend (moved from i18n module top-level)
  syncLocaleToBackend()

  // Register keyboard shortcuts
  registerAppShortcut({
    id: 'command-palette-open',
    keys: 'ctrl+shift+p',
    label: t('commandPalette.title'),
    category: t('commandPalette.categoryGlobal'),
    action: () => commandPaletteRef.value?.toggle(),
  })
  registerAppShortcut({
    id: 'nav-install',
    keys: 'ctrl+1',
    label: t('common.home'),
    category: t('commandPalette.categoryNav'),
    action: () => router.push('/'),
  })
  registerAppShortcut({
    id: 'nav-management',
    keys: 'ctrl+2',
    label: t('management.navTitle'),
    category: t('commandPalette.categoryNav'),
    action: () => router.push('/management'),
  })
  registerAppShortcut({
    id: 'nav-screenshots',
    keys: 'ctrl+3',
    label: t('screenshot.navTitle'),
    category: t('commandPalette.categoryNav'),
    action: () => router.push('/screenshots'),
  })
  registerAppShortcut({
    id: 'nav-doctor',
    keys: 'ctrl+4',
    label: t('doctor.navTitle'),
    category: t('commandPalette.categoryNav'),
    action: () => router.push('/doctor'),
  })
  registerAppShortcut({
    id: 'nav-gateway',
    keys: 'ctrl+5',
    label: t('gatewayManager.navTitle'),
    category: t('commandPalette.categoryNav'),
    action: () => router.push('/gateway'),
  })
  registerAppShortcut({
    id: 'nav-airport-flatten',
    keys: 'ctrl+6',
    label: t('airportFlatten.navTitle'),
    category: t('commandPalette.categoryNav'),
    action: () => router.push('/airport-flatten'),
  })
  registerAppShortcut({
    id: 'nav-settings',
    keys: 'ctrl+,',
    label: t('common.settings'),
    category: t('commandPalette.categoryNav'),
    action: () => router.push('/settings'),
  })
  registerAppShortcut({
    id: 'command-palette-close',
    keys: 'escape',
    label: t('commandPalette.close'),
    category: t('commandPalette.categoryGlobal'),
    action: () => commandPaletteRef.value?.close(),
    when: () => commandPaletteRef.value?.visible ?? false,
  })

  // Keep the first-run directory form clear of update dialogs.
  setTimeout(() => {
    if (isOnboardingRoute.value) return
    void updateStore.checkAndShowPostUpdateChangelog().finally(() => {
      startupChangelogChecked.value = true
    })
  }, 1500)

  setTimeout(() => {
    startupUpdateCheckDue = true
    checkForStartupUpdates()
  }, 3000)

  // Check tracked issue updates in the background
  setTimeout(() => {
    issueTrackerStore.checkAllTrackedIssues()
  }, 5000) // 5 second delay

  // Disable context menu and devtools shortcuts in production
  if (import.meta.env.MODE === 'production') {
    // Disable right-click context menu
    document.addEventListener('contextmenu', (e) => {
      e.preventDefault()
      return false
    })

    // Disable F12, Ctrl+Shift+I, Ctrl+Shift+J, Ctrl+U (devtools shortcuts)
    // Note: Ctrl+Shift+P is reserved for command palette — not blocked
    document.addEventListener('keydown', (e) => {
      // F12
      if (e.key === 'F12') {
        e.preventDefault()
        return false
      }
      // Ctrl+Shift+I (Inspector)
      if (e.ctrlKey && e.shiftKey && e.key === 'I') {
        e.preventDefault()
        return false
      }
      // Ctrl+Shift+J (Console)
      if (e.ctrlKey && e.shiftKey && e.key === 'J') {
        e.preventDefault()
        return false
      }
      // Ctrl+Shift+C (Element picker)
      if (e.ctrlKey && e.shiftKey && e.key === 'C') {
        e.preventDefault()
        return false
      }
      // Ctrl+U (View source)
      if (e.ctrlKey && e.key === 'u') {
        e.preventDefault()
        return false
      }
    })
  }

  // Listen for cli-args events from Rust (emitted by single-instance plugin for subsequent launches)
  try {
    logDebug('Setting up CLI args listener...', 'app')
    await listen<string[]>('cli-args', async (event) => {
      logDebug(`CLI args event received: ${event.payload.join(', ')}`, 'app')
      logBasic('Launched with arguments', 'app')
      if (event.payload && event.payload.length > 0) {
        // Use batch processing to handle multiple file selections
        // (Windows launches separate instances for each file)
        const fileArgs = store.addCliArgsToBatch(event.payload)
        if (fileArgs.length > 0) {
          dismissStartupAd()
          await router.push('/')
        }
      }
    })
  } catch (error) {
    logError(`Failed to setup CLI args listener: ${error}`, 'app')
  }

  // On first launch, the cli-args event from setup() fires before this listener is ready,
  // so we also poll for CLI args to handle the cold-start case
  try {
    logDebug('Getting CLI args from first launch...', 'app')
    const args = await invoke<string[]>('get_cli_args')
    if (args && args.length > 0) {
      logDebug(`CLI args from first launch: ${args.join(', ')}`, 'app')
      logBasic('Launched with arguments', 'app')
      const fileArgs = store.addCliArgsToBatch(args)
      if (fileArgs.length > 0) {
        dismissStartupAd()
        await router.push('/')
      }
    }
    startupFilesChecked.value = true
  } catch (error) {
    dismissStartupAd()
    logError(`Failed to get CLI args on startup: ${error}`, 'app')
  }

  // Set up window close confirmation for active operations
  try {
    logDebug('Setting up window close handler...', 'app')
    const appWindow = getCurrentWindow()
    await appWindow.onCloseRequested(async (event) => {
      // Check conditions in priority order
      if (store.isInstalling) {
        // Installation in progress - highest priority warning
        event.preventDefault()
        modalStore.showConfirm({
          title: t('modal.installInProgressTitle'),
          message: t('modal.installInProgressMessage'),
          warning: t('modal.installInProgressWarning'),
          confirmText: t('modal.closeAnyway'),
          cancelText: t('modal.goBack'),
          type: 'danger',
          onConfirm: async () => await appWindow.destroy(),
          onCancel: () => {},
        })
      } else if (managementStore.isExecutingUpdate) {
        // Addon update installation in progress
        event.preventDefault()
        modalStore.showConfirm({
          title: t('management.updateCloseRunningTitle'),
          message: t('management.updateCloseRunningMessage'),
          warning: t('management.updateCloseRunningWarning'),
          confirmText: t('management.updateCloseRunningConfirm'),
          cancelText: t('management.updateCloseRunningCancel'),
          type: 'warning',
          onConfirm: async () => {
            try {
              await invoke('cancel_installation')
            } catch {
              // Ignore cancellation errors; window close will terminate remaining work.
            } finally {
              await appWindow.destroy()
            }
          },
          onCancel: () => {},
        })
      } else if (updateStore.isDownloading) {
        // App update download in progress
        event.preventDefault()
        modalStore.showConfirm({
          title: t('update.downloadInProgressTitle'),
          message: t('update.downloadInProgressMessage'),
          confirmText: t('modal.closeAnyway'),
          cancelText: t('modal.goBack'),
          type: 'warning',
          onConfirm: async () => await appWindow.destroy(),
          onCancel: () => {},
        })
      } else if (cslStore.linkSyncRunning && cslStore.linkSyncHasWork) {
        // CSL path sync in progress
        event.preventDefault()
        modalStore.showConfirm({
          title: t('modal.cslSyncInProgressTitle'),
          message: t('modal.cslSyncInProgressMessage'),
          warning: t('modal.cslSyncInProgressWarning'),
          confirmText: t('modal.closeAnyway'),
          cancelText: t('modal.goBack'),
          type: 'warning',
          onConfirm: async () => await appWindow.destroy(),
          onCancel: () => {},
        })
      } else if (store.isLibraryLinkSubmitting) {
        // Library link submission in progress
        event.preventDefault()
        modalStore.showError(t('sceneryManager.submissionInProgressCloseBlocked'))
      } else if (feedbackStore.showSubmitModal && feedbackStore.feedbackModalDirty) {
        event.preventDefault()
        modalStore.showConfirm({
          title: t('feedback.discardTitle'),
          message: t('feedback.closeAppDiscardMessage'),
          warning: t('feedback.discardWarning'),
          confirmText: t('feedback.discardConfirm'),
          cancelText: t('feedback.discardCancel'),
          type: 'warning',
          onConfirm: async () => await appWindow.destroy(),
          onCancel: () => {},
        })
      } else if (store.isConfirmationOpen) {
        // Confirmation modal is open - pending installation
        event.preventDefault()
        modalStore.showConfirm({
          title: t('modal.confirmationOpenTitle'),
          message: t('modal.confirmationOpenMessage'),
          confirmText: t('modal.closeAnyway'),
          cancelText: t('modal.goBack'),
          type: 'warning',
          onConfirm: async () => await appWindow.destroy(),
          onCancel: () => {},
        })
      } else if (sceneryStore.hasChanges) {
        // Unsaved scenery changes
        event.preventDefault()
        modalStore.showConfirm({
          title: t('modal.unsavedSceneryChangesTitle'),
          message: t('modal.unsavedSceneryChangesMessage'),
          warning: t('modal.unsavedSceneryChangesWarning'),
          confirmText: t('modal.closeAnyway'),
          cancelText: t('modal.goBack'),
          type: 'warning',
          onConfirm: async () => await appWindow.destroy(),
          onCancel: () => {},
        })
      }
      // If no conditions match, allow the window to close normally
    })
  } catch (error) {
    logError(`Failed to setup window close listener: ${error}`, 'app')
  }

  logDebug('App.vue onMounted completed', 'app')
})

onBeforeUnmount(() => {
  navLayoutObserver?.disconnect()
  if (navLayoutFrame) {
    cancelAnimationFrame(navLayoutFrame)
  }
  if (overflowNavHeightFrame) {
    cancelAnimationFrame(overflowNavHeightFrame)
  }
})
</script>

<style scoped>
.app-container {
  position: absolute;
  inset: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  background: linear-gradient(135deg, var(--app-bg-from), var(--app-bg-via), var(--app-bg-to));
  background-color: var(--app-bg-from);
}

nav {
  transform: translateZ(0);
  will-change: transform;
  backface-visibility: hidden;
}

.nav-measurements {
  position: absolute;
  top: 0;
  left: -9999px;
  height: 0;
  overflow: hidden;
  visibility: hidden;
  pointer-events: none;
}

.main-content {
  flex: 1;
  min-height: 0;
  transition: padding-top 0.3s ease;
  /* Do not reserve scrollbar gutter globally; we will control visual scrollbar per-route */
  scrollbar-gutter: auto;
  /* Allow inner container to manage the actual scrolling */
}

/* Ensure the immediate child scroll container always shows a vertical scrollbar area
   so the scrollbar won't appear/disappear during route transitions. */
.main-content > div {
  height: 100%;
  overflow-y: auto;
}

/* Hide visual scrollbar for Home page while keeping scroll functionality */
.hide-scrollbar > div {
  overflow-y: auto;
  /* Firefox */
  scrollbar-width: none;
}
.hide-scrollbar > div::-webkit-scrollbar {
  width: 0;
  height: 0;
  display: none;
}

/* When .no-scrollbar is applied (Settings route) completely disable scrolling
   and remove any reserved scrollbar gutter so there's no scrollbar area on all platforms. */
.no-scrollbar {
  /* Reset any reserved gutter from the global setting */
  scrollbar-gutter: auto;
}
.no-scrollbar > div {
  /* Completely disable scrolling and hide scrollbars visually */
  overflow: hidden !important;
  /* Firefox */
  scrollbar-width: none;
}
.no-scrollbar > div::-webkit-scrollbar {
  /* Chromium-based */
  width: 0;
  height: 0;
  display: none;
}

/* Page transitions - left direction (going to higher index route) */
.page-left-enter-active,
.page-left-leave-active,
.page-right-enter-active,
.page-right-leave-active {
  transition: all 0.2s ease;
  will-change: transform, opacity;
  backface-visibility: hidden;
}

/* Going left (e.g., Home -> Management -> Settings) */
.page-left-enter-from {
  opacity: 0;
  transform: translateX(15px);
}

.page-left-leave-to {
  opacity: 0;
  transform: translateX(-15px);
}

/* Going right (e.g., Settings -> Management -> Home) */
.page-right-enter-from {
  opacity: 0;
  transform: translateX(-15px);
}

.page-right-leave-to {
  opacity: 0;
  transform: translateX(15px);
}

/* Navigation animations */
.nav-link {
  position: relative;
  overflow: hidden;
}

.nav-link::before {
  content: '';
  position: absolute;
  top: 0;
  left: -100%;
  width: 100%;
  height: 100%;
  background: linear-gradient(90deg, transparent, rgba(255, 255, 255, 0.1), transparent);
  transition: left 0.5s;
}

.nav-link:hover::before {
  left: 100%;
}

/* Sponsor heart: intermittent red pulse every 4s */
@keyframes heartbeat {
  0%,
  100% {
    transform: scale(1);
    color: inherit;
  }
  6% {
    transform: scale(1.25);
    color: #ef4444;
  }
  12% {
    transform: scale(1);
    color: #ef4444;
  }
  16% {
    transform: scale(1.2);
    color: #ef4444;
  }
  22% {
    transform: scale(1);
    color: inherit;
  }
}

.sponsor-heartbeat {
  animation: heartbeat 10s ease-in-out infinite;
}
</style>
