// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The design engine served for the whole server (geom-served.ts), against a stand-in sx-geom (served-engine.ts):
// one process for every call, bodies held there by number and named by that process, a process that stops never sent
// a number from before it, today's process per call for an sx-geom with no serve mode, and two tool calls at once on
// one served engine, where no body is freed while another replay still uses it. Then the engine process killed from
// outside, under a call and between steps: the call says it ended before it answered (only the server's own time limit
// says the deadline), and a design replays once more on a new process.
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { clearReplayCache } from '@slicerx/cad-history'
import { HELLO } from '@slicerx/cad-history/served'
import { geomEngine } from '../src/geom'
import { paintCodes, servedGeomEngine } from '../src/geom-served'
import { connect, data, text } from './helpers'
import { standInBin } from './served-engine'

const dirs: string[] = []
afterEach(() => {
  vi.unstubAllEnvs()
  clearReplayCache()
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true })
})

/** A stand-in sx-geom and the log of what reached it. */
function setUp() {
  const dir = mkdtempSync(join(tmpdir(), 'sx-geom-served-'))
  dirs.push(dir)
  const log = join(dir, 'calls.jsonl')
  vi.stubEnv('SX_STANDIN_LOG', log)
  const read = (): { pid: number; op?: string; body?: unknown; asText?: boolean; freed?: number; slow?: string; panic?: boolean }[] => {
    try {
      return readFileSync(log, 'utf8').trim().split('\n').filter(Boolean).map((l) => JSON.parse(l))
    } catch {
      return []
    }
  }
  return { bin: standInBin(dir), read, dir }
}

const PER_PROCESS = 2 ** 32

