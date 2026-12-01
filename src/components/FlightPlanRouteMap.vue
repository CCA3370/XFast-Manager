<script setup lang="ts">
import { computed, onMounted, onBeforeUnmount, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { invoke } from '@tauri-apps/api/core'
import * as L from 'leaflet'
import 'leaflet/dist/leaflet.css'
import { loadMapTile, type TileResult } from '@/services/mapTiles'
import { smoothMapZoom } from '@/utils/smoothMapZoom'
import type { Waypoint } from '@/services/flightPlanDetails'
import { flightPlanDiagram, sectionColors, type MarkerRole } from '@/services/flightPlanDiagram'
// Leaflet 1.9's gesture lifecycle keeps existing tile levels during a continuous
// transform; public setView() would invalidate all tiles on every animation frame.
type AnimatedMap = L.Map & {
  _moveStart(changed: boolean): void
  _moveEnd(changed: boolean): void
  _move(center: L.LatLng, zoom: number, data: { pinch: boolean; round: boolean }): void
}
const props = defineProps<{ points: Waypoint[] }>()
const { t } = useI18n()
const host = ref<HTMLDivElement | null>(null)
const toolbar = ref<HTMLDivElement | null>(null)
const failures = ref(0)
const sources = new Map<HTMLElement, string>()
let disposed = false
class CachedMapLayer extends L.GridLayer {
  private pending = new Map<HTMLElement, { controller: AbortController; revoke?: () => void }>()
  constructor() {
    super({
      maxZoom: 19,
      keepBuffer: 2,
      updateWhenZooming: true,
      updateWhenIdle: true,
      attribution:
        '&copy; <a href="https://www.openstreetmap.org/copyright">OpenStreetMap contributors</a>',
    })
    this.on('tileunload', (e) => {
      const job = this.pending.get(e.tile)
      job?.controller.abort()
      job?.revoke?.()
      this.pending.delete(e.tile)
      sources.delete(e.tile)
      failures.value = [...sources.values()].filter((s) => s === 'missing').length
    })
  }
  createTile(coords: L.Coords, done: L.DoneCallback) {
    const image = document.createElement('img')
    image.alt = ''
    image.dataset.tileKey = `${coords.z}/${coords.x}/${coords.y}`
    image.width = 256
    image.height = 256
    image.draggable = false
    const job: { controller: AbortController; revoke?: () => void } = {
      controller: new AbortController(),
    }
    this.pending.set(image, job)
    void loadMapTile(coords.z, coords.x, coords.y, job.controller.signal).then(
      (result: TileResult) => {
        if (job.controller.signal.aborted || disposed) {
          result.revoke?.()
          return
        }
        job.revoke = result.revoke
        sources.set(image, result.source)
        image.dataset.mapSource = result.source
        failures.value = [...sources.values()].filter((s) => s === 'missing').length
        image.onload = () => done(undefined, image)
        image.onerror = () => done(new Error('Map image unavailable'), image)
        image.src = result.url
      },
    )
    return image
  }
}
function refreshTiles() {
  if (map && tiles) {
    tiles.remove()
    tiles.addTo(map)
  }
}
const offline = ref(!navigator.onLine)
// Polar routes can extend beyond the last OSM tile row. Keep the tile bounds
// and scale, and let the vector overlay continue to its actual latitude.
const flightPlanCrs = {
  ...L.CRS.EPSG3857,
  projection: { ...L.Projection.SphericalMercator, MAX_LATITUDE: 89.99 },
}
let map: L.Map | undefined
let route: L.LayerGroup | undefined
let tiles: L.GridLayer | undefined
let observer: ResizeObserver | undefined
let viewport: HTMLElement | null = null
let fitFrame = 0
let sized = false
let autoFit = true
let smooth: ReturnType<typeof smoothMapZoom> | undefined
const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches
const diagram = computed(() => flightPlanDiagram(props.points))
const sections = computed(() => [...new Set(diagram.value.lines.map((line) => line.section))])
const hasEstimated = computed(() => diagram.value.lines.some((line) => line.estimated))
const bounds = computed(() => {
  const result = L.latLngBounds(diagram.value.markers.map((marker) => marker.at))
  for (const line of diagram.value.lines) {
    for (const point of line.coords) result.extend(point)
  }
  return result
})
function fit(animate = true) {
  autoFit = true
  if (!map || !host.value?.clientWidth || !host.value.clientHeight || !bounds.value.isValid())
    return
  smooth?.cancel()
  const frame = host.value.getBoundingClientRect()
  const pane = viewport?.getBoundingClientRect()
  let top = frame.top,
    bottom = frame.bottom
  if (pane && frame.height > pane.height) {
    const visibleTop = Math.max(top, pane.top),
      visibleBottom = Math.min(bottom, pane.bottom)
    if (visibleBottom - visibleTop >= 140) {
      top = visibleTop
      bottom = visibleBottom
    }
  }
  const height = bottom - top
  const toolbarSpace = (toolbar.value?.getBoundingClientRect().bottom ?? top) - top
  map.fitBounds(bounds.value, {
    paddingTopLeft: [30, top - frame.top + Math.min(height / 2, Math.max(0, toolbarSpace) + 24)],
    paddingBottomRight: [30, frame.bottom - bottom + Math.min(30, height / 10)],
    maxZoom: 12,
    animate: animate && sized && !reducedMotion,
    duration: 0.18,
  })
}
function fitAfterScroll() {
  if (!autoFit || fitFrame || !viewport || (host.value?.clientHeight ?? 0) <= viewport.clientHeight)
    return
  fitFrame = requestAnimationFrame(() => {
    fitFrame = 0
    if (autoFit) fit(false)
  })
}
type LabelDirection = 'top' | 'bottom' | 'right' | 'left'
const priority: Record<MarkerRole, number> = {
  departure: 0,
  destination: 0,
  junction: 1,
  transfer: 2,
  turn: 3,
  fix: 4,
}
const labels: {
  layer: L.Marker | L.CircleMarker
  at: L.LatLng
  title: HTMLElement
  rank: number
  direction?: LabelDirection | 'hover'
}[] = []
function placeLabels() {
  if (!map || !labels.length || map.getZoom() === undefined) return
  const { x: width, y: height } = map.getSize()
  const zoom = map.getZoom()
  const occupied: L.Bounds[] = []
  for (const label of labels) {
    const pixel = map.latLngToContainerPoint(label.at)
    const w = label.title.textContent!.length * 7 + 16,
      h = 21
    const offsets: [LabelDirection, number, number][] = [
      ['top', -w / 2, -h - 12],
      ['bottom', -w / 2, 12],
      ['right', 12, -h / 2],
      ['left', -w - 12, -h / 2],
    ]
    let direction: LabelDirection | 'hover' = 'hover'
    if (label.rank <= 1 || zoom >= [0, 0, 7, 8, 11][label.rank]!) {
      for (const [side, dx, dy] of offsets) {
        const min = pixel.add([dx, dy]),
          max = min.add([w, h])
        const box = L.bounds(min, max)
        if (
          min.x < 1 ||
          min.y < 1 ||
          max.x >= width ||
          max.y >= height ||
          occupied.some((b) => b.intersects(box))
        )
          continue
        occupied.push(box)
        direction = side
        break
      }
    }
    if (direction === label.direction) continue
    label.direction = direction
    const offset: Record<LabelDirection | 'hover', [number, number]> = {
      top: [0, -7],
      bottom: [0, 7],
      left: [-7, 0],
      right: [7, 0],
      hover: [0, -6],
    }
    label.layer.unbindTooltip().bindTooltip(label.title, {
      permanent: direction !== 'hover',
      direction: direction === 'hover' ? 'top' : direction,
      offset: offset[direction],
      className: 'flight-route-label',
    })
  }
}
let fittedAirports = ''
function draw() {
  if (!map || !route) return
  route.clearLayers()
  labels.length = 0
  const { lines, markers } = diagram.value
  if (!markers.length) {
    fittedAirports = ''
    map.setView([0, 0], 2)
    return
  }
  const stroke: L.PolylineOptions = {
    smoothFactor: 0,
    lineJoin: 'miter',
    lineCap: 'butt',
    interactive: false,
  }
  for (const line of lines) {
    L.polyline(line.coords, { ...stroke, color: '#fff', weight: 6.5, opacity: 0.92 }).addTo(route)
  }
  for (const line of lines) {
    L.polyline(line.coords, {
      ...stroke,
      color: sectionColors[line.section],
      weight: 3.5,
      opacity: 1,
      className: 'flight-leg-' + line.section,
      dashArray: line.estimated ? '6 5' : undefined,
    }).addTo(route)
  }
  // Draw significant symbols last so ordinary fixes cannot cover a junction or airport.
  for (const marker of [...markers].sort((a, b) => priority[b.role] - priority[a.role])) {
    const at = L.latLng(marker.at)
    const title = document.createElement('span')
    title.textContent = marker.label
    let layer: L.Marker | L.CircleMarker
    const color = sectionColors[marker.section]
    if (marker.role === 'fix' || marker.role === 'turn') {
      const turn = marker.role === 'turn'
      layer = L.circleMarker(at, {
        radius: turn ? 4 : 2.3,
        color: turn ? color : '#fff',
        weight: turn ? 2.4 : 1,
        fillColor: turn ? '#fff' : color,
        fillOpacity: 1,
        className: 'flight-point-' + marker.role,
      })
    } else {
      const symbol = document.createElement('span')
      symbol.className = 'route-symbol ' + marker.role
      symbol.style.setProperty('--route-color', color)
      const size = priority[marker.role] === 0 ? 17 : 12
      layer = L.marker(at, {
        icon: L.divIcon({
          html: symbol,
          className: 'flight-map-marker',
          iconSize: [size, size],
          iconAnchor: [size / 2, size / 2],
        }),
        keyboard: false,
        zIndexOffset: (3 - priority[marker.role]) * 1000,
        alt: marker.label,
      })
    }
    layer.addTo(route)
    labels.push({ layer, at, title, rank: priority[marker.role] })
  }
  labels.sort((a, b) => a.rank - b.rank)
  const airports = JSON.stringify([markers[0]!.at, markers.at(-1)!.at])
  if (autoFit || airports !== fittedAirports) {
    fittedAirports = airports
    fit(false)
  }
  placeLabels()
}
function networkOnline() {
  offline.value = false
  refreshTiles()
}
function networkOffline() {
  offline.value = true
}
onMounted(() => {
  if (!host.value) return
  viewport = host.value.closest<HTMLElement>('[data-flight-plan-viewport]')
  map = L.map(host.value, {
    crs: flightPlanCrs,
    zoomControl: false,
    minZoom: 0,
    maxZoom: 19,
    zoomAnimation: !reducedMotion,
    fadeAnimation: !reducedMotion,
    markerZoomAnimation: !reducedMotion,
    zoomSnap: 0,
    scrollWheelZoom: false,
    zoomDelta: 1,
    worldCopyJump: false,
  })
  tiles = new CachedMapLayer()
  tiles.addTo(map)
  route = L.layerGroup().addTo(map)
  L.control.scale({ imperial: false }).addTo(map)
  map.on('zoomend moveend resize', placeLabels)
  map.on('dragstart boxzoomstart dblclick', () => {
    autoFit = false
  })
  draw()
  smooth = smoothMapZoom(
    {
      begin: () => {
        autoFit = false
        host.value?.classList.add('is-zooming')
        ;(map as AnimatedMap)._moveStart(true)
      },
      end: () => {
        ;(map as AnimatedMap)._moveEnd(true)
        host.value?.classList.remove('is-zooming')
      },
      getZoom: () => map!.getZoom(),
      getMinZoom: () => map!.getMinZoom(),
      getMaxZoom: () => map!.getMaxZoom(),
      setZoomAround: (point, zoom) => {
        const half = map!.getSize().divideBy(2)
        const offset = L.point(point)
          .subtract(half)
          .multiplyBy(1 - 1 / map!.getZoomScale(zoom))
        const center = map!.containerPointToLatLng(half.add(offset))
        ;(map as AnimatedMap)._move(center, zoom, { pinch: true, round: false })
      },
    },
    host.value,
  )
  observer = new ResizeObserver(() => {
    if (!host.value?.clientWidth || !host.value.clientHeight) return
    map?.invalidateSize({ animate: false })
    if (autoFit) fit(false)
    sized = true
  })
  observer.observe(host.value)
  if (toolbar.value) observer.observe(toolbar.value)
  if (viewport) {
    observer.observe(viewport)
    viewport.addEventListener('scroll', fitAfterScroll, { passive: true })
  }
  window.addEventListener('online', networkOnline)
  window.addEventListener('offline', networkOffline)
})
watch(() => props.points, draw)
onBeforeUnmount(() => {
  viewport?.removeEventListener('scroll', fitAfterScroll)
  cancelAnimationFrame(fitFrame)
  window.removeEventListener('online', networkOnline)
  window.removeEventListener('offline', networkOffline)
  smooth?.dispose()
  observer?.disconnect()
  map?.remove()
  map = undefined
  disposed = true
  sources.clear()
})
function attribution(event: MouseEvent) {
  const target = (event.target as HTMLElement).closest('a')
  if (!target) return
  event.preventDefault()
  const href = target.href
  if (href.startsWith('https://leafletjs.com') || href.startsWith('https://www.openstreetmap.org/'))
    void invoke('open_url', { url: href }).catch(() => {})
}
</script>
<template>
  <section class="relative isolate min-h-[clamp(16rem,44vh,26rem)] p-2">
    <div
      ref="host"
      class="route-map absolute inset-0 rounded-lg border border-gray-400/20"
      role="region"
      :aria-label="t('flightPlanDetails.route')"
      @click="attribution"
    />
    <div
      ref="toolbar"
      class="pointer-events-none sticky top-2 z-10 space-y-1 rounded-md bg-white/95 px-2.5 py-2 text-slate-800 shadow-sm dark:bg-slate-900/95 dark:text-slate-100"
    >
      <div class="flex items-center justify-between gap-2">
        <h3 class="text-sm font-semibold">{{ t('flightPlanDetails.route') }}</h3>
        <div class="pointer-events-auto flex gap-1 text-sm">
          <button
            class="map-button"
            :aria-label="t('flightPlanDetails.zoomOut')"
            @click="smooth?.step(-1)"
            v-text="'−'"
          /><button
            class="map-button"
            :aria-label="t('flightPlanDetails.zoomIn')"
            @click="smooth?.step(1)"
            v-text="'+'"
          /><button class="map-button" @click="fit()">{{ t('flightPlanDetails.fit') }}</button>
        </div>
      </div>
      <div
        v-if="sections.length"
        class="route-legend flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-slate-600 dark:text-slate-300"
      >
        <span v-for="section in sections" :key="section"
          ><i class="legend-line" :style="{ borderColor: sectionColors[section] }" />{{
            section === 'enroute' ? t('flightPlanner.enroute') : section.toUpperCase()
          }}</span
        >
        <span v-if="hasEstimated"
          ><i class="legend-line border-dashed" />{{ t('flightPlanner.estimated') }}</span
        >
        <span><b aria-hidden="true">▲</b>{{ t('flightPlanDetails.departure') }}</span>
        <span><b aria-hidden="true">■</b>{{ t('flightPlanDetails.destination') }}</span>
        <span v-if="diagram.markers.some((m) => m.role === 'junction' || m.role === 'transfer')"
          ><b aria-hidden="true">◇</b>{{ t('flightPlanner.junction') }}</span
        >
      </div>
      <p v-if="failures" role="status" class="text-xs text-amber-600">
        {{ t('flightPlanDetails.missingMap') }}
      </p>
      <p v-else-if="offline" role="status" class="text-xs text-amber-600">
        {{ t('flightPlanDetails.mapUnavailable') }}
      </p>
    </div>
  </section>
</template>
<style scoped>
.route-map.is-zooming :deep(.leaflet-tile-container) {
  will-change: transform;
}
.route-map :deep(.leaflet-zoom-anim .leaflet-zoom-animated) {
  transition-duration: 0.14s;
}
.route-map {
  z-index: 0;
  background: #e5edf3;
}
.route-legend span {
  display: inline-flex;
  align-items: center;
  gap: 0.3rem;
}
.legend-line {
  width: 1.1rem;
  border-top-width: 3px;
}
.route-map :deep(.route-symbol) {
  display: block;
  width: 100%;
  height: 100%;
  box-sizing: border-box;
  background: var(--route-color);
  border: 2px solid white;
  box-shadow: 0 0 0 1px var(--route-color);
}
.route-map :deep(.departure) {
  border: 0;
  background: white;
  clip-path: polygon(50% 0, 100% 100%, 0 100%);
}
.route-map :deep(.departure::after) {
  content: '';
  position: absolute;
  inset: 3px 3px 2px;
  background: var(--route-color);
  clip-path: polygon(50% 0, 100% 100%, 0 100%);
}
.route-map :deep(.destination) {
  border-radius: 2px;
}
.route-map :deep(.junction),
.route-map :deep(.transfer) {
  transform: rotate(45deg) scale(0.85);
}
.route-map :deep(.transfer) {
  background: white;
  border-color: var(--route-color);
  box-shadow: 0 0 0 1.5px white;
}
.route-map,
.route-map :deep(*) {
  user-select: none;
  -webkit-user-select: none;
}
.route-map :deep(.flight-route-label) {
  background: rgb(255 255 255 / 90%);
  border: 1px solid rgb(148 163 184 / 25%);
  border-radius: 5px;
  box-shadow: 0 1px 4px rgb(15 23 42 / 12%);
  color: #153f85;
  font:
    11px ui-monospace,
    monospace;
  padding: 2px 4px;
}
.map-button {
  border: 1px solid #94a3b84d;
  border-radius: 0.375rem;
  padding: 0.2rem 0.65rem;
}
</style>
