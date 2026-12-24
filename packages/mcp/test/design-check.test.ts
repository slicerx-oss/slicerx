// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A built part checked against its plan: first the comparison on fixture bodies (the size tolerance, each named
// hole, the feature count, a closed body, the thinnest wall for the nozzle, an inch plan), then slicerx_design_check
// on real designs, whose facts are read from the body the steps made.
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { gunzipSync } from 'node:zlib'
import { deckOf, designNamed, loftParams, type Design as HostDesign, type DesignHost, type Step, type StepParams, type Vec3 } from '@slicerx/cad-history'
import type { ToolContext } from '@slicerx/pilot'
import { afterAll, describe, expect, it } from 'vitest'
import { minWall as creativeWall } from '../evals/creative/mesh-checks'
import { featureHeights, minWall, WALL_BUDGET } from '../src/body-facts'
import { frameFor } from '../src/cad'
import { createPlanRegistry, designCheck, FIX_ROUNDS, hasHookLip, MAX_PLANS, partPlanSchema, PlanOwnedError, type BodyFacts, type PartPlan } from '../src/design-check'
import { stackItem } from '../src/plan-detail'
import { createCardPlans } from '../src/tab-tools'
import { designToolset, NO_ENGINE_HOST } from '../src/toolset'
import { connect, data, text } from './helpers'
import { useGeomEngine } from './geom-engine'

const bracket: PartPlan = {
  planId: 'bracket-1',
  part: 'Bracket',
  units: 'mm',
  features: [
    { name: 'base', kind: 'extrude', sizes: { width: 60, depth: 30, thickness: 4 } },
    { name: 'upright', kind: 'extrude', sizes: { height: 40, thickness: 4 } },
    { name: 'mount holes', kind: 'hole', sizes: { diameter: 6 } },
  ],
  overall: { x: 60, y: 30, z: 40 },
  holes: [
    { name: 'mount hole', diameter: 6 },
    { name: 'cable hole', diameter: 4 },
  ],
  assumptions: ['M5 screws'],
  questions: [],
}

const built: BodyFacts = { size: { x: 60.05, y: 29.9, z: 40.3 }, holes: [{ diameterMm: 4.02 }, { diameterMm: 6.04 }], features: 3, watertight: true, minWallMm: 4 }

const failed = (r: ReturnType<typeof designCheck>) => r.items.filter((i) => !i.pass).map((i) => i.name)

describe('designCheck', () => {
  it('a matching bracket passes', () => {
    const r = designCheck(bracket, built, 0.4)
    expect(r.pass).toBe(true)
    expect(r.items.map((i) => i.name)).toEqual(['overall size', 'mount hole', 'cable hole', 'feature count', 'watertight', 'minimum wall'])
    expect(r.items.every((i) => i.pass)).toBe(true)
  })

  it('a recess or a through hole the body reads as none fails', () => {
    // a row of 1 mm round dents in a curved side
    const dented: PartPlan = { ...bracket, holes: [{ name: 'dents', diameter: 1, count: 12, recess: true }] }
    const dent = (widthMm: number) => ({ round: true, widthMm, lengthMm: widthMm, depthMm: 0.6 })
    const r = designCheck(dented, { ...built, holes: [], recesses: [] }, 0.4)
    expect(failed(r)).toEqual(['dents'])
    expect(r.items.find((i) => i.name === 'dents')!.got).toBe('no recess')
    expect(designCheck(dented, { ...built, holes: [] }, 0.4).items.find((i) => i.name === 'dents')!.got).toBe('not read')
    const through = designCheck({ ...dented, holes: [{ name: 'dents', diameter: 1, count: 12 }] }, { ...built, holes: [] }, 0.4)
    expect(failed(through)).toEqual(['dents'])
    // a recess the body does read is held to its size and count as a hole is
    const wide = designCheck(dented, { ...built, holes: [], recesses: Array.from({ length: 12 }, () => dent(2)) }, 0.4)
    expect(failed(wide)).toEqual(['dents'])
    expect(wide.items.find((i) => i.name === 'dents')!.got).toBe('none at that size; read 12 x 2 mm round')
    const short = designCheck(dented, { ...built, holes: [], recesses: Array.from({ length: 9 }, () => dent(1.02)) }, 0.4)
    expect(short.items.find((i) => i.name === 'dents')).toMatchObject({ pass: false, got: '9 x 1 mm round (3 short)' })
    expect(failed(designCheck(dented, { ...built, holes: [], recesses: Array.from({ length: 12 }, () => dent(1.02)) }, 0.4))).toEqual([])
    // a through hole is not a recess: twelve 1 mm holes leave the row unmet
    expect(failed(designCheck(dented, { ...built, holes: Array.from({ length: 12 }, () => ({ diameterMm: 1 })), recesses: [] }, 0.4))).toContain('dents')
  })

  // a color band planned as a feature, met by paint: a vase with a white band under its rim
  const banded: PartPlan = {
    planId: 'vase-1',
    part: 'Vase',
    units: 'mm',
    features: [
      { name: 'Body', kind: 'loft', sizes: { height: 30, width: 40 } },
      { name: 'Neck', kind: 'extrude', sizes: { height: 6, diameter: 20 } },
      { name: 'Rim band', kind: 'paint', sizes: { from: 26, to: 30 } },
    ],
    colors: { Body: 'black', Neck: 'black', 'Rim band': 'white' },
    assumptions: [],
    questions: [],
  }
  const vase = (painted: BodyFacts['painted']): BodyFacts => ({
    size: { x: 40, y: 40, z: 36 },
    holes: [],
    features: 2,
    steps: ['Loft', 'Extrude'],
    tags: ['Body', 'Neck'],
    watertight: true,
    minWallMm: 2,
    painted,
    bandColors: { white: 'white' },
  })
  const band = (color: string | null, fromMm: number, toMm: number) => ({ part: 0, slot: 2, color, fromMm, toMm, partFromMm: 0, partToMm: 36 })
  const count = (r: ReturnType<typeof designCheck>) => r.items.find((i) => i.name === 'feature count')!

  it('a planned color band painted at its height and color counts as built', () => {
    const r = designCheck(banded, vase([band('white', 25.8, 30.1)]), 0.4)
    expect(failed(r)).toEqual([])
    expect(count(r).got).toBe('2 steps for 3 features; Rim band painted white from 25.8 to 30.1 mm')
  })

  it('a planned color band neither built nor painted fails', () => {
    for (const painted of [[], undefined]) {
      const r = designCheck(banded, vase(painted), 0.4)
      expect(failed(r)).toEqual(['feature count'])
    }
    expect(count(designCheck(banded, vase([]), 0.4)).got).toContain('Rim band: planned white from 26 mm to 30 mm; no paint')
  })

  it('a color band painted in another color fails', () => {
    const r = designCheck(banded, vase([band('red', 26, 30)]), 0.4)
    expect(failed(r)).toEqual(['feature count'])
    expect(count(r).got).toContain('Rim band: planned white from 26 mm to 30 mm; painted red from 26 to 30 mm')
    // a filament whose color is not known never stands for the band
    expect(failed(designCheck(banded, vase([band(null, 26, 30)]), 0.4))).toEqual(['feature count'])
  })

  it('a color band painted at another height fails', () => {
    // the whole lower half, and a band of the right color 6 mm too low
    for (const [lo, hi] of [[0, 18], [20, 24], [26, 34]] as const) {
      const r = designCheck(banded, vase([band('white', lo, hi)]), 0.4)
      expect(failed(r), `${lo} to ${hi}`).toEqual(['feature count'])
    }
    // below a height runs to the part's bottom; above one, to its top
    const below: PartPlan = { ...banded, features: [...banded.features.slice(0, 2), { name: 'Base band', kind: 'paint', sizes: { below: 5 } }], colors: { Body: 'black', 'Base band': 'white' } }
    expect(failed(designCheck(below, vase([band('white', 0, 5.2)]), 0.4))).toEqual([])
    expect(failed(designCheck(below, vase([band('white', 3, 5.2)]), 0.4))).toEqual(['feature count'])
  })

  it('a 6 mm hole built at 5 mm fails that item only', () => {
    const r = designCheck(bracket, { ...built, holes: [{ diameterMm: 4 }, { diameterMm: 5 }] }, 0.4)
    expect(r.pass).toBe(false)
    expect(failed(r)).toEqual(['mount hole'])
    expect(r.items.find((i) => i.name === 'mount hole')).toEqual({ name: 'mount hole', want: '6 mm diameter', got: '5 mm diameter', pass: false })
  })

  it('a 0.6 mm wall fails for a 0.4 nozzle', () => {
    const r = designCheck(bracket, { ...built, minWallMm: 0.6 }, 0.4)
    expect(failed(r)).toEqual(['minimum wall'])
    expect(r.items.at(-1)).toMatchObject({ want: 'at least 0.8 mm (twice the 0.4 mm nozzle)', got: '0.6 mm' })
    // the same wall passes for a 0.25 nozzle
    expect(designCheck(bracket, { ...built, minWallMm: 0.6 }, 0.25).pass).toBe(true)
  })

  it('an open mesh fails watertight', () => {
    const r = designCheck(bracket, { ...built, watertight: false }, 0.4)
    expect(failed(r)).toEqual(['watertight'])
    expect(r.items.find((i) => i.name === 'watertight')).toMatchObject({ want: 'closed', got: 'open' })
  })

  it('holds sizes to 0.2 mm or 1 percent, whichever is larger, holes to 0.1 mm, and fails fewer steps than planned features', () => {
    const small: PartPlan = { ...bracket, overall: { x: 10, y: 10, z: 10 }, holes: [{ name: 'pin', diameter: 3 }] }
    const body = (size: BodyFacts['size'], d = 3): BodyFacts => ({ ...built, size, holes: [{ diameterMm: d }] })
    expect(designCheck(small, body({ x: 10.2, y: 9.8, z: 10 }), 0.4).pass).toBe(true)
    expect(failed(designCheck(small, body({ x: 10.25, y: 10, z: 10 }), 0.4))).toEqual(['overall size'])
    // 1 percent of 60 is 0.6 mm
    expect(designCheck(bracket, { ...built, size: { x: 60.55, y: 30, z: 40 } }, 0.4).pass).toBe(true)
    expect(failed(designCheck(bracket, { ...built, size: { x: 60.65, y: 30, z: 40 } }, 0.4))).toEqual(['overall size'])
    expect(designCheck(small, body({ x: 10, y: 10, z: 10 }, 3.09), 0.4).pass).toBe(true)
    expect(failed(designCheck(small, body({ x: 10, y: 10, z: 10 }, 3.15), 0.4))).toEqual(['pin'])
    expect(failed(designCheck(bracket, { ...built, features: 2 }, 0.4))).toEqual(['feature count'])
  })

  it('a planned hole the body lacks fails as no hole', () => {
    const r = designCheck(bracket, { ...built, holes: [{ diameterMm: 6 }] }, 0.4)
    expect(r.items.find((i) => i.name === 'cable hole')).toMatchObject({ got: 'no hole', pass: false })
  })

  it('a hole the plan does not list fails as an extra hole; a plan without a hole list says nothing about holes', () => {
    const r = designCheck(bracket, { ...built, holes: [{ diameterMm: 4.02 }, { diameterMm: 5 }, { diameterMm: 6.04 }] }, 0.4)
    expect(failed(r)).toEqual(['extra hole, 5 mm'])
    expect(r.items.find((i) => !i.pass)).toEqual({ name: 'extra hole, 5 mm', want: 'no hole (not in the plan)', got: '5 mm diameter', pass: false })
    expect(failed(designCheck({ ...bracket, holes: [] }, built, 0.4))).toEqual(['extra hole, 4.02 mm', 'extra hole, 6.04 mm'])
    const { holes: _, ...noList } = bracket
    expect(designCheck(noList, built, 0.4).pass).toBe(true)
  })

  it('a row with a count stands for that many holes: four 3.4 mm holes pass as one row', () => {
    const motor: PartPlan = { ...bracket, holes: [{ name: 'motor screw holes', diameter: 3.4, count: 4 }, { name: 'pilot', diameter: 22 }] }
    const four = { ...built, holes: [{ diameterMm: 3.42 }, { diameterMm: 22 }, { diameterMm: 3.4 }, { diameterMm: 3.38 }, { diameterMm: 3.41 }] }
    const r = designCheck(motor, four, 0.4)
    expect(r.pass).toBe(true)
    expect(r.items.map((i) => i.name)).toEqual(['overall size', 'motor screw holes', 'pilot', 'feature count', 'watertight', 'minimum wall'])
    expect(r.items[1]).toEqual({ name: 'motor screw holes', want: '4 x 3.4 mm diameter', got: '3.38 mm, 3.4 mm, 3.41 mm, 3.42 mm diameter', pass: true })
    expect(designCheck(motor, { ...four, holes: [{ diameterMm: 22 }, ...Array(4).fill({ diameterMm: 3.4 })] }, 0.4).items[1]!.got).toBe('4 x 3.4 mm diameter')
  })

  it('a row of four with one missing fails that row with how many are short', () => {
    const motor: PartPlan = { ...bracket, holes: [{ name: 'motor screw holes', diameter: 3.4, count: 4 }] }
    const r = designCheck(motor, { ...built, holes: Array(3).fill({ diameterMm: 3.4 }) }, 0.4)
    expect(failed(r)).toEqual(['motor screw holes'])
    expect(r.items[1]).toEqual({ name: 'motor screw holes', want: '4 x 3.4 mm diameter', got: '3 x 3.4 mm diameter (1 short)', pass: false })
    expect(designCheck(motor, { ...built, holes: [] }, 0.4).items[1]).toMatchObject({ got: 'no holes', pass: false })
  })

  it('a row of four with one more of its size fails that row as a surplus, not as an extra hole', () => {
    const motor: PartPlan = { ...bracket, holes: [{ name: 'motor screw holes', diameter: 3.4, count: 4 }] }
    const r = designCheck(motor, { ...built, holes: [...Array(5).fill({ diameterMm: 3.4 }), { diameterMm: 8 }] }, 0.4)
    expect(failed(r)).toEqual(['motor screw holes', 'extra hole, 8 mm'])
    expect(r.items[1]).toEqual({ name: 'motor screw holes', want: '4 x 3.4 mm diameter', got: '5 x 3.4 mm diameter (1 more than planned)', pass: false })
    // a wrong size in the row shows among its diameters
    const wrong = designCheck(motor, { ...built, holes: [...Array(3).fill({ diameterMm: 3.4 }), { diameterMm: 4 }] }, 0.4)
    expect(wrong.items[1]).toMatchObject({ got: '3 x 3.4 mm, 4 mm diameter', pass: false })
  })

  it('a hole count is a positive whole number, 1 when left out', () => {
    const row = (count: unknown) => partPlanSchema.safeParse({ ...bracket, holes: [{ name: 'h', diameter: 3, count }] }).success
    expect(row(4)).toBe(true)
    expect(row(undefined)).toBe(true)
    for (const bad of [0, -1, 1.5, 61, '4']) expect(row(bad), String(bad)).toBe(false)
  })

  it('a reading thin only at a sharp edge or point warns where it is and passes; a thin wall away from it still fails', () => {
    const tip = { mm: 0.04, at: [25.04, -12.99, 10] as [number, number, number] }
    const r = designCheck(bracket, { ...built, minWallMm: 0.88, minWallTip: tip }, 0.4)
    expect(r.pass).toBe(true)
    const wall = r.items.at(-1)!
    expect(wall).toMatchObject({ name: 'minimum wall', got: '0.88 mm', pass: true })
    expect(wall.warning).toContain('0.04 mm within 0.8 mm of a sharp edge or point near (25.04, -12.99, 10)')
    // a real thin wall elsewhere still fails, tip or not
    const thin = designCheck(bracket, { ...built, minWallMm: 0.5, minWallTip: tip }, 0.4)
    expect(failed(thin)).toEqual(['minimum wall'])
    expect(thin.items.at(-1)!.warning).toBeUndefined()
  })

  it('a wall that was not measured fails, and says why when it was on purpose', () => {
    const r = designCheck(bracket, { ...built, minWallMm: null }, 0.4)
    expect(failed(r)).toEqual(['minimum wall'])
    expect(r.items.at(-1)).toMatchObject({ name: 'minimum wall', got: 'not measured', pass: false })
    const dense = designCheck(bracket, { ...built, minWallMm: null, minWallWhy: 'part too dense' }, 0.4)
    expect(dense.items.at(-1)).toMatchObject({ got: 'not measured (part too dense)', pass: false })
  })

  it('compares the size axis by axis: an x and y swap passes, a swap with z fails and says to rotate it', () => {
    const turned = designCheck(bracket, { ...built, size: { x: 30, y: 60, z: 40 } }, 0.4)
    expect(turned.pass).toBe(true)
    expect(turned.items[0]!.got).toBe('30 x 60 x 40 mm (x and y swapped: turned on the bed, it prints the same)')
    const lying = designCheck(bracket, { ...built, size: { x: 60, y: 40, z: 30 } }, 0.4)
    expect(failed(lying)).toEqual(['overall size'])
    expect(lying.items[0]!.got).toBe('60 x 40 x 30 mm (same size, axes swapped: rotate it)')
    // a different size altogether gets no note
    expect(designCheck(bracket, { ...built, size: { x: 60, y: 41, z: 30 } }, 0.4).items[0]!.got).toBe('60 x 41 x 30 mm')
  })

  it('a nozzle that is not a positive finite number counts as 0.4 mm', () => {
    for (const n of [Number.NaN, 0, -0.4, Number.POSITIVE_INFINITY]) {
      const r = designCheck(bracket, { ...built, minWallMm: 0.6 }, n)
      expect(r.items.at(-1)).toMatchObject({ want: 'at least 0.8 mm (twice the 0.4 mm nozzle)', pass: false })
    }
  })

  it('an inch plan passes against a body measured in mm, and fails a size off past the mm tolerance', () => {
    const plate: PartPlan = { planId: 'plate-in', part: 'Plate', units: 'in', features: [{ name: 'plate', sizes: { width: 2, depth: 1, thickness: 0.25 } }], overall: { x: 2, y: 1, z: 0.25 }, holes: [{ name: 'hole', diameter: 0.25 }], assumptions: [], questions: [] }
    const mm: BodyFacts = { size: { x: 50.8, y: 25.4, z: 6.35 }, holes: [{ diameterMm: 6.35 }], features: 1, watertight: true, minWallMm: 6.35 }
    const r = designCheck(plate, mm, 0.4)
    expect(r.pass).toBe(true)
    expect(r.items[0]).toMatchObject({ name: 'overall size', want: '50.8 x 25.4 x 6.35 mm (2 x 1 x 0.25 in)' })
    // 0.6 mm over on 50.8 mm is past 1 percent (0.508 mm); a hole 0.15 mm wide of 6.35 mm is past 0.1 mm
    expect(failed(designCheck(plate, { ...mm, size: { x: 51.4, y: 25.4, z: 6.35 } }, 0.4))).toEqual(['overall size'])
    expect(failed(designCheck(plate, { ...mm, holes: [{ diameterMm: 6.5 }] }, 0.4))).toEqual(['hole'])
    // read as mm, the same numbers fail
    expect(designCheck({ ...plate, units: 'mm' }, mm, 0.4).pass).toBe(false)
  })

  it('holds a stacked part of an inch plan to its height in mm', () => {
    const plan: PartPlan = { planId: 'post-in', part: 'Post on a base', units: 'in', features: [{ name: 'Base', sizes: { width: 2, depth: 2, height: 0.5 } }, { name: 'Post', on: 'Base', sizes: { width: 0.5, depth: 0.5, height: 2 } }], overall: { x: 2, y: 2, z: 2.5 }, assumptions: [], questions: [] }
    const body = (postMm: number): BodyFacts => ({ size: { x: 50.8, y: 50.8, z: 12.7 + postMm }, holes: [], features: 2, tags: ['Base', 'Post'], steps: ['Base', 'Post'], watertight: true, minWallMm: 12.7, featureHeights: { base: { lo: 0, hi: 12.7 }, post: { lo: 12.7, hi: 12.7 + postMm } } })
    const stands = (postMm: number) => designCheck(plan, body(postMm), 0.4).items.find((i) => i.name === 'stands on')
    expect(stands(50.8)).toMatchObject({ pass: true })
    // a post 2 mm tall is the plan's number read as mm, and is told the height in mm
    expect(stands(2)).toMatchObject({ pass: false, got: expect.stringContaining('2 mm of it shows of a planned 50.8 mm; make it 50.8 mm tall') as string })
  })

  it('never holds a count or an angle among the sizes to a size of the body, in mm or inches', () => {
    // a count of 4 and a 30 degree draft beside the lengths: no item compares either to the body
    const gear: PartPlan = { ...bracket, features: [...bracket.features, { name: 'teeth', kind: 'pattern', sizes: { count: 4, angle_deg: 30, teeth: 12 } }] }
    const body = { ...built, features: 4 }
    for (const plan of [gear, { ...gear, units: 'in' as const, overall: { x: 60 / 25.4, y: 30 / 25.4, z: 40 / 25.4 }, holes: bracket.holes!.map((h) => ({ ...h, diameter: h.diameter / 25.4 })) }]) {
      const r = designCheck(plan, body, 0.4)
      expect(failed(r), plan.units).toEqual([])
      expect(r.items.map((i) => i.name)).toEqual(['overall size', 'mount hole', 'cable hole', 'feature count', 'watertight', 'minimum wall'])    }
  })

  it('takes a kind for each size, count, angle or length, and leaves a plan without kinds as it was', () => {
    const withKinds = { ...bracket, features: [{ name: 'base', sizes: { width: 60, holes: 4, rake: 15 }, kinds: { holes: 'count', rake: 'angle', width: 'length' } }] }
    expect(partPlanSchema.parse(withKinds)).toEqual(withKinds)
    expect(partPlanSchema.parse(bracket)).toEqual(bracket)
    expect('kinds' in partPlanSchema.parse(bracket).features[0]!).toBe(false)
    for (const bad of ['deg', 'mm', 'number', '', 3]) expect(partPlanSchema.safeParse({ ...withKinds, features: [{ name: 'base', sizes: { width: 60 }, kinds: { width: bad } }] }).success, String(bad)).toBe(false)
    // design.check is the same with or without kinds: no feature size is held to the body
    expect(designCheck({ ...bracket, features: bracket.features.map((f) => ({ ...f, kinds: { width: 'count' as const } })) }, built, 0.4)).toEqual(designCheck(bracket, built, 0.4))
  })

  it('design.plan is 1.25.0 and tells the model to give a kind for each count and angle, locally too', () => {
    const t = createCardPlans(createPlanRegistry()).planTool()
    expect(t.version).toBe('1.25.0')
    expect(t.description).toMatch(/kinds/)
    expect(t.localDescription).toMatch(/kinds/)
  })

  it('takes plans by planId, checked against the plan shape', () => {
    const plans = createPlanRegistry()
    expect(plans.latest()).toBeUndefined()
    plans.put(bracket)
    plans.put({ ...bracket, planId: 'bracket-2' }, 'd1')
    expect(plans.get('bracket-1')).toEqual({ plan: bracket, origin: 'client' })
    expect(plans.get('bracket-2')?.design).toBe('d1')
    expect(plans.latest()?.planId).toBe('bracket-2')
    expect(() => plans.put({ ...bracket, units: 'cm' } as unknown as PartPlan)).toThrow()
    expect(partPlanSchema.safeParse({ ...bracket, holes: [{ name: 'x', diameterMm: 3 }] }).success).toBe(false)
  })

  it('ties a plan made before its design, and keeps the last 50 plans', () => {
    const plans = createPlanRegistry()
    plans.put(bracket)
    expect(plans.tie('bracket-1', 'd7')).toBe(true)
    expect(plans.get('bracket-1')).toEqual({ plan: bracket, origin: 'client', design: 'd7' })
    expect(plans.tie('nope', 'd7')).toBe(false)
    for (let k = 0; k < MAX_PLANS; k++) plans.put({ ...bracket, planId: `p${k}` })
    expect(MAX_PLANS).toBe(50)
    expect(plans.get('bracket-1')).toBeUndefined()
    expect(plans.get('p0')).toBeDefined()
    plans.put({ ...bracket, planId: 'one more' })
    expect(plans.get('p0')).toBeUndefined()
    expect(plans.get('p1')).toBeDefined()
    expect(plans.latest()?.planId).toBe('one more')
  })

  it('keeps card plans apart from client plans: a client never replaces or pushes out a card plan', () => {
    const plans = createPlanRegistry()
    plans.put(bracket, undefined, 'card')
    expect(() => plans.put({ ...bracket, part: 'Other' })).toThrow(PlanOwnedError)
    expect(plans.get('bracket-1')).toEqual({ plan: bracket, origin: 'card' })
    for (let k = 0; k < 60; k++) plans.put({ ...bracket, planId: `c${k}` }, undefined, 'client')
    expect(plans.get('bracket-1')?.origin).toBe('card')
    expect(plans.get('c9')).toBeUndefined()
    expect(plans.get('c10')?.origin).toBe('client')
    // a card plan may take over a client's id
    plans.put({ ...bracket, planId: 'c59' }, undefined, 'card')
    expect(plans.get('c59')?.origin).toBe('card')
  })

  it('lets a failed plan be replaced once per failed check, and keeps that through an edit put under its planId', () => {
    const plans = createPlanRegistry()
    plans.put(bracket, 'd1', 'card')
    expect(plans.replace('bracket-1', 'd2')).toBe(false)
    expect(plans.checked('bracket-1', false, ['d1'])).toBe(1)
    // the card edits the plan after the failed check: the same planId put again keeps its one rebuild
    plans.put({ ...bracket, part: 'Bracket, wider' }, 'd1', 'card')
    expect(plans.get('bracket-1')).toMatchObject({ design: 'd1', failedChecks: 1, replaceable: true, openAtFail: ['d1'] })
    expect(plans.replace('bracket-1', 'd2')).toBe(true)
    expect(plans.get('bracket-1')?.replaceable).toBeUndefined()
    expect(plans.replace('bracket-1', 'd3')).toBe(false)
    // the next failed check opens one more, a pass closes it
    plans.checked('bracket-1', false, ['d1', 'd2'])
    expect(plans.get('bracket-1')).toMatchObject({ design: 'd2', failedChecks: 2, replaceable: true, openAtFail: ['d1', 'd2'] })
    plans.checked('bracket-1', true)
    expect(plans.replace('bracket-1', 'd3')).toBe(false)
    expect(plans.get('bracket-1')?.design).toBe('d2')
  })

  it('reads the latest plan of one origin', () => {
    const plans = createPlanRegistry()
    expect(plans.latest('card')).toBeUndefined()
    plans.put(bracket, undefined, 'card')
    plans.put({ ...bracket, planId: 'client-1' })
    expect(plans.latest()?.planId).toBe('client-1')
    expect(plans.latest('card')?.planId).toBe('bracket-1')
    expect(plans.latest('client')?.planId).toBe('client-1')
  })

  it('rejects a plan with a size, hole or overall value of zero or less', () => {
    expect(partPlanSchema.safeParse(bracket).success).toBe(true)
    for (const v of [0, -1]) {
      expect(partPlanSchema.safeParse({ ...bracket, features: [{ name: 'base', sizes: { width: v } }] }).success).toBe(false)
      expect(partPlanSchema.safeParse({ ...bracket, holes: [{ name: 'mount hole', diameter: v }] }).success).toBe(false)
      for (const axis of ['x', 'y', 'z'] as const) expect(partPlanSchema.safeParse({ ...bracket, overall: { ...bracket.overall!, [axis]: v } }).success).toBe(false)
    }
    expect(() => createPlanRegistry().put({ ...bracket, features: [{ name: 'base', sizes: { width: 0 } }] })).toThrow()
  })
})