describe.skipIf(process.platform === 'win32')('the served design engine', () => {
  it('runs every call in one process and holds bodies there, named by that process', async () => {
    const { bin, read } = setUp()
    const engine = servedGeomEngine(bin, { perCall: geomEngine(bin) })
    expect(await engine.keepsBodies()).toBe(true)
    const made = (await engine('brep.extrude', { withKeys: true, keySalt: 10 })) as { body: number; bodyKeys: number[] }
    expect(made.body).toBe(PER_PROCESS + 1)
    expect(made.bodyKeys).toEqual([11, 12, 13])
    const mesh = (await engine('brep.tessellate', { body: made.body })) as { faceIds: number[] }
    expect(mesh.faceIds).toEqual([0, 1, 2])
    // the engine saw its own number, from one process
    const calls = read().filter((c) => c.op)
    expect(calls.map((c) => [c.op, c.body])).toEqual([['brep.extrude', null], ['brep.tessellate', 1]])
    expect(new Set(calls.map((c) => c.pid)).size).toBe(1)
  }, 30_000)

  it('never sends a body of a process that stopped to the next one, and starts the next one for the next call', async () => {
    const { bin, read } = setUp()
    const engine = servedGeomEngine(bin, { perCall: geomEngine(bin) })
    const made = (await engine('brep.extrude', { withKeys: true })) as { body: number }
    await expect(engine('test.exit', {})).rejects.toThrow(/ended before it answered/)
    await expect(engine('brep.tessellate', { body: made.body })).rejects.toThrow(/named a body of an engine process that stopped/)
    expect(await engine('brep.free', { body: made.body })).toEqual({ freed: false })
    // the next call runs in a new process, whose bodies are named by it
    const next = (await engine('brep.extrude', { withKeys: true })) as { body: number }
    expect(next.body).toBe(2 * PER_PROCESS + 1)
    const calls = read().filter((c) => c.op)
    expect(calls.filter((c) => c.op === 'brep.tessellate' || c.op === 'brep.free')).toEqual([])
    expect(new Set(calls.map((c) => c.pid)).size).toBe(2)
  }, 30_000)

  it('reads no bytes of a process that ended into the next one, though they come after it has ended', async () => {
    const { bin, read } = setUp()
    // the late bytes come once the next process has said HELLO, and before its first answer is read
    vi.stubEnv('SX_STANDIN_LATE_MS', '200')
    const engine = servedGeomEngine(bin, { perCall: geomEngine(bin) })
    expect(await engine.keepsBodies()).toBe(true)
    await expect(engine('test.late', {})).rejects.toThrow(/ended before it answered/)
    expect(await engine.keepsBodies()).toBe(true)
    // the next process's answers, each its own, while the ended one's late bytes arrive
    for (let k = 1; k <= 3; k++) {
      const made = (await engine('brep.extrude', { withKeys: true })) as { body: number }
      expect(made.body).toBe(2 * PER_PROCESS + k)
      await new Promise((r) => setTimeout(r, 150))
    }
    // all three in the one process started after it
    const calls = read().filter((c) => c.op)
    expect(calls.map((c) => c.op)).toEqual(['brep.extrude', 'brep.extrude', 'brep.extrude'])
    expect(new Set(calls.map((c) => c.pid)).size).toBe(1)
  }, 30_000)

  it('holds no bodies while its process cannot start again, and refuses a call that holds one in plain words', async () => {
    const { bin, dir } = setUp()
    // the first probe and the first start serve; every later start never says HELLO
    vi.stubEnv('SX_STANDIN_SERVE_ONCE', join(dir, 'served'))
    const engine = servedGeomEngine(bin, { perCall: geomEngine(bin), helloMs: 1500 })
    expect(await engine.keepsBodies()).toBe(true)
    const made = (await engine('brep.extrude', { withKeys: true })) as { body: number }
    await expect(engine('test.exit', {})).rejects.toThrow(/ended before it answered/)
    // a replay that starts now is told no bodies are held: its calls go per call, as bodies of text
    expect(await engine.keepsBodies()).toBe(false)
    expect(await engine('brep.extrude', { save: true })).toEqual({ bodySmb: 'faces:3' })
    // a call of a replay told they are held is refused, not sent per call to fail there
    const stopped = 'The geometry engine stopped and did not start again, so this step did not run. Try it again.'
    await expect(engine('brep.extrude', { withKeys: true })).rejects.toThrow(stopped)
    await expect(engine('brep.tessellate', { body: made.body })).rejects.toThrow(stopped)
    expect(await engine('brep.free', { body: made.body })).toEqual({ freed: false })
  }, 60_000)

  it('runs an sx-geom with no serve mode once per call, as before, holding no bodies', async () => {
    const { bin, read } = setUp()
    vi.stubEnv('SX_STANDIN_NO_SERVE', '1')
    const engine = servedGeomEngine(bin, { perCall: geomEngine(bin), helloMs: 500 })
    expect(await engine.keepsBodies()).toBe(false)
    expect(await engine('brep.count', {})).toEqual({ bodies: 0 })
    expect(await engine('brep.extrude', { save: true })).toEqual({ bodySmb: 'faces:3' })
    const calls = read().filter((c) => c.op)
    // the one look at whether it serves (it takes `serve` as an operation and refuses it), then a process per call
    expect(calls.map((c) => c.op)).toEqual(['serve', 'brep.count', 'brep.extrude'])
    expect(new Set(calls.map((c) => c.pid)).size).toBe(3)
  }, 30_000)

  it('serves a binary that ends without HELLO when its input closes before it says it, as sx-geom serve could on a busy machine', async () => {
    const { bin, read } = setUp()
    vi.stubEnv('SX_STANDIN_EOF_FIRST', '1')
    const engine = servedGeomEngine(bin, { perCall: geomEngine(bin) })
    expect(await engine.keepsBodies()).toBe(true)
    const made = (await engine('brep.extrude', { withKeys: true })) as { body: number }
    expect(made.body).toBe(PER_PROCESS + 1)
    expect(new Set(read().filter((c) => c.op).map((c) => c.pid)).size).toBe(1)
  }, 30_000)

  it('looks again when a look at whether it serves ends without a word, and serves', async () => {
    const { bin, dir } = setUp()
    const silent = join(dir, 'silent')
    writeFileSync(silent, '2')
    vi.stubEnv('SX_STANDIN_SILENT', silent)
    const engine = servedGeomEngine(bin, { perCall: geomEngine(bin) })
    expect(await engine.keepsBodies()).toBe(true)
    expect(readFileSync(silent, 'utf8')).toBe('0')
    const made = (await engine('brep.extrude', { withKeys: true })) as { body: number }
    expect(made.body).toBe(PER_PROCESS + 1)
  }, 30_000)

  it('is never left once per call for life by looks that end without a word: that call runs per call, and the next one looks again', async () => {
    const { bin, dir, read } = setUp()
    const silent = join(dir, 'silent')
    // three silent looks for the first ask, three more for the call after it
    writeFileSync(silent, '6')
    vi.stubEnv('SX_STANDIN_SILENT', silent)
    const engine = servedGeomEngine(bin, { perCall: geomEngine(bin) })
    expect(await engine.keepsBodies()).toBe(false)
    // while it is undecided a call is answered as one per call is, so a replay cannot take it for served: the same
    // answer as the engine run once per call, its body not named by a served process
    const perCall = await geomEngine(bin)('brep.extrude', { withKeys: true })
    const undecided = (await engine('brep.extrude', { withKeys: true })) as { body: number }
    expect(undecided).toEqual(perCall)
    expect(undecided.body).toBeLessThan(PER_PROCESS)
    expect(readFileSync(silent, 'utf8')).toBe('0')
    // the binary answers now: the server serves it, and names its bodies by its process
    expect(await engine.keepsBodies()).toBe(true)
    const made = (await engine('brep.extrude', { withKeys: true })) as { body: number }
    expect(made.body).toBe(PER_PROCESS + 1)
    const calls = read().filter((c) => c.op)
    expect(calls.map((c) => c.op)).toEqual(['brep.extrude', 'brep.extrude', 'brep.extrude'])
    expect(new Set(calls.map((c) => c.pid)).size).toBe(3)
  }, 30_000)

  it('starts a binary served with the arguments it is given, as the desktop app takes --sx-geom-engine', async () => {
    const { bin, read } = setUp()
    const engine = servedGeomEngine(bin, { args: ['--sx-geom-engine'], perCall: geomEngine(bin) })
    expect(await engine.keepsBodies()).toBe(true)
    const made = (await engine('brep.extrude', { withKeys: true })) as { body: number }
    expect(made.body).toBe(PER_PROCESS + 1)
    expect(new Set(read().filter((c) => c.op).map((c) => c.pid)).size).toBe(1)
  })

  it('names a lofted body by the process that made it, as it names a kernel body, so later calls reach it', async () => {
    const { bin, read } = setUp()
    vi.stubEnv('SX_BREP_DEV', '1')
    const h = await connect({ sxGeomBin: bin })
    const created = await h.call('slicerx_design_new', { name: 'Lofted', exact: true })
    const design = data<{ output: { design: string } }>(created).output.design
    const section = (x: number, half: number) => ({ frame: { origin: [x, 0, 0], normal: [1, 0, 0], u: [0, 1, 0], v: [0, 0, 1] }, loops: [{ points: [[-half, 0], [half, 0], [half, 12], [-half, 12]] }] })
    const lofted = await h.call('slicerx_geom_loft', { design, profiles: [section(0, 4), section(40, 12)], name: 'Body' })
    expect(lofted.isError, text(lofted)).toBeFalsy()
    const calls = read().filter((c) => c.op)
    // the loft went to the engine as an exact one, and its body was then read there by number, in the same process
    expect(calls.map((c) => c.op)).toEqual(expect.arrayContaining(['sketch.loft', 'brep.tessellate']))
    expect(calls.find((c) => c.op === 'brep.tessellate')?.body).toBe(1)
    expect(new Set(calls.map((c) => c.pid)).size).toBe(1)
  }, 30_000)

  it('takes two tool calls at once on one served engine, and frees no body another replay still uses', async () => {
    const { bin, read } = setUp()
    vi.stubEnv('SX_BREP_DEV', '1')
    const h = await connect({ sxGeomBin: bin })
    const ids: string[] = []
    for (const name of ['Left', 'Right']) {
      const created = await h.call('slicerx_design_new', { name, exact: true })
      expect(created.isError, text(created)).toBeFalsy()
      const design = data<{ output: { design: string } }>(created).output.design
      ids.push(design)
      const made = await h.call('slicerx_geom_extrude', { design, shape: { type: 'rectangle', widthMm: 30, heightMm: 10 }, placement: { center: [15, 5] }, distance_mm: 5 })
      expect(made.isError, text(made)).toBeFalsy()
    }
    const cut = (design: string, x: number) => h.call('slicerx_geom_extrude', { design, shape: { type: 'circle', diameterMm: 3 }, frame: { origin: [x, 5, 5], normal: [0, 0, 1] }, distance_mm: 5, operation: 'cut' })
    const both = await Promise.all(ids.flatMap((d) => [cut(d, 5), cut(d, 10)]))
    for (const r of both) expect(r.isError, text(r)).toBeFalsy()
    const lines = read()
    // one process, bodies by number only: no solid text went to the engine
    expect(new Set(lines.map((l) => l.pid)).size).toBe(1)
    expect(lines.filter((l) => l.op && l.asText)).toEqual([])
    // no call named a body after it was freed, and none was freed twice
    const freed = new Set<number>()
    for (const l of lines) {
      if (l.freed !== undefined) {
        expect(freed.has(l.freed)).toBe(false)
        freed.add(l.freed)
      } else if (typeof l.body === 'number') expect(freed.has(l.body)).toBe(false)
    }
  }, 60_000)
})

