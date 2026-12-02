import { mapCoordinates, type Waypoint } from './flightPlanDetails'

type Coordinate = [number, number]
export type RouteSection = NonNullable<Waypoint['section']>
export type MarkerRole = 'departure' | 'destination' | 'junction' | 'transfer' | 'turn' | 'fix'
export const sectionColors: Record<RouteSection, string> = {
  sid: '#08786e',
  enroute: '#245cc4',
  star: '#b45309',
}
const section = (p: Waypoint) => p.section ?? 'enroute'
const airway = (via: string) => (['ADEP', 'ADES', 'DCT', 'DRCT', ''].includes(via) ? 'DCT' : via)
const rad = Math.PI / 180

function bearing(from: Coordinate, to: Coordinate) {
  const a = from[0] * rad,
    b = to[0] * rad,
    d = (to[1] - from[1]) * rad
  return (
    Math.atan2(
      Math.sin(d) * Math.cos(b),
      Math.cos(a) * Math.sin(b) - Math.sin(a) * Math.cos(b) * Math.cos(d),
    ) / rad
  )
}

// Leaflet connects projected pixels. Sample each long geographic leg independently so
// polar arcs follow the globe and published turns still meet exactly at their fixes.
function appendLeg(line: Coordinate[], from: Coordinate, to: Coordinate) {
  const a = from[0] * rad,
    b = to[0] * rad,
    longitude = to[1] - from[1]
  const haversine =
    Math.sin((b - a) / 2) ** 2 + Math.cos(a) * Math.cos(b) * Math.sin((longitude * rad) / 2) ** 2
  const arc = 2 * Math.asin(Math.sqrt(Math.min(1, Math.max(0, haversine))))
  if (arc > 2 * rad || Math.abs(longitude) > 4) {
    const course = bearing(from, to) * rad
    const steps = Math.ceil(Math.max(arc / rad, Math.abs(longitude) / 8))
    for (let i = 1; i < steps; i++) {
      const fraction = i / steps,
        angle = arc * fraction
      const north = Math.sin(a) * Math.cos(angle) + Math.cos(a) * Math.sin(angle) * Math.cos(course)
      const lat = Math.asin(Math.max(-1, Math.min(1, north)))
      const east =
        Math.atan2(
          Math.sin(course) * Math.sin(angle) * Math.cos(a),
          Math.cos(angle) - Math.sin(a) * Math.sin(lat),
        ) / rad
      const lon = from[1] + east + 360 * Math.round((longitude * fraction - east) / 360)
      line.push([lat / rad, lon])
    }
  }
  line.push(to)
}

export function flightPlanDiagram(points: Waypoint[]) {
  const coords = mapCoordinates(points)
  const lines: { section: RouteSection; estimated: boolean; coords: Coordinate[] }[] = []
  const markers: {
    at: Coordinate
    role: MarkerRole
    section: RouteSection
    label: string
  }[] = []
  let line: (typeof lines)[number] | undefined
  points.forEach((p, i) => {
    const at = coords[i],
      previous = coords[i - 1],
      next = coords[i + 1]
    if (!at) {
      line = undefined
      return
    }
    const incoming = section(p),
      outgoing = points[i + 1] ? section(points[i + 1]!) : incoming
    const estimated = !!p.estimated
    if (previous) {
      if (!line || line.section !== incoming || line.estimated !== estimated) {
        line = { section: incoming, estimated, coords: [previous] }
        lines.push(line)
      }
      appendLeg(line.coords, previous, at)
    }
    let role: MarkerRole = 'fix'
    if (i === 0) role = 'departure'
    else if (i === points.length - 1) role = 'destination'
    else if (incoming !== outgoing) role = 'junction'
    else if (incoming === 'enroute' && airway(p.via) !== airway(points[i + 1]!.via))
      role = 'transfer'
    else if (previous && next) {
      // Reverse the inbound bearing at the vertex to compare both courses at the same location.
      const turn = Math.abs(((bearing(at, next) - bearing(at, previous) + 720) % 360) - 180)
      if (turn >= 18) role = 'turn'
    }
    const colorSection =
      i === 0 || (role === 'junction' && incoming === 'enroute') ? outgoing : incoming
    const prefix =
      role === 'junction'
        ? [incoming, outgoing]
            .filter((s) => s !== 'enroute')
            .map((s) => s.toUpperCase())
            .join('/')
        : ''
    markers.push({
      at,
      role,
      section: colorSection,
      label: prefix ? prefix + ' · ' + p.id : p.id,
    })
  })
  return { coords, lines, markers }
}
