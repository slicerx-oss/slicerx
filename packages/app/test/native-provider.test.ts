// @vitest-environment node
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The native geometry provider (native-provider.ts): frames, meshes as raw buffers both ways, one call at a time, cancel
// and time limits that end the engine process, a crash that fails only its call, body numbers that never reach a
// process that did not make them, and the idle end. A stand-in engine answers here; with SLICERX_GEOM_SERVE_BIN (a
// build of the engine's serve loop, packages/geom/src/serve.rs) the same provider also runs the real engine in a
// process of its own, and SX_NATIVE_BENCH=1 prints its times.
import { spawn, type ChildProcess } from 'node:child_process'
import { existsSync, readFileSync } from 'node:fs'
import { JSDOM } from 'jsdom'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { clearReplayCache, HISTORY_VERSION, replayHistory, timelineOf, type EngineCall, type History, type StepParams } from '@slicerx/cad-history'
import { unpackNormal, type MeshPart } from '@slicerx/contracts'
import { CANCEL_GRACE_MS, IDLE_MS, setGeomProvider, usesWorker } from '../src/geom/client'
import { decodeFrame, encodeFrame, EngineEnded, nativeProvider, type NativeEngine } from '../src/geom/native-provider'
import { withStep } from '../src/cad/history/record'
import { boxMesh } from '../src/plate/mesh-ops'
import { liveEngine, wasmGeom } from './geom-engine'
import { designToolset } from '@slicerx/mcp/toolset'
import { appDesignHost } from '../src/cad/design-host'
import { forgetWaiting } from '../src/cad/waiting'
import { get, set, type PlateEntry } from '../src/state/store'
import { applyHistory, runReplay, toPart } from '../src/cad/history/ops'
import { lastReplay } from '../src/cad/history/exact-flag'
import { appState } from '../src/agent-bridge/page'
import { readProject, readProjectsWithGeom } from '../src/export/import3mf'
import { writeProject } from '../src/export/threemf'
import { geomEngine } from '../../mcp/src/geom'
import { f32Only, FLUSH_JOINS } from './flush-joins'

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
  setGeomProvider(null)
  clearReplayCache()
})

/** An answer frame as the engine writes it. */
const answerFrame = (answer: unknown, buffers: Uint8Array[] = []) => encodeFrame(JSON.stringify(answer), buffers)

/**
 * A stand-in engine process: `answer` gives each call's answer (or a promise of it, for a call that runs a while). It
 * keeps what reached it, and its process number goes up each time it is ended and called again.
 */
function standIn(answer: (op: string, request: Record<string, unknown>, buffers: Uint8Array[]) => unknown) {
  const seen: { op: string; request: Record<string, unknown>; buffers: Uint8Array[]; generation: number }[] = []
  let generation = 0
  let alive = false
  let crash: (() => void) | null = null
  const engine: NativeEngine = {
    async call(frame) {
      if (!alive) {
        alive = true
        generation++
      }
      const from = generation
      const { answer: call, buffers } = decodeFrame(frame)
      const op = call['op'] as string
      const request = call['request'] as Record<string, unknown>
      seen.push({ op, request, buffers: buffers.map((b) => b.slice()), generation: from })
      const ended = new Promise<never>((_, reject) => {
        crash = () => reject(new EngineEnded(null))
      })
      const out = (await Promise.race([Promise.resolve(answer(op, request, buffers)), ended])) as { frame?: Uint8Array } | unknown
      crash = null
      const f = out !== null && typeof out === 'object' && 'frame' in out ? (out as { frame: Uint8Array }).frame : answerFrame({ id: call['id'], result: out })
      return { generation: from, frame: f }
    },
    async end() {
      alive = false
      crash?.()
    },
  }
  return { engine, seen, generation: () => generation }
}

/** A promise and its resolve, for a call that runs until the test says. */
function later<T = unknown>() {
  let resolve!: (v: T) => void
  const promise = new Promise<T>((r) => (resolve = r))
  return { promise, resolve }
}

describe('frames', () => {
  it('carry a JSON text and its buffers', () => {
    const f = encodeFrame('{"id":1}', [new Uint8Array([1, 2, 3]), new Uint8Array(0)])
    const { answer, buffers } = decodeFrame(f)
    expect(answer).toEqual({ id: 1 })
    expect(buffers.map((b) => [...b])).toEqual([[1, 2, 3], []])
  })
})

describe('native provider', () => {
  it('runs the worker jobs, so the app hands it what it hands the worker', async () => {
    const { engine } = standIn(() => ({}))
    setGeomProvider(nativeProvider(engine))
    expect(usesWorker()).toBe(true)
    const p = nativeProvider(engine)
    await expect(p.call('engine.full', null)).resolves.toBe(true)
  })

  it('sends a mesh of typed arrays as a raw buffer and reads raw output back as typed arrays', async () => {
    const { engine, seen } = standIn((_op, _r, buffers) => {
      const raw = buffers[0]!
      return { frame: answerFrame({ id: 1, result: { mesh: { rawOut: 0 }, report: { ok: true } } }, [raw]) }
    })
    const p = nativeProvider(engine)
    const positions = new Float32Array([0, 0, 0, 1, 0, 0, 0, 1, 0])
    const indices = new Uint32Array([0, 1, 2])
    const r = await p.call<{ mesh: { positions: Float32Array; indices: Uint32Array }; report: unknown }>('repair', { mesh: { positions, indices }, meshOutput: 'raw' })
    expect(seen[0]!.request).toEqual({ mesh: { rawPath: 'mem:0' }, meshOutput: 'raw', withFaces: true })
    expect(seen[0]!.buffers[0]!.length).toBe(8 + 12 * 3 + 12)
    expect(r.mesh.positions).toBeInstanceOf(Float32Array)
    expect([...r.mesh.positions]).toEqual([...positions])
    expect([...r.mesh.indices]).toEqual([...indices])
    expect(r.report).toEqual({ ok: true })
  })

  it('sends a project as its bytes and other files as base64, as the worker does', async () => {
    const { engine, seen } = standIn(() => ({}))
    const p = nativeProvider(engine)
    await p.call('format.read3mf', { data: { bytes: new Uint8Array([80, 75]) } })
    await p.call('import.auto', { data: { bytes: new Uint8Array([104, 105]) }, name: 'a.stl' })
    expect(seen[0]!.request).toEqual({ data: { path: 'mem:0' }, withFaces: true })
    expect([...seen[0]!.buffers[0]!]).toEqual([80, 75])
    expect(seen[1]!.request).toEqual({ data: { base64: 'aGk=' }, name: 'a.stl', withFaces: true })
  })

  it('runs calls one at a time, in order', async () => {
    const first = later()
    const { engine, seen } = standIn((op) => (op === 'one' ? first.promise : { op }))
    const p = nativeProvider(engine)
    const a = p.call('one', {})
    const b = p.call('two', {})
    await new Promise((r) => setTimeout(r, 10))
    expect(seen.map((s) => s.op)).toEqual(['one'])
    first.resolve({ op: 'one' })
    expect(await a).toEqual({ op: 'one' })
    expect(await b).toEqual({ op: 'two' })
    expect(seen.map((s) => s.op)).toEqual(['one', 'two'])
  })

  it('never runs a call canceled while it waits', async () => {
    const first = later()
    const { engine, seen } = standIn((op) => (op === 'one' ? first.promise : {}))
    const p = nativeProvider(engine)
    const a = p.call('one', {})
    const stop = new AbortController()
    const b = p.call('two', {}, stop.signal)
    stop.abort()
    await expect(b).rejects.toMatchObject({ name: 'AbortError' })
    first.resolve({})
    await a
    await new Promise((r) => setTimeout(r, 10))
    expect(seen.map((s) => s.op)).toEqual(['one'])
  })

  it('ends the engine process when a canceled call is still running after the grace time', async () => {
    const stuck = later()
    const { engine, seen, generation } = standIn((op) => (op === 'slow' ? stuck.promise : { op }))
    const p = nativeProvider(engine)
    const stop = new AbortController()
    const slow = p.call('slow', {}, stop.signal)
    await new Promise((r) => setTimeout(r, 10))
    stop.abort()
    await expect(slow).rejects.toMatchObject({ name: 'AbortError' })
    expect(generation()).toBe(1)
    await new Promise((r) => setTimeout(r, CANCEL_GRACE_MS + 50))
    // the next call runs in a new process
    expect(await p.call('next', {})).toEqual({ op: 'next' })
    expect(seen.at(-1)!.generation).toBe(2)
  })

  it('refuses a call past its time limit with the worker words and ends its process', async () => {
    const { engine, seen } = standIn((op) => (op === 'slow' ? new Promise(() => {}) : { op }))
    const p = nativeProvider(engine, { limit: () => 50 })
    await expect(p.call('slow', {})).rejects.toThrow(/past its 0\.1 s limit/)
    expect(await p.call('next', {})).toEqual({ op: 'next' })
    expect(seen.map((s) => s.generation)).toEqual([1, 2])
  })

  it('fails only the running call when the engine process crashes', async () => {
    let crashed = false
    const s = standIn((op) => {
      if (op === 'crash') {
        crashed = true
        void s.engine.end()
        return new Promise(() => {})
      }
      return { op }
    })
    const p = nativeProvider(s.engine)
    await expect(p.call('crash', {})).rejects.toThrow('The geometry engine stopped on an internal error: the engine process ended')
    expect(crashed).toBe(true)
    expect(await p.call('next', {})).toEqual({ op: 'next' })
  })

  it('gives a panic and a failure in the worker words', async () => {
    const { engine } = standIn((op) =>
      op === 'brep.box' ? { body: 1 } : { frame: answerFrame(op === 'panics' ? { id: 1, panic: 'boom at serve.rs:1:1' } : { id: 1, error: 'brep: no such body' }) },
    )
    const p = nativeProvider(engine)
    await expect(p.call('panics', {})).rejects.toThrow('The geometry engine stopped on an internal error: boom at serve.rs:1:1')
    // the kernel's message, without the native engine's name for it, as the worker's kernel gives it
    const { body } = await p.call<{ body: number }>('brep.box', {})
    await expect(p.call('brep.info', { body })).rejects.toThrow(/^no such body$/)
  })

  it('runs a replay step the engine answers with a panic once, as the worker does', async () => {
    const { engine, seen } = standIn((op) => (op === 'brep.extrude' ? { frame: answerFrame({ id: 1, panic: 'boom at kernel.rs:1:1' }) } : {}))
    const p = nativeProvider(engine)
    const r = await p.call<{ status: { state: string; message?: string }[] }>('history.replay', exactBlock())
    expect(r.status[0]).toMatchObject({ state: 'broken', message: 'Exact operation failed: The geometry engine stopped on an internal error: boom at kernel.rs:1:1' })
    expect(seen.filter((x) => x.op === 'brep.extrude')).toHaveLength(1)
  })

  it('names each body by the process that made it and never sends it to another', async () => {
    const { engine, seen } = standIn((op, r) => (op === 'brep.box' ? { body: 3 } : op === 'brep.free' ? { freed: true } : { body: r['body'] }))
    const p = nativeProvider(engine)
    const { body } = await p.call<{ body: number }>('brep.box', { min: [0, 0, 0], max: [1, 1, 1] })
    expect(body).toBe(2 ** 32 + 3)
    await p.call('brep.info', { body })
    expect(seen[1]!.request).toEqual({ body: 3 })
    await engine.end()
    // a new process: the old body is gone with its process
    await p.call('brep.count', {})
    await expect(p.call('brep.free', { body })).resolves.toEqual({ freed: false })
    await expect(p.call('brep.info', { body })).rejects.toThrow(/interrupted/)
    expect(seen.map((s) => s.op)).toEqual(['brep.box', 'brep.info', 'brep.count'])
  })

  it('ends the engine process after IDLE_MS with nothing to do', async () => {
    vi.useFakeTimers()
    const { engine, seen } = standIn((op) => ({ op }))
    const end = vi.spyOn(engine, 'end')
    const p = nativeProvider(engine)
    const a = p.call('one', {})
    await vi.advanceTimersByTimeAsync(0)
    await a
    expect(end).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(IDLE_MS)
    expect(end).toHaveBeenCalledTimes(1)
    const b = p.call('two', {})
    await vi.advanceTimersByTimeAsync(0)
    await b
    expect(seen.map((s) => s.generation)).toEqual([1, 2])
  })

  it('replays a history in TypeScript with its engine calls going to the engine', async () => {
    const { engine } = standIn(() => ({}))
    const p = nativeProvider(engine)
    const r = await p.call<{ parts: unknown[]; status: unknown[] }>('history.replay', { history: { version: HISTORY_VERSION, base: [], steps: [] } })
    expect(r.parts).toEqual([])
    expect(r.status).toEqual([])
  })
})

