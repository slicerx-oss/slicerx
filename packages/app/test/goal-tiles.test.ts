// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The Goal tiles in the Slice sidebar: each says what it gives on the printer in use, the picked tile's tooltip says
// about how long and how much from the last slice, and a moved control keeps the goal's tile picked, marked edited.
import type { SliceResult } from '@slicerx/contracts'
import { createElement } from 'react'
import { flushSync } from 'react-dom'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { goalConfig, goalEasy, resolveConfig, setProfileLayer } from '../src/adapters/config'
import { builtinCommands } from '../src/commands/builtin'
import type { Host } from '@slicerx/contracts'
import { stockLayer } from '@slicerx/settings'
import { goalEdits, goalEditsTip, nearestGoal } from '../src/lib/goal-edits'
import { get, set, type AppState } from '../src/state/store'
import { EasySettingsPanel } from '../src/workspaces/prepare/easy-settings'

const result = { id: 'r1', stats: { timeS: 5760, filamentG: [148], filamentMm: [], cost: 2, toolChanges: 0 }, warnings: [] } as unknown as SliceResult

let el: HTMLDivElement
let root: Root
const initial = get()

function mount(): void {
  flushSync(() => root.render(createElement(EasySettingsPanel)))
}

const tile = (tier: string) => el.querySelector<HTMLElement>(`[data-testid="slice-goal-${tier}"]`)
const estimate = () => el.querySelector<HTMLElement>('[role="radio"][aria-checked="true"]')?.getAttribute('data-tip-body') ?? null
const chip = () => el.querySelector<HTMLElement>('.goal-custom')
const checked = () => [...el.querySelectorAll<HTMLElement>('[aria-label="Goal"] [role="radio"][aria-checked="true"]')].map((t) => t.dataset['testid'])
const dot = (tier: string) => tile(tier)?.querySelector('.goal-edited-dot') ?? null

beforeEach(() => {
  set({ settingsMode: 'simple', goal: 'standard', goalBase: 'standard', easy: goalEasy('standard'), easyTouched: [], overrides: {}, profile: null, slice: { status: 'idle' } })
  el = document.createElement('div')
  document.body.append(el)
  root = createRoot(el)
})

afterEach(() => {
  root.unmount()
  el.remove()
  setProfileLayer(null, [])
  set({ settingsMode: initial.settingsMode, goal: initial.goal, goalBase: initial.goalBase, overrides: initial.overrides, easy: initial.easy, easyTouched: initial.easyTouched, profile: initial.profile, slice: initial.slice })
})