type Tri = [number[], number[], number[]]

/** A closed box's 12 facets, outward, as [-y, -z, -y, -z, +y, +z, +y, +z, -x, -x, +x, +x]: its z faces at odd places. */
function boxTris([x0, y0, z0]: number[], [x1, y1, z1]: number[]): Tri[] {
  const v = (i: number): number[] => [i & 1 ? x1! : x0!, i & 2 ? y1! : y0!, i & 4 ? z1! : z0!]
  const f = (a: number, b: number, c: number): Tri => [v(a), v(b), v(c)]
  return [f(0, 1, 5), f(0, 2, 3), f(0, 5, 4), f(0, 3, 1), f(2, 6, 7), f(4, 5, 7), f(2, 7, 3), f(4, 7, 6), f(0, 4, 6), f(0, 6, 2), f(1, 3, 7), f(1, 7, 5)]
}

const meshOf = (tris: readonly Tri[]) => ({ positions: tris.flat(2), indices: tris.flatMap((_, t) => [t * 3, t * 3 + 1, t * 3 + 2]) })

/** `tris`, each split into n by n facets turned the same way, as one mesh with every facet's corners its own. */
function finely(tris: readonly Tri[], n: number) {
  const positions: number[] = []
  const at = ([a, b, c]: Tri, i: number, j: number): number[] => [0, 1, 2].map((k) => a[k]! + ((b[k]! - a[k]!) * i) / n + ((c[k]! - a[k]!) * j) / n)
  for (const t of tris)
    for (let i = 0; i < n; i++)
      for (let j = 0; i + j < n; j++) {
        positions.push(...at(t, i, j), ...at(t, i + 1, j), ...at(t, i, j + 1))
        if (i + j < n - 1) positions.push(...at(t, i + 1, j), ...at(t, i + 1, j + 1), ...at(t, i, j + 1))
      }
  return { positions, indices: Array.from({ length: positions.length / 3 }, (_, v) => v) }
}

/**
 * One part of 7222 facets: a 100 x 100 x 10 mm slab whose top is 7200 small facets, and apart from it a 20 x 20 mm plate
 * 0.5 mm thick from facet 7210 on, whose top and bottom facets sit at odd places. Casting from every second facet (as
 * a cap of 6000 casts by index stride did) never casts from those four, and reads 10 mm.
 */
function denseWithThinPlate(thick = 0.5) {
  const tris: Tri[] = []
  const cells = 60
  const s = 100 / cells
  for (let i = 0; i < cells; i++)
    for (let j = 0; j < cells; j++) {
      const [a, b, c, d] = [[i * s, j * s, 10], [(i + 1) * s, j * s, 10], [(i + 1) * s, (j + 1) * s, 10], [i * s, (j + 1) * s, 10]]
      tris.push([a!, b!, c!], [a!, c!, d!])
    }
  // the slab's bottom and sides: the box's facets but its top
  tris.push(...boxTris([0, 0, 0], [100, 100, 10]).filter((_, k) => k !== 5 && k !== 7))
  expect(tris.length).toBe(7210)
  tris.push(...boxTris([200, 0, 0], [220, 20, thick]))
  return meshOf(tris)
}

/**
 * A closed tube that tapers, its inner and outer radii at the foot and the top, in `sides` sides: with `needle`, one
 * facet of its top face is split around a point that far from the bore's edge, leaving a needle facet along the edge.
 */
function taperedTube(o: { foot: [number, number]; top: [number, number]; height: number; sides: number; needle?: number }) {
  const positions: number[] = []
  const at = (r: number, k: number, z: number): number => (positions.push(r * Math.cos((2 * Math.PI * k) / o.sides), r * Math.sin((2 * Math.PI * k) / o.sides), z), positions.length / 3 - 1)
  const ring = (r: number, z: number) => Array.from({ length: o.sides }, (_, k) => at(r, k, z))
  const [fi, fo, ti, to] = [ring(o.foot[0], 0), ring(o.foot[1], 0), ring(o.top[0], o.height), ring(o.top[1], o.height)]
  const indices: number[] = []
  const quad = (a: number, b: number, c: number, d: number) => indices.push(a, b, c, a, c, d)
  for (let k = 0; k < o.sides; k++) {
    const j = (k + 1) % o.sides
    quad(fo[k]!, fo[j]!, to[j]!, to[k]!) // outside, facing out
    // the bore, facing in; by the needle, its top facet split at the top edge's middle, a corner the needle does not
    // share, as a cut leaves it
    if (k === 0 && o.needle) {
      const mid = at(o.top[0] * Math.cos(Math.PI / o.sides), 0.5, o.height)
      indices.push(fi[j]!, fi[k]!, ti[k]!, fi[j]!, ti[k]!, mid, fi[j]!, mid, ti[j]!)
    } else quad(fi[j]!, fi[k]!, ti[k]!, ti[j]!)
    quad(fi[k]!, fi[j]!, fo[j]!, fo[k]!) // the foot, facing down
    if (k === 0 && o.needle) {
      // the top's triangle on the bore's edge, split around a point just off the edge's middle
      const m = o.top[0] * Math.cos(Math.PI / o.sides) + o.needle
      const p = at(m, 0.5, o.height)
      indices.push(to[k]!, to[j]!, ti[j]!, to[k]!, ti[j]!, p, ti[j]!, ti[k]!, p, ti[k]!, to[k]!, p)
    } else quad(to[k]!, to[j]!, ti[j]!, ti[k]!) // the top, facing up
  }
  return { positions, indices }
}

