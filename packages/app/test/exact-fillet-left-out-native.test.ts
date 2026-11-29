// @vitest-environment node
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A round that may leave edges out, on the native engine with the exact kernel and on the mesh: an edge whose key names
// no face of the part is left as it was on both, with the same code, words and note.
import { afterEach, expect, it, vi } from 'vitest'
import { IDENTITY, clearReplayCache, replayHistory, type History, type HistoryMesh, type Step, type StepParams, type Vec3 } from '@slicerx/cad-history'
import { geomEngine } from '../../mcp/src/geom'
import { binBuilt } from './binaries'

const bin = process.env['SLICERX_SX_GEOM_BIN']
const exact = binBuilt(bin, 'build sx-geom with the exact kernel (cargo build -p sx-geom --features brep) and name it in SLICERX_SX_GEOM_BIN')
afterEach(() => {
  vi.unstubAllEnvs()
  clearReplayCache()
})

const MISSING = 'the face reference is missing; repair the reference before editing'
const step = (id: string, params: StepParams): Step => ({ id, part: 0, transform: [...IDENTITY], params })
// a 30 x 20 x 3 mm plate with a boss joined on its top
const plate = step('plate-1', { op: 'shape.extrude', shape: { type: 'rectangle', widthMm: 30, heightMm: 20 }, placement: { center: [0, 0], rotationDeg: 0 }, spec: { distanceMm: 3, extent: 'oneSide', operation: 'new' }, name: 'Plate' } as StepParams)
const boss = step('boss-2', { op: 'shape.extrude', frame: { origin: [0, 0, 3], normal: [0, 0, 1], u: [1, 0, 0], v: [0, 1, 0] }, shape: { type: 'circle', diameterMm: 6 }, placement: { center: [0, 0] }, spec: { distanceMm: 5, extent: 'oneSide', operation: 'join' } } as StepParams)
const history = (...steps: Step[]): History => ({ version: 1, base: [], steps })
const keyOf = (part: HistoryMesh, n: Vec3): number => {
  const f = part.faces!
  const i = (f.table as { kind?: string; normal?: number[] }[]).findIndex((t) => t.kind === 'plane' && (t.normal ?? []).every((v, k) => Math.abs(v - n[k]!) < 1e-9))
  return f.keys![i]!
}

it.skipIf(!exact)('leaves an edge whose key names no face as it was on the exact kernel, in the words the mesh path uses', async () => {
  vi.stubEnv('SX_BREP_DEV', '1')
  const native = geomEngine(bin!, 60_000)
  // each path's keys for the plate's front, back and bottom: the mesh and the kernel key them apart after the join
  const keys = async (exactly: boolean) => {
    clearReplayCache()
    const r = await replayHistory(native, { history: history(plate, boss), ...(exactly ? { exact: true } : {}) })
    const p = r.parts[0]!
    return { front: keyOf(p, [0, -1, 0]), back: keyOf(p, [0, 1, 0]), bottom: keyOf(p, [0, 0, -1]) }
  }
  const x = await keys(true)
  const m = await keys(false)
  expect(x.front).not.toBe(m.front)
  // the front bottom edge keyed as the kernel keys it, the back bottom edge as the mesh does
  const round = step('round-3', { op: 'edge.fillet', edges: [{ a: [-15, -10, 0], b: [15, -10, 0], face: [0, -1, 0], keys: [x.front, x.bottom] }, { a: [15, 10, 0], b: [-15, 10, 0], face: [0, 1, 0], keys: [m.back, m.bottom] }], radiusMm: 1, allOrNothing: false, skipped: [] } as StepParams)
  clearReplayCache()
  const onExact = await replayHistory(native, { history: history(plate, boss, round), exact: true })
  clearReplayCache()
  const onMesh = await replayHistory(native, { history: history(plate, boss, round) })
  expect(onExact.exactFellBack).toBeUndefined()
  // each leaves out the edge keyed as the other path keys it, with the same code and words
  const said = (n: number) => ({ state: 'done', note: `This step now leaves edges ${n} as they were; when it was made it left none. Edge ${n} was left as it was: ${MISSING}.`, skipped: [{ index: n - 1, code: 'face_reference', message: MISSING }] })
  expect(onMesh.status[2]).toEqual(said(1))
  expect(onExact.status[2]).toEqual(said(2))
})