// --- a solid's triangles: the mesh and the three buffers beside it (packages/geom/src/exact.rs, tessellate)

const FIRST = 2 ** 31

/** A frame as `answerFrame` makes it, its text padded so the buffers start `shift` bytes past a multiple of four. */
function shiftedFrame(answer: unknown, buffers: Uint8Array[], shift: number): Uint8Array {
  const text = JSON.stringify(answer)
  for (let pad = 0; pad < 4; pad++) {
    const f = encodeFrame(text + ' '.repeat(pad), buffers)
    if (decodeFrame(f).buffers.every((b) => b.byteOffset % 4 === shift)) return f
  }
  throw new Error('no padding lines the buffers up')
}

const le = (a: Int16Array | Uint32Array | Float32Array) => new Uint8Array(a.buffer, a.byteOffset, a.byteLength)

/** Two triangles of a held body: the raw mesh, packed normals, a face per triangle and an edge's points, as exact.rs writes them. */
function solidBuffers(o: { normals?: number; faceIds?: number } = {}) {
  const positions = new Float32Array([0, 0, 0, 10, 0, 0, 0, 10, 0, 0, 0, 20, 10, 0, 20, 0, 10, 20])
  const indices = new Uint32Array([0, 1, 2, 3, 4, 5])
  const raw = new Uint8Array(8 + positions.byteLength + indices.byteLength)
  new DataView(raw.buffer).setUint32(0, 6, true)
  new DataView(raw.buffer).setUint32(4, 2, true)
  raw.set(le(positions), 8)
  raw.set(le(indices), 8 + positions.byteLength)
  const normals = Int16Array.from({ length: o.normals ?? 12 }, (_, i) => (i % 2 ? -32767 : i * 1000))
  const faceIds = Uint32Array.from({ length: o.faceIds ?? 2 }, (_, i) => i)
  const edgePoints = new Uint32Array([0, 1])
  return { positions, indices, normals, faceIds, buffers: [raw, le(normals), le(faceIds), le(edgePoints)] }
}

/** The answer's text for those buffers, numbered in that order. */
const solidAnswer = (keys = [7, 8]) => ({
  meshForm: 2,
  rawOut: 0,
  normalsOut: 1,
  faceIdsOut: 2,
  edgePointsOut: 3,
  faces: { table: [{ kind: 'plane', normal: [0, 0, -1], offset: 0 }, { kind: 'other' }], keys },
  surfaces: [{ kind: 'plane' }, { kind: 'spline' }],
  edges: [{ faces: [0, 1], curve: 'line', tangent: false, points: 2 }],
})

type Solid = { positions: Float32Array; indices: Uint32Array; normals?: Int16Array; faceIds?: Uint32Array } & Record<string, unknown>