describe('minWall', () => {
  it('reads a thin plate among more than 6000 facets that casting from every second facet misses', () => {
    const m = denseWithThinPlate()
    expect(m.indices.length / 3).toBeGreaterThan(6000)
    expect(minWall([m])).toEqual({ mm: 0.5 })
    // the same mesh with the plate 0.6 mm thick: the reading follows it
    expect(minWall([denseWithThinPlate(0.6)])).toEqual({ mm: 0.6 })
  })

  it('reads a closed box from its nearest faces, and nothing for no facets', () => {
    expect(minWall([meshOf(boxTris([0, 0, 0], [40, 20, 5]))])).toEqual({ mm: 5 })
    expect(minWall([])).toEqual({ mm: null })
  })

  it('over the budget, says not measured (part too dense) and never a number', () => {
    const m = denseWithThinPlate()
    expect(minWall([m], { maxFacets: 1000, maxWork: Infinity })).toEqual({ mm: null, why: 'part too dense' })
    // out of work: too little to reach the plate
    expect(minWall([m], { maxFacets: 1_000_000, maxWork: 1000 })).toEqual({ mm: null, why: 'part too dense' })
    expect(designCheck(bracket, { ...built, minWallMm: null, minWallWhy: 'part too dense' }, 0.4).pass).toBe(false)
  })

  it('measures a hollowed curved part as dense as a voxel shell leaves it, within the work budget', () => {
    // a 70 mm square bottle lofted into a round neck and shelled to 2 mm comes back from the voxel hollow as about
    // 583,000 facets; here a 70 mm box with a 2 mm wall, its 24 facets each split into 156 by 156
    const m = finely([...boxTris([0, 0, 0], [70, 70, 70]), ...boxTris([2, 2, 2], [68, 68, 68]).map(([a, b, c]): Tri => [a, c, b])], 156)
    expect(m.indices.length / 3).toBe(584_064)
    // the budget is counted work, so a slow runner reads what a fast one does
    const used = { work: 0 }
    expect(minWall([m], WALL_BUDGET, undefined, undefined, used)).toEqual({ mm: 2 })
    // and the same count every run
    const again = { work: 0 }
    minWall([m], WALL_BUDGET, undefined, undefined, again)
    expect(again.work).toBe(used.work)
    expect(used.work).toBeLessThan(WALL_BUDGET.maxWork)
  })

  it('a gap between two bodies of one part is not a wall, even across a facet turned the wrong way', () => {
    // two 10 mm blocks 0.3 mm apart in one part; one facet of the left block's face at the gap points back in
    const left = boxTris([0, 0, 0], [10, 10, 10])
    left[10] = [left[10]![0], left[10]![2], left[10]![1]]
    expect(minWall([meshOf([...left, ...boxTris([10.3, 0, 0], [20.3, 10, 10])])])).toEqual({ mm: 10 })
  })

  it('a sliver at the end of a knuckle bore does not read the bore as a 0.27 mm wall', () => {
    // a lid with knuckles around a 3.8 mm bore, as a build left it: its thinnest wall is the knuckle around the bore
    const lid = JSON.parse(gunzipSync(readFileSync(join(__dirname, 'fixtures', 'knuckle-lid.json.gz'))).toString('utf8')) as { positions: number[]; indices: number[] }
    expect(minWall([lid]).mm).toBeCloseTo(1.102, 3)
  })

  const fixture = (name: string) => JSON.parse(gunzipSync(readFileSync(join(__dirname, 'fixtures', name))).toString('utf8')) as { positions: number[]; indices: number[] }

  it('the slanted tip of a swept spout reads its 1.6 mm wall, not how near the rim facets sit to the bore', () => {
    // the top 9 mm of a spout a build left: a tube cut at a slant, its bore swept with its own taper. The rays in from
    // the cut beside the rim leave along the bore at cosines of 0.10 to 0.2 and read a few hundredths of a millimeter
    expect(minWall([fixture('spout-tip.json.gz')]).mm).toBeCloseTo(1.334, 3)
  })

  it('the 0.41 mm floor of a cable clip, between its countersink and its bore, still reads 0.41 mm', () => {
    // its rays leave the floor through the bore, whose normal meets the floor's at a cosine of -0.52: a real wall, too thin for a 0.4 mm nozzle
    expect(minWall([fixture('cable-clip-floor.json.gz')]).mm).toBeCloseTo(0.406, 3)
  })

  it('the open rim of a twisted vase reads its wall, not the tilted facets just under the rim', () => {
    // the top 6 mm of a hexagon vase 80 mm across the corners with a 2 mm wall, swept 160 mm up with a 60 degree twist
    // and its cavity swept and cut the same way, as a build left it. The cavity's last section is 1.1 mm under the open
    // top, and the facets between lean up to 25 degrees; the top face's rays leave through them where the two normals
    // meet at cosines of -0.38 to -0.425, and read 0.89 to 0.95 mm
    const rim = fixture('twisted-vase-rim.json.gz')
    expect(minWall([rim]).mm).toBeCloseTo(1.843, 3)
    expect(creativeWall([{ name: 'Vase', slot: 1, positions: new Float32Array(rim.positions), indices: new Uint32Array(rim.indices) }]).minWallMm).toBeCloseTo(1.843, 3)
  })

  it('a needle facet on the rim of a bore that narrows to the top does not read the rim as a wall a hair thick', () => {
    // a stem 2 mm thick around a bore 36 mm across at the foot and 18 mm at the top, as a loft cut leaves it, with a
    // needle facet along the bore's top edge: a ray down from it leaves the solid a few thousandths in, grazing the
    // bore's side, which leans 3.5 degrees, through a facet that shares no edge with it. The thinnest wall is the
    // stem's 2 mm.
    const stem = taperedTube({ foot: [18, 20], top: [9, 11], height: 150, sides: 48, needle: 0.01 })
    expect(minWall([stem]).mm).toBeGreaterThan(1.8)
    expect(minWall([stem]).mm).toBeLessThanOrEqual(2)
  })

  // a stem 2 mm thick, 50 mm tall, around a bore 18 mm across at the top that leans `degrees` from upright, with the
  // needle facet along its top edge: a ray down from the needle meets the bore's side at that lean
  const leaning = (degrees: number, wall = 2) => {
    const spread = 50 * Math.tan((degrees * Math.PI) / 180)
    return taperedTube({ foot: [9 + spread, 9 + spread + wall], top: [9, 9 + wall], height: 50, sides: 48, needle: 0.01 })
  }

  it('reads the stem by its walls when the bore leans 4, 12 or 20 degrees, under the lean a far face must face back by', () => {
    // the needle faces up and the bore's side, leaning d degrees, faces in: their normals meet at a cosine of -sin(d),
    // which counts as a wall only under -0.49 (a lean over about 29 degrees). The needle's ray down measures no wall.
    expect(minWall([leaning(4)]).mm).toBeGreaterThan(1.8)
    expect(minWall([leaning(12)]).mm).toBeGreaterThan(1.8)
    expect(minWall([leaning(20)]).mm).toBeGreaterThan(1.8)
  })

  it('counts the needle when the bore leans 35 degrees, past the lean a far face must face back by, as the rim\'s taper', () => {
    // at 35 degrees the bore's side faces back against the needle squarely enough to count (-0.57): the rim reads a
    // hair thick, as any wall that leans that much from a ray does. The top and the bore meet right there, so it is the
    // rim's taper, a tip that warns. The wall is then the top face read down to the bore, which leans away under it
    // (0.96 mm from the facets nearest the bore), over the floor of two nozzle widths, so the part passes
    const r = minWall([leaning(35)])
    expect(r.tip!.mm).toBeLessThan(0.2)
    expect(r.mm).toBeGreaterThan(0.8)
    expect(r.mm).toBeLessThan(1.8)
  })

  it('still reads a real 0.3 mm wall as thin beside a bore that leans, needle and all', () => {
    // a stem 0.3 mm thick: rays across the wall meet the other side squarely, so the wall read leaves it thin
    const thin = minWall([leaning(4, 0.3)]).mm
    expect(thin).toBeGreaterThan(0.25)
    expect(thin).toBeLessThanOrEqual(0.3)
  })
})

const IDENTITY = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]

/** A design of one closed box part, no steps, on a host whose engine finds no holes and is never asked whether a part is closed. */
const boxDesign = (id: string, name: string): HostDesign => {
  const m = meshOf(boxTris([0, 0, 0], [40, 20, 5]))
  return { id, name, history: { version: 1, base: [], steps: [] }, transform: IDENTITY, parts: [{ name, slot: 0, ...m }], status: [], madeBy: {}, redo: [] } as unknown as HostDesign
}
/** Every op the hosts below were asked to run; design.check must never ask for info. */
const engineOps: string[] = []
afterAll(() => {
  expect(engineOps).not.toContain('info')
})
const hostOf = (all: HostDesign[]): DesignHost =>
  ({
    get: (id: string) => {
      const d = all.find((x) => x.id === id)
      if (!d) throw new Error(`no design ${id}`)
      return d
    },
    list: () => all,
    create: async () => Promise.reject(new Error('not here')),
    add: async () => Promise.reject(new Error('not here')),
    replay: async () => {},
    call: async (op: string) => {
      engineOps.push(op)
      return Promise.reject(new Error(op === 'info' ? 'design.check reads closure itself, not from the engine' : 'no hole there'))
    },
  }) as unknown as DesignHost

const boxPlan: PartPlan = { planId: 'box-1', part: 'Spacer', units: 'mm', features: [], overall: { x: 40, y: 20, z: 5 }, assumptions: [], questions: [] }

/** design.check on a host of these designs; nozzle as given. */
async function checkOn(all: HostDesign[], setup: (plans: ReturnType<typeof createPlanRegistry>) => void, args: Record<string, unknown> = { planId: 'box-1' }, nozzleMm?: () => number | undefined, cardSide?: boolean) {
  const plans = createPlanRegistry()
  setup(plans)
  const tool = designToolset(hostOf(all), {}, { plans, nozzleMm, cardSide }).find((t) => t.name === 'design.check')!
  const r = await tool.run(tool.input.parse(args), {} as ToolContext)
  return { r, out: r.output as { design: string; designName: string; chosen: string; nozzleMm: number; pass: boolean }, plans }
}

// a step that built nothing as the design is now (broken, or skipped after a broken one) builds no planned feature: a
// follow-up that breaks the uprights a lamp's base held fails its check by name, not passes on the step's tag
describe('design.check counts only the steps that built', () => {
  const lamp: PartPlan = { planId: 'lamp-1', part: 'Lamp', units: 'mm', features: ['Base', 'Posts', 'Shade'].map((name) => ({ name, sizes: {} })), overall: { x: 40, y: 20, z: 5 }, assumptions: [], questions: [] }
  const tags = ['Base', 'Posts', 'Shade']
  const body: BodyFacts = { size: { x: 40, y: 20, z: 5 }, holes: [], features: 3, steps: ['Pull 5 mm', 'Pull 30 mm', 'Pull 2 mm'], tags, stepIds: ['s1', 's2', 's3'], watertight: true, minWallMm: 4 }
  const count = (r: ReturnType<typeof designCheck>) => r.items.find((i) => i.name === 'feature count')!

  it('fails a feature whose only step is broken, and one skipped after it, naming each step', () => {
    const r = designCheck(lamp, { ...body, unbuilt: [{ at: 1, state: 'broken' }, { at: 2, state: 'skipped' }] }, 0.4)
    expect(count(r)).toMatchObject({ pass: false, got: '3 steps; Posts is not built: its step "s2" (Pull 30 mm) is broken; Shade is not built: its step "s3" (Pull 2 mm) did not run, after a broken step' })
    expect(designCheck(lamp, body, 0.4).pass).toBe(true)
  })

  it('passes a feature that another step built, and names a feature with no step as before', () => {
    const twice: BodyFacts = { ...body, features: 4, steps: [...body.steps!, 'Pull 31 mm'], tags: [...tags, 'Posts'], stepIds: ['s1', 's2', 's3', 's4'], unbuilt: [{ at: 1, state: 'broken' }] }
    expect(count(designCheck(lamp, twice, 0.4))).toMatchObject({ pass: true })
    const r = designCheck({ ...lamp, features: [...lamp.features, { name: 'Switch', sizes: {} }] }, { ...twice, unbuilt: [{ at: 1, state: 'broken' }, { at: 3, state: 'broken' }] }, 0.4)
    expect(count(r).got).toMatch(/^4 steps, none tagged for Switch; Posts is not built: its step "s2" \(Pull 30 mm\) is broken$/)
  })

  it('reads which steps built from the design, through the tool', async () => {
    const d = boxDesign('d1', 'Lamp')
    const step = (id: string, feature: string): Step => ({ id, part: 0, transform: IDENTITY, params: { op: 'repair' }, feature }) as unknown as Step
    const lit = { ...d, history: { version: 1, base: [], steps: [step('s1', 'Base'), step('s2', 'Posts'), step('s3', 'Shade')] }, status: [{ state: 'done' }, { state: 'broken', message: 'the shape stops 3.2 mm short of the part' }, { state: 'skipped' }] } as unknown as HostDesign
    const { r, out } = await checkOn([lit], (p) => p.put(lamp), { planId: 'lamp-1' })
    expect(out.pass).toBe(false)
    expect(r.summary).toMatch(/Posts is not built: its step "s2" \(Repair\) is broken; Shade is not built: its step "s3" \(Repair\) did not run, after a broken step/)
  })
})

