import { describe, expect, it, vi } from 'vitest'
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
import {
  parsePlan,
  distance,
  legs,
  enrichPlan,
  mapCoordinates,
  flightPlanRouteText,
} from './flightPlanDetails'
const modern =
  'I\n1100 Version\nCYCLE 2611\nADEP KAAA\nADES KBBB\nSID TEST1\nNUMENR 3\n1 KAAA ADEP 100 0 179\n11 FIX DRCT 30000 0 -179\n1 KBBB ADES 200 1 -178\n'
describe('FMS inspection', () => {
  it('compresses consecutive airway segments while retaining every direct leg and both procedure joins', () => {
    const raw = [
      'I',
      '1100 Version',
      'CYCLE 2608',
      'ADEP KAAA',
      'SID SID1',
      'SIDTRANS A',
      'ADES KBBB',
      'STAR STAR2',
      'STARTRANS F',
      'NUMENR 8',
      '1 KAAA ADEP 0 0 0',
      '11 A DRCT 0 0 1',
      '11 B J1 0 0 2',
      '11 C J1 0 0 3',
      '11 D J2 0 0 4',
      '11 E DRCT 0 0 5',
      '11 F DRCT 0 0 6',
      '1 KBBB ADES 0 0 7',
    ].join('\n')
    expect(flightPlanRouteText(parsePlan(raw))).toBe('KAAA SID1 A J1 C J2 D DCT E DCT F STAR2 KBBB')
    expect(
      flightPlanRouteText(
        parsePlan(
          'I\n1100 Version\nADEP KAAA\nADES KBBB\nNUMENR 2\n1 KAAA ADEP 0 0 0\n1 KBBB ADES 0 0 7',
        ),
      ),
    ).toBe('KAAA DCT KBBB')
  })
  it('parses current FMS metadata, heights, airway and BOM/CRLF', () => {
    const p = parsePlan('\uFEFF' + modern.replaceAll('\n', '\r\n'))
    expect(p.version).toBe(1100)
    expect(p.fields.SID).toBe('TEST1')
    expect(p.points).toHaveLength(3)
    expect(p.points[1]?.altitude).toBe(30000)
    expect(p.issues).toEqual([])
  })
  it('parses v3 without treating numeric headers as waypoints', () => {
    const p = parsePlan('A\n3 version\n1\n2\n1 KAAA 0 10 20\n28 LATLON 15000 11 21\n0\n')
    expect(p.points).toHaveLength(2)
    expect(p.points[0]?.altitude).toBeNull()
    expect(p.issues).toEqual([])
  })
  it('uses short great-circle distance across the dateline', () => {
    const p = parsePlan(modern)
    expect(distance(p.points[0]!, p.points[1]!)).toBeCloseTo(120.08, 1)
    expect(legs(p.points)[1]?.cumulative).toBeGreaterThan(200)
  })
  it('preserves raw contents and missing-coordinate gaps without inventing distances', () => {
    const p = parsePlan(modern.replace('0 -179', 'NaN 999'))
    expect(p.raw).toContain('NaN')
    expect(p.points[1]?.lat).toBeNull()
    expect(legs(p.points).map((l) => l.nm)).toEqual([null, null])
    expect(p.issues.length).toBeGreaterThan(0)
  })
  it('reports invalid format and count mismatch without throwing away raw text', () => {
    expect(parsePlan('not a plan').issues).toContain('format')
    expect(parsePlan(modern.replace('NUMENR 3', 'NUMENR 4')).issues).toContain('count')
  })
  it('fills only unambiguous missing coordinates and never replaces plan coordinates', () => {
    const p = parsePlan(modern.replace('0 -179', 'x y'))
    const match = {
      kind: 11,
      id: 'FIX',
      latitude: 0,
      longitude: -179,
      name: 'Fix',
      source: 'user_fix.dat',
    }
    expect(enrichPlan(p, { points: [match], sources: [], warnings: [] }).points[1]?.lon).toBe(-179)
    expect(
      enrichPlan(p, { points: [match, { ...match, latitude: 40 }], sources: [], warnings: [] })
        .points[1]?.lon,
    ).toBeNull()
    expect(
      enrichPlan(parsePlan(modern), {
        points: [{ ...match, longitude: -178.99 }],
        sources: [],
        warnings: [],
      }).points[1]?.lon,
    ).toBe(-179)
  })
})

describe('map longitude wrapping', () => {
  it('keeps dateline crossings short while preserving missing coordinate gaps', () => {
    const p = parsePlan(
      'I\n1100 Version\nNUMENR 4\n11 A DRCT 10000 0 179\n11 B DRCT 10000 1 -179\n11 C DRCT 10000 x y\n11 D DRCT 10000 2 -178',
    )
    expect(mapCoordinates(p.points)).toEqual([[0, 179], [1, 181], null, [2, 182]])
  })
})
