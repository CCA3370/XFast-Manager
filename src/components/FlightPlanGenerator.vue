<script setup lang="ts">
import { computed, ref, shallowRef } from 'vue'
import { useI18n } from 'vue-i18n'
import { invoke } from '@tauri-apps/api/core'
import { useXplaneViewRoot } from '@/composables/useXplaneViewRoot'
import { parsePlan, type PlanDetails } from '@/services/flightPlanDetails'
import FlightPlanDetailsModal from './FlightPlanDetailsModal.vue'

const emit = defineEmits<{ close: []; exported: [] }>()
const { t } = useI18n()
const { xplanePath, isCurrentRoot } = useXplaneViewRoot()
const departure = ref('')
const arrival = ref('')
const preference = ref(2)
const levels = ['shortest', 'preferDistance', 'balanced', 'preferAirways', 'airways'] as const
const valid = computed(
  () =>
    /^[a-z]{4}$/i.test(departure.value) &&
    /^[a-z]{4}$/i.test(arrival.value) &&
    departure.value.toUpperCase() !== arrival.value.toUpperCase(),
)
const generating = ref(false)
const exporting = ref(false)
const error = ref('')
const exportError = ref('')
const savedName = ref('')
const preview = shallowRef<PlanDetails | null>(null)
const previewName = computed(() =>
  preview.value ? `${preview.value.fields.ADEP}${preview.value.fields.ADES}.fms` : '',
)

async function generate() {
  if (!isCurrentRoot() || !valid.value || generating.value) return
  error.value = exportError.value = savedName.value = ''
  generating.value = true
  try {
    const content = await invoke<string>('generate_flight_plan', {
      xplanePath,
      departure: departure.value.toUpperCase(),
      arrival: arrival.value.toUpperCase(),
      preference: preference.value,
    })
    if (isCurrentRoot()) preview.value = parsePlan(content)
  } catch (e) {
    if (!isCurrentRoot()) return
    const message = String(e)
    if (message.startsWith('airportNotFound:')) {
      error.value = t('flightPlanner.airportNotFound', {
        icao: message.slice('airportNotFound:'.length),
      })
    } else if (message === 'arincOverride') {
      error.value = t('flightPlanDetails.arincOverride')
    } else if (['invalidRequest', 'noNavdata', 'invalidCycle'].includes(message)) {
      error.value = t('flightPlanner.' + message)
    } else {
      error.value = message
    }
  } finally {
    generating.value = false
  }
}

async function exportPlan() {
  if (!isCurrentRoot() || !preview.value || exporting.value) return
  exporting.value = true
  exportError.value = ''
  try {
    const name = await invoke<string>('export_generated_flight_plan', {
      xplanePath,
      content: preview.value.raw,
    })
    if (isCurrentRoot()) {
      savedName.value = name
      emit('exported')
    }
  } catch (e) {
    if (isCurrentRoot()) exportError.value = String(e)
  } finally {
    exporting.value = false
  }
}
</script>

