<script setup lang="ts">
import { computed, ref, shallowRef, useTemplateRef, watch } from 'vue'
import { useElementSize, useLocalStorage } from '@vueuse/core'
import { useI18n } from 'vue-i18n'
import { invoke } from '@tauri-apps/api/core'
import { useXplaneViewRoot } from '@/composables/useXplaneViewRoot'
import { parsePlan, type GeneratedFlightPlan, type PlanDetails } from '@/services/flightPlanDetails'
import FlightPlanDetailsModal from './FlightPlanDetailsModal.vue'
import FlightPlanPreference from './FlightPlanPreference.vue'

const emit = defineEmits<{ close: []; exported: [] }>()
const { t } = useI18n()
const { xplanePath, isCurrentRoot } = useXplaneViewRoot()
const departure = ref('')
const arrival = ref('')
const preference = useLocalStorage<number>('xfast.flightPlan.routePreference', 2, {
  flush: 'sync',
  writeDefaults: false,
  serializer: { read: (value) => (/^[0-4]$/.test(value) ? Number(value) : 2), write: String },
})
const viewport = useElementSize(useTemplateRef('plannerViewport'))
const formPage = useElementSize(useTemplateRef('plannerPage'), undefined, { box: 'border-box' })
const formScale = computed(() =>
  viewport.width.value && viewport.height.value && formPage.width.value && formPage.height.value
    ? Math.min(
        viewport.width.value / formPage.width.value,
        viewport.height.value / formPage.height.value,
      )
    : 1,
)
const altitudeInput = ref('35000')
const cruiseAltitudeFeet = computed(() => {
  const text = altitudeInput.value.trim()
  const level = /^FL\s*(\d{1,3})$/i.exec(text)
  if (!level && !/^(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$/i.test(text)) return null
  const feet = level ? Number(level[1]) * 100 : Number(text)
  return Number.isInteger(feet) && feet >= 100 && feet <= 60000 ? feet : null
})
const valid = computed(
  () =>
    /^[a-z]{4}$/i.test(departure.value) &&
    /^[a-z]{4}$/i.test(arrival.value) &&
    departure.value.toUpperCase() !== arrival.value.toUpperCase() &&
    cruiseAltitudeFeet.value !== null,
)
const generating = ref(false)
const exporting = ref(false)
const error = ref('')
const exportError = ref('')
const savedName = ref('')
const alternatives = shallowRef<PlanDetails[]>([])
const preview = computed(() => alternatives.value[preference.value])
const previewName = computed(() =>
  preview.value ? `${preview.value.fields.ADEP}${preview.value.fields.ADES}.fms` : '',
)

function generationError(e: unknown) {
  const message = String(e)
  if (message.startsWith('airportNotFound:')) {
    return t('flightPlanner.airportNotFound', {
      icao: message.slice('airportNotFound:'.length),
    })
  }
  if (message.startsWith('belowAirport:'))
    return t('flightPlanner.belowAirport', { altitude: message.slice('belowAirport:'.length) })
  if (message === 'arincOverride') return t('flightPlanDetails.arincOverride')
  if (['invalidRequest', 'invalidAltitude', 'noNavdata', 'invalidCycle'].includes(message))
    return t('flightPlanner.' + message)
  return message
}

async function generate() {
  if (!isCurrentRoot() || !valid.value || generating.value) return
  error.value = exportError.value = savedName.value = ''
  generating.value = true
  try {
    const variants = await invoke<GeneratedFlightPlan[]>('generate_flight_plan', {
      xplanePath,
      departure: departure.value.toUpperCase(),
      arrival: arrival.value.toUpperCase(),
      cruiseAltitude: cruiseAltitudeFeet.value,
    })
    if (isCurrentRoot())
      alternatives.value = variants.map((v) => ({
        ...parsePlan(v.content),
        track: v.track,
        profile: v.profile,
      }))
  } catch (e) {
    if (isCurrentRoot()) error.value = generationError(e)
  } finally {
    generating.value = false
  }
}

watch(preference, () => {
  savedName.value = exportError.value = ''
})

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
  <div ref="plannerViewport" class="relative h-full w-full overflow-clip">
    <section
      ref="plannerPage"
      class="absolute top-0 left-1/2 w-[46rem] origin-top space-y-5 p-6 text-gray-900 dark:text-gray-100"
      :style="{ transform: `translateX(-50%) scale(${formScale})` }"
    >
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
        <fieldset :disabled="generating" class="grid grid-cols-3 gap-4">
          <label class="space-y-1.5">
            <span class="block text-sm font-semibold"
              >{{ t('flightPlanDetails.departure') }} ICAO</span
            >
            <input
              v-model.trim="departure"
              name="departure"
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
              >{{ t('flightPlanner.cruiseAltitude') }} (ft / FL)</span
            >
            <input
              v-model="altitudeInput"
              name="cruiseAltitude"
              type="text"
              placeholder="35000 / FL350"
              autocomplete="off"
              spellcheck="false"
              required
              :aria-invalid="cruiseAltitudeFeet === null"
              :aria-describedby="cruiseAltitudeFeet === null ? 'flight-altitude-error' : undefined"
              class="w-full rounded-lg border border-gray-400/40 bg-transparent px-3 py-2 font-mono text-lg"
            />
          </label>
        </fieldset>
        <p
          v-if="cruiseAltitudeFeet === null"
          id="flight-altitude-error"
          role="alert"
          class="text-sm text-red-600 dark:text-red-400"
        >
          {{ t('flightPlanner.invalidAltitude') }}
        </p>
        <FlightPlanPreference v-model="preference" :disabled="generating" />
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
    </section>
    <FlightPlanDetailsModal
      v-if="preview"
      :name="previewName"
      :root="xplanePath"
      :plan="preview"
      :close-disabled="exporting"
      @close="alternatives = []"
    >
      <template #controls>
        <FlightPlanPreference v-model="preference" compact :disabled="exporting" />
      </template>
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
  </div>
</template>