describe("native provider: a solid's triangles", () => {
  it('asks the engine for them as buffers, and only them', async () => {
    const { engine, seen } = standIn((op) => (op === 'brep.box' ? { body: FIRST } : {}))
    const p = nativeProvider(engine)
    const { body } = await p.call<{ body: number }>('brep.box', {})
    await p.call('brep.tessellate', { body, chordMm: 0.05 })
    await p.call('brep.tessellate', { body: { smb: 'text' } })
    await p.call('brep.tessellate', { body, meshOutput: 'flat' })
    await p.call('brep.info', { body })
    expect(seen.map((s) => s.request)).toEqual([{}, { body: FIRST, chordMm: 0.05, meshOutput: 'raw' }, { body: { smb: 'text' }, meshOutput: 'raw' }, { body: FIRST, meshOutput: 'flat' }, { body: FIRST }])
  })

  it('hands the normals over as an Int16Array and the face ids as a Uint32Array, beside the mesh', async () => {
    const s = solidBuffers()
    const { engine } = standIn(() => ({ frame: answerFrame({ id: 1, result: solidAnswer() }, s.buffers) }))
    const r = await nativeProvider(engine).call<Solid>('brep.tessellate', { body: { smb: 'solid' } })
    expect(r.positions).toBeInstanceOf(Float32Array)
    expect([...r.positions]).toEqual([...s.positions])
    expect([...r.indices]).toEqual([...s.indices])
    expect(r.normals).toBeInstanceOf(Int16Array)
    expect([...r.normals!]).toEqual([...s.normals])
    expect(r.faceIds).toBeInstanceOf(Uint32Array)
    expect([...r.faceIds!]).toEqual([0, 1])
    // the buffer numbers they came under are gone; the rest of the answer is as the engine wrote it
    const { positions: _p, indices: _i, normals: _n, faceIds: _f, ...rest } = r
    const { rawOut: _r, normalsOut: _no, faceIdsOut: _fo, ...given } = solidAnswer()
    expect(rest).toEqual(given)
  })

  it('reads them in place, without a copy, when the frame has them lined up', async () => {
    const s = solidBuffers()
    let frame: Uint8Array | undefined
    const { engine } = standIn(() => ({ frame: (frame = shiftedFrame({ id: 1, result: solidAnswer() }, s.buffers, 0)) }))
    const r = await nativeProvider(engine).call<Solid>('brep.tessellate', { body: { smb: 'solid' } })
    expect(r.normals!.buffer).toBe(frame!.buffer)
    expect(r.faceIds!.buffer).toBe(frame!.buffer)
    expect([...r.normals!]).toEqual([...s.normals])
    expect([...r.faceIds!]).toEqual([0, 1])
  })

  it('reads them right when the frame has them out of line', async () => {
    for (const shift of [1, 2, 3]) {
      const s = solidBuffers()
      const { engine } = standIn(() => ({ frame: shiftedFrame({ id: 1, result: solidAnswer() }, s.buffers, shift) }))
      const r = await nativeProvider(engine).call<Solid>('brep.tessellate', { body: { smb: 'solid' } })
      expect([...r.normals!], `shift ${shift}`).toEqual([...s.normals])
      expect([...r.faceIds!], `shift ${shift}`).toEqual([0, 1])
    }
  })

  it('drops normals or face ids that are not one set for each triangle', async () => {
    const cases: { o: { normals?: number; faceIds?: number }; normals: boolean; faceIds: boolean }[] = [
      { o: { normals: 10 }, normals: false, faceIds: true },
      { o: { normals: 18 }, normals: false, faceIds: true },
      { o: { faceIds: 1 }, normals: true, faceIds: false },
      { o: { faceIds: 3 }, normals: true, faceIds: false },
      { o: { normals: 0, faceIds: 0 }, normals: false, faceIds: false },
    ]
    for (const c of cases) {
      const s = solidBuffers(c.o)
      const { engine } = standIn(() => ({ frame: answerFrame({ id: 1, result: solidAnswer() }, s.buffers) }))
      const r = await nativeProvider(engine).call<Solid>('brep.tessellate', { body: { smb: 'solid' } })
      const what = JSON.stringify(c.o)
      expect('normals' in r, what).toBe(c.normals)
      expect('faceIds' in r, what).toBe(c.faceIds)
      expect('normalsOut' in r || 'faceIdsOut' in r, what).toBe(false)
      expect(r.indices.length, what).toBe(6)
    }
    // a buffer that is not a whole number of values
    const s = solidBuffers()
    const bad = [s.buffers[0]!, s.buffers[1]!.subarray(1), s.buffers[2]!.subarray(0, 7), s.buffers[3]!]
    const { engine } = standIn(() => ({ frame: answerFrame({ id: 1, result: solidAnswer() }, bad) }))
    const r = await nativeProvider(engine).call<Solid>('brep.tessellate', { body: { smb: 'solid' } })
    expect('normals' in r || 'faceIds' in r).toBe(false)
  })

  it('refuses an answer that names a buffer it did not send', async () => {
    const s = solidBuffers()
    const { engine } = standIn(() => ({ frame: answerFrame({ id: 1, result: { ...solidAnswer(), faceIdsOut: 9 } }, s.buffers) }))
    await expect(nativeProvider(engine).call('brep.tessellate', { body: { smb: 'solid' } })).rejects.toThrow('The geometry engine named a buffer it did not send: 9')
  })

  it('leaves a mesh answer without them as it was, field for field and in order', async () => {
    const s = solidBuffers()
    const answer = { mesh: { rawOut: 0, faces: { ids: [0, 0], table: [{ kind: 'other' }] } }, report: { ok: true } }
    const { engine } = standIn(() => ({ frame: answerFrame({ id: 1, result: answer }, [s.buffers[0]!]) }))
    const r = await nativeProvider(engine).call<{ mesh: Record<string, unknown>; report: unknown }>('repair', { mesh: { positions: s.positions, indices: s.indices } })
    expect(Object.keys(r)).toEqual(['mesh', 'report'])
    expect(Object.keys(r.mesh)).toEqual(['faces', 'positions', 'indices'])
    expect(r.mesh['faces']).toEqual(answer.mesh.faces)
    expect([...(r.mesh['positions'] as Float32Array)]).toEqual([...s.positions])
    expect([...(r.mesh['indices'] as Uint32Array)]).toEqual([...s.indices])
  })

  it('gives an exact loft its true normals and faces through a whole replay', async () => {
    const s = solidBuffers()
    const sent: { op: string; request: Record<string, unknown> }[] = []
    const { engine } = standIn((op, request) => {
      sent.push({ op, request })
      if (op === 'exact.ops') return { ops: ['sketch.loft'] }
      if (op === 'sketch.loft') return { mesh: { positions: [], indices: [] }, report: { watertight: true }, body: FIRST, bodyKeys: [7, 8] }
      if (op === 'brep.tessellate') return { frame: answerFrame({ id: 1, result: solidAnswer() }, s.buffers) }
      if (op === 'brep.free') return { freed: true }
      throw new Error(`unexpected ${op}`)
    })
    const p = nativeProvider(engine)
    const profiles = [{ loops: [] }, { frame: { origin: [0, 0, 20], normal: [0, 0, 1], u: [1, 0, 0], v: [0, 1, 0] }, loops: [] }]
    const step = { id: 'loft-1', part: 0, transform: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1], params: { op: 'sketch.loft', profiles, operation: 'new', name: 'Hull' } }
    const r = await p.call<{ parts: { name: string; positions: ArrayLike<number>; indices: ArrayLike<number>; normals?: Int16Array; faces?: { ids: ArrayLike<number>; table: unknown[]; keys?: number[] } }[]; status: unknown[] }>('history.replay', { history: { version: HISTORY_VERSION, base: [], steps: [step] }, exact: true })
    expect(r.status).toEqual([{ state: 'done' }])
    expect(sent.map((x) => x.op)).toEqual(['exact.ops', 'sketch.loft', 'brep.tessellate'])
    // the body goes back to the engine as the number it gave, and its triangles are asked for as buffers
    expect(sent[2]!.request).toMatchObject({ body: FIRST, meshOutput: 'raw' })
    const [part] = r.parts
    expect(part!.name).toBe('Hull')
    expect(part!.positions).toBeInstanceOf(Float32Array)
    expect(part!.normals).toBeInstanceOf(Int16Array)
    expect([...part!.normals!]).toEqual([...s.normals])
    expect(Array.from(part!.faces!.ids)).toEqual([0, 1])
    expect(part!.faces!.table).toEqual(solidAnswer().faces.table)
    expect(part!.faces!.keys).toEqual([7, 8])
  })

  it('frees the bodies its replays kept when the plate is cleared, and starts no process for none', async () => {
    const s = solidBuffers()
    const sent: { op: string; request: Record<string, unknown> }[] = []
    const { engine, seen } = standIn((op, request) => {
      sent.push({ op, request })
      if (op === 'exact.ops') return { ops: ['sketch.loft'] }
      if (op === 'sketch.loft') return { mesh: { positions: [], indices: [] }, report: { watertight: true }, body: FIRST, bodyKeys: [7, 8] }
      if (op === 'brep.tessellate') return { frame: answerFrame({ id: 1, result: solidAnswer() }, s.buffers) }
      if (op === 'brep.free') return { freed: true }
      throw new Error(`unexpected ${op}`)
    })
    // a provider whose engine never ran keeps nothing, and its process is not started to say so
    const idle = nativeProvider(standIn(() => {
      throw new Error('no call')
    }).engine)
    await expect(idle.call('history.release', {})).resolves.toEqual({ freed: 0 })
    const p = nativeProvider(engine)
    const profiles = [{ loops: [] }, { frame: { origin: [0, 0, 20], normal: [0, 0, 1], u: [1, 0, 0], v: [0, 1, 0] }, loops: [] }]
    const step = { id: 'loft-r', part: 0, transform: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1], params: { op: 'sketch.loft', profiles, operation: 'new', name: 'Hull' } }
    const r = await p.call<{ status: unknown[] }>('history.replay', { history: { version: HISTORY_VERSION, base: [], steps: [step] }, exact: true })
    expect(r.status).toEqual([{ state: 'done' }])
    // the replay keeps its body for the next edit
    expect(sent.filter((x) => x.op === 'brep.free').map((x) => x.request['body'])).not.toContain(FIRST)
    const freed = await p.call<{ freed: number }>('history.release', {})
    expect(freed.freed).toBeGreaterThanOrEqual(1)
    expect(sent.filter((x) => x.op === 'brep.free').map((x) => x.request['body'])).toContain(FIRST)
    // nothing is kept now: a second release asks the engine nothing
    const calls = seen.length
    await expect(p.call('history.release', {})).resolves.toEqual({ freed: 0 })
    expect(seen).toHaveLength(calls)
  })

  it('asks for an exact loft in every replay, with no exact solids asked for', async () => {
    const s = solidBuffers()
    const sent: { op: string; request: Record<string, unknown> }[] = []
    const { engine } = standIn((op, request) => {
      sent.push({ op, request })
      if (op === 'exact.ops') return { ops: ['sketch.loft'] }
      if (op === 'sketch.loft') return { mesh: { positions: [], indices: [] }, report: { watertight: true }, body: FIRST, bodyKeys: [7, 8] }
      if (op === 'brep.tessellate') return { frame: answerFrame({ id: 1, result: solidAnswer() }, s.buffers) }
      if (op === 'brep.free') return { freed: true }
      throw new Error(`unexpected ${op}`)
    })
    const p = nativeProvider(engine)
    const profiles = [{ loops: [] }, { frame: { origin: [0, 0, 20], normal: [0, 0, 1], u: [1, 0, 0], v: [0, 1, 0] }, loops: [] }]
    const step = { id: 'loft-2', part: 0, transform: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1], params: { op: 'sketch.loft', profiles, operation: 'new', name: 'Hull' } }
    const r = await p.call<{ parts: { normals?: Int16Array }[]; status: unknown[]; exactFellBack?: string[] }>('history.replay', { history: { version: HISTORY_VERSION, base: [], steps: [step] } })
    expect(r.status).toEqual([{ state: 'done' }])
    expect(r.exactFellBack).toBeUndefined()
    expect(sent.map((x) => x.op)).toEqual(['exact.ops', 'sketch.loft', 'brep.tessellate'])
    expect(sent[1]!.request).toMatchObject({ exact: true, withKeys: true })
    expect(r.parts[0]!.normals).toBeInstanceOf(Int16Array)
  })

  it("lofts on the mesh with no note when the engine makes no exact body, and gives the reason quietly", async () => {
    const why = 'These profiles are not covered yet.'
    const sent: string[] = []
    const { engine } = standIn((op) => {
      // a body an earlier test left held is freed by the next replay that keeps bodies, through this engine
      if (op === 'brep.free') return { freed: true }
      sent.push(op)
      if (op === 'exact.ops') return { ops: ['sketch.loft'] }
      if (op === 'sketch.loft') return { mesh: { positions: [0, 0, 0, 10, 0, 0, 0, 10, 0], indices: [0, 1, 2] }, report: { watertight: true }, exact: { made: false, why } }
      throw new Error(`unexpected ${op}`)
    })
    const p = nativeProvider(engine)
    const profiles = [{ loops: [] }, { frame: { origin: [0, 0, 20], normal: [0, 0, 1], u: [1, 0, 0], v: [0, 1, 0] }, loops: [] }]
    const step = { id: 'loft-3', part: 0, transform: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1], params: { op: 'sketch.loft', profiles, operation: 'new', name: 'Hull' } }
    const r = await p.call<{ parts: { normals?: Int16Array }[]; status: unknown[]; exactFellBack?: string[]; exactLoftsQuiet?: unknown }>('history.replay', { history: { version: HISTORY_VERSION, base: [], steps: [step] } })
    expect(r.status).toEqual([{ state: 'done' }])
    expect(r.exactFellBack).toBeUndefined()
    expect(r.exactLoftsQuiet).toEqual([{ step: 'loft-3', why }])
    expect(sent).toEqual(['exact.ops', 'sketch.loft'])
    expect('normals' in r.parts[0]!).toBe(false)
  })
})

