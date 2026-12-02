import { describe, expect, it } from 'vitest'
import { flightPlanDiagram } from './flightPlanDiagram'
import { flightPlanRouteText, parsePlan, type Waypoint } from './flightPlanDetails'

const point = (
  id: string,
  lat: number | null,
  lon: number | null,
  section: Waypoint['section'] = 'enroute',
  via = 'DRCT',
): Waypoint => ({ id, lat, lon, section, via, altitude: null, kind: 11 })

describe('flight plan route drawing', () => {
  it('plots the polar great circle on the same world copy for direct and airway legs', () => {
    for (const via of ['DRCT', 'A1']) {
      const points = [point('A', 42, 117), point('B', 42, -74, 'enroute', via)]
      const { lines, markers } = flightPlanDiagram(points)
      const path = lines[0]!.coords
      expect(Math.max(...path.map(([lat]) => lat))).toBeGreaterThan(83)
      expect(path.at(-1)).toEqual([42, 286])
      expect(path.every((v, i) => !i || Math.abs(v[1] - path[i - 1]![1]) < 15)).toBe(true)
      expect(markers).toHaveLength(2)
    }
  })

  it('joins SID, airway and STAR segments at shared fixes and identifies changes in ATS route', () => {
    const points = [
      point('APT1', 0, 0),
      point('EXIT', 0, 1, 'sid', 'SID1'),
      point('SWAP', 0, 2, 'enroute', 'A1'),
      point('ENTRY', 0, 3, 'enroute', 'A2'),
      point('TURN', 1, 3, 'star', 'STAR2'),
      { ...point('APT2', 1, 4, 'star', 'STAR2'), estimated: true },
    ]
    const { lines, markers } = flightPlanDiagram(points)
    expect(lines.map((l) => [l.section, l.estimated, l.coords.length])).toEqual([
      ['sid', false, 2],
      ['enroute', false, 3],
      ['star', false, 2],
      ['star', true, 2],
    ])
    expect(markers.map((m) => m.role)).toEqual([
      'departure',
      'junction',
      'transfer',
      'junction',
      'turn',
      'destination',
    ])
    expect(markers.map((m) => m.label)).toContain('STAR · ENTRY')
    expect(lines[0]!.coords.at(-1)).toEqual(lines[1]!.coords[0])
  })
  it('keeps a straight crossing of the dateline and breaks the line at unlocated fixes', () => {
    const { lines, markers } = flightPlanDiagram([
      point('A', 0, 178),
      point('B', 0, 179),
      point('C', 0, -179),
      point('UNKNOWN', null, null),
      point('E', 1, -178),
    ])
    expect(lines).toHaveLength(1)
    expect(lines[0]!.coords).toEqual([
      [0, 178],
      [0, 179],
      [0, 181],
    ])
    expect(markers[1]!.role).toBe('fix')
  })
  it('keeps direct altitude markers out of the copyable lateral route', () => {
    const plan = parsePlan(
      'I\n1100 Version\nADEP KAAA\nADES KBBB\nNUMENR 4\n1 KAAA ADEP 2 0 0\n28 TOC DRCT 34000 0 2\n28 TOD DRCT 34000 0 4\n1 KBBB ADES 1 0 6',
    )
    expect(flightPlanRouteText(plan)).toBe('KAAA DCT KBBB')
  })
})
