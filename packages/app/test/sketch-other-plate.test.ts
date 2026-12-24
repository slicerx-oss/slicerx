// @vitest-environment node
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A finished sketch changed while a body made from it stands on another plate: the body is rebuilt there as it would be
// on the shown plate, in one undo step, and what is projected from it follows.
import type { MeshHandle, MeshPart } from '@slicerx/contracts'
import { clearReplayCache, type ProjectSource, type SketchLoop } from '@slicerx/cad-history'
import { afterEach, beforeEach, expect, it } from 'vitest'
import { applyExtrude, BED_FRAME } from '../src/cad/cad-ops'
import { finishSketch, sketchById, updateSketch } from '../src/cad/sketches'
import { setGeomProvider } from '../src/geom/client'
import { createHistory } from '../src/plate/history'
import { boxMesh } from '../src/plate/mesh-ops'
import { switchPlate } from '../src/plate/plates'
import { startTimeline } from '../src/plate/timeline'
import { appStore, get, set, type PlateEntry } from '../src/state/store'

const handle = (id: string): MeshHandle => ({ id, hash: id, name: id, triangles: 12, bboxMm: [1, 1, 1], openEdges: 0, parts: [] })
const loader = { loadParts: async (name: string, _parts: MeshPart[]) => handle(name) }
const circle = (d: number): SketchLoop => ({ type: 'circle', center: [100, 100], diameterMm: d })
const width = (m: { positions: ArrayLike<number> }) => {
  const xs = Array.from(m.positions).filter((_, i) => i % 3 === 0)
  return Math.max(...xs) - Math.min(...xs)
}
/** An extrude of a circle is a box as wide as the circle, and a body projects as a circle as wide as it is. */
const engine = {
  async call<T>(op: string, request: unknown): Promise<T> {
    const r = request as { shape: { loops: { diameterMm: number }[] }; parts: { mesh: { positions: number[] } }[] }
    if (op === 'sketch.project') return { loops: [circle(width(r.parts[0]!.mesh))] } as T
    if (op !== 'shape.extrude') throw new Error(`${op} is not in this engine`)
    const box = boxMesh(r.shape.loops[0]!.diameterMm, 10, 5)
    return { mesh: { positions: Array.from(box.positions), indices: Array.from(box.indices) }, report: { touches: true } } as T
  },
}
const onPlate = (id: string): PlateEntry[] => (id === get().activePlate ? get().plate : get().plates.find((p) => p.id === id)!.objects)

let stop: () => void = () => undefined
beforeEach(() => {
  clearReplayCache()
  setGeomProvider(engine)
  set({ plate: [], plates: [{ id: 'p1', name: 'Plate 1', objects: [], settings: {} }, { id: 'p2', name: 'Plate 2', objects: [], settings: {} }], activePlate: 'p1', selection: null, selectedIds: [], historyEdit: null, timeline: { bodies: [], items: [], marker: 0 }, rollback: null })
  stop = startTimeline()
})
afterEach(() => {
  stop()
  setGeomProvider(null)
  set({ plate: [], plates: [{ id: 'plate-1', name: 'Plate 1', objects: [], settings: {} }], activePlate: 'plate-1', timeline: { bodies: [], items: [], marker: 0 } })
})

/** A body on plate 2 made from a 10 mm circle, with plate 1 shown. */
async function bodyOnPlate2() {
  const k = finishSketch({ loops: [circle(10)] })
  await applyExtrude(loader, { frame: BED_FRAME, shape: { type: 'sketch', loops: [circle(10)] }, placement: {}, spec: { distanceMm: 5, operation: 'new' }, name: 'Peg' }, { sketch: k.id })
  const body = get().plate[0]!
  set((s) => ({ plate: [], plates: s.plates.map((p) => (p.id === 'p2' ? { ...p, objects: [body] } : p)) }))
  return { k, body }
}

it('rebuilds the body on its own plate, as one undo step', async () => {
  const { k, body } = await bodyOnPlate2()
  const undo = createHistory(appStore)
  try {
    expect(await updateSketch(loader, k.id, { loops: [circle(20)] })).toEqual({ replayed: 1 })
    expect(get().plate).toEqual([])
    const now = onPlate('p2')[0]!
    expect(width(now.parts[0]!)).toBeCloseTo(20)
    expect(now.history!.steps[0]!.params).toMatchObject({ shape: { loops: [circle(20)] } })
    switchPlate('p2')
    expect(sketchById(get().timeline, k.id)!.loops).toEqual([circle(20)])
    undo.undo()
    expect(onPlate('p2')[0]!.parts).toBe(body.parts)
    expect(sketchById(get().timeline, k.id)!.loops).toEqual([circle(10)])
  } finally {
    undo.dispose()
  }
})

it('finds what is projected from the body again', async () => {
  const { k, body } = await bodyOnPlate2()
  const source: ProjectSource = { kind: 'silhouette', body: body.id }
  const on = finishSketch({ loops: [{ ...circle(10), projected: 'p1' }], projections: [{ id: 'p1', source, mode: 'real' }], nextProjection: 1 })
  await updateSketch(loader, k.id, { loops: [circle(20)] })
  const after = sketchById(get().timeline, on.id)!
  expect(after.projections![0]).not.toHaveProperty('lost')
  expect((after.loops[0] as { diameterMm: number }).diameterMm).toBeCloseTo(20)
})
