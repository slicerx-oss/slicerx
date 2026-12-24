// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// An object's colors are per part (colors[i] is part i's), so split and merge carry each part's own color. So do its
// filament choices, settings, paint and volumes.
import { beforeEach, describe, expect, it } from 'vitest'
import type { MeshHandle, MeshPart } from '@slicerx/contracts'
import { effectiveSlot } from '../src/filament/slots'
import { mergeSelected, splitSelectedToObjects, splitSelectedToParts } from '../src/plate/edit'
import { bake, boxMesh } from '../src/plate/mesh-ops'
import { objectOverrides, partOverridesOf } from '../src/plate/object-settings'
import { bounds, compose } from '../src/plate/transform'
import { requestVolumes } from '../src/plate/volumes'
import { get, set, type PlateEntry } from '../src/state/store'

const handle = (id: string): MeshHandle => ({ id, hash: id, name: id, triangles: 12, bboxMm: [20, 20, 20], openEdges: 0, parts: [] })
const loader = { loadParts: async (name: string) => handle(name) }
const at = (x: number) => compose({ position: [x, 0, 0], rotation: [0, 0, 0], scale: [1, 1, 1] })

/** One part made of two boxes that do not touch, so it splits in two. */
function twoBoxes(name: string, slot: number): MeshPart {
  const a = bake(boxMesh(10, 10, 10), at(0))
  const b = bake(boxMesh(10, 10, 10), at(40))
  const n = a.positions.length / 3
  return { name, slot, positions: Float32Array.from([...a.positions, ...b.positions]), indices: Uint32Array.from([...a.indices, ...[...b.indices].map((i) => i + n)]) }
}