describe('design.check picks the design it checks', () => {
  const a = boxDesign('d1', 'Bracket')
  const b = boxDesign('d2', 'Clip')

  it('refuses with two designs open and the plan neither tied nor named, asking which', async () => {
    await expect(checkOn([a, b], (p) => p.put(boxPlan))).rejects.toThrow(/not tied to a design.*Which design is it\? Open: Bracket \(d1\), Clip \(d2\)/)
  })

  it('checks the tied design once the plan is tied after it was made', async () => {
    const { r, out } = await checkOn([a, b], (p) => {
      p.put(boxPlan)
      p.tie('box-1', 'd1')
    })
    expect(out).toMatchObject({ design: 'd1', designName: 'Bracket', chosen: 'tied to the plan', pass: true })
    expect(r.summary).toContain('Bracket (d1, tied to the plan) matches plan box-1')
  })

  it('a design given in the call is checked and the plan tied to it', async () => {
    const { out, plans } = await checkOn([a, b], (p) => p.put(boxPlan), { planId: 'box-1', design: 'd2' })
    expect(out).toMatchObject({ design: 'd2', chosen: 'tied to the plan' })
    expect(plans.get('box-1')?.design).toBe('d2')
  })

  it("never ties a card plan again: a client's other design is refused, its tied design is checked", async () => {
    const card = (p: ReturnType<typeof createPlanRegistry>) => p.put(boxPlan, 'd1', 'card')
    // a read-class client (no cardSide) naming another design for a tied card plan
    await expect(checkOn([a, b], card, { planId: 'box-1', design: 'd2' })).rejects.toThrow(/made in the mimir tab and is already tied to design d1\. It is not tied again/)
    // nor on the card's own side, where the refusal shows in the mimir card's step row and names no plan or design id
    await expect(checkOn([a, b], card, { planId: 'box-1', design: 'd2' }, undefined, true)).rejects.toThrow(/^design: the plan for (?:Hinge|Spacer) was made in the mimir tab and is already tied to its own design\. It is not tied again; check it without design, or check another plan\.$/)
    // naming the design it is tied to checks it and changes nothing
    const { out, plans } = await checkOn([a, b], card, { planId: 'box-1', design: 'd1' })
    expect(out).toMatchObject({ design: 'd1', chosen: 'tied to the plan' })
    expect(plans.get('box-1')?.design).toBe('d1')
  })

  it('a design given by its name is the design it names: a card plan tied to its id checks, and a client plan ties to the id', async () => {
    const named = (all: HostDesign[]): DesignHost => {
      const h = hostOf(all)
      return { ...h, get: (id: string) => all.find((x) => x.id === id) ?? designNamed(all, id) ?? h.get(id) }
    }
    const check = async (setup: (p: ReturnType<typeof createPlanRegistry>) => void, args: Record<string, unknown>) => {
      const plans = createPlanRegistry()
      setup(plans)
      const tool = designToolset(named([a, b]), {}, { plans }).find((t) => t.name === 'design.check')!
      const r = await tool.run(tool.input.parse(args), {} as ToolContext)
      return { out: r.output as { design: string; chosen: string }, plans }
    }
    const card = await check((p) => p.put(boxPlan, 'd1', 'card'), { planId: 'box-1', design: 'bracket' })
    expect(card.out).toMatchObject({ design: 'd1', chosen: 'tied to the plan' })
    const client = await check((p) => p.put(boxPlan), { planId: 'box-1', design: 'Clip' })
    expect(client.out).toMatchObject({ design: 'd2', chosen: 'tied to the plan' })
    expect(client.plans.get('box-1')?.design).toBe('d2')
  })

  it('follows a replacement: a card plan whose part failed is checked on the design started to fix it', async () => {
    // as in a recorded run: the plan is approved, design.new starts d1 (the tab ties the plan to it), the check fails,
    // design.new starts d2 to fix it, and the check names d2
    const d1 = boxDesign('d1', 'Spinner ring')
    d1.parts[0] = { name: 'Spinner ring', slot: 0, ...meshOf(boxTris([0, 0, 0], [30, 20, 5])) }
    const d2 = boxDesign('d2', 'Spinner ring v2')
    const plans = createPlanRegistry()
    plans.put({ ...boxPlan, part: 'Spinner ring' }, undefined, 'card')
    plans.tie('box-1', 'd1')
    const all = [d1]
    const tool = designToolset(hostOf(all), {}, { plans, cardSide: true }).find((t) => t.name === 'design.check')!
    const check = async (args: Record<string, unknown>) => (await tool.run(tool.input.parse(args), {} as ToolContext)).output as { design: string; pass: boolean; chosen: string }
    expect(await check({ planId: 'box-1' })).toMatchObject({ design: 'd1', pass: false })
    all.push(d2)
    expect(await check({ planId: 'box-1', design: 'd2' })).toMatchObject({ design: 'd2', pass: true, chosen: 'tied to the plan' })
    expect(plans.get('box-1')).toMatchObject({ design: 'd2', failedChecks: 1 })
    // the plan now follows d2, with or without the design named
    expect(await check({ planId: 'box-1' })).toMatchObject({ design: 'd2', pass: true })
    // a client off the card's side still cannot move it
    const client = designToolset(hostOf(all), {}, { plans }).find((t) => t.name === 'design.check')!
    await expect(client.run(client.input.parse({ planId: 'box-1', design: 'd1' }), {} as ToolContext)).rejects.toThrow(/already tied to design d2/)
  })

  it('never follows a design named in the check that is older than the tied one or tied to another plan', async () => {
    // the hinge plan failed on d2; d0 is older, d1 is the bracket, tied to its own plan and passed. A design id the model
    // names, by mistake or from text in a file, moves the hinge plan to neither
    const bad = (id: string, name: string) => {
      const d = boxDesign(id, name)
      d.parts[0] = { name, slot: 0, ...meshOf(boxTris([0, 0, 0], [30, 20, 5])) }
      return d
    }
    const plans = createPlanRegistry()
    plans.put({ ...boxPlan, planId: 'bracket-1', part: 'Bracket' }, 'd1', 'card')
    plans.put({ ...boxPlan, part: 'Hinge' }, 'd2', 'card')
    const all = [boxDesign('d0', 'Old'), boxDesign('d1', 'Bracket'), bad('d2', 'Hinge')]
    const tool = designToolset(hostOf(all), {}, { plans, cardSide: true }).find((t) => t.name === 'design.check')!
    const check = async (args: Record<string, unknown>) => (await tool.run(tool.input.parse(args), {} as ToolContext)).output as { design: string; pass: boolean }
    expect(await check({ planId: 'bracket-1' })).toMatchObject({ design: 'd1', pass: true })
    expect(await check({ planId: 'box-1' })).toMatchObject({ design: 'd2', pass: false })
    await expect(check({ planId: 'box-1', design: 'd1' })).rejects.toThrow(/^design: the plan for (?:Hinge|Spacer) was made in the mimir tab and is already tied to its own design\. It is not tied again; check it without design, or check another plan\.$/)
    await expect(check({ planId: 'box-1', design: 'd0' })).rejects.toThrow(/^design: the plan for (?:Hinge|Spacer) was made in the mimir tab and is already tied to its own design\. It is not tied again; check it without design, or check another plan\.$/)
    expect(plans.get('box-1')).toMatchObject({ design: 'd2', failedChecks: 1 })
    expect(plans.get('box-1')?.closed).toBeUndefined()
  })

  it('follows a rebuild started after the failed check whatever the list order, and refuses one open before it', async () => {
    // undo and redo put a design back at the end of the plate, and a design with no body yet is listed last: the
    // order of the list says nothing about which design came first
    const failing = (id: string, name: string) => {
      const d = boxDesign(id, name)
      d.parts[0] = { name, slot: 0, ...meshOf(boxTris([0, 0, 0], [30, 20, 5])) }
      return d
    }
    const run = async (afterFail: (all: HostDesign[]) => void, given: string) => {
      const plans = createPlanRegistry()
      plans.put({ ...boxPlan, part: 'Hinge' }, 'd2', 'card')
      const all = [boxDesign('d1', 'Older'), failing('d2', 'Hinge')]
      const tool = designToolset(hostOf(all), {}, { plans, cardSide: true }).find((t) => t.name === 'design.check')!
      const check = async (args: Record<string, unknown>) => (await tool.run(tool.input.parse(args), {} as ToolContext)).output as { design: string; pass: boolean }
      expect(await check({ planId: 'box-1' })).toMatchObject({ design: 'd2', pass: false })
      afterFail(all)
      return { plans, result: check({ planId: 'box-1', design: given }) }
    }
    // the rebuild listed first, ahead of the failed design: still a rebuild
    const first = await run((all) => all.unshift(boxDesign('d3', 'Hinge v2')), 'd3')
    await expect(first.result).resolves.toMatchObject({ design: 'd3', pass: true })
    // the older design moved to the end of the list: still older
    const moved = await run((all) => all.push(all.shift()!), 'd1')
    await expect(moved.result).rejects.toThrow(/^design: the plan for (?:Hinge|Spacer) was made in the mimir tab and is already tied to its own design\. It is not tied again; check it without design, or check another plan\.$/)
    expect(moved.plans.get('box-1')?.design).toBe('d2')
  })

  it('refuses to move a plan whose tied design is no longer open, even to a design started after the failed check', async () => {
    // the person deletes the failed design before a rebuild: the plan does not follow any design named next
    const d2 = boxDesign('d2', 'Hinge')
    d2.parts[0] = { name: 'Hinge', slot: 0, ...meshOf(boxTris([0, 0, 0], [30, 20, 5])) }
    const plans = createPlanRegistry()
    plans.put({ ...boxPlan, part: 'Hinge' }, 'd2', 'card')
    const all = [boxDesign('d1', 'Older'), d2]
    const tool = designToolset(hostOf(all), {}, { plans, cardSide: true }).find((t) => t.name === 'design.check')!
    const check = async (args: Record<string, unknown>) => (await tool.run(tool.input.parse(args), {} as ToolContext)).output as { design: string; pass: boolean }
    expect(await check({ planId: 'box-1' })).toMatchObject({ design: 'd2', pass: false })
    all.splice(1, 1)
    all.push(boxDesign('d3', 'Hinge v2'))
    for (const given of ['d1', 'd3']) await expect(check({ planId: 'box-1', design: given })).rejects.toThrow(/^design: the plan for Hinge was made in the mimir tab for a design that is no longer open\. It is not moved to another design/)
    expect(plans.get('box-1')).toMatchObject({ design: 'd2', failedChecks: 1 })
  })

  it('never follows a design started after the failed check that another plan is tied to', async () => {
    // the hinge failed on d2; a bracket is then started as d3 and tied to its own plan. Only the rule that a rebuild is
    // tied to no other plan keeps the hinge plan off it: d3 is open, newer than d2 and was not open at the failure
    const hinge = boxDesign('d2', 'Hinge')
    hinge.parts[0] = { name: 'Hinge', slot: 0, ...meshOf(boxTris([0, 0, 0], [30, 20, 5])) }
    const plans = createPlanRegistry()
    plans.put({ ...boxPlan, part: 'Hinge' }, 'd2', 'card')
    const all = [hinge]
    const tool = designToolset(hostOf(all), {}, { plans, cardSide: true }).find((t) => t.name === 'design.check')!
    const check = async (args: Record<string, unknown>) => (await tool.run(tool.input.parse(args), {} as ToolContext)).output as { design: string; pass: boolean }
    expect(await check({ planId: 'box-1' })).toMatchObject({ design: 'd2', pass: false })
    all.push(boxDesign('d3', 'Bracket'))
    plans.put({ ...boxPlan, planId: 'bracket-1', part: 'Bracket' }, 'd3', 'card')
    await expect(check({ planId: 'box-1', design: 'd3' })).rejects.toThrow(/^design: the plan for (?:Hinge|Spacer) was made in the mimir tab and is already tied to its own design\. It is not tied again; check it without design, or check another plan\.$/)
    expect(plans.get('box-1')).toMatchObject({ design: 'd2', failedChecks: 1, replaceable: true })
    expect(plans.tiedTo('d3')).toEqual(['bracket-1'])
  })

  it('follows one replacement per failed check, and none after a pass', async () => {
    const d1 = boxDesign('d1', 'Hinge')
    d1.parts[0] = { name: 'Hinge', slot: 0, ...meshOf(boxTris([0, 0, 0], [30, 20, 5])) }
    const plans = createPlanRegistry()
    plans.put({ ...boxPlan, part: 'Hinge' }, 'd1', 'card')
    const all = [d1]
    const tool = designToolset(hostOf(all), {}, { plans, cardSide: true }).find((t) => t.name === 'design.check')!
    const check = async (args: Record<string, unknown>) => (await tool.run(tool.input.parse(args), {} as ToolContext)).output as { design: string; pass: boolean }
    expect(await check({ planId: 'box-1' })).toMatchObject({ design: 'd1', pass: false })
    all.push(boxDesign('d2', 'Hinge v2'), boxDesign('d3', 'Hinge v3'))
    expect(await check({ planId: 'box-1', design: 'd2' })).toMatchObject({ design: 'd2', pass: true })
    // the rebuild passed: the plan stays with it
    await expect(check({ planId: 'box-1', design: 'd3' })).rejects.toThrow(/^design: the plan for (?:Hinge|Spacer) was made in the mimir tab and is already tied to its own design\. It is not tied again; check it without design, or check another plan\.$/)
    expect(plans.get('box-1')?.design).toBe('d2')
  })

  it('a replacement keeps the one fix round: a second miss on the new design closes the plan', async () => {
    const bad = (id: string) => {
      const d = boxDesign(id, 'Spinner ring')
      d.parts[0] = { name: 'Spinner ring', slot: 0, ...meshOf(boxTris([0, 0, 0], [30, 20, 5])) }
      return d
    }
    const plans = createPlanRegistry()
    plans.put(boxPlan, 'd1', 'card')
    const all = [bad('d1')]
    const tool = designToolset(hostOf(all), {}, { plans, cardSide: true }).find((t) => t.name === 'design.check')!
    await tool.run(tool.input.parse({ planId: 'box-1' }), {} as ToolContext)
    all.push(bad('d2'))
    const second = (await tool.run(tool.input.parse({ planId: 'box-1', design: 'd2' }), {} as ToolContext)).output as { design: string; stop?: string }
    expect(second.design).toBe('d2')
    expect(second.stop).toContain('The fix round is used')
    expect(plans.get('box-1')?.closed).toBeDefined()
  })

  it('names no plan or design id on the card side when it refuses: nothing built, several open, two named as the part', async () => {
    const card = (p: ReturnType<typeof createPlanRegistry>) => p.put(boxPlan, undefined, 'card')
    const refusal = (all: HostDesign[]) =>
      checkOn(all, card, { planId: 'box-1' }, undefined, true).then(
        () => '',
        (e: Error) => e.message,
      )
    const none = await refusal([])
    expect(none).toBe('No design to check: build Spacer first, then check it against its plan.')
    const several = await refusal([a, b])
    expect(several).toContain('Open: Bracket, Clip.')
    const named = await refusal([boxDesign('d1', 'Spacer'), boxDesign('d2', 'spacer '), b])
    expect(named).toContain('2 open designs are named Spacer')
    for (const m of [none, several, named]) expect(m, m).not.toMatch(/box-1|\bd[12]\b/)
    // off the card side the ids stay, for an integrator to check again with
    await expect(checkOn([], card)).rejects.toThrow('check it against plan box-1')
  })

  it("checks a client's given design for an untied card plan without tying it; the card side ties it", async () => {
    const card = (p: ReturnType<typeof createPlanRegistry>) => p.put(boxPlan, undefined, 'card')
    const client = await checkOn([a, b], card, { planId: 'box-1', design: 'd2' })
    expect(client.out).toMatchObject({ design: 'd2', chosen: 'given' })
    expect(client.plans.get('box-1')?.design).toBeUndefined()
    const tab = await checkOn([a, b], card, { planId: 'box-1', design: 'd2' }, undefined, true)
    expect(tab.out).toMatchObject({ design: 'd2', chosen: 'tied to the plan' })
    expect(tab.plans.get('box-1')?.design).toBe('d2')
  })

  it('still ties a client plan to a design given again', async () => {
    const { plans } = await checkOn([a, b], (p) => p.put(boxPlan, 'd1'), { planId: 'box-1', design: 'd2' })
    expect(plans.get('box-1')?.design).toBe('d2')
  })

  it('a design named as the part beats the latest one', async () => {
    const { r, out } = await checkOn([boxDesign('d1', 'Spacer'), b], (p) => p.put(boxPlan))
    expect(out).toMatchObject({ design: 'd1', designName: 'Spacer', chosen: 'matched by name' })
    expect(r.summary).toContain('Spacer (d1, matched by name)')
  })

  it('two open designs named as the part refuse and ask which', async () => {
    await expect(checkOn([boxDesign('d1', 'Spacer'), boxDesign('d2', 'spacer '), b], (p) => p.put(boxPlan))).rejects.toThrow(/2 open designs are named Spacer\. Which design is it\? Spacer \(d1\), spacer  \(d2\)/)
  })

  it('with one design open, checks it and says latest', async () => {
    const { r, out } = await checkOn([b], (p) => p.put(boxPlan))
    expect(out).toMatchObject({ design: 'd2', designName: 'Clip', chosen: 'latest' })
    expect(r.summary).toContain('Clip (d2, latest)')
  })

  it('a nozzle that is not a positive finite number counts as 0.4 mm', async () => {
    for (const n of [Number.NaN, 0, -1, undefined]) {
      const { out } = await checkOn([b], (p) => p.put(boxPlan), undefined, () => n)
      expect(out.nozzleMm).toBe(0.4)
    }
    expect((await checkOn([b], (p) => p.put(boxPlan), undefined, () => 0.6)).out.nozzleMm).toBe(0.6)
  })
})

