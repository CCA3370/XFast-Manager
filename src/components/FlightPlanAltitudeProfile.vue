<script setup lang="ts">
import { computed, useTemplateRef } from 'vue'
import { useElementSize } from '@vueuse/core'
import { useI18n } from 'vue-i18n'
import { legs, type VerticalProfile, type Waypoint } from '@/services/flightPlanDetails'
const props = defineProps<{ points: Waypoint[]; vertical?: VerticalProfile }>()
const { t } = useI18n()
const label = (key: string) => t(`flightPlanDetails.${key}`)
const frame = useElementSize(useTemplateRef('profileFrame'))
const plot = computed(() => {
  const width = frame.width.value || 480
  const height = frame.height.value || 144
  return { width, height, left: 16, right: width - 16, top: 20, bottom: height - 24 }
})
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
  const { left, right, top, bottom } = plot.value
  return samples.map((p) => {
    const x = p.station
    if (x === null || x === undefined || p.altitude === null) return null
    return {
      x: left + (x / total) * (right - left),
      y: bottom - ((p.altitude - low) / (high - low)) * (bottom - top),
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
  const { bottom } = plot.value
  const areas: string[] = []
  let group: { x: number; y: number }[] = []
  const flush = () => {
    if (group.length > 1)
      areas.push(
        `M${group[0]!.x},${bottom} ` +
          group.map((p) => `L${p.x},${p.y}`).join(' ') +
          ` L${group.at(-1)!.x},${bottom} Z`,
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
  <section class="@container flex min-w-0 flex-col gap-2">
    <h3 class="font-semibold">{{ label('profile') }}</h3>
    <div
      ref="profileFrame"
      class="profile-frame relative grid w-full flex-1 place-items-center rounded-lg border border-gray-400/20"
    >
      <svg
        v-if="profile.some(Boolean)"
        :viewBox="`0 0 ${plot.width} ${plot.height}`"
        font-size="12"
        class="absolute inset-0 size-full text-blue-600 dark:text-blue-400"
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
          v-for="fraction in [0, 0.25, 0.5, 0.75]"
          :key="fraction"
          :d="`M${plot.left} ${plot.top + fraction * (plot.bottom - plot.top)} H${plot.right}`"
          stroke="currentColor"
          stroke-opacity=".08"
        />
        <path
          v-for="(area, i) in profileAreas"
          :key="i"
          :d="area"
          fill="url(#flight-altitude-fill)"
        />
        <path
          :d="`M${plot.left} ${plot.top} V${plot.bottom} H${plot.right}`"
          fill="none"
          stroke="currentColor"
          opacity=".3"
        />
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
          :text-anchor="point.x < 40 ? 'start' : point.x > plot.width - 40 ? 'end' : 'middle'"
          fill="currentColor"
        >
          {{ point.altitude.toLocaleString() }} ft
        </text>
        <text :x="plot.left" :y="plot.height - 7" fill="currentColor">0 NM</text>
        <text :x="plot.right" :y="plot.height - 7" text-anchor="end" fill="currentColor">
          {{ totalNm?.toFixed(1) }} NM
        </text>
      </svg>
      <p v-else class="text-sm text-gray-500">{{ label('unknown') }}</p>
    </div>
  </section>
</template>
<style scoped>
.profile-frame {
  min-height: var(--profile-min-height, clamp(7rem, 28cqw, 12rem));
}
svg,
svg * {
  user-select: none;
  -webkit-user-select: none;
}
</style>
