// @vitest-environment node
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The fillet and chamfer tool (docs/cad-fillet.md): edge picks as a set, the op landing as a history
// step that replays, an edge on a pulled face following the pull when it changes, and sketch corners
// reopening in sketch mode. Against the geometry engine (live wasm when built, recorded replies otherwise).
import type { MeshHandle, MeshPart } from '@slicerx/contracts'
import { beforeEach, describe, expect, it } from 'vitest'
import { applyPush, pickPushFace } from '../src/cad/push'
import { addEdge, applyEdges, edgeDistance, edgeParams, fitsOf, pathLines, sameEdge, setLimit, withFits } from '../src/cad/edges'
import { edgePreview, filletSketch, pickEdge, type EdgePick, type EdgeRef } from '../src/cad/edge-api'
import { clearReplayCache, followsOf, HISTORY_VERSION, stepName, type History } from '@slicerx/cad-history'
import { applyHistory, runReplay, setParams } from '../src/cad/history/ops'
import { fromLoops, rectangle, straightCorners, toLoops, type Entity } from '../src/cad/sketch-model'
import { toGeom } from '../src/geom/client'
import { boxMesh } from '../src/plate/mesh-ops'
import { compose } from '../src/plate/transform'
import { get, set } from '../src/state/store'
import { useGeomEngine } from './geom-engine'

type V3 = [number, number, number]

useGeomEngine('cad-fillet-replies')

const handle = (id: string): MeshHandle => ({ id, hash: id, name: id, triangles: 12, bboxMm: [1, 1, 1], openEdges: 0, parts: [] })
const host = { loadParts: async (name: string, _parts: MeshPart[]) => handle(name) }
const T = compose({ position: [100, 100, 0], rotation: [0, 0, 0], scale: [1, 1, 1] })
const entry = () => get().plate.find((p) => p.id === 'a')!
const topZ = (m: Pick<MeshPart, 'positions'>) => Math.max(...Array.from(m.positions).filter((_, i) => i % 3 === 2))

beforeEach(() => {
  clearReplayCache()
  set({ plate: [{ id: 'a', name: 'Block', handle: handle('a'), parts: [boxMesh(30, 20, 10)], colors: ['#bd93f9'], transform: T }], selection: 'a', selectedIds: ['a'], historyEdit: null })
})