// --- a design tool's answer on the native provider: whether the body its replay made is exact

/** A 20 by 10 mm block's section at height z, in the bed's directions. */
const blockAt = (z: number) => ({ frame: { origin: [0, 0, z], normal: [0, 0, 1], u: [1, 0, 0], v: [0, 1, 0] }, loops: [{ points: [[-10, -5], [10, -5], [10, 5], [-10, 5]] }] })
/** A section with an arc beside a spline at height z, which the kernel does not loft exactly yet. */
const curvedAt = (z: number) => ({ frame: { origin: [0, 0, z], normal: [0, 0, 1], u: [1, 0, 0], v: [0, 1, 0] }, loops: [{ start: [-10, -5], segments: [{ type: 'line', to: [10, -5] }, { type: 'arc', to: [10, 5], center: [10, 0], sweepDeg: 180 }, { type: 'spline', points: [[0, 8]], to: [-10, 5] }, { type: 'line', to: [-10, -5] }] }] })

/** The design tools on the app's design host, with the geometry calls going to `p`, run as a client calls them. */
function toolsOnPlate(p: ReturnType<typeof nativeProvider>) {
  setGeomProvider(p)
  forgetWaiting()
  set({ plate: [], selection: null, selectedIds: [], historyEdit: null, bed: { ...get().bed, widthMm: 256, depthMm: 256, heightMm: 256 } })
  const handle = (name: string) => ({ id: name, hash: name, name, triangles: 2, bboxMm: [10, 10, 20] as [number, number, number], openEdges: 0, parts: [] })
  const tools = new Map(designToolset(appDesignHost({ loadParts: async (name: string, _parts: MeshPart[]) => handle(name) }), {}, {}).map((t) => [t.name, t]))
  return async (name: string, input: Record<string, unknown>): Promise<{ summary: string; output: Record<string, unknown> }> => {
    const tool = tools.get(name)!
    const out = await tool.run(tool.input.parse(input) as never, {} as never)
    return { summary: out.summary, output: out.output as Record<string, unknown> }
  }
}

describe("native provider: a design tool's answer", () => {
  const why = 'These sections have curved sides, which an exact loft cannot follow yet.'
  /** A stand-in that lofts an exact body (`made`) or today's mesh loft with the engine's sentence. */
  const lofting = (made: boolean) =>
    standIn((op) => {
      if (op === 'exact.ops') return { ops: ['sketch.loft'] }
      if (op === 'sketch.loft' && made) return { mesh: { positions: [], indices: [] }, report: { watertight: true }, body: FIRST, bodyKeys: [7, 8] }
      if (op === 'sketch.loft') return { mesh: { positions: [0, 0, 0, 10, 0, 0, 0, 10, 0, 0, 0, 20], indices: [0, 1, 2, 0, 1, 3] }, report: { watertight: true }, exact: { made: false, why } }
      if (op === 'brep.tessellate') return { frame: answerFrame({ id: 1, result: solidAnswer() }, solidBuffers().buffers) }
      if (op === 'brep.free') return { freed: true }
      throw new Error(`unexpected ${op}`)
    })
  const loft = async (made: boolean) => {
    const run = toolsOnPlate(nativeProvider(lofting(made).engine))
    const design = String((await run('design.new', { name: 'Block' })).output['design'])
    return run('geom.loft', { design, profiles: [blockAt(0), blockAt(15)], operation: 'new' })
  }

  it('says exact when the replay made the lofted body an exact solid', async () => {
    const out = await loft(true)
    expect(out.output['exact']).toBe(true)
    expect((out.output['parts'] as Record<string, unknown>[]).map((p) => 'mesh' in p)).toEqual([false])
  })

  it('says not exact when the engine made no body, with no note, as before', async () => {
    const out = await loft(false)
    expect(out.output['exact']).toBe(false)
    expect((out.output['parts'] as Record<string, unknown>[]).map((p) => 'mesh' in p)).toEqual([false])
    expect(out.summary).not.toContain(why.replace(/\.$/, ''))
  })

  it("says not exact with the engine's sentence when exact solids are asked for too", async () => {
    set({ settingsMode: 'developer' })
    vi.stubGlobal('localStorage', { getItem: (k: string) => (k === 'sx.exactSolids' ? '1' : null), setItem: () => {}, removeItem: () => {} })
    vi.spyOn(console, 'warn').mockImplementation(() => {})
    try {
      const out = await loft(false)
      expect(out.output['exact']).toBe(false)
      expect(out.summary).toContain(why.replace(/\.$/, ''))
      expect((out.output['lastStep'] as { note?: string }).note).toBe(why)
    } finally {
      set({ settingsMode: 'simple' })
      vi.restoreAllMocks()
    }
  })
})

// --- the real engine in a process of its own

const serveBin = process.env['SLICERX_GEOM_SERVE_BIN']
const serveArgs = JSON.parse(process.env['SLICERX_GEOM_SERVE_ARGS'] ?? '[]') as string[]
// sx-geom with the exact kernel, run once per call (cad-exact-native.test.ts)
const onceBin = process.env['SLICERX_SX_GEOM_BIN']
const HELLO = Buffer.from('SXGEOM1\n')

/**
 * The engine's serve loop as a process, the way the desktop app runs it (geom_host.rs), with the time each call took: a
 * call for one process goes to no other. `killAt` kills each of the next `times` processes it starts with `signal`,
 * right after the `at`-th call to it is written, as a crash in the middle of that call.
 */
