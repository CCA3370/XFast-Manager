// @vitest-environment happy-dom
import * as L from 'leaflet'
import { mount } from '@vue/test-utils'
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import FlightPlanRouteMap from './FlightPlanRouteMap.vue'

vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/services/mapTiles', () => ({
  loadMapTile: async () => ({ source: 'cache', url: 'data:image/svg+xml,<svg/>' }),
}))

const maps: L.Map[] = []
let height: number
let resize: () => void
let unmount: () => void

beforeAll(() => {
  L.Map.addInitHook(function (this: L.Map) {
    maps.push(this)
  })
})
beforeEach(() => {
  height = 577
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockImplementation(() => height)
  vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(460)
  vi.stubGlobal(
    'ResizeObserver',
    class {
      constructor(callback: () => void) {
        resize = callback
      }
      observe() {}
      disconnect() {}
    },
  )
})
afterEach(() => {
  unmount()
  maps.length = 0
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

function mountMap() {
  const wrapper = mount(FlightPlanRouteMap, { props: { points: [] }, attachTo: document.body })
  unmount = () => wrapper.unmount()
}

function expectTileCoverage(map: L.Map) {
  const viewport = map.getPixelBounds()
  const tiles = map.getPixelWorldBounds()
  expect(viewport.min!.y).toBeGreaterThanOrEqual(tiles.min!.y - 0.5)
  expect(viewport.max!.y).toBeLessThanOrEqual(tiles.max!.y + 0.5)
}

describe('flight plan map tile coverage', () => {
  it('waits for the preview dialog to open before measuring the first view', () => {
    height = 0
    mountMap()
    expect(maps).toHaveLength(0)
    height = 740
    resize()
    const map = maps[0]!
    expect(map.getSize().y).toBe(height)
    expect(map.getPixelWorldBounds(map.getMinZoom()).getSize().y).toBeCloseTo(height)
  })

  it('fits the tile world to the frame height and keeps wrapped longitudes accessible', () => {
    mountMap()
    const map = maps[0]!
    map.setView([80, 540], -2, { animate: false })
    expect(map.getPixelWorldBounds().getSize().y).toBeCloseTo(height)
    expectTileCoverage(map)
    expect(map.getCenter().lng).toBeCloseTo(540)
    for (const latitude of [-89, 89]) {
      map.setView([latitude, -410], 4, { animate: false })
      expectTileCoverage(map)
      expect(map.getCenter().lng).toBeCloseTo(-410)
    }
  })

  it('updates the zoom floor and the manual view when the frame grows or shrinks', () => {
    mountMap()
    const map = maps[0]!
    map.fire('dragstart')
    map.setView([-78, 182], map.getMinZoom(), { animate: false })
    height = 905
    resize()
    expectTileCoverage(map)
    expect(map.getPixelWorldBounds(map.getMinZoom()).getSize().y).toBeCloseTo(height)
    height = 224
    resize()
    map.setZoom(-2, { animate: false })
    expect(map.getZoom()).toBe(0)
    expectTileCoverage(map)
    expect(map.getCenter().lng).toBeCloseTo(182, 0)
  })

  it('keeps both edges covered throughout an off-centre smooth wheel zoom', () => {
    mountMap()
    const map = maps[0]!
    map.setView([78, 180], 4, { animate: false })
    let render: FrameRequestCallback
    vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => {
      render = callback
      return 1
    })
    const gaps: number[] = []
    map.on('zoom', () => {
      const view = map.getPixelBounds()
      const world = map.getPixelWorldBounds()
      gaps.push(Math.max(world.min!.y - view.min!.y, view.max!.y - world.max!.y))
    })
    const host = map.getContainer()
    for (let i = 0; i < 4; i++) {
      const event = new MouseEvent('wheel', { clientX: 80, clientY: height - 8 })
      host.dispatchEvent(Object.assign(event, { deltaY: 240, deltaMode: 0 }))
    }
    for (let t = 16; t < 1000 && host.classList.contains('is-zooming'); t += 16) render!(t)
    expect(map.getZoom()).toBe(map.getMinZoom())
    expect(gaps.length).toBeGreaterThan(1)
    expect(Math.max(...gaps)).toBeLessThanOrEqual(0.5)
  })
})