describe('a project read on a served engine', () => {
  it('reads each part\'s paint buffer as the per-call run prints it, layer by layer as [triangle, code] pairs', () => {
    // the engine's paint buffer (packages/geom/src/format/json.rs, paint): per layer a count, then triangle, length, code
    const bytes: number[] = []
    const u32 = (n: number) => bytes.push(n & 0xff, (n >> 8) & 0xff, (n >> 16) & 0xff, (n >>> 24) & 0xff)
    const entry = (t: number, code: string) => (u32(t), u32(code.length), bytes.push(...new TextEncoder().encode(code)))
    u32(2), entry(2, '7FC'), entry(3, '7FC')
    u32(1), entry(0, '4')
    u32(0), u32(0)
    const answer = { objects: [{ id: 1, parts: [{ name: 'Box', paint: { rawBytes: 0 } }, { name: 'Box 2', paint: null }] }] }
    expect(paintCodes(answer, [new Uint8Array(bytes)])).toEqual({
      objects: [{ id: 1, parts: [{ name: 'Box', paint: { color: [[2, '7FC'], [3, '7FC']], seam: [[0, '4']], support: [], fuzzy: [] } }, { name: 'Box 2', paint: null }] }],
    })
    expect(() => paintCodes({ paint: { rawBytes: 1 } }, [])).toThrow('The geometry engine named a buffer it did not send: 1')
  })
})