describe('the Goal tiles', () => {
  it('are one radiogroup of four tiles, each with an icon, a label and what it gives in the mono face', () => {
    mount()
    expect(el.querySelectorAll('[role="radiogroup"][aria-label="Goal"]')).toHaveLength(1)
    const names = ['draft', 'standard', 'fine', 'strong'].map((t) => tile(t)?.querySelector('.goal-name')?.textContent)
    expect(names).toEqual(['Draft', 'Standard', 'Fine', 'Strong'])
    for (const t of ['draft', 'standard', 'fine', 'strong']) {
      expect(tile(t)?.getAttribute('role')).toBe('radio')
      expect(tile(t)?.querySelector('.sx-ic')).not.toBeNull()
      expect(tile(t)?.querySelector('.goal-sub.sx-mono')).not.toBeNull()
    }
    // Without a printer: SlicerX's own goals on a 0.4 mm nozzle.
    expect(tile('draft')?.querySelector('.goal-sub')?.textContent).toBe('0.28 mm')
    expect(tile('fine')?.querySelector('.goal-sub')?.textContent).toMatch(/^0\.1\d mm$/)
    expect(tile('strong')?.querySelector('.goal-sub')?.textContent).toMatch(/^\d walls$/)
    expect(tile('standard')?.getAttribute('aria-checked')).toBe('true')
  })

  it("read the printer's own numbers for each goal, so another nozzle shows other numbers", () => {
    const values = { draft: { layer_height: 0.42 }, standard: { layer_height: 0.3 }, fine: { layer_height: [0.18] }, strong: { layer_height: 0.3, wall_loops: 3 } }
    set({ profile: { printerId: 'bambu-p1s', nozzle: 0.6, nozzles: [0.4, 0.6], nozzleFrom: 'choice', tier: 'standard', source: 'orca', shippedGcode: true, gcodeKeys: [], limits: {}, goalValues: values } })
    mount()
    expect(['draft', 'standard', 'fine', 'strong'].map((t) => tile(t)?.querySelector('.goal-sub')?.textContent)).toEqual(['0.42 mm', '0.30 mm', '0.18 mm', '3 walls'])
  })

  it('show no estimate before a slice', () => {
    mount()
    expect(estimate()).toBeNull()
  })

  it('show about how long and how much from a fresh slice, and Updating while it is stale or slicing again', () => {
    set({ slice: { status: 'done', result, stale: false } })
    mount()
    expect(estimate()).toBe('About 1h 36m, 148 g from the last slice.')
    flushSync(() => set({ slice: { status: 'done', result, stale: true } }))
    expect(estimate()).toBe('Updating the estimate.')
    flushSync(() => set({ slice: { status: 'running', progress: null, startedAt: 0, last: result } }))
    expect(estimate()).toBe('Updating the estimate.')
    flushSync(() => set({ slice: { status: 'error', message: 'no' } }))
    expect(estimate()).toBeNull()
  })

  it('keep the goal it started from picked, marked edited, with the changed settings in its tip', () => {
    mount()
    expect(chip()).toBeNull()
    expect(dot('standard')).toBeNull()
    flushSync(() => set({ goal: 'custom' as AppState['goal'], easy: { ...goalEasy('standard'), detail: 80 }, easyTouched: ['detail'] }))
    expect(checked()).toEqual(['slice-goal-standard'])
    expect(dot('standard')).not.toBeNull()
    expect(dot('fine')).toBeNull()
    expect(chip()?.textContent).toBe('Edited')
    // The chip is a note, not another control.
    expect(chip()?.closest('button')).toBeNull()
    const rows = JSON.parse(tile('standard')?.getAttribute('data-tip-rows') ?? '[]') as string[][]
    expect(rows[0]?.[0]).toBe('Layer height')
    expect(rows[0]?.[1]).toMatch(/^0\.1\d mm$/)
    expect(rows[0]?.[2]).toBe('(0.2)')
    expect(rows.length).toBeLessThanOrEqual(4)
    expect(tile('standard')?.getAttribute('data-tip-body')).toMatch(/Press Standard to go back to its settings\.$/)
    expect(chip()?.getAttribute('data-tip-rows')).toBe(tile('standard')?.getAttribute('data-tip-rows'))
  })

  it('go back to the stock values when the edited tile is pressed, overrides of what the goal sets included', () => {
    mount()
    flushSync(() => set({ goal: 'custom' as AppState['goal'], easy: { ...goalEasy('standard'), strength: 60 }, easyTouched: ['strength'], overrides: { wall_loops: 6, seam_position: 'back' } }))
    expect(dot('standard')).not.toBeNull()
    flushSync(() => tile('standard')?.click())
    expect(get().goal).toBe('standard')
    expect(get().easy).toEqual(goalEasy('standard'))
    expect(get().easyTouched).toEqual([])
    // What a goal decides goes back; other settings of the person's stay.
    expect(get().overrides).toEqual({ seam_position: 'back' })
    expect(chip()).toBeNull()
    expect(dot('standard')).toBeNull()
  })

  it('picking another goal starts over from it', () => {
    mount()
    flushSync(() => set({ goal: 'custom' as AppState['goal'], easy: { ...goalEasy('standard'), detail: 55 }, easyTouched: ['detail'] }))
    flushSync(() => tile('fine')?.click())
    expect(get().goal).toBe('fine')
    expect(get().easyTouched).toEqual([])
    expect(checked()).toEqual(['slice-goal-fine'])
    expect(chip()).toBeNull()
  })

  it('show no mark for settings that came back to the goal', () => {
    mount()
    flushSync(() => set({ goal: 'custom' as AppState['goal'], easy: goalEasy('fine'), goalBase: 'fine' }))
    expect(checked()).toEqual(['slice-goal-fine'])
    expect(dot('fine')).toBeNull()
    expect(chip()).toBeNull()
  })
})