describe('edge picks', () => {
  const e1 = { a: [0, 0, 0] as [number, number, number], b: [10, 0, 0] as [number, number, number], face: [0, 0, 1] as [number, number, number] }
  const e2 = { a: [10, 0, 0] as [number, number, number], b: [10, 5, 0] as [number, number, number], face: [0, 0, 1] as [number, number, number] }
  it('keeps a set: a click replaces, Shift adds, Shift on a picked edge takes it off', () => {
    expect(addEdge([e1], e2, false)).toEqual([e2])
    expect(addEdge([e1], e2, true)).toEqual([e1, e2])
    expect(addEdge([e1, e2], { ...e1, a: e1.b, b: e1.a }, true)).toEqual([e2])
    expect(sameEdge(e1, { ...e1, a: e1.b, b: e1.a })).toBe(true)
    expect(edgeDistance([5, 3, 0], e1)).toBeCloseTo(3)
    expect(edgeDistance([-4, 3, 0], e1)).toBeCloseTo(5)
    expect(edgeParams('chamfer', [e1], 1, 2)).toEqual({ op: 'edge.chamfer', edges: [e1], distanceMm: 1, distance2Mm: 2 })
  })

  it('offers the most the whole set takes, not what the last picked edge takes alone', () => {
    // a straight side of a rounded box holds a 6 mm round alone; its loop, with the 3 mm corners, holds 3 mm
    const corner = { a: [0, 0, 0] as V3, b: [0, 5, 0] as V3, face: [0, 0, 1] as V3 }
    const pick = (edge: typeof e1, max: number): EdgePick => ({
      edge, lengthMm: 10, faces: [], dihedralDeg: 90, convex: true, supported: true,
      maxDistanceMm: [max, max], maxRadiusMm: max, chainMaxDistanceMm: [max, max], chainMaxRadiusMm: max,
      loopMaxDistanceMm: [2.5, 3], loopMaxRadiusMm: 3, chain: [edge], loop: [{ edge: e1, supported: true }, { edge: corner, supported: true }],
    })
    const side = pick(e1, 6)
    let fits = withFits([], fitsOf(side, false))
    expect(setLimit('fillet', [e1], fits)).toBe(6)
    // Whole loop holds every edge of it to the loop's limit, the side picked on its own before included
    fits = withFits(fits, fitsOf(side, true))
    expect(setLimit('fillet', [e1, corner], fits)).toBe(3)
    expect(setLimit('chamfer', [e1, corner], fits)).toBe(2.5)
    fits = withFits(fits, fitsOf(pick(e2, 8), false))
    expect(setLimit('fillet', [e1, corner, e2], fits)).toBe(3)
    // an edge taken off the set no longer limits it, and a set opened on a step has nothing to offer
    expect(setLimit('fillet', [e2], fits)).toBe(8)
    expect(setLimit('fillet', [e1], [])).toBeNull()
  })

  it('offers no size limit for a curved edge, which only the exact solid rounds, and draws it along its points', () => {
    const rim = { a: [5, 0, 0] as V3, b: [5, 0, 0] as V3, face: [0, 0, 1] as V3, keys: [1, 2] as [number, number], curved: true }
    const path: V3[] = [[5, 0, 0], [0, 5, 0], [-5, 0, 0], [0, -5, 0], [5, 0, 0]]
    const p: EdgePick = {
      edge: rim, lengthMm: 28, faces: [], dihedralDeg: 90, convex: true, supported: true,
      maxDistanceMm: [0, 0], maxRadiusMm: 0, chainMaxDistanceMm: [0, 0], chainMaxRadiusMm: 0,
      loopMaxDistanceMm: [0, 0], loopMaxRadiusMm: 0, chain: [rim], loop: [{ edge: rim, supported: true }], path,
    }
    expect(fitsOf(p, false)).toEqual([])
    expect(fitsOf(p, true)).toEqual([])
    expect(setLimit('fillet', [rim], withFits([], fitsOf(p, false)))).toBeNull()
    expect(pathLines(path)).toHaveLength(4)
    expect(pathLines(path)[1]).toEqual({ from: [0, 5, 0], to: [-5, 0, 0] })
  })
})