describe('a plan whose sizes changed after it was approved', () => {
  it('is refused by design.check in plain words, without using a check, and still once a later plan was answered', async () => {
    const plans = createPlanRegistry()
    plans.put(boxPlan, 'd1', 'card')
    expect(plans.stale('box-1')).toBe(true)
    expect(plans.get('box-1')?.stale).toBe(true)
    const tool = designToolset(hostOf([boxDesign('d1', 'Spacer')]), {}, { plans, cardSide: true }).find((t) => t.name === 'design.check')!
    const refused = await tool.run(tool.input.parse({ planId: 'box-1' }), {} as ToolContext).then(
      () => null,
      (e: Error) => e.message,
    )
    expect(refused).toContain('The person changed sizes after the plan for Spacer was approved')
    expect(refused).toContain('Make the plan again with the confirmed sizes and the same moving pieces')
    expect(refused).not.toMatch(/box-1|d1|design\.plan|printInPlace/)
    // off the card's side the tool and field names stay, for an integrator to act on
    const client = designToolset(hostOf([boxDesign('d1', 'Spacer')]), {}, { plans }).find((t) => t.name === 'design.check')!
    const told = await client.run(client.input.parse({ planId: 'box-1' }), {} as ToolContext).then(
      () => null,
      (e: Error) => e.message,
    )
    expect(told).toContain('Call design.plan again with the confirmed sizes and the same printInPlace')
    expect(plans.get('box-1')?.failedChecks).toBeUndefined()
    // a later plan answered, approved or declined: the sizes the person rejected are never checked against
    plans.supersede('box-1')
    expect(plans.get('box-1')).toMatchObject({ superseded: true })
    expect(plans.get('box-1')?.stale).toBeUndefined()
    const superseded = await tool.run(tool.input.parse({ planId: 'box-1' }), {} as ToolContext).then(
      () => null,
      (e: Error) => e.message,
    )
    expect(superseded).toContain('Nothing was checked')
    expect(superseded).toContain('a newer plan has been answered since')
    expect(superseded).not.toMatch(/box-1|d1/)
    expect(plans.get('box-1')?.failedChecks).toBeUndefined()
  })

  it('is not tied to a design while it waits, nor once superseded; a plan it does not have is not marked', () => {
    const plans = createPlanRegistry()
    plans.put(boxPlan, undefined, 'card')
    plans.stale('box-1')
    expect(plans.tie('box-1', 'd1')).toBe(false)
    expect(plans.get('box-1')?.design).toBeUndefined()
    plans.supersede('box-1')
    expect(plans.tie('box-1', 'd1')).toBe(false)
    expect(plans.get('box-1')?.design).toBeUndefined()
    expect(plans.stale('nope')).toBe(false)
    // an edit put under its planId keeps either mark
    plans.put({ ...boxPlan, overall: { x: 60, y: 20, z: 5 } }, undefined, 'card')
    expect(plans.get('box-1')?.superseded).toBe(true)
    const other = { ...boxPlan, planId: 'box-2' }
    plans.put(other, undefined, 'card')
    plans.stale('box-2')
    plans.put({ ...other, overall: { x: 60, y: 20, z: 5 } }, 'd1', 'card')
    expect(plans.get('box-2')?.stale).toBe(true)
    // a plan that was never stale is left as it is
    const fresh = { ...boxPlan, planId: 'box-3' }
    plans.put(fresh, undefined, 'card')
    plans.supersede('box-3')
    expect(plans.get('box-3')?.superseded).toBeUndefined()
    expect(plans.tie('box-3', 'd1')).toBe(true)
  })

  it('keeps the design the chat started for its part while it waits, apart from its tie, through an edit', () => {
    const plans = createPlanRegistry()
    plans.put(boxPlan, undefined, 'card')
    plans.stale('box-1')
    plans.claim('box-1', 'd2')
    expect(plans.get('box-1')).toMatchObject({ stale: true, claimed: 'd2' })
    expect(plans.get('box-1')?.design).toBeUndefined()
    plans.put({ ...boxPlan, overall: { x: 60, y: 20, z: 5 } }, undefined, 'card')
    expect(plans.get('box-1')?.claimed).toBe('d2')
    // a plan it does not have records nothing
    plans.claim('nope', 'd2')
    expect(plans.get('nope')).toBeUndefined()
  })
})

describe('a print-in-place plan', () => {
  const pip: PartPlan = { planId: 'hinge-1', part: 'Hinge', units: 'mm', features: [], printInPlace: ['Leaf', 'Pin'], assumptions: [], questions: [] }
  // a leaf and a pin, two closed boxes 0.5 mm apart, on a host whose fit check finds that gap clear of the limit
  const hinge = (): HostDesign => {
    const leaf = meshOf(boxTris([0, 0, 0], [20, 10, 5]))
    const pin = meshOf(boxTris([20.5, 0, 0], [30, 10, 5]))
    return { id: 'd1', name: 'Hinge', history: { version: 1, base: [], steps: [] }, transform: IDENTITY, parts: [{ name: 'Leaf', slot: 0, ...leaf }, { name: 'Pin', slot: 0, ...pin }], status: [], madeBy: {}, redo: [] } as unknown as HostDesign
  }
  const fitHost = (all: HostDesign[]): DesignHost => ({
    ...hostOf(all),
    call: async (op: string, req: { meshes?: unknown[] }) => {
      if (op === 'info') return { watertight: true }
      // one piece measured alone has no gap
      if (op === 'fit.check' && req.meshes?.length === 1) return { parts: [{ bounds: { min: [0, 0, 0], max: [20, 10, 5] }, item: 0 }], gaps: [], pieces: 1 }
      if (op === 'fit.check')
        return {
          parts: [
            { bounds: { min: [0, 0, 0], max: [20, 10, 5] }, item: 0 },
            { bounds: { min: [20.5, 0, 0], max: [30, 10, 5] }, item: 1 },
          ],
          gaps: [{ parts: [0, 1], gapMm: 0.5, limitMm: 0.3, kind: 'apart', from: [20, 5, 2.5], to: [20.5, 5, 2.5] }],
          pieces: 2,
        }
      throw new Error('no hole there')
    },
  })
  const tools = (d: HostDesign, plans: ReturnType<typeof createPlanRegistry>) => {
    const all = designToolset(fitHost([d]), {}, { plans, cardSide: true })
    const run = (name: string, args: Record<string, unknown>) => {
      const t = all.find((x) => x.name === name)!
      return t.run(t.input.parse(args), {} as ToolContext)
    }
    const refusal = (name: string, args: Record<string, unknown>) =>
      run(name, args).then(
        () => '',
        (e: Error) => e.message,
      )
    return { run, refusal }
  }

  it('is checked only once geom.fit_check has run on its pieces as built, and again after the part changes', async () => {
    const plans = createPlanRegistry()
    plans.put(pip, 'd1', 'card')
    const d = hinge()
    const { run, refusal } = tools(d, plans)
    const first = await refusal('design.check', { planId: 'hinge-1' })
    expect(first).toContain('Nothing was checked')
    expect(first).toContain('run the fit check on the design Hinge as it is now')
    expect(first).not.toMatch(/hinge-1|\bd1\b|geom\.fit_check|printInPlace/)
    expect(plans.get('hinge-1')?.failedChecks).toBeUndefined()
    // a fit check of one piece alone is not one of the planned pieces
    await run('geom.fit_check', { design: 'd1', part: [0] })
    expect(await refusal('design.check', { planId: 'hinge-1' })).toContain('run the fit check')
    await run('geom.fit_check', { design: 'd1' })
    const r = await run('design.check', { planId: 'hinge-1' })
    expect((r.output as { pass: boolean }).pass, r.summary).toBe(true)
    // the pin moved after the fit check: it is checked again first
    d.parts = [d.parts[0]!, { ...d.parts[1]!, positions: Array.from(d.parts[1]!.positions, (v, k) => (k % 3 === 0 ? v + 1 : v)) }]
    expect(await refusal('design.check', { planId: 'hinge-1' })).toContain('run the fit check')
    await run('geom.fit_check', { design: 'd1', part: [1, 0] })
    expect((await run('design.check', { planId: 'hinge-1' })).output).toMatchObject({ pass: true })
  })

  it('names the fit check tool and the design id to an integrator off the card side', async () => {
    const plans = createPlanRegistry()
    plans.put(pip, 'd1', 'card')
    const t = designToolset(fitHost([hinge()]), {}, { plans }).find((x) => x.name === 'design.check')!
    const told = await t.run(t.input.parse({ planId: 'hinge-1' }), {} as ToolContext).then(
      () => '',
      (e: Error) => e.message,
    )
    expect(told).toContain('run geom.fit_check on design d1 as it is now')
  })

  it('is not built again as a new design once its part passed its check, and says which design has it', async () => {
    const plans = createPlanRegistry()
    plans.put(pip, 'd1', 'card')
    const { run, refusal } = tools(hinge(), plans)
    // before its check passes a second design of that name may start (the host here starts none)
    expect(await refusal('design.new', { name: 'Hinge' })).toBe('not here')
    await run('geom.fit_check', { design: 'd1' })
    await run('design.check', { planId: 'hinge-1' })
    const again = await refusal('design.new', { name: ' hinge' })
    expect(again).toContain('Hinge is already built and passed its check against its plan, in the open design Hinge')
    expect(again).not.toMatch(/\bd1\b|hinge-1/)
    // another part starts as usual
    expect(await refusal('design.new', { name: 'Spacer' })).toBe('not here')
  })
})

describe('the tool list says when the design tools refuse', () => {
  const all = designToolset(NO_ENGINE_HOST)
  const tool = (name: string) => all.find((t) => t.name === name)!

  it('design.new, at 1.5.0, says a name whose part already passed its check is refused', () => {
    expect(tool('design.new').version).toBe('1.5.0')
    expect(tool('design.new').description).toContain('A name of an open design whose part already passed slicerx_design_check against its plan is refused')
  })

  it('design.check says a print-in-place plan waits for the fit check, and a plan changed after approval is refused', () => {
    const d = tool('design.check').description
    expect(d).toContain('is checked only after slicerx_geom_fit_check has run on the design as it is now')
    expect(d).toContain('whose sizes they changed on a sheet after approving it is refused until a new plan is answered, and still refused after that answer')
    expect(tool('geom.fit_check').description).toContain('slicerx_design_check of a plan with printInPlace waits for this check')
  })
})

// a headphone stand's plan, as the build eval's runs make it: a hook among the features and a lip in their names
const stand: PartPlan = {
  planId: 'stand-1',
  part: 'Headphone stand',
  units: 'mm',
  features: [
    { name: 'Base', kind: 'extrude', sizes: { diameter: 110, thickness: 12 } },
    { name: 'Stem', kind: 'loft', sizes: { height: 150, wall: 2.5 } },
    { name: 'Curved hook', kind: 'sweep', sizes: { reach: 60, lip_height: 15 } },
  ],
  assumptions: [],
  questions: [],
}

/** A closed round column from z0 to z1 around (cx, cy), r0 in radius at the bottom and r1 at the top, 48 sides. */
function columnTris(cx: number, cy: number, z0: number, z1: number, r0: number, r1: number): Tri[] {
  const n = 48
  const at = (k: number, z: number, r: number): number[] => [cx + r * Math.cos((2 * Math.PI * k) / n), cy + r * Math.sin((2 * Math.PI * k) / n), z]
  const tris: Tri[] = []
  for (let k = 0; k < n; k++) {
    const [b0, b1, t0, t1] = [at(k, z0, r0), at(k + 1, z0, r0), at(k, z1, r1), at(k + 1, z1, r1)]
    tris.push([b0, b1, t1], [b0, t1, t0], [[cx, cy, z0], b1, b0], [[cx, cy, z1], t0, t1])
  }
  return tris
}

/**
 * A stand of one part: a base 110 mm across, a stem tapering from 30 to 22 mm up to 162 mm, an arm out of its side
 * 10 mm below its top reaching 60 mm, and with `lip`, a lip 15 mm up at the arm's end.
 */
const standDesign = (lip: boolean): HostDesign => {
  const tris = [...columnTris(128, 128, 0, 12, 55, 55), ...columnTris(128, 128, 12, 162, 15, 11), ...boxTris([137, 122, 146], [196, 134, 158]), ...(lip ? boxTris([186, 122, 158], [196, 134, 173]) : [])]
  return { id: 'd1', name: 'Headphone stand', history: { version: 1, base: [], steps: [] }, transform: IDENTITY, parts: [{ name: 'Headphone stand', slot: 0, ...meshOf(tris) }], status: [], madeBy: {}, redo: [] } as unknown as HostDesign
}

describe('design.check holds a planned hook with a lip to a tip that rises', () => {
  const body: BodyFacts = { size: { x: 110, y: 110, z: 173 }, holes: [], features: 3, steps: ['Base', 'Stem', 'Curved hook'], tags: ['Base', 'Stem', 'Curved hook'], watertight: true, minWallMm: 2.5 }

  it('reads a hook with a lip from the names, kinds and sizes of the plan', () => {
    expect(hasHookLip(stand)).toBe(true)
    // a lip as a feature of its own, or the hook in a kind
    expect(hasHookLip({ ...stand, features: [{ name: 'Arm', kind: 'hook sweep', sizes: { reach: 60 } }, { name: 'Soft lips', sizes: { height: 15 } }] })).toBe(true)
    // a hook with no lip (a cable hook's J), or a lip with no hook (a phone stand's), is not one
    expect(hasHookLip({ ...stand, features: [{ name: 'J hook', kind: 'sweep', sizes: { radius: 20 } }] })).toBe(false)
    expect(hasHookLip({ ...stand, features: [{ name: 'Front lip', kind: 'extrude', sizes: { height: 10 } }] })).toBe(false)
  })

  it('fails a tip that does not rise, and passes one that rises 3 mm or more', () => {
    const flat = designCheck(stand, { ...body, hookTipRiseMm: 0 }, 0.4)
    expect(failed(flat)).toEqual(['hook lip'])
    expect(flat.items.at(-1)).toEqual({ name: 'hook lip', want: "the hook's tip rises at least 3 mm above the hook's lowest point toward its end", got: 'rises 0 mm', pass: false })
    expect(designCheck(stand, { ...body, hookTipRiseMm: 2.9 }, 0.4).pass).toBe(false)
    expect(designCheck(stand, { ...body, hookTipRiseMm: 15 }, 0.4).pass).toBe(true)
    // no hook out past the stem fails too
    expect(designCheck(stand, { ...body, hookTipRiseMm: null }, 0.4).items.at(-1)).toMatchObject({ got: 'no hook reaches out past the stem', pass: false })
    // a part with no upright stem to read, or a plan with no lip, has no such item
    expect(designCheck(stand, body, 0.4).items.map((i) => i.name)).not.toContain('hook lip')
    const bare = { ...stand, features: stand.features.map((f) => ({ ...f, sizes: { reach: 60 } })) }
    expect(designCheck(bare, { ...body, hookTipRiseMm: 0 }, 0.4).items.map((i) => i.name)).not.toContain('hook lip')
  })

  it("reads the hook off the built stand's stem: a tip with no lip fails, one with its lip passes", async () => {
    const check = async (lip: boolean) => (await checkOn([standDesign(lip)], (p) => p.put(stand), { planId: 'stand-1' })).out as unknown as { items: { name: string; got: string; pass: boolean }[] }
    expect((await check(false)).items.find((i) => i.name === 'hook lip')).toMatchObject({ got: 'rises 0 mm', pass: false })
    expect((await check(true)).items.find((i) => i.name === 'hook lip')).toMatchObject({ got: 'rises 15 mm', pass: true })
  })
})

describe('design.check gives a plan one fix round', () => {
  // a spacer built 5 mm tall, planned 6 mm: every check of it fails on the overall size
  const tall: PartPlan = { ...boxPlan, overall: { x: 40, y: 20, z: 6 } }
  type Out = { pass: boolean; stop?: string; repeated?: boolean; items: { name: string; pass: boolean }[] }

  /**
   * A scripted run: design.check called again and again on one host, counting the geometry work it does: engine calls
   * and reads of a design's body (closure is read from the body without the engine).
   */
  function run(designs: HostDesign[] = [boxDesign('d1', 'Spacer')]) {
    const plans = createPlanRegistry()
    let calls = 0
    const watched = designs.map((d) => {
      const parts = d.parts
      return Object.defineProperty({ ...d }, 'parts', { get: () => (calls++, parts), enumerable: true }) as HostDesign
    })
    const host = hostOf(watched)
    const counted = { ...host, call: async (op: string, req: unknown) => (calls++, host.call(op as never, req as never)) } as unknown as DesignHost
    const tool = designToolset(counted, {}, { plans }).find((t) => t.name === 'design.check')!
    const check = async (planId = 'box-1') => {
      const r = await tool.run(tool.input.parse({ planId }), {} as ToolContext)
      return { summary: r.summary, out: r.output as Out }
    }
    return { plans, check, calls: () => calls }
  }

  it('is one round, as the prompt says', () => {
    expect(FIX_ROUNDS).toBe(1)
  })

  it('two failed checks stop after the second, and a third call does no new geometry work', async () => {
    const { plans, check, calls } = run()
    plans.put(tall, 'd1', 'card')
    const first = await check()
    expect(first.out.pass).toBe(false)
    expect(first.out.stop).toBeUndefined()
    // the first miss says its fix round is open, so the reply fixes the items rather than stopping on them
    expect(first.summary).toMatch(/: 1 of \d+ checks against plan box-1 failed: overall size \(want 40 x 20 x 6 mm, got [^)]*\)\. This is not the last check: the plan has one fix round, and it is open\./)
    expect(first.summary).not.toContain('The fix round is used')
    const second = await check()
    expect(second.out.pass).toBe(false)
    expect(second.out.items.filter((i) => !i.pass).map((i) => i.name)).toEqual(['overall size'])
    expect(second.out.stop).toMatch(/^The fix round is used: stop building, and tell the person exactly what is off/)
    expect(second.summary).toContain('overall size (want 40 x 20 x 6 mm')
    expect(second.summary).toContain(second.out.stop!)
    expect(second.summary).not.toContain('This is not the last check')
    expect(plans.get('box-1')?.failedChecks).toBe(2)
    const measured = calls()
    expect(measured).toBeGreaterThan(0)
    // the third call: the same result, said to be the last one, with no geometry calls and no further count
    const third = await check()
    expect(calls()).toBe(measured)
    expect(third.out).toEqual({ ...second.out, repeated: true })
    expect(third.summary).toMatch(/^Plan box-1 has had its fix round, so the part was not checked again\. Its last check: /)
    expect(third.summary).toContain(second.summary)
    expect(plans.get('box-1')?.failedChecks).toBe(2)
  })

  it('a check that passes after one miss ends it as usual', async () => {
    const { plans, check } = run()
    plans.put(tall, 'd1')
    await check()
    plans.put(boxPlan, 'd1')
    const fixed = await check()
    expect(fixed.out.pass).toBe(true)
    expect(fixed.out.stop).toBeUndefined()
    // the same planId put again kept its one miss
    expect(plans.get('box-1')?.failedChecks).toBe(1)
  })

  it('a new plan, with a new planId, starts over', async () => {
    const { plans, check } = run()
    plans.put(tall, 'd1')
    await check()
    await check()
    plans.put({ ...tall, planId: 'box-2' }, 'd1')
    const fresh = await check('box-2')
    expect(fresh.out.stop).toBeUndefined()
    expect(fresh.out.repeated).toBeUndefined()
    expect((await check('box-2')).out.stop).toMatch(/fix round is used/)
    // the old plan still answers with its closed result
    expect((await check('box-1')).out.repeated).toBe(true)
  })
})

