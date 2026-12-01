// @vitest-environment happy-dom
import { DOMWrapper, flushPromises, mount } from '@vue/test-utils'
import { reactive, watch } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import FlightPlans from './FlightPlans.vue'
import { parsePlan } from '@/services/flightPlanDetails'

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  open: vi.fn(),
  confirm: vi.fn(),
  stop: vi.fn(),
  listen: vi.fn(),
  copy: vi.fn(),
  app: { xplanePath: '/sim' },
}))
vi.mock('@/components/FlightPlanRouteMap.vue', () => ({
  default: { template: '<div data-map-stub />' },
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }))
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({ writeText: mocks.copy }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: mocks.open }))
vi.mock('@tauri-apps/api/webviewWindow', () => ({
  getCurrentWebviewWindow: () => ({ onDragDropEvent: mocks.listen }),
}))
const app = reactive(mocks.app)
let generation = 0
watch(
  () => app.xplanePath,
  () => {
    generation += 1
  },
  { flush: 'sync' },
)
vi.mock('@/stores/app', () => ({
  useAppStore: () =>
    Object.assign(app, {
      captureXplaneContext: () => {
        const captured = generation
        return { path: app.xplanePath, isCurrent: () => captured === generation }
      },
    }),
}))
vi.mock('@/stores/modal', () => ({ useModalStore: () => ({ showConfirm: mocks.confirm }) }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))

beforeEach(() => {
  vi.resetAllMocks()
  localStorage.clear()
  reactive(mocks.app).xplanePath = '/sim'
  mocks.listen.mockResolvedValue(mocks.stop)
  mocks.invoke.mockResolvedValue([])
})

function generated(raw: string) {
  return {
    content: raw,
    track: parsePlan(raw).points,
    profile: {
      cruiseAltitude: 31000,
      peakAltitude: 31000,
      climbEndNm: 100,
      descentStartNm: 260,
      totalNm: 360,
    },
  }
}