/** The stand-in process `pid` killed with `signal`, after checking it is still the stand-in this test's server started. */
function killStandIn(pid: number, signal: NodeJS.Signals): void {
  const cmd = readFileSync(`/proc/${pid}/cmdline`, 'utf8').split('\0').join(' ')
  if (!cmd.includes('served-engine-cli.ts')) throw new Error(`pid ${pid} is no longer the stand-in: ${cmd}`)
  process.kill(pid, signal)
}

const gone = async (pid: number) => {
  for (let i = 0; i < 200 && existsSync(`/proc/${pid}`) && !/\) Z /.test(readFileSync(`/proc/${pid}/stat`, 'utf8')); i++) await new Promise((r) => setTimeout(r, 25))
}

/** The log line `pick` finds, once the stand-in has written it. */
async function logged<T>(read: () => T[], pick: (l: T) => boolean): Promise<T> {
  for (let i = 0; i < 400; i++) {
    const l = read().find(pick)
    if (l) return l
    await new Promise((r) => setTimeout(r, 25))
  }
  throw new Error('the stand-in never logged it')
}

describe.skipIf(process.platform === 'win32' || !existsSync('/proc/self/cmdline'))('the served design engine killed from outside', () => {
  it('says a call killed while it runs ended before it answered, and only its own time limit says the deadline', async () => {
    const { bin, read, dir } = setUp()
    const slow = join(dir, 'slow')
    vi.stubEnv('SX_STANDIN_SLOW', slow)
    const engine = servedGeomEngine(bin, { perCall: geomEngine(bin) })
    expect(await engine.keepsBodies()).toBe(true)
    writeFileSync(slow, 'brep.extrude')
    const running = engine('brep.extrude', { withKeys: true }).catch((e: unknown) => e)
    const { pid } = await logged(read, (l) => l.slow === 'brep.extrude')
    killStandIn(pid, 'SIGKILL')
    const killed = (await running) as Error
    expect(killed.message).toBe('sx-geom brep.extrude ended before it answered (the engine process stopped). Retry the operation.')
    expect(killed.name).not.toBe('AbortError')
    expect(engine.stops()).toBe(1)
    // the next call runs on a new process
    expect(((await engine('brep.extrude', { withKeys: true })) as { body: number }).body).toBe(2 * 2 ** 32 + 1)

    // the server's own limit: the deadline, and no stop of the process's own
    const limited = servedGeomEngine(bin, { perCall: geomEngine(bin), timeoutMs: 500 })
    expect(await limited.keepsBodies()).toBe(true)
    writeFileSync(slow, 'brep.extrude')
    const late = (await limited('brep.extrude', { withKeys: true }).catch((e: unknown) => e)) as Error
    expect(late.message).toBe('sx-geom brep.extrude exceeded its execution deadline (500 ms). Retry the operation.')
    expect(late.name).toBe('AbortError')
    expect(limited.stops()).toBe(0)
  }, 60_000)

  it('makes the next step of a design whose engine process was killed between steps, on a new process', async () => {
    const { bin, read } = setUp()
    vi.stubEnv('SX_BREP_DEV', '1')
    const h = await connect({ sxGeomBin: bin })
    const created = await h.call('slicerx_design_new', { name: 'Block', exact: true })
    const design = data<{ output: { design: string } }>(created).output.design
    const box = await h.call('slicerx_geom_extrude', { design, shape: { type: 'rectangle', widthMm: 30, heightMm: 10 }, placement: { center: [15, 5] }, distance_mm: 5 })
    expect(box.isError, text(box)).toBeFalsy()
    const first = read().filter((l) => l.op).at(-1)!.pid
    killStandIn(first, 'SIGKILL')
    await gone(first)
    const cut = await h.call('slicerx_geom_extrude', { design, shape: { type: 'circle', diameterMm: 3 }, frame: { origin: [5, 5, 5], normal: [0, 0, 1] }, distance_mm: 5, operation: 'cut' })
    expect(cut.isError, text(cut)).toBeFalsy()
    // the cut ran with the design's whole history on the new process, and no call named a body of the killed one there
    const after = read().filter((l) => l.op && l.pid !== first)
    expect(after.length).toBeGreaterThan(0)
    expect(new Set(after.map((l) => l.pid)).size).toBe(1)
  }, 60_000)

  it('makes a step of a design whose engine process was killed while the step ran, on a new process', async () => {
    const { bin, read, dir } = setUp()
    const slow = join(dir, 'slow')
    vi.stubEnv('SX_BREP_DEV', '1')
    vi.stubEnv('SX_STANDIN_SLOW', slow)
    const h = await connect({ sxGeomBin: bin })
    const created = await h.call('slicerx_design_new', { name: 'Block', exact: true })
    const design = data<{ output: { design: string } }>(created).output.design
    const box = await h.call('slicerx_geom_extrude', { design, shape: { type: 'rectangle', widthMm: 30, heightMm: 10 }, placement: { center: [15, 5] }, distance_mm: 5 })
    expect(box.isError, text(box)).toBeFalsy()
    for (const signal of ['SIGKILL', 'SIGABRT'] as const) {
      writeFileSync(slow, 'brep.tessellate')
      const cutting = h.call('slicerx_geom_extrude', { design, shape: { type: 'circle', diameterMm: 3 }, frame: { origin: [signal === 'SIGKILL' ? 5 : 10, 5, 5], normal: [0, 0, 1] }, distance_mm: 5, operation: 'cut' })
      const { pid } = await logged(read, (l) => l.slow === 'brep.tessellate' && existsSync(`/proc/${l.pid}`))
      killStandIn(pid, signal)
      const cut = await cutting
      expect(cut.isError, `${signal}: ${text(cut)}`).toBeFalsy()
      expect(read().some((l) => l.op && l.pid !== pid && l.op === 'brep.extrude')).toBe(true)
    }
  }, 90_000)

  it('runs a step the engine answers with a panic once, and says the panic', async () => {
    const { bin, read } = setUp()
    vi.stubEnv('SX_BREP_DEV', '1')
    vi.stubEnv('SX_STANDIN_PANIC', 'brep.extrude')
    const h = await connect({ sxGeomBin: bin })
    const created = await h.call('slicerx_design_new', { name: 'Block', exact: true })
    const design = data<{ output: { design: string } }>(created).output.design
    const box = await h.call('slicerx_geom_extrude', { design, shape: { type: 'rectangle', widthMm: 30, heightMm: 10 }, placement: { center: [15, 5] }, distance_mm: 5 })
    expect(box.isError).toBe(true)
    expect(text(box)).toContain('boom at kernel.rs:1:1')
    expect(read().filter((l) => l.panic)).toHaveLength(1)
  }, 30_000)
})

