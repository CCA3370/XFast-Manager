<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { writeText } from '@tauri-apps/plugin-clipboard-manager'
import { flightPlanRouteText, type PlanDetails } from '@/services/flightPlanDetails'

const props = defineProps<{ plan: PlanDetails }>()
const { t } = useI18n()
const route = computed(() => flightPlanRouteText(props.plan))
const tokens = computed(() => route.value.split(' '))
const copyState = ref<'copy' | 'copied' | 'copyFailed'>('copy')
watch(route, () => {
  copyState.value = 'copy'
})
const procedures = computed(() => [
  { key: 'SID', airport: props.plan.fields.ADEP, runway: props.plan.fields.DEPRWY },
  { key: 'STAR', airport: props.plan.fields.ADES, runway: props.plan.fields.DESRWY },
])

async function copyRoute() {
  const text = route.value
  try {
    await writeText(text)
    if (route.value === text) copyState.value = 'copied'
  } catch {
    if (route.value === text) copyState.value = 'copyFailed'
  }
}
</script>

<template>
  <section class="space-y-3">
    <div class="grid gap-2 @min-[17rem]:grid-cols-2">
      <div
        v-for="p in procedures"
        :key="p.key"
        class="rounded-lg border-l-4 px-3 py-2"
        :class="
          p.key === 'SID'
            ? 'border-teal-600 bg-teal-50 dark:bg-teal-500/10'
            : 'border-amber-600 bg-amber-50 dark:bg-amber-500/10'
        "
      >
        <p class="text-xs font-semibold text-slate-600 dark:text-slate-300">
          {{ p.airport }} · {{ p.key }}
        </p>
        <div class="mt-1 flex flex-wrap items-baseline gap-x-3 gap-y-1">
          <strong v-if="plan.fields[p.key]" class="select-text font-mono text-lg">{{
            plan.fields[p.key]
          }}</strong>
          <span v-else class="text-sm text-gray-500">{{ t('flightPlanner.noProcedure') }}</span>
          <span v-if="p.runway" class="select-text font-mono text-sm">{{ p.runway }}</span>
          <span
            v-if="plan.fields[p.key + 'TRANS']"
            class="select-text font-mono text-xs text-gray-600 dark:text-gray-300"
          >
            {{ p.key }}TRANS {{ plan.fields[p.key + 'TRANS'] }}
          </span>
        </div>
      </div>
    </div>
    <div class="rounded-lg border border-gray-400/30 px-3 py-2">
      <div class="flex items-center justify-between gap-2">
        <h3 class="text-sm font-semibold">{{ t('flightPlanner.routeText') }}</h3>
        <button
          type="button"
          class="rounded px-2 py-1 text-xs font-semibold text-blue-700 hover:bg-blue-500/10 disabled:opacity-50 dark:text-blue-300"
          :aria-label="t('flightPlanner.copyRoute')"
          @click="copyRoute"
        >
          <span aria-live="polite">{{ t('copy.' + copyState) }}</span>
        </button>
      </div>
      <p
        dir="ltr"
        data-testid="route-text"
        class="select-text break-words py-1 font-mono text-sm leading-relaxed text-blue-800 dark:text-blue-200"
      >
        <span
          v-for="(token, i) in tokens"
          :key="i"
          :class="
            i === 1 && plan.fields.SID
              ? 'font-semibold text-teal-700 dark:text-teal-300'
              : i === tokens.length - 2 && plan.fields.STAR
                ? 'font-semibold text-amber-700 dark:text-amber-300'
                : ''
          "
          >{{ token + (i + 1 < tokens.length ? ' ' : '') }}</span
        >
      </p>
    </div>
    <section v-if="plan.profile" class="space-y-2 rounded-lg border border-gray-400/30 px-3 py-3">
      <dl class="grid grid-cols-3 gap-3">
        <div>
          <dt class="text-xs text-gray-500 dark:text-gray-400">
            {{ t('flightPlanner.cruiseAltitude') }}
          </dt>
          <dd class="mt-1 text-sm font-semibold tabular-nums">
            {{ plan.profile.cruiseAltitude.toLocaleString() }} ft
          </dd>
        </div>
        <div>
          <dt class="text-xs text-gray-500 dark:text-gray-400">TOC</dt>
          <dd class="mt-1 text-sm font-semibold tabular-nums">
            {{ plan.profile.climbEndNm.toFixed(1) }} NM
          </dd>
        </div>
        <div>
          <dt class="text-xs text-gray-500 dark:text-gray-400">TOD</dt>
          <dd class="mt-1 text-sm font-semibold tabular-nums">
            {{ plan.profile.descentStartNm.toFixed(1) }} NM
          </dd>
        </div>
      </dl>
      <p
        v-if="Math.round(plan.profile.peakAltitude) < plan.profile.cruiseAltitude"
        class="text-xs font-semibold text-amber-700 dark:text-amber-300"
      >
        {{
          t('flightPlanner.shortPeak', {
            altitude: Math.round(plan.profile.peakAltitude).toLocaleString(),
          })
        }}
      </p>
      <p class="text-xs text-slate-500 dark:text-slate-400">
        {{ t('flightPlanner.verticalHint') }}
      </p>
    </section>
  </section>
</template>
