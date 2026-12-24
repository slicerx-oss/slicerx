// @vitest-environment node
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A history step open for editing or looked at rolls its object back on the shown plate. When the object leaves that
// plate (another plate shown, the plate copied or removed, the object moved, cut, deleted, merged or split) the step
// closes first: the object stays whole on its own plate, a deleted one stays gone, and undo brings back the whole one.
import type { MeshHandle, MeshPart } from '@slicerx/contracts'
import { clearReplayCache, IDENTITY, type History } from '@slicerx/cad-history'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { beginEdit, cancelEdit, viewStep } from '../src/cad/history/ops'
import { setGeomProvider } from '../src/geom/client'
import { cutSelection } from '../src/plate/clipboard'
import { mergeSelected, splitSelectedToObjects } from '../src/plate/edit'
import { createHistory } from '../src/plate/history'
import { boxMesh } from '../src/plate/mesh-ops'
import { moveObjectsToPlate } from '../src/plate/move-to-plate'
import { addPlate, allPlates, duplicatePlate, removePlate, switchPlate } from '../src/plate/plates'
import { removeSelected } from '../src/state/actions'
import { appStore, get, set, type PlateEntry } from '../src/state/store'

const handle = (id: string): MeshHandle => ({ id, hash: id, name: id, triangles: 12, bboxMm: [1, 1, 1], openEdges: 0, parts: [] })
const host = { loadParts: async (name: string, _parts: MeshPart[]) => handle(name) }
const step = (id: string) => ({ id, part: 0, transform: [...IDENTITY], params: { op: 'repair' as const } })
const bodyStep = { id: 'n1', part: 0, transform: [...IDENTITY], params: { op: 'shape.extrude' as const, shape: { type: 'circle' as const, diameterMm: 5 }, spec: { distanceMm: 5 } } }
const entry = (id: string, history?: History): PlateEntry => ({ id, name: id, handle: handle(id), parts: [boxMesh(20, 20, 20)], colors: ['#bd93f9'], transform: [...IDENTITY], ...(history ? { history } : {}) })
const a = entry('a', { version: 1, base: [boxMesh(10, 10, 10)], steps: [step('s1'), step('s2')] })
const made = entry('a', { version: 1, base: [], steps: [bodyStep, step('s2')] })
const b = entry('b')

/** The objects of each plate, the shown one's too. */
const plates = () => Object.fromEntries(allPlates(get()).map((p) => [p.id, p.objects]))
const start = (first: PlateEntry) =>
  set({ plate: [first], plates: [{ id: 'p1', name: 'Plate 1', objects: [], settings: {} }, { id: 'p2', name: 'Plate 2', objects: [b], settings: {} }], activePlate: 'p1', selection: 'a', selectedIds: ['a'], historyEdit: null, objectTool: null })

beforeEach(() => {
  clearReplayCache()
  setGeomProvider({ call: async <T>(_op: string, req: unknown) => ({ mesh: (req as { mesh?: unknown }).mesh ?? boxMesh(5, 5, 5) }) as T })
})
afterEach(() => {
  setGeomProvider(null)
  set({ plate: [], plates: [{ id: 'plate-1', name: 'Plate 1', objects: [], settings: {} }], activePlate: 'plate-1', selection: null, selectedIds: [], historyEdit: null, objectTool: null })
})

describe('an earlier step looked at', () => {
  beforeEach(async () => {
    start(a)
    await viewStep(host, 'a', 0)
    expect(get().plate[0]!.parts).not.toBe(a.parts)
  })

  it('ends when another plate is shown, the object whole on its own plate', () => {
    switchPlate('p2')
    expect(plates()).toEqual({ p1: [a], p2: [b] })
    cancelEdit()
    expect(plates()).toEqual({ p1: [a], p2: [b] })
  })

  it('leaves a deleted object deleted, and undo brings it back whole', () => {
    const undo = createHistory(appStore)
    try {
      removeSelected()
      cancelEdit()
      expect(plates()).toEqual({ p1: [], p2: [b] })
      undo.undo()
      expect(plates()).toEqual({ p1: [a], p2: [b] })
    } finally {
      undo.dispose()
    }
  })

  it('leaves a cut object off the plate', () => {
    expect(cutSelection()).toBe(1)
    cancelEdit()
    expect(plates()).toEqual({ p1: [], p2: [b] })
  })

  it('moves the whole object to another plate', () => {
    expect(moveObjectsToPlate('p2', ['a'])).toBe(1)
    cancelEdit()
    expect(plates()['p1']).toEqual([])
    expect(plates()['p2']!.map((e) => e.id)).toEqual(['b', 'a'])
    expect(plates()['p2']![1]!.parts).toBe(a.parts)
  })

  it('goes with its plate', () => {
    expect(removePlate('p1')).toBe(true)
    cancelEdit()
    expect(plates()).toEqual({ p2: [b] })
  })

  it('copies the plate with the whole object', () => {
    const copy = duplicatePlate('p1')!
    expect(plates()['p1']).toEqual([a])
    expect(plates()[copy]!.map((e) => e.parts)).toEqual([a.parts])
  })

  it('merges the whole object, and both stay merged', async () => {
    set((s) => ({ plate: [...s.plate, entry('c')], selectedIds: ['a', 'c'] }))
    expect(await mergeSelected(host)).toBe(true)
    cancelEdit()
    expect(plates()['p1']!.map((e) => e.id)).toEqual(['a'])
    expect(plates()['p1']![0]!.parts).toHaveLength(2)
  })

  it('splits the whole object, and it does not come back beside its pieces', async () => {
    const two = { ...a, parts: [boxMesh(20, 20, 20), boxMesh(5, 5, 5)] }
    cancelEdit()
    start(two)
    await viewStep(host, 'a', 0)
    expect(await splitSelectedToObjects(host)).toBe(2)
    cancelEdit()
    expect(plates()['p1']!.map((e) => e.name)).toEqual(['a 1', 'a 2'])
  })

  const edits: [string, () => void][] = [
    ['a new plate', () => void addPlate()],
    ['a copy of the plate', () => void duplicatePlate('p1')],
    ['a change to another object', () => set((s) => ({ plate: [...s.plate, entry('c')] }))],
  ]
  for (const [name, edit] of edits)
    it(`comes back whole when ${name} is undone`, () => {
      const undo = createHistory(appStore)
      try {
        edit()
        undo.undo()
        expect(plates()).toEqual({ p1: [a], p2: [b] })
        expect(get().historyEdit).toBeNull()
      } finally {
        undo.dispose()
      }
    })
})

it('a body hidden while its first step is edited stays on its plate when another is shown', async () => {
  start(made)
  await beginEdit(host, 'a', 0)
  expect(get()).toMatchObject({ plate: [], objectTool: 'shape' })
  switchPlate('p2')
  expect(get().objectTool).toBeNull()
  cancelEdit()
  expect(plates()).toEqual({ p1: [made], p2: [b] })
})

it('a step that is still replaying when another plate is shown does not open there', async () => {
  start(a)
  const opening = viewStep(host, 'a', 0)
  switchPlate('p2')
  await opening
  expect(get().historyEdit).toBeNull()
  expect(plates()).toEqual({ p1: [a], p2: [b] })
})