/** An engine that sends each answer in the pieces the call names, after a frame nobody asked for beside its HELLO. */
const PIECES = `#!${process.execPath}
const frame = (o) => {
  const text = Buffer.from(JSON.stringify(o))
  const head = Buffer.alloc(4)
  head.writeUInt32LE(text.length)
  return Buffer.concat([head, text, Buffer.alloc(4)])
}
let got = Buffer.alloc(0)
process.stdout.write(Buffer.concat([Buffer.from(process.env.SX_TEST_HELLO), frame({ id: 0, result: 'stray' })]))
process.stdin.on('end', () => process.exit(0))
process.stdin.on('data', (d) => {
  got = Buffer.concat([got, d])
  while (got.length >= 4 && got.length >= 8 + got.readUInt32LE(0)) {
    const n = got.readUInt32LE(0)
    const { id, request } = JSON.parse(got.subarray(4, 4 + n))
    got = got.subarray(8 + n)
    const numbers = Array.from({ length: request.numbers }, (_, i) => (i * 7919 + request.numbers) % 100003)
    let out = frame({ id, result: { numbers } })
    const send = (k) => {
      if (!out.length) return
      const size = request.pieces[Math.min(k, request.pieces.length - 1)]
      process.stdout.write(out.subarray(0, size), () => setImmediate(send, k + 1))
      out = out.subarray(size)
    }
    send(0)
  }
})
`

describe.skipIf(process.platform === 'win32')('an answer in pieces', () => {
  it('reads the same whatever the pieces, big and small answers in turn, and drops a frame nobody asked for', async () => {
    const dir = mkdtempSync(join(tmpdir(), 'sx-geom-pieces-'))
    dirs.push(dir)
    const bin = join(dir, 'sx-geom')
    writeFileSync(bin, PIECES)
    chmodSync(bin, 0o755)
    vi.stubEnv('SX_TEST_HELLO', HELLO)
    const engine = servedGeomEngine(bin, { perCall: () => Promise.reject(new Error('not served')) })
    const one = Array.from({ length: 40 }, () => 1)
    for (const [numbers, pieces] of [
      [3, [1]],
      [600_000, [...one, 7, 7, 7, 65_536]],
      [5, [7]],
      [60_000, [65_536]],
      [600_000, [100_000, 3, 65_536]],
      [2, [4096]],
    ] as const) {
      const r = (await engine('test.pieces', { numbers, pieces })) as { numbers: number[] }
      expect(r.numbers).toHaveLength(numbers)
      expect(r.numbers.every((v, i) => v === (i * 7919 + numbers) % 100003)).toBe(true)
    }
    expect(engine.stops()).toBe(0)
  }, 60_000)
})