function processEngine(): NativeEngine & { times: { op: string; ms: number }[]; pid(): number | undefined; starts(): number; killAt(at: number, signal: NodeJS.Signals, times?: number): void; kill(signal: NodeJS.Signals): Promise<void> } {
  let child: ChildProcess | null = null
  let generation = 0
  let held: Buffer = Buffer.alloc(0)
  let hello = false
  let waiting: { resolve: (f: Uint8Array) => void; reject: (e: Error) => void } | null = null
  const times: { op: string; ms: number }[] = []
  const started = new Set<number>()
  let killer: { at: number; signal: NodeJS.Signals; times: number; seen: number; in: number } | null = null
  // a signal only to a process this engine started, and still the engine (its command line checked)
  const signal = (c: ChildProcess, sig: NodeJS.Signals) => {
    const pid = c.pid!
    const cmd = readFileSync(`/proc/${pid}/cmdline`, 'utf8').split('\0')
    if (!started.has(pid) || cmd[0] !== serveBin) throw new Error(`pid ${pid} is not the engine this test started: ${cmd.join(' ')}`)
    process.kill(pid, sig)
  }
  const take = () => {
    if (!hello) {
      const at = held.indexOf(HELLO)
      if (at < 0) return
      held = held.subarray(at + HELLO.length)
      hello = true
    }
    if (!waiting || held.length < 4) return
    let at = 4 + held.readUInt32LE(0)
    if (held.length < at + 4) return
    const n = held.readUInt32LE(at)
    at += 4
    for (let i = 0; i < n; i++) {
      if (held.length < at + 4) return
      at += 4 + held.readUInt32LE(at)
    }
    if (held.length < at) return
    const frame = new Uint8Array(held.subarray(0, at))
    held = held.subarray(at)
    const w = waiting
    waiting = null
    w.resolve(frame)
  }
  const start = () => {
    const c = spawn(serveBin!, serveArgs, { stdio: ['pipe', 'pipe', 'ignore'], env: { ...process.env, SX_GEOM_SERVE_CHILD: 'plain' } })
    started.add(c.pid!)
    c.stdin!.on('error', () => {})
    generation++
    held = Buffer.alloc(0)
    hello = false
    c.stdout!.on('data', (d: Buffer) => {
      held = held.length ? Buffer.concat([held, d]) : d
      take()
    })
    c.on('exit', (code) => {
      if (child === c) child = null
      waiting?.reject(new EngineEnded(code))
      waiting = null
    })
    return c
  }
  return {
    times,
    pid: () => child?.pid,
    starts: () => generation,
    killAt(at, sig, n = 1) {
      killer = { at, signal: sig, times: n, seen: 0, in: 0 }
    },
    async kill(sig) {
      const c = child
      if (!c) return
      await new Promise((resolve) => {
        c.once('exit', resolve)
        signal(c, sig)
      })
    },
    call(frame, forProcess = 0) {
      // its bodies went with that process: it goes to no other
      if (forProcess !== 0 && (child === null || forProcess !== generation)) return Promise.reject(new EngineEnded(null))
      child ??= start()
      const from = generation
      const op = decodeFrame(frame).answer['op'] as string
      const t = performance.now()
      return new Promise((resolve, reject) => {
        waiting = { resolve: (f) => (times.push({ op, ms: performance.now() - t }), resolve({ generation: from, frame: f })), reject }
        child!.stdin!.write(frame)
        if (killer && killer.times > 0) {
          if (killer.in !== from) killer = { ...killer, in: from, seen: 0 }
          if (++killer.seen === killer.at) {
            killer.times--
            signal(child!, killer.signal)
          }
        }
      })
    },
    async end() {
      const c = child
      child = null
      if (!c || c.exitCode !== null || c.signalCode !== null) return
      // gone before the next call starts another, so its exit is never taken for the next call's
      await new Promise((resolve) => {
        c.once('exit', resolve)
        c.kill()
      })
    },
  }
}

const T = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 100, 100, 0, 1]
const top = (z: number) => ({ origin: [100, 100, z] as [number, number, number], normal: [0, 0, 1] as [number, number, number], u: [1, 0, 0] as [number, number, number], v: [0, 1, 0] as [number, number, number] })

/** A 80 by 40 by 6 mm bracket foot with `n` steps: holes, bosses and a pull every few steps (cad-history-bench.test.ts). */
function bracket(n: number): History {
  let e: { parts: MeshPart[]; transform: number[]; history?: History } = { parts: [boxMesh(80, 40, 6)], transform: T }
  let pulls = 0
  for (let i = 0; i < n; i++) {
    const x = -36 + (i % 10) * 8
    const y = -16 + (Math.floor(i / 10) % 5) * 8
    let params: StepParams
    if (i % 5 === 4) params = { op: 'face.push', at: [140 + pulls++, 100, 3], normal: [1, 0, 0], distanceMm: 1 }
    else if (i % 2 === 0) params = { op: 'shape.extrude', frame: top(6), shape: { type: 'circle', diameterMm: 3 }, placement: { center: [x, y] }, spec: { distanceMm: 4, operation: 'cut' } }
    else params = { op: 'shape.extrude', frame: top(6), shape: { type: 'rectangle', widthMm: 4, heightMm: 3, cornerRadiusMm: 1 }, placement: { center: [x, y] }, spec: { distanceMm: 3, operation: 'join' } }
    e = { ...e, history: withStep(e, 0, params) }
  }
  return e.history!
}

type Replayed = { parts: { positions: ArrayLike<number>; indices: ArrayLike<number> }[]; status: { state: string }[] }