<template>
  <section class="mx-auto max-w-3xl space-y-5 p-6 text-gray-900 dark:text-gray-100">
    <button
      type="button"
      class="text-sm font-medium text-blue-700 hover:underline dark:text-blue-300"
      @click="emit('close')"
    >
      <span aria-hidden="true">‹</span> {{ t('flightPlans.title') }}
    </button>
    <header>
      <h1 class="text-2xl font-bold">{{ t('flightPlanner.title') }}</h1>
      <p class="mt-1 text-sm text-gray-600 dark:text-gray-400">
        {{ t('flightPlanner.description') }}
      </p>
    </header>
    <form
      class="space-y-6 rounded-xl border border-gray-400/30 bg-white p-5 dark:bg-gray-900"
      @submit.prevent="generate"
    >
      <fieldset :disabled="generating" class="grid gap-4 sm:grid-cols-2">
        <label class="space-y-1.5">
          <span class="block text-sm font-semibold"
            >{{ t('flightPlanDetails.departure') }} ICAO</span
          >
          <input
            v-model.trim="departure"
            name="departure"
            placeholder="ZBAA"
            required
            maxlength="4"
            pattern="[A-Za-z]{4}"
            autocomplete="off"
            autocapitalize="characters"
            spellcheck="false"
            class="w-full rounded-lg border border-gray-400/40 bg-transparent px-3 py-2 font-mono text-lg uppercase tracking-wide"
          />
        </label>
        <label class="space-y-1.5">
          <span class="block text-sm font-semibold"
            >{{ t('flightPlanDetails.destination') }} ICAO</span
          >
          <input
            v-model.trim="arrival"
            name="arrival"
            placeholder="ZSPD"
            required
            maxlength="4"
            pattern="[A-Za-z]{4}"
            autocomplete="off"
            autocapitalize="characters"
            spellcheck="false"
            class="w-full rounded-lg border border-gray-400/40 bg-transparent px-3 py-2 font-mono text-lg uppercase tracking-wide"
          />
        </label>
      </fieldset>
      <div class="space-y-3">
        <div class="flex flex-wrap items-baseline justify-between gap-2">
          <label for="route-preference" class="text-sm font-semibold">{{
            t('flightPlanner.preference')
          }}</label>
          <output
            for="route-preference"
            class="text-sm font-medium text-blue-700 dark:text-blue-300"
            >{{ t('flightPlanner.' + levels[preference]) }} · {{ preference + 1 }}/5</output
          >
        </div>
        <input
          id="route-preference"
          v-model.number="preference"
          :disabled="generating"
          type="range"
          min="0"
          max="4"
          step="1"
          list="route-levels"
          :aria-valuetext="t('flightPlanner.' + levels[preference])"
          aria-describedby="route-preference-help"
          class="block w-full cursor-pointer accent-blue-600"
        />
        <datalist id="route-levels">
          <option v-for="(_, i) in levels" :key="i" :value="i" />
        </datalist>
        <div class="flex justify-between gap-3 text-xs text-gray-600 dark:text-gray-400">
          <span>{{ t('flightPlanner.shortest') }}</span
          ><span>{{ t('flightPlanner.airways') }}</span>
        </div>
        <p id="route-preference-help" class="text-sm text-gray-600 dark:text-gray-400">
          {{ t('flightPlanner.preferenceHint') }}
        </p>
      </div>
      <p
        v-if="departure.length === 4 && departure.toUpperCase() === arrival.toUpperCase()"
        role="alert"
        class="text-sm text-red-600 dark:text-red-400"
      >
        {{ t('flightPlanner.invalidRequest') }}
      </p>
      <p
        v-if="error"
        role="alert"
        class="select-text break-words text-sm text-red-600 dark:text-red-400"
      >
        {{ error }}
      </p>
      <div class="flex justify-end border-t border-gray-400/20 pt-4">
        <button
          type="submit"
          :disabled="!valid || generating"
          class="rounded-lg bg-blue-600 px-4 py-2 text-sm font-semibold text-white hover:bg-blue-700 disabled:opacity-50"
        >
          {{ generating ? t('common.loading') : t('flightPlanner.generate') }}
        </button>
      </div>
    </form>
    <FlightPlanDetailsModal
      v-if="preview"
      :name="previewName"
      :root="xplanePath"
      :plan="preview"
      :close-disabled="exporting"
      @close="preview = null"
    >
      <template #footer>
        <div class="min-w-0 flex-1 text-sm">
          <p
            v-if="exportError"
            role="alert"
            class="select-text break-words text-red-600 dark:text-red-400"
          >
            {{ exportError }}
          </p>
          <p
            v-else-if="savedName"
            role="status"
            class="select-text break-all text-teal-700 dark:text-teal-300"
          >
            {{ t('flightPlanner.saved', { path: 'Output/FMS plans/' + savedName }) }}
          </p>
          <p v-else class="font-mono text-xs text-gray-600 dark:text-gray-400">Output/FMS plans/</p>
        </div>
        <button
          type="button"
          :disabled="exporting"
          class="rounded-lg bg-blue-600 px-4 py-2 text-sm font-semibold text-white hover:bg-blue-700 disabled:opacity-50"
          @click="exportPlan"
        >
          {{ exporting ? t('common.loading') : t('flightPlanner.export') }}
        </button>
      </template>
    </FlightPlanDetailsModal>
  </section>
</template>