const box = (name: string, slot: number, x = 0): MeshPart => ({ ...bake(boxMesh(10, 10, 10), at(x)), name, slot })
const entry = (id: string, parts: MeshPart[], colors: string[], x = 100): PlateEntry => ({ id, name: id, handle: handle(id), parts, colors, transform: compose({ position: [x, 100, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }) })

beforeEach(() => set({ plate: [], plates: [{ id: 'p1', name: 'Plate 1', objects: [], settings: { sequence: 'by-layer' } }], activePlate: 'p1', selection: null, selectedIds: [], objectSettings: {}, toast: null }))

describe('per-part colors', () => {
  // Part 0 prints in slot 2 and part 1 in slot 1: indexing the colors by slot would swap them.
  const RED = '#aa0000'
  const GREEN = '#00bb00'

  it('stay with their pieces when a part splits into parts', async () => {
    set({ plate: [entry('a', [twoBoxes('body', 2), box('cap', 1, 80)], [RED, GREEN])], selection: 'a', selectedIds: ['a'] })
    expect(await splitSelectedToParts(loader)).toBe(3)
    const o = get().plate[0]!
    expect(o.parts.map((p) => p.slot)).toEqual([2, 2, 1])
    expect(o.colors).toEqual([RED, RED, GREEN])
  })

  it('stay with their pieces when an object splits into objects', async () => {
    set({ plate: [entry('a', [twoBoxes('body', 2), box('cap', 1, 80)], [RED, GREEN])], selection: 'a', selectedIds: ['a'] })
    expect(await splitSelectedToObjects(loader)).toBe(3)
    expect(get().plate.map((o) => [o.parts[0]!.slot, o.colors[0]])).toEqual([[2, RED], [2, RED], [1, GREEN]])
  })

  it('stay with their parts when objects merge', async () => {
    const one = entry('one', [box('a', 1), box('c', 3, 20)], ['#111111', '#333333'], 60)
    const two = entry('two', [box('b', 2)], ['#222222'], 160)
    set({ plate: [one, two], selection: 'one', selectedIds: ['one', 'two'] })
    expect(await mergeSelected(loader)).toBe(true)
    const merged = get().plate[0]!
    expect(merged.parts.map((p) => p.slot)).toEqual([1, 3, 2])
    expect(merged.colors).toEqual(['#111111', '#333333', '#222222'])
  })

  it('give no part a color from another slot after a merge', async () => {
    set({ plate: [entry('one', [box('a', 2)], [RED], 60), entry('two', [box('b', 1)], [GREEN], 160)], selection: 'one', selectedIds: ['one', 'two'] })
    await mergeSelected(loader)
    expect(get().plate[0]!.colors).toEqual([RED, GREEN])
  })
})

const slots = (e: PlateEntry) => e.parts.map((p) => effectiveSlot(e, p))
const negative = (id: string, x: number) => ({ id, name: 'Negative volume 1', role: 'negative' as const, handle: handle(id), part: boxMesh(4, 4, 4), local: at(x) })
/** The middle of a volume on the bed, along X. */
const middle = (e: PlateEntry, i: number) => {
  const b = bounds([e.volumes![i]!.part], requestVolumes(e)[i]!.transform!)!
  return (b.min[0] + b.max[0]) / 2
}

describe('what an object keeps through a split', () => {
  // Triangle 14 is the second box's third one.
  const src = (): PlateEntry => ({
    ...entry('a', [box('cap', 1, 80), twoBoxes('body', 1)], ['#111111', '#222222']),
    slotOverrides: { body: 3 },
    partSettings: { body: { wall_loops: 5 } },
    paint: { 0: { seam: { 1: '4' } }, 1: { color: { 14: '8' }, support: { 0: '4', 13: '8' } } },
    volumes: [negative('v', 40)],
  })

  it('into parts: filament, settings and paint stay on their pieces', async () => {
    set({ plate: [src()], selection: 'a', selectedIds: ['a'] })
    expect(await splitSelectedToParts(loader)).toBe(3)
    const o = get().plate[0]!
    expect(o.parts.map((p) => p.name)).toEqual(['cap', 'body 1', 'body 2'])
    expect(slots(o)).toEqual([1, 3, 3])
    expect(o.partSettings).toEqual({ 'body 1': { wall_loops: 5 }, 'body 2': { wall_loops: 5 } })
    expect(o.paint).toEqual({ 0: { seam: { 1: '4' } }, 1: { support: { 0: '4' } }, 2: { color: { 2: '8' }, support: { 1: '8' } } })
    expect(middle(o, 0)).toBeCloseTo(140)
  })

  it('into objects: filament, settings, paint and volumes go with their pieces', async () => {
    set({ plate: [src()], selection: 'a', selectedIds: ['a'], objectSettings: { a: { layer_height: 0.12 } } })
    expect(await splitSelectedToObjects(loader)).toBe(3)
    const s = get()
    expect(s.plate.map(slots)).toEqual([[1], [3], [3]])
    expect(s.plate.map((e) => e.partSettings)).toEqual([undefined, { 'body 1': { wall_loops: 5 } }, { 'body 2': { wall_loops: 5 } }])
    expect(s.plate.map((e) => objectOverrides(s, e))).toEqual([{ layer_height: 0.12 }, { layer_height: 0.12 }, { layer_height: 0.12 }])
    expect(s.plate.map((e) => e.paint)).toEqual([{ 0: { seam: { 1: '4' } } }, { 0: { support: { 0: '4' } } }, { 0: { color: { 2: '8' }, support: { 1: '8' } } }])
    // the volume sits in the second box and stays there
    expect(s.plate.map((e) => e.volumes?.length ?? 0)).toEqual([0, 0, 1])
    expect(middle(s.plate[2]!, 0)).toBeCloseTo(140)
  })

  it('a copy split into parts keeps what it shared with its source, and the source\'s other copies keep theirs', async () => {
    const { partSettings: _own, ...copy } = src()
    set({ plate: [src(), { ...copy, id: 'b', instanceOf: 'a' }, { ...copy, id: 'c', instanceOf: 'a' }], selection: 'b', selectedIds: ['b'], objectSettings: { a: { layer_height: 0.12 } } })
    await splitSelectedToParts(loader)
    const b = get().plate[1]!
    expect(objectOverrides(get(), b)).toEqual({ layer_height: 0.12 })
    expect(partOverridesOf(get().plate, b)).toEqual({ 'body 1': { wall_loops: 5 }, 'body 2': { wall_loops: 5 } })
    set({ selection: 'a', selectedIds: ['a'] })
    await splitSelectedToParts(loader)
    expect(partOverridesOf(get().plate, get().plate[0]!)).toMatchObject({ 'body 1': { wall_loops: 5 }, 'body 2': { wall_loops: 5 } })
    expect(partOverridesOf(get().plate, get().plate[2]!)['body']).toEqual({ wall_loops: 5 })
  })
})

describe('what every object keeps through a merge', () => {
  it('filament, settings, paint and volumes, where they were on the bed', async () => {
    const one: PlateEntry = { ...entry('one', [box('a', 1)], ['#111111'], 60), paint: { 0: { color: { 2: '4' } } } }
    const two: PlateEntry = { ...entry('two', [box('b', 1)], ['#222222'], 160), slotOverrides: { b: 2 }, partSettings: { b: { top_shell_layers: 7 } }, paint: { 0: { color: { 5: '8' } } }, volumes: [negative('v', 3)] }
    set({ plate: [one, two], selection: 'one', selectedIds: ['one', 'two'], objectSettings: { one: { layer_height: 0.2, enable_support: true }, two: { layer_height: 0.12, enable_support: true, wall_loops: 6 } } })
    expect(await mergeSelected(loader)).toBe(true)
    const o = get().plate[0]!
    expect(slots(o)).toEqual([1, 2])
    // what the second object set for itself holds for its part; what both set alike and the layer height stay the object's
    expect(o.partSettings).toEqual({ b: { wall_loops: 6, top_shell_layers: 7 } })
    expect(objectOverrides(get(), o)).toEqual({ layer_height: 0.2, enable_support: true })
    expect(o.paint).toEqual({ 0: { color: { 2: '4' } }, 1: { color: { 5: '8' } } })
    expect(o.volumes).toHaveLength(1)
    expect(middle(o, 0)).toBeCloseTo(163)
  })

  it('parts of one name with different filaments each keep their own', async () => {
    const one: PlateEntry = { ...entry('one', [box('body', 1)], ['#111111'], 60), slotOverrides: { body: 3 } }
    set({ plate: [one, entry('two', [box('body', 1)], ['#222222'], 160), entry('three', [box('body', 2)], ['#333333'], 200)], selection: 'one', selectedIds: ['one', 'two', 'three'] })
    await mergeSelected(loader)
    expect(slots(get().plate[0]!)).toEqual([3, 1, 2])
  })

  it('a copy merged first keeps the settings it shared with its source', async () => {
    const a: PlateEntry = { ...entry('a', [box('body', 1)], ['#111111'], 60), partSettings: { body: { wall_loops: 5 } } }
    set({ plate: [a, { ...entry('b', a.parts, a.colors, 100), instanceOf: 'a' }, entry('c', [box('cap', 1)], ['#222222'], 160)], selection: 'b', selectedIds: ['b', 'c'], objectSettings: { a: { layer_height: 0.12 } } })
    await mergeSelected(loader)
    const merged = get().plate[1]!
    expect(objectOverrides(get(), merged)).toEqual({ layer_height: 0.12 })
    expect(merged.partSettings).toEqual({ body: { wall_loops: 5 } })
  })
})