describe('a part that passed its check, broken by a later change', () => {
  // the spacer passes as built; a follow-up change then breaks it (here the plan is put again 1 mm taller, as a part
  // changed away from its plan would read): the check says to fix or undo that change in the same turn, and never stops
  const tall: PartPlan = { ...boxPlan, overall: { x: 40, y: 20, z: 6 } }
  type Out = { pass: boolean; stop?: string; repeated?: boolean; brokenByChange?: boolean }
  function run() {
    const plans = createPlanRegistry()
    const tool = designToolset(hostOf([boxDesign('d1', 'Spacer')]), {}, { plans }).find((t) => t.name === 'design.check')!
    const check = async () => {
      const r = await tool.run(tool.input.parse({ planId: 'box-1' }), {} as ToolContext)
      return { summary: r.summary, out: r.output as Out }
    }
    return { plans, check }
  }

  it('says to fix the change now or undo it, with no stop and no question, however often it fails', async () => {
    const { plans, check } = run()
    plans.put(boxPlan, 'd1', 'card')
    expect((await check()).out.pass).toBe(true)
    plans.put(tall, 'd1', 'card')
    const first = await check()
    expect(first.out.pass).toBe(false)
    expect(first.out.stop).toBeUndefined()
    expect(first.out.brokenByChange).toBe(true)
    expect(first.summary).toContain('The part was built to plan box-1 before this change, so the change broke it. Fix that change now, in this turn')
    expect(first.summary).toContain('Do not stop or ask the person how to go on, and make whatever else they asked for.')
    const second = await check()
    expect(second.out.stop).toBeUndefined()
    expect(second.out.repeated).toBeUndefined()
    expect(second.summary).toContain('undo the change that broke it now')
    // a third failure still measures the part and still asks for the undo, never the old closed answer
    const third = await check()
    expect(third.out.repeated).toBeUndefined()
    expect(third.summary).toContain('undo the change that broke it now')
    // undone: it passes, and a later break starts over at "fix it"
    plans.put(boxPlan, 'd1', 'card')
    expect((await check()).out.pass).toBe(true)
    plans.put(tall, 'd1', 'card')
    expect((await check()).summary).toContain('Fix that change now, in this turn')
  })

  it('treats a change the person asked for after a build that never passed the same way: fix or undo, no stop', async () => {
    const { plans, check } = run()
    plans.put(tall, 'd1', 'card')
    await check()
    // the build used its fix round and stopped
    expect((await check()).out.stop).toMatch(/fix round is used/)
    // the person then asks for a change: it reopens and is never a stop; the size failed before the change, so the
    // change is not told it broke it (check-failed-before.test.ts)
    plans.asked('box-1', 'add window slits')
    const after = await check()
    expect(after.out.stop).toBeUndefined()
    expect(after.out.brokenByChange).toBeUndefined()
    expect((after.out as { failedBefore?: string[] }).failedBefore).toEqual(['overall size'])
    expect((await check()).out.repeated).toBeUndefined()
  })

  it('checks a part changed after its build stopped on the fix round again, and never repeats the stop', async () => {
    const plans = createPlanRegistry()
    const d = boxDesign('d1', 'Spacer')
    const tool = designToolset(hostOf([d]), {}, { plans }).find((t) => t.name === 'design.check')!
    const check = async () => {
      const r = await tool.run(tool.input.parse({ planId: 'box-1' }), {} as ToolContext)
      return { summary: r.summary, out: r.output as Out }
    }
    plans.put(tall, 'd1', 'card')
    await check()
    expect((await check()).out.stop).toMatch(/fix round is used/)
    // unchanged: the closed answer again
    expect((await check()).out.repeated).toBe(true)
    // a later request adds a step to the part: the check measures again, fix or undo, no stop
    d.history = { ...d.history, steps: [...d.history.steps, { id: 'later', part: 0, params: { op: 'repair' }, transform: IDENTITY } as never] }
    const after = await check()
    expect(after.out.repeated).toBeUndefined()
    expect(after.out.stop).toBeUndefined()
    // the size failed before the step was added, so the step is not told it broke it
    expect(after.out.brokenByChange).toBeUndefined()
    expect((after.out as { failedBefore?: string[] }).failedBefore).toEqual(['overall size'])
  })

  it('leaves a part that never passed on its one fix round, as before', async () => {
    const { plans, check } = run()
    plans.put(tall, 'd1', 'card')
    expect((await check()).out.stop).toBeUndefined()
    expect((await check()).out.stop).toMatch(/fix round is used/)
  })
})

type Check = { pass: boolean; planId: string; design: string; items: { name: string; want: string; got: string; pass: boolean }[]; body: BodyFacts }

const geom = useGeomEngine('design-check-replies')
const engine = (op: string, request: unknown): Promise<unknown> => geom.engine(op, request)
const top = (z: number) => ({ origin: [0, 0, z], normal: [0, 0, 1] })

/** A 40 x 20 plate `t` mm thick with one through hole of `d` mm, planned with a 6 mm hole; each step tagged with its feature, as `tags` says. */
async function plate(t: number, d: number, plan: Partial<PartPlan> = {}, tags: [string | undefined, string | undefined] = ['plate', 'hole']) {
  const plans = createPlanRegistry()
  const h = await connect({ geomEngine: engine, plans })
  const ok = async <T,>(name: string, args: Record<string, unknown>): Promise<T> => {
    const r = await h.call(name, args)
    expect(r.isError, `${name}: ${text(r)}`).toBeFalsy()
    return data<{ output: T }>(r).output
  }
  const design = (await ok<{ design: string }>('slicerx_design_new', { name: 'Plate' })).design
  const tag = (k: 0 | 1) => (tags[k] ? { feature: tags[k] } : {})
  await ok('slicerx_geom_extrude', { design, shape: { type: 'rectangle', widthMm: 40, heightMm: 20 }, placement: { center: [20, 10] }, distance_mm: t, ...tag(0) })
  await ok('slicerx_geom_extrude', { design, shape: { type: 'circle', diameterMm: d }, frame: top(t), placement: { center: [12, 10] }, distance_mm: t, operation: 'cut', ...tag(1) })
  plans.put({ planId: 'plate-1', part: 'Plate', units: 'mm', features: [{ name: 'plate', kind: 'extrude', sizes: { width: 40, depth: 20, thickness: t } }, { name: 'hole', kind: 'cut', sizes: { diameter: 6 } }], overall: { x: 40, y: 20, z: t }, holes: [{ name: 'mount hole', diameter: 6 }], assumptions: [], questions: [], ...plan })
  return { h, ok, design, plans }
}

describe('a display plan\'s stacked parts', () => {
  /**
   * Two decks and a funnel on a hull, each extruded from the height `funnelFrom` gives the funnel, as the stage 1 ships
   * were; with `row`, the funnel is joined to the deck and is one of a row of four patterned from it with geom.array, the row its own
   * feature. With `copies` as well, the funnel is a part of its own and the row is that whole part arrayed by `copies`,
   * merged (geom.array without steps).
   */
  async function ship(funnelFrom: number, plan: Partial<PartPlan>, row?: string, copies?: Record<string, unknown>) {
    const plans = createPlanRegistry()
    const h = await connect({ geomEngine: engine, plans })
    const ok = async <T,>(name: string, args: Record<string, unknown>): Promise<T> => {
      const r = await h.call(name, args)
      expect(r.isError, `${name}: ${text(r)}`).toBeFalsy()
      return data<{ output: T }>(r).output
    }
    const design = (await ok<{ design: string }>('slicerx_design_new', { name: 'Ship' })).design
    await ok('slicerx_geom_extrude', { design, shape: { type: 'rectangle', widthMm: 100, heightMm: 20 }, placement: { center: [50, 10] }, distance_mm: 14.5, feature: 'Hull' })
    await ok('slicerx_geom_extrude', { design, shape: { type: 'rectangle', widthMm: 40, heightMm: 10 }, frame: top(14.5), placement: { center: [50, 10] }, distance_mm: 3.65, feature: 'Lower deckhouse' })
    await ok('slicerx_geom_extrude', { design, shape: { type: 'rectangle', widthMm: 30, heightMm: 8 }, frame: top(18.1), placement: { center: [50, 10] }, distance_mm: 3.05, feature: 'Upper deckhouse' })
    const funnel = await ok<{ parts: unknown[] }>('slicerx_geom_extrude', { design, shape: { type: 'circle', diameterMm: 4 }, frame: top(funnelFrom), placement: { center: [row ? 38 : 50, 10] }, distance_mm: 29.5 - funnelFrom, feature: 'Funnel 1', ...(copies ? { operation: 'new' } : row ? { operation: 'join', part: 2 } : {}) })
    if (row && copies) await ok('slicerx_geom_array', { design, part: funnel.parts.length - 1, merge: true, spec: copies, feature: row })
    else if (row) await ok('slicerx_geom_array', { design, steps: ['Funnel 1'], spec: { kind: 'linear', count: 4, step: [8, 0, 0] }, feature: row })
    plans.put({
      planId: 'ship-1', part: 'Ship', units: 'mm', detail: 'display', assumptions: [], questions: [],
      features: [
        { name: 'Hull', kind: 'extrude', sizes: { length: 100, width: 20, height: 14.5 } },
        { name: 'Lower deckhouse', kind: 'extrude', sizes: { length: 40, width: 10, height: 3.6 } },
        { name: 'Upper deckhouse', kind: 'extrude', sizes: { length: 30, width: 8, height: 3 } },
        { name: 'Funnel 1', kind: 'extrude', sizes: { diameter: 4, height: funnelFrom === 14.5 ? 15 : 8.4 }, on: 'Upper deckhouse' },
      ],
      tiers: { 'Lower deckhouse': ['Lower deckhouse', 'Upper deckhouse'] },
      ...plan,
    })
    return ok<Check>('slicerx_design_check', { planId: 'ship-1', design })
  }
  const stands = (r: Check) => r.items.find((i) => i.name === 'stands on')

  it('fails a funnel built from the hull\'s deck, 6.65 mm under the top of the deckhouse it stands on', async () => {
    const item = stands(await ship(14.5, {}))!
    expect(item.pass).toBe(false)
    expect(item.got).toBe("Funnel 1 stands on Upper deckhouse, but its base sits 6.65 mm below Upper deckhouse's top, so 8.35 mm of it shows where the plan has 15 mm. Upper deckhouse's highest point is at z 21.15 mm. With design.edit_step, set the size of the step that makes Funnel 1 to 21.65 mm along z (it grows up from its base at z 14.5), or move that step by [0, 0, 6.65] and set its size to 15 mm along z.")
  })

  it('passes a funnel built from the top of its deckhouse, and the upper deckhouse its tiers put on the lower one', async () => {
    const item = stands(await ship(21.1, {}))!
    expect(item).toEqual({ name: 'stands on', want: "each stacked part's base on its support's top, within 0.2 mm, its planned height showing above it within 1.35 times", got: '2 stacked parts on their supports', pass: true })
  })

  it('holds a row of funnels patterned from one to the deck its plan puts the row on', async () => {
    // the row is its own feature, read from its pattern step: copies standing on the deck pass, a row sunk into it fails
    const planned = (from: number) => ({
      features: [
        { name: 'Hull', kind: 'extrude', sizes: { length: 100, width: 20, height: 14.5 } },
        { name: 'Lower deckhouse', kind: 'extrude', sizes: { length: 40, width: 10, height: 3.6 } },
        { name: 'Upper deckhouse', kind: 'extrude', sizes: { length: 30, width: 8, height: 3 } },
        { name: 'Funnel 1', kind: 'extrude', sizes: { diameter: 4 } },
        { name: 'Funnels (4)', kind: 'array', sizes: { count: 4, height: from === 14.5 ? 15 : 8.4 }, on: 'Upper deckhouse' },
      ],
    })
    expect(stands(await ship(21.1, planned(21.1), 'Funnels (4)'))).toMatchObject({ got: '2 stacked parts on their supports', pass: true })
    expect(stands(await ship(14.5, planned(14.5), 'Funnels (4)'))).toMatchObject({
      got: "Funnels (4) stands on Upper deckhouse, but its base sits 6.65 mm below Upper deckhouse's top, so 8.35 mm of it shows where the plan has 15 mm. Upper deckhouse's highest point is at z 21.15 mm. With design.edit_step, set the size of the step that makes Funnels (4) to 21.65 mm along z (it grows up from its base at z 14.5), or move that step by [0, 0, 6.65] and set its size to 15 mm along z.",
      pass: false,
    })
  })

  it('holds a merged row of copies of a whole funnel part to the deck, each copy read from the funnel\'s own steps', async () => {
    const planned = (from: number) => ({
      features: [
        { name: 'Hull', kind: 'extrude', sizes: { length: 100, width: 20, height: 14.5 } },
        { name: 'Lower deckhouse', kind: 'extrude', sizes: { length: 40, width: 10, height: 3.6 } },
        { name: 'Upper deckhouse', kind: 'extrude', sizes: { length: 30, width: 8, height: 3 } },
        { name: 'Funnel 1', kind: 'extrude', sizes: { diameter: 4 } },
        { name: 'Funnels (4)', kind: 'array', sizes: { count: 4, height: from === 14.5 ? 15 : 8.4 }, on: 'Upper deckhouse' },
      ],
    })
    const row = { kind: 'linear', count: 4, step: [8, 0, 0] }
    expect(stands(await ship(21.1, planned(21.1), 'Funnels (4)', row))).toMatchObject({ got: '2 stacked parts on their supports', pass: true })
    expect(stands(await ship(14.5, planned(14.5), 'Funnels (4)', row))).toMatchObject({
      got: "Funnels (4) stands on Upper deckhouse, but its base sits 6.65 mm below Upper deckhouse's top, so 8.35 mm of it shows where the plan has 15 mm. Upper deckhouse's highest point is at z 21.15 mm. With design.edit_step, set the size of the step that makes Funnels (4) to 21.65 mm along z (it grows up from its base at z 14.5), or move that step by [0, 0, 6.65] and set its size to 15 mm along z.",
      pass: false,
    })
    // a ring about an upright axis keeps the funnel's height, so the ring stands where the funnel does
    expect(stands(await ship(21.1, planned(21.1), 'Funnels (4)', { kind: 'circular', count: 4, center: [44, 10, 0] }))).toMatchObject({ got: '2 stacked parts on their supports', pass: true })
  })

  it('checks nothing for a plan that names no support and has no tiers', async () => {
    const r = await ship(14.5, { tiers: undefined, features: [{ name: 'Hull', kind: 'extrude', sizes: { height: 14.5 } }, { name: 'Lower deckhouse', kind: 'extrude', sizes: { height: 3.6 } }, { name: 'Upper deckhouse', kind: 'extrude', sizes: { height: 3 } }, { name: 'Funnel 1', kind: 'extrude', sizes: { height: 15 } }] })
    expect(stands(r)).toBeUndefined()
  })
})