describe('fillet and chamfer on a block', () => {
  it('rounds a picked top edge as a history step that replays, and previews it first', async () => {
    const e = entry()
    const p = await pickEdge({ mesh: toGeom(e.parts[0]!), transform: T }, { triangle: 2, at: [110, 109.5, 10] })
    expect(p.supported).toBe(true)
    expect(p.loop).toHaveLength(4)
    expect(p.maxRadiusMm).toBeGreaterThan(2)
    const params = edgeParams('fillet', [p.edge], 2, null)
    const prev = await edgePreview({ mesh: { mesh: toGeom(e.parts[0]!), transform: T }, edges: [p.edge], profile: { kind: 'fillet', radiusMm: 2 } })
    expect(prev.cut.indices.length).toBeGreaterThan(0)
    const r = await applyEdges(host, 'a', 0, params)
    expect(r.message).toBe('Rounded 1 edge of Block.')
    const h = entry().history!
    expect(h.steps.map((s) => stepName(s))).toEqual(['Fillet 2 mm'])
    const back = await runReplay({ history: h })
    expect(back.status[0]!.state).toBe('done')
    expect(back.parts[0]!.indices.length).toBe(entry().parts[0]!.indices.length)
  })

  it('an edge on a pulled face follows the pull when it changes', async () => {
    await applyPush(host, await pickPushFace('a', 0, { triangle: 2, at: [100, 100, 10] }), 5)
    const e = entry()
    const p = await pickEdge({ mesh: toGeom(e.parts[0]!), transform: T }, { triangle: findTop(e.parts[0]!), at: [110, 109.5, 15] })
    await applyEdges(host, 'a', 0, edgeParams('chamfer', [p.edge], 1, null))
    const h = entry().history!
    expect(followsOf(h.steps[1]!).map((f) => f.step)).toEqual([h.steps[0]!.id])
    await setParams(host, 'a', 0, { op: 'face.push', at: [100, 100, 10], normal: [0, 0, 1], distanceMm: 8 })
    const after = entry()
    expect(after.history!.steps.every((s) => s.broken === undefined)).toBe(true)
    expect(topZ(after.parts[0]!)).toBeCloseTo(18)
  })

  it('rounds the top edges of a plate with a ring joined on its top, as the tool picks them', async () => {
    // the join leaves the plate's top in two pieces under one key: around the ring and inside it
    const frame = { origin: [100, 100, 3] as V3, normal: [0, 0, 1] as V3, u: [1, 0, 0] as V3, v: [0, 1, 0] as V3 }
    const loops = [{ type: 'circle' as const, center: [0, 0] as [number, number], diameterMm: 12.5 }, { type: 'circle' as const, center: [0, 0] as [number, number], diameterMm: 8.5 }]
    const ring = { id: 's1', part: 0, transform: T, params: { op: 'shape.extrude' as const, frame, shape: { type: 'sketch' as const, loops }, placement: { center: [0, 0] as [number, number], rotationDeg: 0 }, spec: { distanceMm: 12, operation: 'join' as const } } }
    const plate = boxMesh(30, 20, 3)
    set({ plate: [{ ...entry(), parts: [plate] }] })
    const history: History = { version: HISTORY_VERSION, base: [plate], steps: [ring] }
    expect((await applyHistory(host, 'a', history)).status.map((s) => s.state)).toEqual(['done'])
    const part = () => entry().parts[0]!
    const edges: EdgeRef[] = []
    for (const at of [[100, 90.2, 3], [100, 109.8, 3], [85.2, 100, 3], [114.8, 100, 3]] as V3[]) {
      const p = await pickEdge({ mesh: toGeom(part()), transform: T }, { triangle: topAt(part(), at), at })
      expect(p.supported).toBe(true)
      expect(p.edge.keys).toHaveLength(2)
      edges.push(p.edge)
    }
    const prev = await edgePreview({ mesh: { mesh: toGeom(part()), transform: T }, edges, profile: { kind: 'fillet', radiusMm: 1 } })
    expect(prev.cut.indices.length).toBeGreaterThan(0)
    const r = await applyEdges(host, 'a', 0, edgeParams('fillet', edges, 1, null))
    expect(r.message).toBe('Rounded 4 edges of Block.')
    const back = await runReplay({ history: entry().history! })
    expect(back.status.map((s) => s.state)).toEqual(['done', 'done'])
    expect(back.status[1]!.note).toBeUndefined()
  })

  it('rounds sketch corners into loops that reopen in sketch mode', async () => {
    const sketch: Entity[] = [rectangle([0, 0], [20, 10])]
    const c = sketch[0]!
    expect(c.kind === 'chain' && straightCorners(c)).toEqual([0, 1, 2, 3])
    expect(c.kind === 'chain' && straightCorners(c, 3)).toEqual([3, 0])
    const r = await filletSketch(toLoops(sketch), [{ loop: 0, vertex: 0 }, { loop: 0, vertex: 2 }], 3)
    const back = fromLoops(r.loops)!
    const chain = back[0]!
    expect(chain.kind === 'chain' && chain.closed).toBe(true)
    expect(chain.kind === 'chain' && chain.segs.filter((s) => s.kind === 'arc')).toHaveLength(2)
  })
})

/** A triangle of the part's flat top at height `at[2]` under the world point `at` (the part stands at T). */
function topAt(m: MeshPart, at: V3): number {
  const [x, y] = [at[0] - 100, at[1] - 100]
  for (let t = 0; t < m.indices.length / 3; t++) {
    const v = [0, 1, 2].map((k) => [0, 1, 2].map((c) => m.positions[3 * m.indices[3 * t + k]! + c]!))
    if (!v.every((p) => Math.abs(p[2]! - at[2]) < 1e-4)) continue
    const side = (a: number[], b: number[]) => (b[0]! - a[0]!) * (y - a[1]!) - (b[1]! - a[1]!) * (x - a[0]!)
    const s = [side(v[0]!, v[1]!), side(v[1]!, v[2]!), side(v[2]!, v[0]!)]
    if (s.every((d) => d >= 0) || s.every((d) => d <= 0)) return t
  }
  return -1
}

/** A triangle of the top face of the pulled block. */
function findTop(m: MeshPart): number {
  for (let t = 0; t < m.indices.length / 3; t++) {
    const z = [0, 1, 2].map((k) => m.positions[3 * m.indices[3 * t + k]! + 2]!)
    if (z.every((v) => Math.abs(v - 15) < 1e-4)) return t
  }
  return -1
}