describe('a Simple control over a value the plate already has', () => {
  const press = (group: string, name: string) => flushSync(() => [...el.querySelectorAll<HTMLElement>(`[aria-label="${group}"] [role="radio"]`)].find((r) => r.textContent?.trim() === name)!.click())
  const picked = (group: string) => el.querySelector(`[aria-label="${group}"] [role="radio"][aria-checked="true"]`)?.textContent?.trim()
  const pickLayer = (label: string) => {
    flushSync(() => el.querySelector<HTMLElement>('#easy-layer')!.click())
    flushSync(() => [...document.querySelectorAll<HTMLElement>('[role^="menuitem"]')].find((i) => i.textContent?.trim().startsWith(label))!.click())
  }
  const prints = () => resolveConfig(get().easy, get().overrides)

  it('a picked layer height is the one that prints, and other values stay', () => {
    set({ goal: 'custom', overrides: { layer_height: 0.12, smart_layer: 'quality', seam_position: 'back' } })
    mount()
    pickLayer('0.28 mm')
    expect(prints()).toMatchObject({ layer_height: 0.28, smart_layer: 'off' })
    expect(get().overrides).toEqual({ seam_position: 'back' })
    expect(el.querySelector('#easy-layer')?.textContent).toBe('0.28 mm')
  })

  it("sleipnir turned on keeps the plate's layer height", () => {
    set({ goal: 'custom', overrides: { layer_height: 0.12, smart_layer: 'off' } })
    mount()
    expect(el.querySelector('#easy-layer')?.textContent).toBe('0.12 mm')
    pickLayer('sleipnir')
    expect(prints()['smart_layer']).not.toBe('off')
    expect(prints()['layer_height']).toBe(0.12)
  })

  it('Supports shows what an opened project prints with, and Off turns it off', () => {
    set({ goal: 'custom', overrides: { enable_support: true } })
    mount()
    expect(picked('Supports')).toBe('Auto')
    press('Supports', 'Off')
    expect(prints()['enable_support']).toBe(false)
    expect(picked('Supports')).toBe('Off')
  })

  it('Strength, Speed and Brim take over from the values they decide', () => {
    set({ settingsMode: 'advanced', goal: 'custom', overrides: { wall_loops: 7, outer_wall_speed: 11, brim_type: 'outer_only' } })
    mount()
    const slide = (id: string, value: string) => {
      const input = el.querySelector<HTMLInputElement>(id)!
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, value)
      flushSync(() => input.dispatchEvent(new Event('input', { bubbles: true })))
    }
    slide('#easy-strength', '100')
    expect(prints()['wall_loops']).toBe(6)
    slide('#easy-speed', '3')
    expect(prints()['outer_wall_speed']).not.toBe(11)
    flushSync(() => el.querySelector<HTMLElement>('#easy-brim')!.click())
    expect(prints()['brim_type']).toBe('no_brim')
    expect(get().overrides).toEqual({})
  })

  it("the palette's Supports and Goal commands take over too", () => {
    const run = (id: string) => void builtinCommands({} as Host, []).find((c) => c.id === id)!.run()
    set({ goal: 'custom', overrides: { enable_support: true, wall_loops: 7, seam_position: 'back' } })
    run('supports-off')
    expect(prints()['enable_support']).toBe(false)
    expect(get().overrides).toEqual({ wall_loops: 7, seam_position: 'back' })
    run('goal-strong')
    expect(prints()['wall_loops']).toBe(goalConfig('strong')['wall_loops'])
  })

  it("a goal pick keeps a project's own supports and brim, which no goal decides", () => {
    const own = { enable_support: true, support_type: 'normal(auto)', brim_type: 'outer_only' }
    setProfileLayer({ enable_support: false, brim_type: 'no_brim' }, [])
    set({ goal: 'custom', overrides: { ...own, layer_height: 0.3 } })
    mount()
    flushSync(() => tile('fine')?.click())
    expect(get().overrides).toEqual(own)
    set({ overrides: { ...own, layer_height: 0.3 } })
    void builtinCommands({} as Host, []).find((c) => c.id === 'goal-draft')!.run()
    expect(get().overrides).toEqual(own)
  })

  it("the palette's Supports: auto keeps supports on over a maker's preset without them", () => {
    const layer = { enable_support: false }
    setProfileLayer(layer, [])
    set({ goal: 'custom', overrides: { enable_support: true } })
    void builtinCommands({} as Host, []).find((c) => c.id === 'supports-auto')!.run()
    // as profile sync does after the change
    setProfileLayer(layer, get().easyTouched)
    expect(prints()['enable_support']).toBe(true)
  })

  it("the palette's brim and sleipnir switches turn over what the plate prints with", () => {
    const run = (id: string) => void builtinCommands({} as Host, []).find((c) => c.id === id)!.run()
    set({ goal: 'custom', overrides: { brim_type: 'no_brim', smart_layer: 'off' } })
    run('brim-toggle')
    expect(prints()['brim_type']).toBe('auto_brim')
    run('vary-layer-height')
    expect(prints()['smart_layer']).toBe('quality')
    run('brim-toggle')
    run('vary-layer-height')
    expect(prints()).toMatchObject({ brim_type: 'no_brim', smart_layer: 'off' })
  })

  it("a layer height picked for an object is its own when only an override makes the plate's differ", () => {
    const entry = { id: 'a', name: 'a', handle: { id: 'a', hash: 'a', name: 'a', triangles: 12, bboxMm: [10, 10, 10], openEdges: 0, parts: [] }, parts: [], colors: [], transform: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1] } as unknown as AppState['plate'][number]
    const before = { plate: get().plate, selection: get().selection, selectedIds: get().selectedIds, settingsScope: get().settingsScope, objectSettings: get().objectSettings }
    set({ goal: 'custom', overrides: { layer_height: 0.12 }, plate: [entry], selection: 'a', selectedIds: ['a'], settingsScope: 'objects', objectSettings: {} })
    try {
      mount()
      pickLayer('0.20 mm')
      expect(get().objectSettings['a']?.['layer_height']).toBe(0.2)
      expect(get().overrides).toEqual({ layer_height: 0.12 })
    } finally {
      flushSync(() => set(before))
    }
  })
})