describe('a stacked part on a hull with a sheer', () => {
  // Two stage 1 ship hulls, lofted through their sections as the model built them: each deck is 16 mm amidships and
  // rises toward an end (to 19 mm at x 215, and to 17.8 mm at the bow), and the parts on it are seated on the 16 mm deck
  const across = { normal: [1, 0, 0], u: [0, 1, 0], v: [0, 0, 1] }
  const sheer = (deck: number[]) => [
    { x: 0, pts: [[-0.8, 3], [0.8, 3], [1.275, 5.175], [1.5, 10.25], [1.5, deck[0]!], [-1.5, deck[0]!], [-1.5, 10.25], [-1.275, 5.175]] },
    { x: 10, pts: [[-3, 1], [3, 1], [5.95, 3.4], [7, 9], [7, deck[1]!], [-7, deck[1]!], [-7, 9], [-5.95, 3.4]] },
    { x: 30, pts: [[-5, 0], [5, 0], [8.925, 2.475], [10.5, 8.25], [10.5, deck[2]!], [-10.5, deck[2]!], [-10.5, 8.25], [-8.925, 2.475]] },
    { x: 70, pts: [[-5.5, 0], [5.5, 0], [9.605, 2.4], [11.3, 8], [11.3, 16], [-11.3, 16], [-11.3, 8], [-9.605, 2.4]] },
    { x: 150, pts: [[-5.5, 0], [5.5, 0], [9.605, 2.4], [11.3, 8], [11.3, 16], [-11.3, 16], [-11.3, 8], [-9.605, 2.4]] },
    { x: 185, pts: [[-4, 0], [4, 0], [8.075, 2.475], [9.5, 8.25], [9.5, deck[3]!], [-9.5, deck[3]!], [-9.5, 8.25], [-8.075, 2.475]] },
    { x: 205, pts: [[-1.5, 0.5], [1.5, 0.5], [4.25, 3.05], [5, 9], [5, deck[4]!], [-5, deck[4]!], [-5, 9], [-4.25, 3.05]] },
    { x: 215, pts: [[-0.5, 3], [0.5, 3], [1.02, 5.4], [1.2, 11], [1.2, deck[5]!], [-1.2, deck[5]!], [-1.2, 11], [-1.02, 5.4]] },
  ].map((s) => ({ frame: { origin: [s.x, 0, 0], ...across }, loops: [{ points: s.pts }] }))
  // the first run's hull, its deck rising to 17.5 mm at x 0 and to 19 mm at x 215; flat, the same hull with its whole deck at 16 mm
  const RISING = [17.5, 17, 16.5, 16.5, 17.5, 19]
  const FLAT = [16, 16, 16, 16, 16, 16]
  // the second run's hull: a deck line at 16 mm from x -75 to x 45, rising to 16.5 mm at the stern and 17.8 mm at the bow
  const bow = [[-109, 3, 16.5, 1.8, 3, 2.95, 11.1], [-98, 7.5, 16.3, 4.5, 1.5, 7.3, 10.4], [-75, 10.5, 16, 6.3, 0, 10.3, 9.6], [-40, 11.5, 16, 6.9, 0, 11.3, 9.6], [0, 11.5, 16, 6.9, 0, 11.3, 9.6], [45, 11.2, 16, 6.7, 0, 11, 9.6], [80, 8.5, 16.8, 5.1, 0.5, 8.3, 10.3], [100, 4.5, 17.3, 2.7, 3, 4.4, 11.6], [109, 1.6, 17.8, 1, 8, 1.55, 13.9]].map(([x, w, top, b, lo, tw, tz]) => ({
    frame: { origin: [x!, 0, 0], ...across },
    loops: [{ start: [-w!, top!], segments: [{ type: 'line', to: [w!, top!] }, { type: 'arc', to: [b!, lo!], through: [tw!, tz!] }, { type: 'line', to: [-b!, lo!] }, { type: 'arc', to: [-w!, top!], through: [-tw!, tz!] }] }],
  }))

  type Part = { feature: string; shape: Record<string, unknown>; at: number[]; from: number; up: number; height: number }
  // the hull the engine made in the last hull(), as its loft reply gave it
  let lofted: { positions: number[]; indices: number[] } | undefined
  async function hull(name: string, profiles: unknown[], parts: Part[]) {
    const plans = createPlanRegistry()
    const geomEngine = async (op: string, request: unknown) => {
      const out = await engine(op, request)
      if (op === 'sketch.loft') lofted = (out as { mesh: { positions: number[]; indices: number[] } }).mesh
      return out
    }
    const h = await connect({ geomEngine, plans })
    const ok = async <T,>(tool: string, args: Record<string, unknown>): Promise<T> => {
      const r = await h.call(tool, args)
      expect(r.isError, `${tool}: ${text(r)}`).toBeFalsy()
      return data<{ output: T }>(r).output
    }
    const design = (await ok<{ design: string }>('slicerx_design_new', { name: 'Titanic' })).design
    await ok('slicerx_geom_loft', { design, profiles, smooth: true, operation: 'new', feature: name, name })
    for (const p of parts) await ok('slicerx_geom_extrude', { design, shape: p.shape, frame: top(p.from), placement: { center: p.at }, distance_mm: p.up, extent: 'oneSide', operation: 'join', feature: p.feature })
    plans.put({
      planId: 'titanic-1', part: 'Titanic', units: 'mm', detail: 'display', assumptions: [], questions: [],
      features: [{ name, kind: 'loft', sizes: { length: 215, sections: 8 } }, ...parts.map((p) => ({ name: p.feature, kind: 'extrude', sizes: { height: p.height }, on: name }))],
    })
    return ok<Check>('slicerx_design_check', { planId: 'titanic-1', design })
  }
  const stands = (r: Check) => r.items.find((i) => i.name === 'stands on')
  // each to its top at 20 mm, as the run built it
  const lower = (from: number, up: number) => ({ feature: 'Lower deckhouse', shape: { type: 'rectangle', widthMm: 120, heightMm: 17 }, at: [110, 0], from, up, height: 4.1 })

  it('passes a deckhouse seated on the 16 mm deck under it, though the deck rises to 19 mm at the far end', async () => {
    // the deckhouse runs from x 50 to 170, over the deck's 16 mm stretch; the 19 mm is at x 215, under none of it
    expect(stands(await hull('Hull', sheer(RISING), [lower(15.9, 4.1)]))).toMatchObject({ got: '1 stacked part on its support', pass: true })
    // the deck read from the steps (deckOf) follows the hull the engine made: its top across the beam at each x, on
    // every edge that crosses there, within 0.002 mm of it from end to end (it was 0.0008), where straight lines
    // between the sections are up to 0.16 mm off
    const top = (x: number): number => {
      const [p, t] = [lofted!.positions, lofted!.indices]
      let z = -Infinity
      for (let i = 0; i < t.length; i += 3)
        for (const [a, b] of [[t[i]!, t[i + 1]!], [t[i + 1]!, t[i + 2]!], [t[i + 2]!, t[i]!]]) {
          const [xa, xb] = [p[3 * a!]!, p[3 * b!]!]
          if ((xa - x) * (xb - x) <= 0 && xa !== xb) z = Math.max(z, p[3 * a! + 2]! + ((x - xa) / (xb - xa)) * (p[3 * b! + 2]! - p[3 * a! + 2]!))
        }
      return z
    }
    const deck = deckOf(steps(sheer(RISING), [])[0]!)!
    const along = (x: number): number => {
      const k = deck.at.findIndex((q) => q[0] >= x)
      const [a, b] = [deck.at[k - 1]!, deck.at[k]!]
      return a[1] + ((b[1] - a[1]) * (x - a[0])) / (b[0] - a[0])
    }
    const off = Array.from({ length: 429 }, (_, i) => 0.5 + i / 2).map((x) => Math.abs(along(x) - top(x)))
    expect(Math.max(...off)).toBeLessThan(0.002)
  })

  it('passes decks seated on the 16 mm midship deck line of a hull whose bow rises to 17.8 mm', async () => {
    const r = await hull('Hull (loft)', bow, [
      { feature: 'Promenade deck', shape: { type: 'rectangle', widthMm: 110, heightMm: 19, cornerRadiusMm: 2 }, at: [-5, 0], from: 15.95, up: 5.05, height: 5 },
      { feature: 'Poop deck', shape: { type: 'rectangle', widthMm: 18, heightMm: 14 }, at: [-91, 0], from: 15.95, up: 2.05, height: 2 },
    ])
    expect(stands(r)).toMatchObject({ got: '2 stacked parts on their supports', pass: true })
  })

  // The same hulls as steps, made from the same stations as the tools make them, and read as design.check reads them
  // (featureHeights, then stackItem), with no engine: the deck and the footprint are read from the steps alone.
  const steps = (profiles: unknown[], parts: Part[]): Step[] => [
    { id: 'hull', part: 0, transform: [...IDENTITY], feature: 'Hull', params: loftParams({ profiles: (profiles as { frame: { origin: Vec3; normal: Vec3; u: Vec3 }; loops: unknown[] }[]).map((p) => ({ frame: frameFor(p.frame.origin, p.frame.normal, p.frame.u), loops: p.loops })), smooth: true, operation: 'new', name: 'Hull' }) },
    ...parts.map((p, k): Step => ({ id: `part-${k}`, part: 0, transform: [...IDENTITY], feature: p.feature, params: JSON.parse(JSON.stringify({ op: 'shape.extrude', frame: frameFor([0, 0, p.from], [0, 0, 1]), shape: p.shape, placement: { center: p.at }, spec: { distanceMm: p.up, extent: 'oneSide', operation: 'join' } })) as StepParams })),
  ]
  const heights = (all: Step[]) => featureHeights({ history: { base: [], steps: all }, status: all.map(() => ({ state: 'ok' })) } as unknown as HostDesign, all)
  const plan = (parts: Part[]) => ({ detail: 'display' as const, features: [{ name: 'Hull', sizes: {} }, ...parts.map((p) => ({ name: p.feature, sizes: { height: p.height }, on: 'Hull' }))] })

  it('passes a deckhouse sunk 3 mm into the deck under it with its planned height showing', () => {
    // its top is where the plan puts it (4 mm of the planned 4.1 mm shows, within a layer), and the sunk part is hidden
    // in the deck; a deckhouse sunk and short by more than a layer still fails (plan-detail.test.ts)
    const parts = [lower(13, 7)]
    expect(stackItem(plan(parts), heights(steps(sheer(RISING), parts)))).toMatchObject({ got: '1 stacked part on its support', pass: true })
  })

  it('reads the deck between sections along the smooth loft, so a foremast seated on it passes', () => {
    // the first run's foremast, 2 mm round at x 180 from 16.2 mm: between the sections at x 150 and 185 the loft's deck
    // is 16.33 mm at x 179, where a straight line between them gives 16.41 and read it 0.21 mm sunk
    const parts = [{ feature: 'Foremast', shape: { type: 'circle', diameterMm: 2 }, at: [180, 0], from: 16.2, up: 33.8, height: 33.8 }]
    expect(stackItem(plan(parts), heights(steps(sheer(RISING), parts)))).toMatchObject({ got: '1 stacked part on its support', pass: true })
  })

  it('reads a flat deck as it always has: one top for the whole hull, and no deck or footprint in the body', () => {
    const parts = [lower(15.9, 4.1)]
    const read = heights(steps(sheer(FLAT), parts))
    expect(stackItem(plan(parts), read)).toMatchObject({ got: '1 stacked part on its support', pass: true })
    expect(read).toEqual({ hull: { lo: 0, hi: 16 }, 'lower deckhouse': { lo: 15.9, hi: 20 } })
  })
})