describe.skipIf(!serveBin)('native provider on the real engine', () => {
  it('answers a mesh call as the in-process engine does', async () => {
    const engine = processEngine()
    const p = nativeProvider(engine)
    try {
      const box = boxMesh(20, 10, 5)
      const r = await p.call<{ mesh: { positions: Float32Array; indices: Uint32Array }; report: { watertight: boolean } }>('repair', { mesh: { positions: box.positions, indices: box.indices }, meshOutput: 'raw' })
      expect(r.report.watertight).toBe(true)
      expect(r.mesh.indices.length).toBe(box.indices.length)
      await expect(p.call('no.such.op', {})).rejects.toThrow(/no\.such\.op/)
    } finally {
      await engine.end()
    }
  })

  it('replays a 20 step design with the same result as the WebAssembly engine', async () => {
    const engine = processEngine()
    const p = nativeProvider(engine)
    try {
      const h = bracket(20)
      const native = await p.call<Replayed>('history.replay', { history: h })
      expect(native.status.every((s) => s.state === 'done')).toBe(true)
      if (!liveEngine) return
      clearReplayCache()
      const g = await wasmGeom()
      const call: EngineCall = (op, r) => g.call(op, r)
      const wasm = (await replayHistory(call, { history: h })) as unknown as Replayed
      expect(native.parts.length).toBe(wasm.parts.length)
      for (const [i, part] of native.parts.entries()) {
        expect(Array.from(part.indices)).toEqual(Array.from(wasm.parts[i]!.indices))
        expect(Array.from(part.positions)).toEqual(Array.from(wasm.parts[i]!.positions))
      }
    } finally {
      await engine.end()
    }
  }, 120_000)

  it.skipIf(process.env['SX_NATIVE_KERNEL'] !== '1' || !onceBin)('joins flush onto an exact top as the engine run once per call does, and hands no mesh step an f64 point', async () => {
    vi.stubEnv('SX_BREP_DEV', '1')
    const engine = processEngine()
    const p = nativeProvider(engine)
    const viaApp: EngineCall = (op, r) => p.call(op, r)
    const viaOnce = geomEngine(onceBin!, 60_000) as EngineCall
    try {
      for (const d of FLUSH_JOINS) {
        clearReplayCache()
        const app = await replayHistory(f32Only(viaApp, 'app'), { history: d.history, exact: true }, { keepsBodies: true })
        clearReplayCache()
        const cli = await replayHistory(f32Only(viaOnce, 'once per call'), { history: d.history, exact: true })
        expect(app.status.map((x) => x.state), `${d.name}: ${JSON.stringify(app.status)}`).toEqual(['done', 'done'])
        expect(cli.status, d.name).toEqual(app.status)
        // the replay the app runs itself gives the same part
        clearReplayCache()
        const own = await p.call<Replayed>('history.replay', { history: d.history, exact: true })
        for (const r of [cli, own] as unknown as Replayed[]) {
          expect(Array.from(r.parts[0]!.indices), d.name).toEqual(Array.from(app.parts[0]!.indices))
          expect(Array.from(r.parts[0]!.positions), d.name).toEqual(Array.from(app.parts[0]!.positions))
        }
      }
    } finally {
      vi.unstubAllEnvs()
      await engine.end()
    }
  }, 120_000)

  it.skipIf(process.env['SX_NATIVE_KERNEL'] !== '1')('leaves no kernel body behind once the replays are dropped', async () => {
    const engine = processEngine()
    const p = nativeProvider(engine)
    try {
      for (let i = 0; i < 40; i++) {
        let e: { parts: MeshPart[]; transform: number[]; history?: History } = { parts: [], transform: T, history: { version: HISTORY_VERSION, base: [], steps: [], exact: true } }
        e = { ...e, history: withStep(e, 0, { op: 'shape.extrude', frame: top(0), shape: { type: 'rectangle', widthMm: 30 + i, heightMm: 10 }, placement: { center: [0, 0] }, spec: { distanceMm: 3, operation: 'new' } }, T, true) }
        e = { ...e, history: withStep(e, 0, { op: 'shape.extrude', frame: top(3), shape: { type: 'circle', diameterMm: 3 }, placement: { center: [5, 0] }, spec: { distanceMm: 3, operation: 'cut' } }, T, true) }
        const r = await p.call<Replayed>('history.replay', { history: e.history, exact: true })
        expect(r.status.every((s) => s.state === 'done'), JSON.stringify(r.status)).toBe(true)
      }
      const held = await p.call<{ bodies: number }>('brep.count', {})
      expect(held.bodies).toBeGreaterThan(0)
      // the design goes: what the page kept goes, and the next replay frees the bodies it held
      clearReplayCache()
      await p.call('history.replay', { history: { version: HISTORY_VERSION, base: [], steps: [], exact: true }, exact: true })
      expect(await p.call('brep.count', {})).toEqual({ bodies: 0 })
    } finally {
      await engine.end()
    }
  }, 120_000)

  it.skipIf(process.env['SX_NATIVE_KERNEL'] !== '1')("hands an exact loft's triangles to the page with the solid's own normals and faces", async () => {
    const engine = processEngine()
    const p = nativeProvider(engine)
    // a 20 by 10 mm block lofted 15 mm up: two flat caps and four flat sides
    const level = (z: number) => ({ frame: { origin: [0, 0, z], normal: [0, 0, 1], u: [1, 0, 0], v: [0, 1, 0] }, loops: [{ points: [[-10, -5], [10, -5], [10, 5], [-10, 5]] }] })
    const profiles = [level(0), level(15)]
    // the ask cad-history makes for a new lofted body in a replay that keeps bodies (replay.ts)
    const ask = { profiles, operation: 'new', exact: true, withKeys: true, keySalt: 77 }
    const step = { id: 'loft-1', part: 0, transform: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1], params: { op: 'sketch.loft', profiles, operation: 'new', name: 'Block' } }
    const replay = { history: { version: HISTORY_VERSION, base: [], steps: [step], exact: true }, exact: true }
    type Part = { positions: ArrayLike<number>; indices: ArrayLike<number>; normals?: Int16Array; faces?: { ids: ArrayLike<number>; table: { kind: string }[]; keys?: number[] } }
    const lines: string[] = []
    try {
      expect((await p.call<{ ops: string[] }>('exact.ops', {})).ops).toContain('sketch.loft')
      const made = await p.call<{ body?: number; bodyKeys?: number[] }>('sketch.loft', ask)
      expect(typeof made.body).toBe('number')
      expect(made.bodyKeys).toHaveLength(6)
      for (const chordMm of [0.01, 0.002, 0.0005]) {
        const t = await p.call<Solid & { faces: { table: { kind: string; normal?: number[] }[]; keys?: number[] } }>('brep.tessellate', { body: made.body, chordMm })
        expect(t.positions).toBeInstanceOf(Float32Array)
        expect(t.indices).toBeInstanceOf(Uint32Array)
        const triangles = t.indices.length / 3
        expect(Number.isInteger(triangles) && triangles >= 12).toBe(true)
        expect(t.normals).toBeInstanceOf(Int16Array)
        expect(t.normals).toHaveLength(triangles * 6)
        expect(t.faceIds).toBeInstanceOf(Uint32Array)
        expect(t.faceIds).toHaveLength(triangles)
        const table = t.faces.table
        expect(table).toHaveLength(6)
        expect(t.faces.keys).toEqual(made.bodyKeys)
        // every triangle on a face of the table, and every face with triangles
        expect([...t.faceIds!].every((f) => f < table.length)).toBe(true)
        expect(new Set(t.faceIds).size).toBe(table.length)
        // each corner's normal is unit length and lies along its flat face's own normal, which the winding gives
        const n = [0, 0, 0]
        const at = (i: number, k: number) => t.positions[3 * t.indices[i]! + k]!
        let caps = 0
        for (let tri = 0; tri < triangles; tri++) {
          const e1 = [0, 1, 2].map((k) => at(3 * tri + 1, k) - at(3 * tri, k))
          const e2 = [0, 1, 2].map((k) => at(3 * tri + 2, k) - at(3 * tri, k))
          const c = [e1[1]! * e2[2]! - e1[2]! * e2[1]!, e1[2]! * e2[0]! - e1[0]! * e2[2]!, e1[0]! * e2[1]! - e1[1]! * e2[0]!]
          const len = Math.hypot(c[0]!, c[1]!, c[2]!)
          if (Math.abs(c[2]! / len) > 0.999) caps++
          for (let corner = 0; corner < 3; corner++) {
            expect(unpackNormal(t.normals!, 6 * tri + 2 * corner, n, 0)).toBe(true)
            expect(Math.abs(Math.hypot(n[0]!, n[1]!, n[2]!) - 1)).toBeLessThan(1e-6)
            const cos = (n[0]! * c[0]! + n[1]! * c[1]! + n[2]! * c[2]!) / len
            // the pack holds a direction to about 1e-4 radians
            expect(Math.acos(Math.min(1, cos))).toBeLessThan(1e-3)
          }
        }
        expect(caps).toBeGreaterThanOrEqual(4)
        const read = (a: ArrayBufferView) => (a.byteLength < a.buffer.byteLength ? 'in place' : 'copied')
        lines.push(`chordMm ${chordMm}: ${triangles} triangles, normals ${read(t.normals!)} at frame byte ${t.normals!.byteOffset}, face ids ${read(t.faceIds!)} at ${t.faceIds!.byteOffset}`)
      }

      // through a replay, as the app runs one: the part keeps the normals and the faces' keys
      const first = await p.call<{ parts: Part[]; status: { state: string }[]; exactFellBack?: string[] }>('history.replay', replay)
      expect(first.status).toEqual([{ state: 'done' }])
      expect(first.exactFellBack).toBeUndefined()
      expect(first.parts[0]!.normals).toHaveLength(first.parts[0]!.indices.length * 2)
      expect(first.parts[0]!.faces!.keys).toHaveLength(6)

      // the process ends: its body number is never sent to the next one, and a replay there makes its own
      await engine.end()
      await expect(p.call('brep.tessellate', { body: made.body })).rejects.toThrow('The geometry engine stopped on an internal error: the engine process ended')
      const again = await p.call<{ body?: number }>('sketch.loft', ask)
      expect(typeof again.body).toBe('number')
      expect(again.body).not.toBe(made.body)
      const second = await p.call<{ parts: Part[]; status: { state: string }[] }>('history.replay', replay)
      expect(second.status).toEqual([{ state: 'done' }])
      expect(second.parts[0]!.normals).toHaveLength(second.parts[0]!.indices.length * 2)
      expect(Array.from(second.parts[0]!.normals!)).toEqual(Array.from(first.parts[0]!.normals!))
      expect(second.parts[0]!.faces!.keys).toEqual(first.parts[0]!.faces!.keys)
    } finally {
      await engine.end()
    }
    console.log(lines.join('\n'))
  }, 120_000)

  it.skipIf(process.env['SX_NATIVE_KERNEL'] !== '1')('makes new lofted bodies exact in a replay without exact solids, a round one too, and one with an arc beside a spline on the mesh with no note', async () => {
    const engine = processEngine()
    const p = nativeProvider(engine)
    type Part = { indices: ArrayLike<number>; normals?: Int16Array; faces?: { keys?: number[] } }
    type Out = { parts: Part[]; status: unknown[]; exactFellBack?: string[]; exactLoftsQuiet?: { step: string; why: string }[]; meshParts?: number[] }
    const level = (z: number, loops: unknown[]) => ({ frame: { origin: [0, 0, z], normal: [0, 0, 1], u: [1, 0, 0], v: [0, 1, 0] }, loops })
    const loft = (id: string, loops: unknown[]) => ({ id, part: 0, transform: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1], params: { op: 'sketch.loft', profiles: [level(0, loops), level(15, loops)], operation: 'new', name: 'Block' } })
    try {
      // a 20 by 10 mm block lofted 15 mm up, asked as the app asks: no exact solids, no exact design
      const block = await p.call<Out>('history.replay', { history: { version: HISTORY_VERSION, base: [], steps: [loft('loft-1', [{ points: [[-10, -5], [10, -5], [10, 5], [-10, 5]] }])] } })
      expect(block.status).toEqual([{ state: 'done' }])
      expect(block.exactFellBack).toBeUndefined()
      expect(block.exactLoftsQuiet).toBeUndefined()
      expect(block.parts[0]!.normals).toHaveLength(block.parts[0]!.indices.length * 2)
      expect(block.parts[0]!.faces!.keys).toHaveLength(6)
      expect(block.meshParts).toEqual([])
      // one whole circle on every profile lofts exact too: its side and two caps
      const round = await p.call<Out>('history.replay', { history: { version: HISTORY_VERSION, base: [], steps: [loft('loft-2', [{ type: 'circle', center: [0, 0], diameterMm: 10 }])] } })
      expect(round.status).toEqual([{ state: 'done' }])
      expect(round.exactFellBack).toBeUndefined()
      expect(round.exactLoftsQuiet).toBeUndefined()
      expect(round.parts[0]!.normals).toHaveLength(round.parts[0]!.indices.length * 2)
      expect(round.parts[0]!.faces!.keys).toHaveLength(3)
      expect(round.meshParts).toEqual([])
      // a section with an arc beside a spline, which the kernel does not loft exactly yet: today's mesh loft, no note,
      // the engine's reason kept quietly
      const slotted = { start: [-10, -5], segments: [{ type: 'line', to: [10, -5] }, { type: 'arc', to: [10, 5], center: [10, 0], sweepDeg: 180 }, { type: 'spline', points: [[0, 8]], to: [-10, 5] }, { type: 'line', to: [-10, -5] }] }
      const curved = await p.call<Out>('history.replay', { history: { version: HISTORY_VERSION, base: [], steps: [loft('loft-3', [slotted])] } })
      expect(curved.status).toEqual([{ state: 'done' }])
      expect(curved.exactFellBack).toBeUndefined()
      expect(curved.exactLoftsQuiet).toHaveLength(1)
      expect(curved.exactLoftsQuiet![0]!.step).toBe('loft-3')
      expect(curved.exactLoftsQuiet![0]!.why.length).toBeGreaterThan(0)
      expect('normals' in curved.parts[0]!).toBe(false)
      expect(curved.meshParts).toEqual([0])
    } finally {
      await engine.end()
    }
  }, 120_000)

  it.skipIf(process.env['SX_NATIVE_KERNEL'] !== '1')("says in a loft's answer whether the body it made is exact", async () => {
    const engine = processEngine()
    try {
      const run = toolsOnPlate(nativeProvider(engine))
      const block = String((await run('design.new', { name: 'Block' })).output['design'])
      expect((await run('geom.loft', { design: block, profiles: [blockAt(0), blockAt(15)], operation: 'new' })).output['exact']).toBe(true)
      const curved = String((await run('design.new', { name: 'Curved' })).output['design'])
      expect((await run('geom.loft', { design: curved, profiles: [curvedAt(0), curvedAt(15)], operation: 'new' })).output['exact']).toBe(false)
    } finally {
      await engine.end()
    }
  }, 120_000)

  it.skipIf(process.env['SX_NATIVE_BENCH'] !== '1')('times a replay and a million-triangle call', async () => {
    const engine = processEngine()
    const p = nativeProvider(engine)
    const rows: string[] = []
    try {
      for (const n of [5, 20, 50]) {
        const h = bracket(n)
        clearReplayCache()
        await p.call('history.replay', { history: h })
        clearReplayCache()
        engine.times.length = 0
        const t = performance.now()
        await p.call('history.replay', { history: h })
        const total = performance.now() - t
        const inEngine = engine.times.reduce((s, x) => s + x.ms, 0)
        rows.push(`native replay of ${n} steps: ${total.toFixed(0)} ms, ${(total / n).toFixed(1)} ms a step, ${inEngine.toFixed(0)} ms waiting on ${engine.times.length} engine calls, ${(total - inEngine).toFixed(0)} ms on this thread`)
        if (liveEngine) {
          const g = await wasmGeom()
          const call: EngineCall = (op, r) => g.call(op, r)
          clearReplayCache()
          await replayHistory(call, { history: h })
          clearReplayCache()
          const w = performance.now()
          await replayHistory(call, { history: h })
          const wasm = performance.now() - w
          rows.push(`WebAssembly replay of ${n} steps in process: ${wasm.toFixed(0)} ms, ${(wasm / n).toFixed(1)} ms a step`)
        }
      }
      // about a million triangles: a grid of 708 by 708 squares
      const g = 708
      const positions = new Float32Array((g + 1) * (g + 1) * 3)
      for (let y = 0, k = 0; y <= g; y++) for (let x = 0; x <= g; x++, k += 3) positions.set([x * 0.1, y * 0.1, ((x * 7 + y * 13) % 5) * 0.01], k)
      const indices = new Uint32Array(g * g * 6)
      for (let y = 0, k = 0; y < g; y++) for (let x = 0; x < g; x++, k += 6) {
        const a = y * (g + 1) + x
        indices.set([a, a + 1, a + g + 2, a, a + g + 2, a + g + 1], k)
      }
      for (const op of ['info', 'repair']) {
        const ms: number[] = []
        for (let i = 0; i < 5; i++) {
          const t = performance.now()
          await p.call(op, { mesh: { positions, indices }, ...(op === 'repair' ? { meshOutput: 'raw' } : {}) })
          ms.push(performance.now() - t)
        }
        ms.sort((a, b) => a - b)
        rows.push(`${op} of ${indices.length / 3} triangles through the provider and the pipe: ${ms[2]!.toFixed(0)} ms (median of 5)`)
      }
    } finally {
      await engine.end()
    }
    console.log(rows.join('\n'))
  }, 600_000)
})

