// @vitest-environment node
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A new body on the mesh keeps the faces the engine made it with for the next engine call, without their keys: the
// engine reads their surfaces and still gives the faces the base keys it always has. A stand-in engine.
import { beforeEach, describe, expect, it } from 'vitest'
import { IDENTITY, clearReplayCache, replayHistory, type History, type Mat4, type Step, type StepParams } from '@slicerx/cad-history'

// a 10 by 10 by 10 box from the origin, in world, with one plane face per side and the keys a step gives them
const corners = [0, 0, 0, 10, 0, 0, 10, 10, 0, 0, 10, 0, 0, 0, 10, 10, 0, 10, 10, 10, 10, 0, 10, 10]
const sides: [number[], [number, number, number], number][] = [
  [[0, 2, 1, 0, 3, 2], [0, 0, -1], 0],
  [[4, 5, 6, 4, 6, 7], [0, 0, 1], 10],
  [[0, 1, 5, 0, 5, 4], [0, -1, 0], 0],
  [[1, 2, 6, 1, 6, 5], [1, 0, 0], 10],
  [[2, 3, 7, 2, 7, 6], [0, 1, 0], 10],
  [[3, 0, 4, 3, 4, 7], [-1, 0, 0], 0],
]
const box = {
  positions: corners,
  indices: sides.flatMap(([t]) => t),
  faces: { ids: sides.flatMap((_, i) => [i, i]), table: sides.map(([, normal, offset]) => ({ kind: 'plane', normal, offset })), keys: [11, 12, 13, 14, 15, 16], from: [0, 0, 0, 0, 0, 0] },
}

type Req = Record<string, any>
function engine(reply: object = box) {
  const asked: { op: string; req: Req }[] = []
  const call = async (op: string, req: unknown) => {
    asked.push({ op, req: req as Req })
    if (op === 'shell') return { mesh: { ...box, faces: { ...box.faces, keys: [21, 22, 23, 24, 25, 26] } }, report: {} }
    return { mesh: reply }
  }
  return { call, asked }
}

const at = (t: Mat4) => (id: string, params: StepParams): Step => ({ id, part: 0, transform: [...t], params })
const extrude = { op: 'shape.extrude', frame: { origin: [0, 0, 0], normal: [0, 0, 1], u: [1, 0, 0], v: [0, 1, 0] }, shape: { type: 'rectangle', widthMm: 10, heightMm: 10 }, spec: { distanceMm: 10, operation: 'new' } } as StepParams
const shell = { op: 'shell', open: [], wallMm: 1 } as StepParams
const history = (...steps: Step[]): History => ({ version: 1, base: [], steps })