describe('slicerx_design_check', () => {
  it('reads the body a plate was built to and passes it against its plan', async () => {
    const { ok, design } = await plate(5, 6)
    const r = await ok<Check>('slicerx_design_check', { planId: 'plate-1' })
    expect(r.design).toBe(design)
    expect(r.body.size).toEqual({ x: 40, y: 20, z: 5 })
    expect(r.body.features).toBe(2)
    expect(r.body.watertight).toBe(true)
    expect(r.body.holes).toHaveLength(1)
    expect(Math.abs(r.body.holes[0]!.diameterMm - 6)).toBeLessThan(0.05)
    // the hole sits 10 - 3 = 7 mm from the long edges and 12 - 3 = 9 mm from the near end, so the thinnest wall is the
    // plate's 5 mm thickness
    expect(r.body.minWallMm).toBeCloseTo(5, 2)
    expect(r.items.filter((i) => !i.pass)).toEqual([])
    expect(r.pass).toBe(true)
  })

  it("answers with each shaping step's name, the plan feature it was tagged with, and no parts for one body", async () => {
    const { ok } = await plate(5, 6)
    const r = await ok<Check>('slicerx_design_check', { planId: 'plate-1' })
    expect(r.body.steps).toEqual(['Rectangle extrude 5 mm', 'Hole 6 mm'])
    expect(r.body.tags).toEqual(['plate', 'hole'])
    expect(r.body.parts).toBeUndefined()
  })

  it('a step built without its feature leaves that feature unbuilt, until design.edit_step tags it', async () => {
    const { ok, design } = await plate(5, 6, {}, [undefined, 'hole'])
    const r = await ok<Check>('slicerx_design_check', { planId: 'plate-1' })
    expect(r.body.tags).toEqual([null, 'hole'])
    expect(r.items.find((i) => i.name === 'feature count')).toMatchObject({ pass: false, got: expect.stringContaining('none tagged for plate') })
    const edited = await ok<{ steps: { feature?: string }[] }>('slicerx_design_edit_step', { design, step: 1, feature: 'plate' })
    expect(edited.steps.map((s) => s.feature)).toEqual(['plate', 'hole'])
    const again = await ok<Check>('slicerx_design_check', { planId: 'plate-1' })
    expect(again.items.find((i) => i.name === 'feature count')).toMatchObject({ pass: true })
  })

  it('names an untagged step that looks like the missing feature, and says to tag it rather than build it again', async () => {
    const { ok } = await plate(5, 6, {}, ['plate', undefined])
    const r = await ok<Check>('slicerx_design_check', { planId: 'plate-1' })
    const item = r.items.find((i) => i.name === 'feature count')!
    // the untagged step still never counts as the feature
    expect(item.pass).toBe(false)
    expect(item.got).toMatch(/step "[^"]+" \("Hole 6 mm"\) is untagged: set its feature to "hole" with slicerx_design_edit_step/)
  })

  it('names the untagged step by its id, so a suppressed step ahead of it does not shift which step gets tagged', async () => {
    const plans = createPlanRegistry()
    const h = await connect({ geomEngine: engine, plans })
    const ok = async <T,>(name: string, args: Record<string, unknown>): Promise<T> => {
      const r = await h.call(name, args)
      expect(r.isError, `${name}: ${text(r)}`).toBeFalsy()
      return data<{ output: T }>(r).output
    }
    const design = (await ok<{ design: string }>('slicerx_design_new', { name: 'Plate' })).design
    await ok('slicerx_geom_extrude', { design, shape: { type: 'rectangle', widthMm: 40, heightMm: 20 }, placement: { center: [20, 10] }, distance_mm: 5, feature: 'plate' })
    await ok('slicerx_geom_extrude', { design, shape: { type: 'circle', diameterMm: 4 }, frame: top(5), placement: { center: [30, 10] }, distance_mm: 3, operation: 'join' })
    await ok('slicerx_design_edit_step', { design, step: 2, suppressed: true })
    await ok('slicerx_geom_extrude', { design, shape: { type: 'circle', diameterMm: 6 }, frame: top(5), placement: { center: [12, 10] }, distance_mm: 5, operation: 'cut' })
    plans.put({ planId: 'plate-1', part: 'Plate', units: 'mm', features: [{ name: 'plate', kind: 'extrude', sizes: {} }, { name: 'hole', kind: 'cut', sizes: { diameter: 6 } }], assumptions: [], questions: [] })
    const r = await ok<Check>('slicerx_design_check', { planId: 'plate-1' })
    const got = r.items.find((i) => i.name === 'feature count')!.got
    const id = /step "([^"]+)" \("Hole 6 mm"\)/.exec(got)?.[1]
    const steps = await ok<{ steps: { id: string; name: string }[] }>('slicerx_design_steps', { design })
    // the hole is the third step of the history and the second shaping step: the hint names it, not the suppressed one
    expect(id).toBe(steps.steps[2]!.id)
    await ok('slicerx_design_edit_step', { design, step: id, feature: 'hole' })
    const again = await ok<Check>('slicerx_design_check', { planId: 'plate-1' })
    expect(again.items.find((i) => i.name === 'feature count')).toMatchObject({ pass: true })
    // each untagged step is hinted once
    expect(got.match(/is untagged/g)).toHaveLength(1)
  })

  it('clears a tag with an empty feature, and keeps tags through undo, redo and a replayed edit', async () => {
    const { ok, design, plans } = await plate(5, 6)
    const tags = async () => (await ok<{ steps: { feature?: string }[] }>('slicerx_design_steps', { design })).steps.map((st) => st.feature)
    // a plan gets one fix round, so each check here is of a plan of its own
    let n = 0
    const passes = async () => {
      const planId = `again-${++n}`
      plans.put({ ...plans.get('plate-1')!.plan, planId, overall: undefined })
      return (await ok<Check>('slicerx_design_check', { planId, design })).items.find((i) => i.name === 'feature count')!.pass
    }
    for (const empty of ['', '   ']) {
      await ok('slicerx_design_edit_step', { design, step: 2, feature: empty })
      expect(await tags()).toEqual(['plate', undefined])
      expect(await passes()).toBe(false)
      await ok('slicerx_design_edit_step', { design, step: 2, feature: 'hole' })
    }
    expect(await tags()).toEqual(['plate', 'hole'])
    // a thicker plate replays the hole after it, tag and all
    await ok('slicerx_design_edit_step', { design, step: 1, value: 6 })
    expect(await tags()).toEqual(['plate', 'hole'])
    expect(await passes()).toBe(true)
    // undo takes the last step (the hole) off; redo puts it back with its tag
    await ok('slicerx_design_undo', { design })
    expect(await tags()).toEqual(['plate'])
    await ok('slicerx_design_redo', { design })
    expect(await tags()).toEqual(['plate', 'hole'])
    expect(await passes()).toBe(true)
  })

  it('keeps the tags through design.save and design.open, so the reopened plate still passes its plan', async () => {
    const { ok, design } = await plate(5, 6)
    const saved = await ok<{ path: string }>('slicerx_design_save', { design })
    const opened = (await ok<{ designs: { design: string }[] }>('slicerx_design_open', { path: saved.path })).designs
    expect(opened).toHaveLength(1)
    const steps = await ok<{ steps: { feature?: string }[] }>('slicerx_design_steps', { design: opened[0]!.design })
    expect(steps.steps.map((st) => st.feature)).toEqual(['plate', 'hole'])
    const r = await ok<Check>('slicerx_design_check', { planId: 'plate-1', design: opened[0]!.design })
    expect(r.body.tags).toEqual(['plate', 'hole'])
    expect(r.items.find((i) => i.name === 'feature count')).toMatchObject({ pass: true })
  })

  it('an untagged plate falls back to step names: the default extrude name stands for no feature', async () => {
    const { ok } = await plate(5, 6, {}, [undefined, undefined])
    const r = await ok<Check>('slicerx_design_check', { planId: 'plate-1' })
    expect(r.body.tags).toEqual([null, null])
    const got = r.items.find((i) => i.name === 'feature count')!
    expect(got.pass).toBe(false)
    expect(got.got).toContain('none for plate')
  })

  // geom.build and geom.subtract name their steps "Add Solids 1" and "Subtract 1 solid", which say nothing about the
  // feature: the feature argument ties them to the plan
  it('a base plate from geom.build and a cable notch from geom.subtract pass when tagged, and fail untagged', async () => {
    const run = async (tagged: boolean) => {
      const plans = createPlanRegistry()
      const h = await connect({ geomEngine: engine, plans })
      const ok = async <T,>(name: string, args: Record<string, unknown>): Promise<T> => {
        const r = await h.call(name, args)
        expect(r.isError, `${name}: ${text(r)}`).toBeFalsy()
        return data<{ output: T }>(r).output
      }
      const design = (await ok<{ design: string }>('slicerx_design_new', { name: 'Plate' })).design
      await ok('slicerx_geom_build', { design, solids: [{ type: 'box', min: [0, 0, 0], max: [40, 20, 5] }], ...(tagged ? { feature: 'Base plate' } : {}) })
      await ok('slicerx_geom_subtract', { design, solids: [{ type: 'box', min: [15, -1, -1], max: [25, 5, 6] }], ...(tagged ? { feature: 'Cable notch' } : {}) })
      plans.put({ planId: 'notch-1', part: 'Plate', units: 'mm', features: [{ name: 'Base plate', sizes: { width: 40 } }, { name: 'Cable notch', sizes: { width: 10 } }], assumptions: [], questions: [] })
      return ok<Check>('slicerx_design_check', { planId: 'notch-1' })
    }
    const tagged = await run(true)
    expect(tagged.body.steps).toEqual(['Add Solids 1', 'Subtract 1 solid'])
    expect(tagged.body.tags).toEqual(['Base plate', 'Cable notch'])
    expect(tagged.items.find((i) => i.name === 'feature count')).toMatchObject({ pass: true })
    const untagged = await run(false)
    expect(untagged.items.find((i) => i.name === 'feature count')).toMatchObject({ pass: false })
  })

  it('every modeling tool records the feature it is given on its step', async () => {
    const plans = createPlanRegistry()
    const h = await connect({ geomEngine: engine, plans })
    const ok = async (name: string, args: Record<string, unknown>): Promise<void> => {
      const r = await h.call(name, args)
      expect(r.isError, `${name}: ${text(r)}`).toBeFalsy()
    }
    const design = data<{ output: { design: string } }>(await h.call('slicerx_design_new', { name: 'Tools' })).output.design
    // small bodies and one hollowed part: the hollow's voxel shell is the largest reply the fixture keeps
    await ok('slicerx_geom_build', { design, solids: [{ type: 'box', min: [0, 0, 0], max: [20, 10, 10] }], feature: 'Block' })
    await ok('slicerx_geom_subtract', { design, solids: [{ type: 'cylinder', origin: [5, 5, -1], axis: [0, 0, 1], diameterMm: 3, heightMm: 12 }], feature: 'Pin hole' })
    await ok('slicerx_geom_mirror', { design, plane: { axis: 'x', at: 0 }, copy: true, feature: 'Mirror half' })
    await ok('slicerx_geom_array', { design, part: 0, spec: { kind: 'linear', count: 2, step: [0, 60, 0] }, merge: false, feature: 'Copies' })
    await ok('slicerx_geom_cut', { design, plane: { axis: 'z', at: 8 }, keep: 'below', feature: 'Trim' })
    await ok('slicerx_geom_hollow', { design, part: 0, wall_mm: 2, feature: 'Shell' })
    plans.put({ planId: 'tools-1', part: 'Tools', units: 'mm', features: [{ name: 'Block', sizes: { width: 40 } }], assumptions: [], questions: [] })
    const r = data<{ output: Check }>(await h.call('slicerx_design_check', { planId: 'tools-1' })).output
    expect(r.body.steps).toEqual(['Add Solids 1', 'Hole 3 mm', 'Mirror copy', 'Array of 2, separate', 'Cut, keep below', 'Hollow, 2 mm walls'])
    expect(r.body.tags).toEqual(['Block', 'Pin hole', 'Mirror half', 'Copies', 'Trim', 'Shell'])
    const steps = data<{ output: { steps: { feature?: string }[] } }>(await h.call('slicerx_design_steps', { design })).output.steps
    expect(steps.map((s) => s.feature)).toEqual(['Block', 'Pin hole', 'Mirror half', 'Copies', 'Trim', 'Shell'])
  })

  it('offers feature on every tool that makes or changes a body, and on no read', async () => {
    const h = await connect({ geomEngine: engine })
    const tools = (await h.client.listTools()).tools
    const has = (name: string) => Object.keys((tools.find((t) => t.name === name)?.inputSchema.properties ?? {}) as Record<string, unknown>).includes('feature')
    const modeling = ['extrude', 'revolve', 'loft', 'sweep', 'push_pull', 'boolean', 'fillet', 'chamfer', 'shell', 'hole', 'cut', 'split', 'mirror', 'array', 'repair', 'hollow', 'emboss', 'build', 'subtract'].map((n) => `slicerx_geom_${n}`)
    for (const name of modeling) expect(has(name), name).toBe(true)
    for (const name of ['slicerx_geom_info', 'slicerx_geom_measure', 'slicerx_geom_faces', 'slicerx_design_check']) expect(has(name), name).toBe(false)
  })

  it('a 6 mm hole built at 5 mm fails that item only', async () => {
    const { h } = await plate(5, 5)
    const res = await h.call('slicerx_design_check', { planId: 'plate-1' })
    const r = data<{ output: Check; summary: string }>(res)
    expect(r.output.pass).toBe(false)
    expect(r.output.items.filter((i) => !i.pass).map((i) => i.name)).toEqual(['mount hole'])
    expect(r.output.items.find((i) => i.name === 'mount hole')?.got).toMatch(/^4\.9\d mm diameter$|^5 mm diameter$/)
    expect(text(res)).toContain('mount hole')
  })

  it('a 0.6 mm plate fails the wall for a 0.4 nozzle', async () => {
    const { ok } = await plate(0.6, 6)
    const r = await ok<Check>('slicerx_design_check', { planId: 'plate-1' })
    expect(r.body.minWallMm).toBeCloseTo(0.6, 2)
    expect(r.items.filter((i) => !i.pass).map((i) => i.name)).toEqual(['minimum wall'])
  })

  it('refuses a plan it does not have', async () => {
    const { h } = await plate(5, 6)
    const r = await h.call('slicerx_design_check', { planId: 'nope' })
    expect(r.isError).toBe(true)
    expect(text(r)).toContain('there is no plan nope')
  })
})

describe('design.put_plan', () => {
  const tools = (all: HostDesign[], plans = createPlanRegistry()) => {
    const set = designToolset(hostOf(all), {}, { plans })
    const run = async (name: string, args: Record<string, unknown>) => {
      const t = set.find((x) => x.name === name)!
      return t.run(t.input.parse(args), {} as ToolContext)
    }
    return { plans, run, set }
  }

  it('says plainly that the gaps were not measured, keeping the engine\'s own words out of the items', () => {
    const body: BodyFacts = { size: { x: 40, y: 20, z: 5 }, holes: [], features: 0, watertight: true, minWallMm: 2, fitWhy: 'geom.fit_check: unexpected token < in JSON at position 0' }
    const r = designCheck({ ...boxPlan, printInPlace: ['Lid', 'Tray'] }, body, 0.4)
    expect(r.items.filter((i) => i.name === 'pieces' || i.name === 'gaps').map((i) => [i.got, i.pass])).toEqual([
      ['not measured (the gap check could not run)', false],
      ['not measured (the gap check could not run)', false],
    ])
  })

  it('gives printInPlace examples beyond a two-piece box', () => {
    expect(partPlanSchema.shape.printInPlace.description).toContain('(such as Lid and Tray, Sun and Planet 1, or Segment 1 to Segment 8)')
  })

  it('asks MCP clients for the moving pieces in printInPlace, as the tab asks mimir', () => {
    const put = designToolset(hostOf([]), {}, {}).find((t) => t.name === 'design.put_plan')!
    expect(put.description).toContain('when pieces of the part print assembled and move (hinges, chains, gears, jointed, articulated or flexi segments), those pieces by name in printInPlace')
  })

  it('keeps a plan design.check then checks the built part against, tied to its design', async () => {
    // two designs open, neither named as the part: the tie picks the right one
    const { plans, run } = tools([boxDesign('d1', 'Other'), boxDesign('d2', 'Clip')])
    const kept = await run('design.put_plan', { plan: boxPlan, design: 'd1' })
    expect(kept.output).toEqual({ planId: 'box-1', part: 'Spacer', design: 'd1', features: 0, holes: 0, underFloors: [] })
    expect(kept.summary).toContain('Kept plan box-1 for Spacer (0 features, 40 x 20 x 5 mm overall), tied to Other (d1)')
    expect(plans.get('box-1')).toEqual({ plan: boxPlan, origin: 'client', design: 'd1' })
    const r = await run('design.check', { planId: 'box-1' })
    expect(r.output).toMatchObject({ design: 'd1', chosen: 'tied to the plan', pass: true })
    // the same planId again replaces it, untied
    await run('design.put_plan', { plan: { ...boxPlan, overall: { x: 50, y: 20, z: 5 } } })
    expect(plans.get('box-1')?.plan.overall?.x).toBe(50)
    expect(plans.get('box-1')?.design).toBeUndefined()
  })

  it('counts a row of several holes as that many holes', async () => {
    const { run } = tools([boxDesign('d1', 'Spacer')])
    const kept = await run('design.put_plan', { plan: { ...boxPlan, holes: [{ name: 'corner holes', diameter: 3.4, count: 4 }, { name: 'center', diameter: 8 }] } })
    expect(kept.output).toMatchObject({ holes: 5 })
    expect(kept.summary).toContain('(0 features, 5 holes, 40 x 20 x 5 mm overall)')
  })

  it('refuses a plan off the schema or tied to a design that is not open, and keeps nothing', async () => {
    const { plans, run, set } = tools([boxDesign('d1', 'Spacer')])
    const input = set.find((t) => t.name === 'design.put_plan')!.input
    expect(input.safeParse({ plan: { ...boxPlan, overall: { x: 0, y: 20, z: 5 } } }).success).toBe(false)
    expect(input.safeParse({ plan: { ...boxPlan, units: 'cm' } }).success).toBe(false)
    await expect(run('design.put_plan', { plan: boxPlan, design: 'nope' })).rejects.toThrow(/no design nope/)
    expect(plans.get('box-1')).toBeUndefined()
  })

  it("refuses a card plan's planId, leaves every card plan in place after many client plans, and says it only adds the client's own", async () => {
    const { plans, run, set } = tools([boxDesign('d1', 'Spacer')])
    expect(set.find((t) => t.name === 'design.put_plan')!.description).toContain('only adds plans you make here')
    for (let k = 0; k < 5; k++) plans.put({ ...boxPlan, planId: `card-${k}` }, undefined, 'card')
    await expect(run('design.put_plan', { plan: { ...boxPlan, planId: 'card-0', part: 'Hijack' } })).rejects.toThrow(/plan the person made/)
    expect(plans.get('card-0')).toEqual({ plan: { ...boxPlan, planId: 'card-0' }, origin: 'card' })
    for (let k = 0; k < 60; k++) await run('design.put_plan', { plan: { ...boxPlan, planId: `client-${k}` } })
    for (let k = 0; k < 5; k++) expect(plans.get(`card-${k}`)?.origin).toBe('card')
    expect(plans.get('client-59')?.origin).toBe('client')
  })

  it('is 1.5.0, keeps the kinds of each size, drops an empty kinds map, and refuses kinds that name no size', async () => {
    const { plans, run, set } = tools([boxDesign('d1', 'Spacer')])
    expect(set.find((t) => t.name === 'design.put_plan')!.version).toBe('1.12.0')
    const features = [{ name: 'Wheel', sizes: { spokes: 5, rake: 12 }, kinds: { spokes: 'count', rake: 'angle' } }, { name: 'Rim', sizes: { width: 8 }, kinds: {} }]
    await run('design.put_plan', { plan: { ...boxPlan, planId: 'kinds-1', features } })
    expect(plans.get('kinds-1')!.plan.features).toEqual([features[0], { name: 'Rim', sizes: { width: 8 } }])
    // a kind for a size the feature does not have is refused, naming the feature and its sizes
    const input = set.find((t) => t.name === 'design.put_plan')!.input
    const bad = input.safeParse({ plan: { ...boxPlan, features: [{ name: 'Wheel', sizes: { spokes: 5 }, kinds: { spoke: 'count' } }] } })
    expect(bad.success).toBe(false)
    expect(bad.error!.issues.map((i) => i.message)).toEqual(['kinds names spoke, which is not a size of Wheel; its sizes are spokes'])
    const h = await connect({ geomEngine: engine })
    const r = await h.call('slicerx_design_put_plan', { plan: { ...boxPlan, planId: 'mcp-2', features: [{ name: 'Wheel', sizes: { spokes: 5 }, kinds: { spoke: 'count' } }] } })
    expect(r.isError).toBe(true)
    expect(text(r)).toContain('kinds names spoke, which is not a size of Wheel; its sizes are spokes')
  })

  it('is read class, and is on the MCP server as slicerx_design_put_plan', async () => {
    const { set } = tools([])
    expect(set.find((t) => t.name === 'design.put_plan')?.permission).toBe('read')
    const h = await connect({ geomEngine: engine })
    const r = await h.call('slicerx_design_put_plan', { plan: { ...boxPlan, planId: 'mcp-1' } })
    expect(r.isError, text(r)).toBeFalsy()
    expect(data<{ output: { planId: string } }>(r).output.planId).toBe('mcp-1')
  })
})
