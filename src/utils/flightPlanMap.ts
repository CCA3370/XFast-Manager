import * as L from 'leaflet'

// Keep polar route geometry at its actual latitude. The tile grid still ends at the
// Web Mercator limits and repeats indefinitely across the antimeridian.
const crs = {
  ...L.CRS.EPSG3857,
  projection: { ...L.Projection.SphericalMercator, MAX_LATITUDE: 89.99 },
}
const northTileEdge = crs.pointToLatLng(L.point(0, 0), 0).lat
const tileBounds = L.latLngBounds([-northTileEdge, -Infinity], [northTileEdge, Infinity])

// Leaflet 1.9 routes native pinch gestures and animated tile transforms through
// these hooks without going through setView's bounds checks.
declare module 'leaflet' {
  interface Map {
    _moveStart(zoomChanged: boolean, noMoveStart?: boolean): this
    _moveEnd(zoomChanged: boolean): this
    _move(center: L.LatLng, zoom: number, data?: object, silent?: boolean): this
    _animateZoom(center: L.LatLng, zoom: number, start: boolean, noUpdate?: boolean): void
  }
}

export class FlightPlanMap extends L.Map {
  constructor(host: HTMLElement, options: L.MapOptions) {
    super(host, {
      ...options,
      crs,
      maxBounds: tileBounds,
      maxBoundsViscosity: 1,
      bounceAtZoomLimits: false,
      trackResize: false,
    })
  }

  override getMinZoom() {
    return Math.max(0, crs.zoom(this.getSize().y))
  }

  private limitLatitude(center: L.LatLng, zoom: number) {
    const halfHeight = this.getSize().y / 2
    const point = this.project(center, zoom)
    const y = Math.max(halfHeight, Math.min(crs.scale(zoom) - halfHeight, point.y))
    return y === point.y ? center : this.unproject(L.point(point.x, y), zoom)
  }

  override _move(center: L.LatLng, zoom: number, data?: object, silent?: boolean) {
    zoom = Math.max(zoom, this.getMinZoom())
    return super._move(this.limitLatitude(center, zoom), zoom, data, silent)
  }

  override _animateZoom(center: L.LatLng, zoom: number, start: boolean, noUpdate?: boolean) {
    zoom = Math.max(zoom, this.getMinZoom())
    super._animateZoom(this.limitLatitude(center, zoom), zoom, start, noUpdate)
  }

  moveZoomAround(point: [number, number], zoom: number) {
    const half = this.getSize().divideBy(2)
    const offset = L.point(point)
      .subtract(half)
      .multiplyBy(1 - 1 / this.getZoomScale(zoom))
    this._move(this.containerPointToLatLng(half.add(offset)), zoom, { pinch: true, round: false })
  }
}