describe('Strong shows one number of walls everywhere', () => {
  // The printer's Strong tier is the only source: the Goal tile, the palette's Goal command, the Strength row and the
  // walls a Strong slice gets all read it, so none can say 5 while another says 6.
  const palette = () => builtinCommands({} as Host, []).find((c) => c.id === 'goal-strong')!.title
  const strengthRow = () => el.querySelector<HTMLElement>('#easy-strength')?.getAttribute('aria-valuetext') ?? null

  const profileOf = (printerId: string, layer: NonNullable<Awaited<ReturnType<typeof stockLayer>>>, tier: 'standard' | 'strong') =>
    ({ printerId, nozzle: layer.nozzle, nozzles: layer.nozzles, nozzleFrom: 'choice', tier, source: layer.source, shippedGcode: layer.shippedGcode, gcodeKeys: layer.gcodeKeys, limits: layer.limits, goalValues: layer.goalValues }) as const

  it.each([
    ['bambu-a1', 6],
    ['prusa-mk4s', 5],
    ['voron-2.4-300', 5],
  ])('on %s the tile, the palette and the slice all say %i walls', async (printerId, walls) => {
    set({ settingsMode: 'advanced' })
    // On Standard, the usual start: Strong is read from the tier's numbers, not from the layer in use
    const onStandard = (await stockLayer({ printerId, tier: 'standard', slots: [] }))!
    const tier = Number(onStandard.goalValues.strong['wall_loops'])
    expect(tier).toBe(walls)
    setProfileLayer(onStandard.values, [])
    set({ goal: 'standard', goalBase: 'standard', easy: goalEasy('standard'), easyTouched: [], overrides: {}, profile: profileOf(printerId, onStandard, 'standard') })
    mount()
    expect(tile('strong')?.querySelector('.goal-sub')?.textContent).toBe(`${tier} walls`)
    expect(palette()).toBe(`Goal: Strong (${tier} walls)`)
    // Picking Strong builds the layer of the Strong tier: the slice, the Strength row, the tile and the palette keep agreeing
    const onStrong = (await stockLayer({ printerId, tier: 'strong', slots: [] }))!
    expect(onStrong.goalValues.strong['wall_loops']).toBe(onStandard.goalValues.strong['wall_loops'])
    setProfileLayer(onStrong.values, [])
    flushSync(() => set({ goal: 'strong', goalBase: 'strong', easy: goalEasy('strong'), easyTouched: [], overrides: {}, profile: profileOf(printerId, onStrong, 'strong') }))
    expect(Number(resolveConfig(get().easy, get().overrides)['wall_loops'])).toBe(tier)
    expect(strengthRow()).toContain(`${tier} walls`)
    expect(tile('strong')?.querySelector('.goal-sub')?.textContent).toBe(`${tier} walls`)
    expect(palette()).toBe(`Goal: Strong (${tier} walls)`)
  })

  it('without a printer all of them say what SlicerX\'s own Strong gives', () => {
    set({ settingsMode: 'advanced', goal: 'strong', goalBase: 'strong', easy: goalEasy('strong') })
    mount()
    const own = Number(goalConfig('strong')['wall_loops'])
    expect(tile('strong')?.querySelector('.goal-sub')?.textContent).toBe(`${own} walls`)
    expect(palette()).toBe(`Goal: Strong (${own} walls)`)
    expect(strengthRow()).toContain(`${own} walls`)
  })
})

