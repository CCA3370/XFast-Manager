<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import FlightPlanRouteMap from './FlightPlanRouteMap.vue'
import { legs, type VerticalProfile, type Waypoint } from '@/services/flightPlanDetails'
const props = defineProps<{ points: Waypoint[]; vertical?: VerticalProfile }>()
const { t } = useI18n()
const label = (key: string) => t(`flightPlanDetails.${key}`)
const segments = computed(() => legs(props.points))
const totalNm = computed(() => props.vertical?.totalNm ?? segments.value.at(-1)?.cumulative)
const profile = computed(() => {
  const total = totalNm.value
  if (!total) return []
  let samples = props.points.map((p, i) => ({
    id: p.id,
    altitude: p.altitude,
    station: i ? segments.value[i - 1]?.cumulative : 0,
  }))
  const v = props.vertical
  if (v && samples.length >= 2) {
    const knees = [{ id: 'TOC', station: v.climbEndNm, altitude: Math.round(v.peakAltitude) }]
    if (v.descentStartNm - v.climbEndNm >= 0.1)
      knees.push({ id: 'TOD', station: v.descentStartNm, altitude: Math.round(v.peakAltitude) })
    else knees[0]!.id = 'TOC / TOD'
    samples = [
      samples[0]!,
      ...knees.filter((k) => k.station > 0 && k.station < total),
      { ...samples.at(-1)!, station: total },
    ]
  }
  const altitudes = samples.flatMap((p) => (p.altitude === null ? [] : [p.altitude]))
  const low = Math.min(0, ...altitudes),
    high = Math.max(1000, ...altitudes)
  return samples.map((p) => {
    const x = p.station
    if (x === null || x === undefined || p.altitude === null) return null
    return {
      x: 50 + (x / total) * 700,
      y: 145 - ((p.altitude - low) / (high - low)) * 120,
      id: p.id,
      altitude: p.altitude,
    }
  })
})
const altitudeLabels = computed(() => {
  const labels: { x: number; y: number; altitude: number }[] = []
  for (let i = 0; i < profile.value.length; i++) {
    const first = profile.value[i]
    if (!first) continue
    let last = first
    while (i + 1 < profile.value.length && profile.value[i + 1]?.altitude === first.altitude)
      last = profile.value[++i]!
    labels.push({ x: (first.x + last.x) / 2, y: first.y, altitude: first.altitude })
  }
  return labels
})
const profileAreas = computed(() => {
  const areas: string[] = []
  let group: { x: number; y: number }[] = []
  const flush = () => {
    if (group.length > 1)
      areas.push(
        `M${group[0]!.x},145 ` +
          group.map((p) => `L${p.x},${p.y}`).join(' ') +
          ` L${group.at(-1)!.x},145 Z`,
      )
    group = []
  }
  for (const point of profile.value) {
    if (point) group.push(point)
    else flush()
  }
  flush()
  return areas
})
const profileLines = computed(() =>
  profile.value.flatMap((p, i) =>
    p && profile.value[i - 1] ? [{ a: profile.value[i - 1]!, b: p }] : [],
  ),
)
</script>
<template>
  <FlightPlanRouteMap :points="points" />
  <section class="space-y-2">
    <h3 class="font-semibold">{{ label('profile') }}</h3>
    <div
      v-if="vertical"
      class="flex flex-wrap gap-x-5 gap-y-1 text-xs text-slate-600 dark:text-slate-300"
    >
      <span
        >{{ t('flightPlanner.cruiseAltitude') }}
        <strong>{{ vertical.cruiseAltitude.toLocaleString() }} ft</strong></span
      >
      <span
        v-if="Math.round(vertical.peakAltitude) < vertical.cruiseAltitude"
        class="font-semibold text-amber-700 dark:text-amber-300"
      >
        {{
          t('flightPlanner.shortPeak', {
            altitude: Math.round(vertical.peakAltitude).toLocaleString(),
          })
        }}
      </span>
      <span
        >TOC <strong>{{ vertical.climbEndNm.toFixed(1) }} NM</strong></span
      >
      <span
        >TOD <strong>{{ vertical.descentStartNm.toFixed(1) }} NM</strong></span
      >
    </div>
    <svg
      v-if="profile.some(Boolean)"
      viewBox="0 0 800 180"
      class="w-full rounded-lg border border-gray-400/20 text-blue-600 dark:text-blue-400"
      role="img"
      :aria-label="label('profile')"
    >
      <defs>
        <linearGradient id="flight-altitude-fill" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#3b82f6" stop-opacity=".22" />
          <stop offset="100%" stop-color="#3b82f6" stop-opacity=".02" />
        </linearGradient>
      </defs>
      <path
        v-for="y in [25, 65, 105]"
        :key="y"
        :d="`M50 ${y} H760`"
        stroke="currentColor"
        stroke-opacity=".08"
      />
      <path
        v-for="(area, i) in profileAreas"
        :key="i"
        :d="area"
        fill="url(#flight-altitude-fill)"
      />
      <path d="M50 20 V145 H760" fill="none" stroke="currentColor" opacity=".3" />
      <line
        v-for="(line, i) in profileLines"
        :key="i"
        :x1="line.a.x"
        :y1="line.a.y"
        :x2="line.b.x"
        :y2="line.b.y"
        stroke="currentColor"
        stroke-width="2"
        stroke-linecap="round"
      />
      <template v-for="(point, i) in profile" :key="i">
        <g v-if="point">
          <circle
            :cx="point.x"
            :cy="point.y"
            r="3"
            fill="currentColor"
            stroke="white"
            stroke-width="1"
          >
            <title>{{ point.id }} · {{ point.altitude }} ft</title>
          </circle>
        </g>
      </template>
      <text
        v-for="(point, i) in altitudeLabels"
        :key="i"
        data-altitude-label
        :x="point.x"
        :y="point.y - 7"
        text-anchor="middle"
        font-size="10"
        fill="currentColor"
      >
        {{ point.altitude.toLocaleString() }} ft
      </text>
      <text x="50" y="170" font-size="11" fill="currentColor">0 NM</text>
      <text x="750" y="170" text-anchor="end" font-size="11" fill="currentColor">
        {{ totalNm?.toFixed(1) }} NM
      </text>
    </svg>
    <p v-else class="py-4 text-sm text-gray-500">{{ label('unknown') }}</p>
    <p v-if="vertical" class="text-xs text-slate-500 dark:text-slate-400">
      {{ t('flightPlanner.verticalHint') }}
    </p>
  </section>
</template>
<style scoped>
svg,
svg * {
  user-select: none;
  -webkit-user-select: none;
}
</style>