// placed literally, so no platform trig feeds a request: a quarter turn about z and a move, a mirror, a stretch
const TURNED: Mat4 = [0, 1, 0, 0, -1, 0, 0, 0, 0, 0, 1, 0, 5, -3, 2, 1]
const MIRRORED: Mat4 = [-1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
const STRETCHED: Mat4 = [2, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]

/** The shell request's mesh after a new-body extrude, both steps at `t`. */
async function shellMesh(t: Mat4, reply?: object) {
  const e = engine(reply)
  const r = await replayHistory(e.call, { history: history(at(t)('box', extrude), at(t)('shell', shell)) })
  expect(r.status.map((s) => s.state)).toEqual(['done', 'done'])
  const req = e.asked.find((a) => a.op === 'shell')!.req
  return req['mesh']['mesh'] as { positions: number[]; indices: number[]; faces?: { ids: number[]; table: Req[]; keys?: number[]; from?: number[] } }
}

/** Each triangle's corners on its face's plane, and its normal the plane's, in the mesh's own frame. */
function planesFit(m: { positions: number[]; indices: number[]; faces?: { ids: number[]; table: Req[] } }) {
  const p = (v: number) => [m.positions[3 * v]!, m.positions[3 * v + 1]!, m.positions[3 * v + 2]!]
  for (let t = 0; t < m.indices.length / 3; t++) {
    const [a, b, c] = [0, 1, 2].map((k) => p(m.indices[3 * t + k]!)) as [number[], number[], number[]]
    const s = m.faces!.table[m.faces!.ids[t]!]!
    expect(s['kind']).toBe('plane')
    const n = s['normal'] as number[]
    for (const q of [a, b, c]) expect(Math.abs(n[0]! * q[0]! + n[1]! * q[1]! + n[2]! * q[2]! - s['offset'])).toBeLessThan(1e-9)
    const u = [b[0]! - a[0]!, b[1]! - a[1]!, b[2]! - a[2]!]
    const w = [c[0]! - a[0]!, c[1]! - a[1]!, c[2]! - a[2]!]
    const tn = [u[1]! * w[2]! - u[2]! * w[1]!, u[2]! * w[0]! - u[0]! * w[2]!, u[0]! * w[1]! - u[1]! * w[0]!]
    expect(tn[0]! * n[0]! + tn[1]! * n[1]! + tn[2]! * n[2]!).toBeGreaterThan(0)
  }
}

beforeEach(() => clearReplayCache())

describe('a new body on the mesh keeps its faces for the next engine call', () => {
  it('sends the shell after a new-body extrude the extrude faces, without their keys', async () => {
    const m = await shellMesh(IDENTITY)
    expect(m.faces).toBeDefined()
    expect(m.faces!.ids).toEqual(box.faces.ids)
    expect(m.faces!.table).toEqual(box.faces.table)
    // keys stay the engine's to give (base keys), so references saved today still name the same faces
    expect(m.faces!.keys).toBeUndefined()
    expect(m.faces!.from).toBeUndefined()
    planesFit(m)
  })

  for (const [name, t] of [['turned and moved', TURNED], ['mirrored', MIRRORED], ['stretched', STRETCHED]] as const) {
    it(`moves the faces into the part's frame when the step is ${name}`, async () => {
      const m = await shellMesh(t)
      expect(m.faces!.ids).toEqual(box.faces.ids)
      planesFit(m)
    })
  }

  it('keeps a round only where the step keeps it round', async () => {
    const tube = { positions: [10, 0, 0, 0, 10, 0, 10, 0, 5], indices: [0, 1, 2], faces: { ids: [0], table: [{ kind: 'cylinder', origin: [0, 0, 0], axis: [0, 0, 1], radius: 10 }], keys: [31] } }
    const turned = (await shellMesh(TURNED, tube)).faces!.table[0]!
    expect(turned['kind']).toBe('cylinder')
    expect(turned['radius']).toBe(10)
    const near = (v: number[], w: number[]) => v.forEach((x, k) => expect(x).toBeCloseTo(w[k]!, 12))
    near(turned['axis'], [0, 0, 1])
    // the origin back in the part's frame: the inverse of a quarter turn and the move (5, -3, 2)
    near(turned['origin'], [3, 5, -2])
    expect((await shellMesh(STRETCHED, tube)).faces!.table[0]).toEqual({ kind: 'other' })
  })

  it('shows the body as before: the replay gives no faces until the engine has keyed them', async () => {
    const e = engine()
    const r = await replayHistory(e.call, { history: history(at(IDENTITY)('box', extrude)) })
    expect(r.parts[0]!.faces).toBeUndefined()
    expect(Object.keys(r.parts[0]!).sort()).toEqual(['indices', 'name', 'positions', 'slot'])
  })

  it('sends the faces the engine keyed once a step has changed the body', async () => {
    const e = engine()
    await replayHistory(e.call, { history: history(at(IDENTITY)('box', extrude), at(IDENTITY)('shell', shell), at(IDENTITY)('shell-2', shell)) })
    const second = e.asked.filter((a) => a.op === 'shell')[1]!.req['mesh']['mesh']
    expect(second.faces.keys).toEqual([21, 22, 23, 24, 25, 26])
  })
})

// The shell answers with the voxel wall's keys when its body comes without the faces it was made with (the old way),
// and with others when they come: a push saved on the old wall's face finds it only the old way.
function shellEngine(oldKeys: number[]) {
  const asked: string[] = []
  const call = async (op: string, req: unknown) => {
    const r = req as Req
    asked.push(op === 'shell' ? `shell ${r['mesh']['mesh']['faces'] ? 'with faces' : 'old way'}` : op)
    if (op === 'shell') return { mesh: { ...box, faces: { ...box.faces, keys: r['mesh']['mesh']['faces'] ? [21, 22, 23, 24, 25, 26] : oldKeys } }, report: { exact: !!r['mesh']['mesh']['faces'] } }
    if (op === 'face.push') return { mesh: { ...box, faces: { ...box.faces, keys: [31, 32, 33, 34, 35, 36] } }, moved: { from: [0, 0, 10], to: [0, 0, 10.5] } }
    return { mesh: box }
  }
  return { call, asked }
}
const push = (faceKey: number) => ({ op: 'face.push', at: [5, 5, 10], normal: [0, 0, 1], distanceMm: 0.5, faceKey }) as StepParams

describe('a shell with steps saved on its old wall', () => {
  it('is asked once more the old way when a later step lost its face, and that answer is kept when it does more', async () => {
    const e = shellEngine([11, 999, 13, 14, 15, 16])
    const r = await replayHistory(e.call, { history: history(at(IDENTITY)('box', extrude), at(IDENTITY)('shell', shell), at(IDENTITY)('push', push(999))) })
    expect(r.status.map((s) => s.state)).toEqual(['done', 'done', 'done'])
    expect(e.asked.filter((x) => x.startsWith('shell'))).toEqual(['shell with faces', 'shell old way'])
  })

  it('keeps the first answer and its words when the old way loses the face too', async () => {
    const e = shellEngine([11, 12, 13, 14, 15, 16])
    const r = await replayHistory(e.call, { history: history(at(IDENTITY)('box', extrude), at(IDENTITY)('shell', shell), at(IDENTITY)('push', push(999))) })
    expect(r.status.map((s) => s.state)).toEqual(['done', 'done', 'broken'])
    expect(r.status[2]!.message).toBe('Missing face; pick the face again to repair this step.')
  })

  it('keeps the first answer when the old way would break a step that was done', async () => {
    const e = shellEngine([11, 999, 13, 14, 15, 16])
    // the first push is on a face of the new wall, the second on the old wall's
    const r = await replayHistory(e.call, { history: history(at(IDENTITY)('box', extrude), at(IDENTITY)('shell', shell), at(IDENTITY)('push', push(22)), at(IDENTITY)('push-2', push(999))) })
    expect(r.status.map((s) => s.state)).toEqual(['done', 'done', 'done', 'broken'])
    expect(r.status[3]!.message).toBe('Missing face; pick the face again to repair this step.')
  })
})