// --- the real engine's process killed under a replay and between replays, as a crash in the kernel ends it

const slab = (z: number) => ({ frame: { origin: [0, 0, z], normal: [0, 0, 1], u: [1, 0, 0], v: [0, 1, 0] }, loops: [{ points: [[-10, -5], [10, -5], [10, 5], [-10, 5]] }] })
const plane = (z: number) => ({ origin: [0, 0, z] as [number, number, number], normal: [0, 0, 1] as [number, number, number], u: [1, 0, 0] as [number, number, number], v: [0, 1, 0] as [number, number, number] })
const I = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
const cutAt = (id: string, z: number, x: number, d: number) => ({ id, part: 0, transform: I, params: { op: 'shape.extrude', frame: plane(z), shape: { type: 'circle', diameterMm: d }, placement: { center: [x, 0] }, spec: { distanceMm: 3, operation: 'cut' } } })
const joinAt = (id: string, z: number, x: number) => ({ id, part: 0, transform: I, params: { op: 'shape.extrude', frame: plane(z), shape: { type: 'rectangle', widthMm: 4, heightMm: 3 }, placement: { center: [x, 0] }, spec: { distanceMm: 3, operation: 'join' } } })
/** A box with two cuts and a join, every step on the kernel's bodies; `more` adds a cut. */
const exactBlock = (more = false) => ({ history: { version: HISTORY_VERSION, base: [], exact: true, steps: [{ id: 'box', part: 0, transform: I, params: { op: 'shape.extrude', frame: plane(0), shape: { type: 'rectangle', widthMm: 30, heightMm: 10 }, placement: { center: [0, 0] }, spec: { distanceMm: 3, operation: 'new' } } }, cutAt('cut-1', 3, 5, 3), joinAt('join-1', 3, -5), cutAt('cut-2', 3, 10, 2), ...(more ? [cutAt('cut-3', 3, -10, 2)] : [])] }, exact: true })
/** As the app asks by default: a lofted body, which the replay makes exact, then a cut and a join on it. */
const loftedBlock = (more = false) => ({ history: { version: HISTORY_VERSION, base: [], steps: [{ id: 'loft', part: 0, transform: I, params: { op: 'sketch.loft', profiles: [slab(0), slab(15)], operation: 'new', name: 'Block' } }, cutAt('cut-1', 15, 3, 3), joinAt('join-1', 15, -5), ...(more ? [cutAt('cut-2', 15, 7, 2)] : [])] } })

type Made = { parts: { positions: ArrayLike<number>; indices: ArrayLike<number>; normals?: ArrayLike<number>; faces?: { keys?: number[] } }[]; status: { state: string; message?: string }[] }
/** What a person gets of a replay: each step's state and each part's triangles, normals and face keys. */
const outcome = (r: Made) => ({ status: r.status, parts: r.parts.map((p) => ({ positions: Array.from(p.positions), indices: Array.from(p.indices), normals: Array.from(p.normals ?? []), keys: p.faces?.keys ?? [] })) })

/** The replay of `ask` on a fresh process, as it comes when nothing goes wrong. */
async function untouched(ask: unknown): Promise<ReturnType<typeof outcome>> {
  clearReplayCache()
  const engine = processEngine()
  try {
    return outcome(await nativeProvider(engine).call<Made>('history.replay', ask))
  } finally {
    await engine.end()
    clearReplayCache()
  }
}