describe('goal edits', () => {
  it('list only what a goal decides, the layer height first', () => {
    const cfg = { ...resolveConfig({ ...goalEasy('standard'), detail: 80 }, { seam_position: 'back', wall_loops: 5 }) }
    const edits = goalEdits(cfg, 'standard')
    expect(edits[0]?.key).toBe('layer_height')
    expect(edits.map((e) => e.key)).toContain('wall_loops')
    expect(edits.map((e) => e.key)).not.toContain('seam_position')
    expect(goalEdits(goalConfig('standard'), 'standard')).toEqual([])
  })

  it('make a row per setting, the unit shown once, and say how many more past the first few', () => {
    const e = (k: string, now = '1', goal = '2') => ({ key: k, label: k, now, goal })
    expect(goalEditsTip([e('Layer height', '0.18 mm', '0.2 mm'), e('sleipnir', 'Off', 'Quality')], 'Fine')).toEqual({
      rows: [
        ['Layer height', '0.18 mm', '(0.2)'],
        ['sleipnir', 'Off', '(Quality)'],
      ],
      body: 'Press Fine to go back to its settings.',
    })
    const six = goalEditsTip(['a', 'b', 'c', 'd', 'e', 'f'].map((k) => e(k)), 'Fine')
    expect(six.rows).toHaveLength(4)
    expect(six.body).toBe('And 2 more. Press Fine to go back to its settings.')
  })

  it('start a project that matches no goal from the nearest by layer height', () => {
    expect(nearestGoal({ layer_height: 0.14 })).toBe('fine')
    expect(nearestGoal({ layer_height: 0.3 })).toBe('draft')
    // Standard and Strong share a height: Standard.
    expect(nearestGoal({ layer_height: 0.2 })).toBe('standard')
    expect(nearestGoal({ layer_height: 0.2 }, { draft: { layer_height: 0.3 }, standard: { layer_height: 0.24 }, fine: { layer_height: 0.18 }, strong: { layer_height: 0.24 } })).toBe('fine')
    expect(nearestGoal({})).toBe('standard')
  })
})
