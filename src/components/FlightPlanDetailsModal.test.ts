// @vitest-environment happy-dom
import { flushPromises, mount } from '@vue/test-utils'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import FlightPlanDetailsModal from './FlightPlanDetailsModal.vue'
import { parsePlan } from '@/services/flightPlanDetails'
const api = vi.hoisted(() => ({ invoke: vi.fn() }))
vi.mock('@/components/FlightPlanRouteMap.vue', () => ({
  default: { template: '<div data-map-stub />' },
}))
vi.mock('@tauri-apps/api/core', () => api)
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
beforeEach(() => {
  vi.resetAllMocks()
  api.invoke.mockResolvedValue({ points: [], sources: [], warnings: [] })
})
describe('automatic navigation and separate inspector sections', () => {
  it('shows cruise and attainable peak data with the route summary for a short flight', async () => {
    const plan = parsePlan(
      'I\n1100 Version\nADEP KPAO\nADES KSQL\nNUMENR 2\n1 KPAO ADEP 4 37.46 -122.11\n1 KSQL ADES 5 37.51 -122.25',
    )
    const wrapper = mount(FlightPlanDetailsModal, {
      props: {
        name: 'KPAOKSQL.fms',
        root: '/sim',
        plan: {
          ...plan,
          track: plan.points,
          profile: {
            cruiseAltitude: 35000,
            peakAltitude: 1071,
            climbEndNm: 3.5,
            descentStartNm: 3.5,
            totalNm: 7.1,
          },
        },
      },
      attachTo: document.body,
    })
    await flushPromises()
    const summary = document.querySelector('dialog [data-testid="route-text"]')?.closest('section')
    expect(summary?.textContent).toContain('flightPlanner.shortPeak')
    expect(summary?.textContent).toContain((35000).toLocaleString() + ' ft')
    expect(summary?.textContent).toContain('3.5 NM')
    wrapper.unmount()
  })
  it('does not scan navigation for complete coordinates and separates waypoints from legs', async () => {
    const wrapper = mount(FlightPlanDetailsModal, {
      props: {
        name: 'route.fms',
        root: '/sim',
        plan: parsePlan('I\n1100 Version\nNUMENR 2\n11 A DRCT 10000 0 0\n11 B DRCT 10000 0 1'),
      },
      attachTo: document.body,
    })
    await flushPromises()
    expect(api.invoke).not.toHaveBeenCalled()
    expect(document.querySelector('dialog header')?.textContent).not.toContain('FMS')
    expect(document.querySelector('dialog')?.textContent).not.toContain('flightPlanDetails.navHint')
    expect(document.querySelector('dialog')?.textContent).not.toContain('flightPlanDetails.altHint')

    const tabs = document.querySelectorAll('dialog nav button')
    expect(tabs).toHaveLength(4)
    ;(tabs[1] as HTMLButtonElement).click()
    await flushPromises()
    expect(document.querySelectorAll('dialog table')).toHaveLength(1)
    ;(tabs[2] as HTMLButtonElement).click()
    await flushPromises()
    expect(document.querySelectorAll('dialog table')).toHaveLength(1)
    expect(wrapper.text()).not.toContain('flightPlanDetails.navigation')
    wrapper.unmount()
  })
  it('automatically queries local navigation when a supported point lacks coordinates', async () => {
    const wrapper = mount(FlightPlanDetailsModal, {
      props: {
        name: 'route.fms',
        root: '/sim',
        plan: parsePlan('I\n1100 Version\nNUMENR 1\n11 MISSING DRCT 10000 x y'),
      },
      attachTo: document.body,
    })
    await flushPromises()
    expect(api.invoke).toHaveBeenCalledWith('lookup_flight_plan_navigation', {
      xplanePath: '/sim',
      identifiers: ['MISSING'],
    })
    wrapper.unmount()
  })
})