const CRASH = 'The geometry engine stopped on an internal error: the engine process ended'

describe.skipIf(!serveBin || process.env['SX_NATIVE_KERNEL'] !== '1' || !existsSync('/proc/self/cmdline'))('native provider on the real engine, its process killed', () => {
  for (const [name, design] of [['every step on kernel bodies', exactBlock], ['a lofted body', loftedBlock]] as const) {
    for (const signal of ['SIGKILL', 'SIGABRT'] as const) {
      it(`replays ${name} once more from its history when ${signal} ends the process under a step, and gives the same design`, async () => {
        const want = await untouched(design())
        const engine = processEngine()
        const p = nativeProvider(engine)
        try {
          engine.killAt(3, signal)
          const got = await p.call<Made>('history.replay', design())
          expect(outcome(got)).toEqual(want)
          expect(engine.starts()).toBe(2)
        } finally {
          await engine.end()
        }
      }, 120_000)
    }
  }

  it("gives the crash's words when the process is killed under the same step again", async () => {
    const engine = processEngine()
    const p = nativeProvider(engine)
    try {
      engine.killAt(3, 'SIGKILL', 2)
      const e = (await p.call('history.replay', exactBlock()).catch((x: unknown) => x)) as Error
      expect(e.message).toBe(CRASH)
      // run once more, no more: two processes
      expect(engine.starts()).toBe(2)
      // and the next replay, on a process left alone, goes through
      expect((await p.call<Made>('history.replay', exactBlock())).status.every((s) => s.state === 'done')).toBe(true)
    } finally {
      await engine.end()
    }
  }, 120_000)

  for (const [name, design] of [['every step on kernel bodies', exactBlock], ['a lofted body', loftedBlock]] as const) {
    it(`makes the next step of ${name} when the process was killed between steps`, async () => {
      const want = await untouched(design(true))
      const engine = processEngine()
      const p = nativeProvider(engine)
      try {
        expect((await p.call<Made>('history.replay', design())).status.every((s) => s.state === 'done')).toBe(true)
        await engine.kill('SIGKILL')
        expect(outcome(await p.call<Made>('history.replay', design(true)))).toEqual(want)
      } finally {
        await engine.end()
      }
    }, 120_000)
  }
})

// --- a saved design that must stay exact, opened and edited (a lofted body cut by a plane,
// a second lofted body subtracted from it)

/** A lofted block cut by a tilted plane at `cutZ`, with a lofted pocket subtracted from it, as a design that must stay exact. */
const caseHistory = (cutZ: number): History => ({
  version: HISTORY_VERSION,
  base: [],
  exact: true,
  steps: [
    { id: 'outside', part: 0, transform: I, params: { op: 'sketch.loft', profiles: [slab(0), slab(15)], operation: 'new', name: 'Outside' } as StepParams },
    { id: 'trim', part: 0, transform: I, params: { op: 'plane.cut', plane: { point: [0, 0, cutZ], normal: [0, -0.1, 0.995] }, keep: 'below' } },
    { id: 'pocket', part: 1, transform: I, params: { op: 'sketch.loft', profiles: [{ ...slab(4), loops: [{ points: [[-4, -2], [4, -2], [4, 2], [-4, 2]] }] }, { ...slab(20), loops: [{ points: [[-4, -2], [4, -2], [4, 2], [-4, 2]] }] }], operation: 'new', name: 'Pocket' } as StepParams },
    { id: 'hollow', part: 0, transform: I, params: { op: 'boolean', kind: 'difference', with: [1] } },
  ],
})

describe.skipIf(!serveBin || process.env['SX_NATIVE_KERNEL'] !== '1')('a saved exact design opened and edited on the real engine', () => {
  afterEach(() => {
    set({ plate: [], settingsMode: 'simple', historyEdit: null })
    readProjectsWithGeom(true)
  })

  it('opens with its required exact history and no replay, and an edit of an early step replays every step on exact solids', async () => {
    vi.stubGlobal('localStorage', { getItem: (k: string) => (k === 'sx.exactSolids' ? '1' : null), setItem: () => {}, removeItem: () => {} })
    // the project's model is read on the page here, so this test reads it with the page's XML reader
    vi.stubGlobal('DOMParser', new JSDOM().window.DOMParser)
    set({ settingsMode: 'developer' })
    readProjectsWithGeom(false)
    const engine = processEngine()
    // each engine call as it reached the process, with exact on the ones that asked for an exact body
    const sent: string[] = []
    const watched: NativeEngine = {
      call(frame, forProcess) {
        const a = decodeFrame(frame).answer
        const req = a['request'] as Record<string, unknown> | undefined
        sent.push(`${a['op'] as string}${req?.['exact'] === true ? ' exact' : ''}`)
        return engine.call(frame, forProcess)
      },
      end: () => engine.end(),
    }
    setGeomProvider(nativeProvider(watched))
    const loader = { loadParts: async (name: string, parts: MeshPart[]) => ({ id: name, hash: name, name, triangles: parts.reduce((n, p) => n + p.indices.length / 3, 0), bboxMm: [20, 10, 15] as [number, number, number], openEdges: 0, parts: [] }) }
    try {
      // made in an earlier session and saved: its parts are the replay's, its history the design's
      const made = await runReplay({ history: caseHistory(12) })
      expect(made.status.map((s) => s.state)).toEqual(['done', 'done', 'done', 'done'])
      const saved: PlateEntry = { id: 'case', name: 'Case', handle: await loader.loadParts('Case', made.parts.map(toPart)), parts: made.parts.map(toPart), colors: ['#bd93f9'], transform: I, history: caseHistory(12) }
      const bytes = writeProject({ plates: [{ id: 'p1', name: 'Plate 1', objects: [saved], settings: {} }], bed: { widthMm: 256, depthMm: 256 }, settings: { layer_height: '0.2' }, timeline: timelineOf([{ id: 'case', history: saved.history! }]) })
      // a new session: nothing kept from the one that made it
      await engine.end()
      clearReplayCache()
      sent.length = 0
      const replayed = lastReplay()
      const project = await readProject(bytes, { widthMm: 256, depthMm: 256 })
      const object = project.plates[0]!.objects[0]!
      const opened = project.histories.get(object.fileId)!
      expect(opened.exact).toBe(true)
      expect(project.timeline?.bodies.map((b) => b.exact)).toEqual([true])
      expect(opened.steps.map((s) => s.params.op)).toEqual(['sketch.loft', 'plane.cut', 'sketch.loft', 'boolean'])
      // opening keeps the saved mesh: no replay, no engine call, and the last replay the state shows is still the one before
      expect(sent).toEqual([])
      set({ plate: [{ ...saved, parts: object.parts, transform: object.transform, history: opened }] })
      expect(((appState(get())['plate'] as { objects: Record<string, unknown>[] }).objects[0])!['history']).toEqual({ steps: 4, exact: true })
      expect(lastReplay()).toEqual(replayed)

      // the plane cut moved down: every step runs again, each on the kernel, none on the mesh
      await applyHistory(loader, 'case', { ...opened, steps: opened.steps.map((s, i) => (i === 1 ? caseHistory(9).steps[1]! : s)) })
      expect(sent.filter((o) => o.startsWith('sketch.loft'))).toEqual(['sketch.loft exact', 'sketch.loft exact'])
      expect(sent).toContain('brep.cut')
      expect(sent).toContain('brep.boolean')
      expect(sent.filter((o) => o === 'cut' || o === 'boolean')).toEqual([])
      const edited = get().plate[0]!
      expect(edited.history?.exact).toBe(true)
      expect(edited.history?.steps.every((s) => !s.broken && !s.note)).toBe(true)
      const top = Math.max(...edited.parts.flatMap((p) => Array.from(p.positions).filter((_, j) => j % 3 === 2)))
      expect(top).toBeLessThan(9.6)
      expect(top).toBeGreaterThan(8.4)
      expect(lastReplay()).toEqual({ exact: true, steps: 4, done: 4, broken: 0, fellBack: 0, meshLofts: 0 })
      expect((appState(get())['geometry'] as Record<string, unknown>)['lastReplay']).toEqual(lastReplay())

      // looking back to before the cut: the first loft comes from the edit just made, exact, with nothing new asked
      sent.length = 0
      const back = await runReplay({ history: edited.history!, before: 1 })
      expect(back.before?.length).toBe(1)
      expect(sent.filter((o) => o.startsWith('sketch.loft') || o === 'cut' || o === 'boolean')).toEqual([])
      expect(lastReplay()).toMatchObject({ exact: true, fellBack: 0, meshLofts: 0 })
    } finally {
      await engine.end()
    }
  }, 120_000)
})