describe('flight plan management', () => {
  it('remembers the last slider position from both the form and the preview when reopened', async () => {
    const raw =
      'I\n1100 Version\nADEP KSEA\nADES KSFO\nNUMENR 2\n1 KSEA ADEP 400 47 -122\n1 KSFO ADES 13 37 -122'
    mocks.invoke.mockImplementation(async (cmd) =>
      cmd === 'generate_flight_plan' ? Array.from({ length: 5 }, () => generated(raw)) : [],
    )
    async function openPlanner() {
      const wrapper = mount(FlightPlans, { attachTo: document.body })
      await wrapper.get('header button').trigger('click')
      return wrapper
    }
    const first = await openPlanner()
    expect(first.get<HTMLInputElement>('input[type=range]').element.value).toBe('2')
    await first.get('input[type=range]').setValue('4')
    first.unmount()
    const second = await openPlanner()
    expect(second.get<HTMLInputElement>('input[type=range]').element.value).toBe('4')
    await second.get('[name=departure]').setValue('KSEA')
    await second.get('[name=arrival]').setValue('KSFO')
    await second.get('form').trigger('submit')
    await flushPromises()
    const dialog = new DOMWrapper(document.querySelector('dialog')!)
    await dialog.get('input[type=range]').setValue('0')
    second.unmount()
    const third = await openPlanner()
    expect(third.get<HTMLInputElement>('input[type=range]').element.value).toBe('0')
    expect(third.get<HTMLInputElement>('[name=departure]').element.value).toBe('')
    expect(third.get<HTMLInputElement>('[name=arrival]').element.value).toBe('')
    third.unmount()
  })

  it('submits flight levels and feet as the same altitude and rejects invalid levels', async () => {
    const wrapper = mount(FlightPlans)
    await wrapper.get('header button').trigger('click')
    await wrapper.get('[name=departure]').setValue('KSEA')
    await wrapper.get('[name=arrival]').setValue('KSFO')
    const input = wrapper.get('[name=cruiseAltitude]')
    const button = wrapper.get('button[type=submit]')
    for (const [text, feet] of [
      ['FL350', 35000],
      ['35000', 35000],
      [' fl 095 ', 9500],
      ['FL001', 100],
      ['FL600', 60000],
    ] as const) {
      await input.setValue(text)
      expect(button.element).toHaveProperty('disabled', false)
      await wrapper.get('form').trigger('submit')
      await flushPromises()
      expect(mocks.invoke).toHaveBeenLastCalledWith(
        'generate_flight_plan',
        expect.objectContaining({ cruiseAltitude: feet }),
      )
    }
    mocks.invoke.mockClear()
    for (const text of ['FL', 'FL000', 'FL601', 'FL35000', 'FL35.5', 'FL35x', '99', '60001']) {
      await input.setValue(text)
      expect(button.element).toHaveProperty('disabled', true)
      await wrapper.get('form').trigger('submit')
    }
    expect(mocks.invoke).not.toHaveBeenCalled()
    wrapper.unmount()
  })

  it('generates, previews, copies and exports the same route before refreshing the list', async () => {
    const raw =
      'I\n1100 Version\nCYCLE 2608\nADEP KAAA\nDEPRWY RW09\nSID DEPAR1\nADES KBBB\nDESRWY RW27\nSTAR ARRIV2\nNUMENR 4\n1 KAAA ADEP 1 0 0\n11 START DRCT 0 0 1\n11 END J1 0 0 5\n1 KBBB ADES 2 0 6\n'
    const name = 'KAAAKBBB.1.fms'
    let saved = false
    mocks.invoke.mockImplementation(async (command: string) => {
      if (command === 'generate_flight_plan') return Array.from({ length: 5 }, () => generated(raw))
      if (command === 'read_flight_plan') return raw
      if (command === 'export_generated_flight_plan') {
        saved = true
        return name
      }
      return saved ? [{ name, size: raw.length, modified: 1 }] : []
    })
    const wrapper = mount(FlightPlans, { attachTo: document.body })
    await wrapper.get('header button').trigger('click')
    const departure = wrapper.get<HTMLInputElement>('[name=departure]')
    const arrival = wrapper.get<HTMLInputElement>('[name=arrival]')
    expect(departure.element).toMatchObject({ value: '', placeholder: '' })
    expect(arrival.element).toMatchObject({ value: '', placeholder: '' })
    expect(wrapper.get('button[type=submit]').element).toHaveProperty('disabled', true)
    await departure.setValue('kaaa')
    await arrival.setValue('KAAA')
    expect(wrapper.get('button[type=submit]').element).toHaveProperty('disabled', true)
    await arrival.setValue('kbbb')
    await wrapper.get('[name=cruiseAltitude]').setValue('70000')
    expect(wrapper.get('button[type=submit]').element).toHaveProperty('disabled', true)
    await wrapper.get('[name=cruiseAltitude]').setValue('31000')
    await wrapper.get('[type=range]').setValue('4')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(mocks.invoke).toHaveBeenCalledWith('generate_flight_plan', {
      xplanePath: '/sim',
      departure: 'KAAA',
      arrival: 'KBBB',
      cruiseAltitude: 31000,
    })
    expect(mocks.invoke).not.toHaveBeenCalledWith('export_generated_flight_plan', expect.anything())
    const dialog = new DOMWrapper(document.querySelector('dialog')!)
    expect(dialog.get('[data-testid=route-text]').text()).toBe(
      'KAAA DEPAR1 START J1 END ARRIV2 KBBB',
    )
    await dialog.get('[aria-label="flightPlanner.copyRoute"]').trigger('click')
    expect(mocks.copy).toHaveBeenCalledWith('KAAA DEPAR1 START J1 END ARRIV2 KBBB')
    await dialog.findAll('nav button')[3]!.trigger('click')
    expect(dialog.get('pre').element.textContent).toBe(raw)
    await dialog.get('footer button').trigger('click')
    await flushPromises()
    expect(mocks.invoke).toHaveBeenCalledWith('export_generated_flight_plan', {
      xplanePath: '/sim',
      content: raw,
    })
    expect(dialog.get('[role=status]').text()).toBe('flightPlanner.saved')
    await dialog.get('header button').trigger('click')
    await wrapper.get('section > button').trigger('click')
    expect(wrapper.get('li').text()).toContain(name)
    wrapper.unmount()
  })

  it('switches all five previews instantly, keeps the selected tab and exports the displayed route', async () => {
    const raw = (id: string) =>
      `I\n1100 Version\nCYCLE 2612\nADEP KSEA\nADES KSFO\nNUMENR 3\n1 KSEA ADEP 400 47 -122\n11 ${id} DRCT 31000 42 -122\n1 KSFO ADES 13 37 -122\n`
    mocks.invoke.mockImplementation(async (cmd) => {
      if (cmd === 'generate_flight_plan')
        return ['FIRST', 'SECOND', 'THIRD', 'FOURTH', 'LATEST'].map((id) => generated(raw(id)))
      return cmd === 'export_generated_flight_plan' ? 'KSEAKSFO.fms' : []
    })
    const wrapper = mount(FlightPlans, { attachTo: document.body })
    await wrapper.get('header button').trigger('click')
    await wrapper.get('[name=departure]').setValue('KSEA')
    await wrapper.get('[name=arrival]').setValue('KSFO')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    const dialog = new DOMWrapper(document.querySelector('dialog')!)
    const slider = dialog.get('input[type=range]')
    const save = dialog.get('footer button')
    await dialog.findAll('nav button')[3]!.trigger('click')
    await slider.setValue('0')
    expect(dialog.get('pre').text()).toContain('FIRST')
    await slider.setValue('1')
    expect(dialog.get('pre').text()).toContain('SECOND')
    await slider.setValue('2')
    expect(dialog.get('pre').text()).toContain('THIRD')
    await slider.setValue('3')
    expect(dialog.get('pre').text()).toContain('FOURTH')
    await slider.setValue('4')
    expect(mocks.invoke.mock.calls.filter(([c]) => c === 'generate_flight_plan')).toHaveLength(1)
    expect(save.element).toHaveProperty('disabled', false)
    expect(dialog.get('pre').text()).toContain('LATEST')
    await dialog.findAll('nav button')[0]!.trigger('click')
    await dialog.get('[aria-label="flightPlanner.copyRoute"]').trigger('click')
    expect(mocks.copy).toHaveBeenCalledWith('KSEA DCT LATEST DCT KSFO')
    await save.trigger('click')
    expect(mocks.invoke).toHaveBeenCalledWith('export_generated_flight_plan', {
      xplanePath: '/sim',
      content: raw('LATEST'),
    })
    wrapper.unmount()
  })

  it('ignores a pending generated preview when the installation has changed', async () => {
    let resolve!: (raw: string) => void
    mocks.invoke.mockImplementation((command) =>
      command === 'generate_flight_plan'
        ? new Promise<string>((done) => (resolve = done))
        : Promise.resolve([]),
    )
    const wrapper = mount(FlightPlans, { attachTo: document.body })
    await wrapper.get('header button').trigger('click')
    await wrapper.get('[name=departure]').setValue('KSEA')
    await wrapper.get('[name=arrival]').setValue('KSFO')
    await wrapper.get('form').trigger('submit')
    reactive(mocks.app).xplanePath = '/other-sim'
    resolve('I\n1100 Version\nNUMENR 0\n')
    await flushPromises()
    expect(document.querySelector('dialog')).toBeNull()
    expect(wrapper.get('button[type=submit]').element).toHaveProperty('disabled', false)
    wrapper.unmount()
  })

  it('lists and searches plans without offering or registering imports', async () => {
    mocks.invoke.mockResolvedValue([
      { name: 'route.fms', size: 300, modified: 1 },
      { name: 'other.fms', size: 200, modified: 1 },
    ])
    const wrapper = mount(FlightPlans)
    await flushPromises()
    expect(wrapper.findAll('li')).toHaveLength(2)
    expect(wrapper.find('[data-testid="import-flight-plans"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('flightPlans.drop')
    expect(mocks.listen).not.toHaveBeenCalled()
    expect(mocks.open).not.toHaveBeenCalled()
    await wrapper.get('input').setValue('ROUTE')
    expect(wrapper.findAll('li')).toHaveLength(1)
    expect(wrapper.get('li').text()).toContain('route.fms')
    expect(
      mocks.invoke.mock.calls.every(([command]) =>
        ['list_flight_plans', 'read_flight_plan'].includes(command),
      ),
    ).toBe(true)
    wrapper.unmount()
  })

  it('lazily expands basic information and opens the route details dialog', async () => {
    mocks.invoke.mockImplementation(async (command: string) =>
      command === 'list_flight_plans'
        ? [{ name: 'route.fms', size: 300, modified: 1 }]
        : 'I\n1100 Version\nCYCLE 2611\nADEP KAAA\nADES KBBB\nNUMENR 2\n1 KAAA ADEP 100 30 120\n1 KBBB ADES 100 31 121\n',
    )
    const wrapper = mount(FlightPlans, { attachTo: document.body })
    await flushPromises()
    expect(mocks.invoke).toHaveBeenCalledTimes(2)
    await wrapper.get('li button').trigger('click')
    await flushPromises()
    expect(wrapper.get('li').text()).toContain('KAAA')
    expect(wrapper.get('li button').attributes('aria-expanded')).toBe('true')
    await wrapper.findAll('li button')[1]!.trigger('click')
    await flushPromises()
    expect(document.querySelector('dialog')?.open).toBe(true)
    expect(document.querySelector('dialog')?.textContent).toContain('KBBB')
    wrapper.unmount()
  })

  it('combines airport, cycle and text filters using parsed metadata, with no future-cycle option', async () => {
    vi.useFakeTimers({ toFake: ['Date'] })
    vi.setSystemTime(new Date('2026-11-06T12:00:00Z'))
    const fixtures = [
      ['a.fms', 'ZBAA', 'ZSPD', '2611'],
      ['b.fms', 'ZBAA', 'ZGGG', '2610'],
      ['c.fms', 'ZSPD', 'ZBAA', '2611'],
      ['unknown.fms', 'ZBAA', 'ZSPD', ''],
      ['future.fms', 'ZBAA', 'ZSPD', '2612'],
    ]
    mocks.invoke.mockImplementation(async (command: string, args: { name: string }) =>
      command === 'list_flight_plans'
        ? fixtures.map(([name]) => ({ name, size: 100, modified: 1 }))
        : (() => {
            const [, dep, arr, cycle] = fixtures.find((p) => p[0] === args.name)!
            return `I\n1100 Version\nCYCLE ${cycle}\nADEP ${dep}\nADES ${arr}\nNUMENR 0\n`
          })(),
    )
    const wrapper = mount(FlightPlans)
    await flushPromises()
    const selects = [
      wrapper.get('[data-testid="departure-filter"]'),
      wrapper.get('[data-testid="arrival-filter"]'),
      wrapper.get('select'),
    ]
    expect(selects[2]!.find('option[value="future"]').exists()).toBe(false)
    await selects[0]!.setValue('zba')
    expect(wrapper.findAll('li')).toHaveLength(4)
    await selects[1]!.setValue('ZSPD')
    expect(wrapper.findAll('li')).toHaveLength(3)
    await selects[2]!.setValue('current')
    expect(wrapper.findAll('li')).toHaveLength(1)
    expect(wrapper.get('li').text()).toContain('a.fms')
    await selects[2]!.setValue('outdated')
    expect(wrapper.findAll('li')).toHaveLength(0)
    await selects[1]!.setValue('')
    expect(wrapper.get('li').text()).toContain('b.fms')
    await selects[1]!.setValue('ZSPD')
    await selects[2]!.setValue('unknown')
    expect(wrapper.findAll('li')).toHaveLength(2)
    await wrapper.get('input').setValue('unknown')
    expect(wrapper.findAll('li')).toHaveLength(1)
    wrapper.unmount()
    vi.useRealTimers()
  })

  it('requires confirmation before deleting a listed plan', async () => {
    mocks.invoke.mockResolvedValue([{ name: 'route.fms', size: 300, modified: 1 }])
    const wrapper = mount(FlightPlans)
    await flushPromises()
    await wrapper.find('[data-testid="delete-plan"]').trigger('click')
    expect(mocks.invoke).not.toHaveBeenCalledWith('delete_flight_plan', expect.anything())
    const confirmation = mocks.confirm.mock.calls[0][0]
    await confirmation.onCancel()
    expect(mocks.invoke).not.toHaveBeenCalledWith('delete_flight_plan', expect.anything())
    await confirmation.onConfirm()
    expect(mocks.invoke).toHaveBeenCalledWith('delete_flight_plan', {
      xplanePath: '/sim',
      name: 'route.fms',
    })
    wrapper.unmount()
  })

  it('ignores a delete confirmation from an installation that is no longer active', async () => {
    mocks.invoke.mockResolvedValue([{ name: 'route.fms', size: 300, modified: 1 }])
    const wrapper = mount(FlightPlans)
    await flushPromises()
    await wrapper.get('[data-testid="delete-plan"]').trigger('click')
    const confirmation = mocks.confirm.mock.calls[0][0]
    reactive(mocks.app).xplanePath = '/other-sim'

    await confirmation.onConfirm()

    expect(mocks.invoke).not.toHaveBeenCalledWith('delete_flight_plan', expect.anything())
    wrapper.unmount()
  })

  it('ignores a list response even after switching away and back to the same root', async () => {
    let resolve!: (plans: Array<{ name: string; size: number; modified: number }>) => void
    mocks.invoke.mockImplementationOnce(() => new Promise((done) => (resolve = done)))
    const wrapper = mount(FlightPlans)
    reactive(mocks.app).xplanePath = '/other-sim'
    reactive(mocks.app).xplanePath = '/sim'
    resolve([{ name: 'old.fms', size: 100, modified: 1 }])
    await flushPromises()

    expect(wrapper.findAll('li')).toHaveLength(0)
    expect(mocks.invoke).not.toHaveBeenCalledWith('read_flight_plan', expect.anything())
    wrapper.unmount()
  })

  it('refreshes the list without importing files', async () => {
    const wrapper = mount(FlightPlans)
    await flushPromises()
    await wrapper.get('[data-testid="refresh-plans"]').trigger('click')
    await flushPromises()
    expect(
      mocks.invoke.mock.calls.filter(([command]) => command === 'list_flight_plans'),
    ).toHaveLength(2)
    expect(mocks.listen).not.toHaveBeenCalled()
    expect(mocks.open).not.toHaveBeenCalled()
    expect(mocks.invoke).not.toHaveBeenCalledWith('import_flight_plan', expect.anything())
    wrapper.unmount()
  })
})
