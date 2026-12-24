// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Cloud slicing through the app's slicer: models the app loads reach the upload, and a cloud slice carries everything
// a local slice gets (options, per-object settings, volumes, brim ears), against the in-memory service stand-in.
import { describe, expect, it } from 'vitest'
import { isNoLocalEngine, type MeshHandle, type MeshPart, NO_LOCAL_ENGINE, readPreview, type SliceOptions, type SliceRequest, type SlicerHost } from '@slicerx/contracts'
import { createCloudClient } from '../src/client'
import { sha256Hex } from '../src/hash'
import { cloudRoutedSlicer, createCloudSlicer, encodeParts, lineStarts } from '../src/slicer-host'
import { MOCK_GCODE, mockCloudService, mockPlateGcode } from './mock-service'

/** A local slicer that hands out handles and records what it was asked to do. */
function fakeLocal() {
  let next = 1
  const released: string[] = []
  const sliced: SliceRequest[] = []
  const handle = (name: string): MeshHandle => ({ id: String(next++), hash: name, name, triangles: 1, bboxMm: [10, 10, 10], openEdges: 0, parts: [] })
  const local: SlicerHost = {
    loadModel: async (_data, name) => handle(name),
    loadParts: async (name) => handle(name),
    slice: async (req) => {
      sliced.push(req)
      throw new Error('the local engine was not meant to slice')
    },
    getPreview: async () => new ArrayBuffer(0),
    exportGcode: async () => ({ fileName: 'local.gcode', bytes: 0, sha256: '' }),
    // As the desktop shell does: it knows only its own slices.
    gcodeLineStarts: async (id) => {
      throw new Error(`the local slicer has no slice ${id}`)
    },
    gcodeBytes: async (id) => {
      throw new Error(`the local slicer has no slice ${id}`)
    },
    release: (id) => void released.push(id),
  }
  return { local, released, sliced }
}

const part = (name: string, size = 10): MeshPart => ({
  name,
  slot: 1,
  positions: new Float32Array([0, 0, 0, size, 0, 0, 0, size, 0, 0, 0, size]),
  indices: new Uint32Array([0, 2, 1, 0, 1, 3, 1, 2, 3, 0, 3, 2]),
})

const T = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 100, 100, 0, 1]
const plate = (objects: SliceRequest['plate']['objects']): SliceRequest['plate'] => ({ bed: { widthMm: 256, depthMm: 256, heightMm: 256 }, objects })

function setup(enabled = true, encode?: (parts: MeshPart[]) => Uint8Array) {
  const svc = mockCloudService()
  const { local, released, sliced } = fakeLocal()
  const client = createCloudClient({ baseUrl: 'http://cloud.test', credential: () => 'session-token', fetch: svc.fetch })
  const cloud = createCloudSlicer({ client, local, pollMs: 1, ...(encode ? { encodeParts: encode } : {}) })
  const slicer = cloudRoutedSlicer({ local, cloud, enabled: () => enabled })
  return { svc, slicer, cloud, released, sliced }
}

/** The plate check a report carries for a hit of the nozzle in a keep-out zone while `id` prints, as sx writes it. */
const hitOn = (id: string) => ({
  collisions: [{ kind: 'keep_out', severity: 'hit', part: 'nozzle', objectId: id, hitId: 'exclusion-area', damagedId: id, layer: 0, segment: 3, timeS: 12, lastLayer: 4, at: [5, 5, 0.2], point: [5, 5, 0.2], worstLayer: 0, worstPoint: [5, 5, 0.2], depthMm: 0, hitHeightMm: 0, contactMin: [2, 2, 0.2], contactMax: [8, 8, 1] }],
  collisionFixes: [{ kind: 'move_object', costS: 0, clears: [0], oneClick: false }],
  collisionPlate: { bed: [[0, 0], [256, 0], [256, 256], [0, 256]], objects: [{ id, name: 'Hook', hull: [[0, 0], [20, 0], [20, 20], [0, 20]] }], zones: [{ id: 'exclusion-area', outline: [[0, 0], [18, 0], [18, 28], [0, 28]] }] },
  primeTower: { x: 200, y: 200, width: 30, depth: 30, angle: 0, reason: 'kept', footprint: [198, 198, 232, 232] },
})

describe('cloud slicing through the app slicer', () => {
  it('turns down a local slice on the cloud slicer itself (a host with no engine of its own) before asking the service anything', async () => {
    const { svc, cloud } = setup()
    const body = await cloud.loadParts('Body', [part('Body')])
    const before = svc.calls.length
    const req: SliceRequest = { plate: plate([{ id: 'a', name: 'Body', mesh: body.id, transform: T }]), config: {} as never, options: { emitGcode: false, emitPreview: false } }
    const err = await cloud.slice(req, { local: true }).then(() => null, (e: unknown) => e)
    expect(isNoLocalEngine(err)).toBe(true)
    expect((err as Error).message).toBe(NO_LOCAL_ENGINE)
    expect(svc.calls.slice(before)).toEqual([])
    expect(svc.requests).toEqual([])
  })

  it('slices on this device a slice asked for locally, with cloud slicing on: no upload, no job, no quota', async () => {
    const { svc, slicer, sliced } = setup()
    const body = await slicer.loadParts('Body', [part('Body')])
    const before = svc.calls.length
    const req: SliceRequest = { plate: plate([{ id: 'a', name: 'Body', mesh: body.id, transform: T }]), config: {} as never, options: { emitGcode: false, emitPreview: false } }
    // The fake local engine refuses every slice, so reaching it shows where the slice went.
    await expect(slicer.slice(req, { local: true })).rejects.toThrow('the local engine was not meant to slice')
    expect(sliced).toEqual([req])
    expect(svc.calls.slice(before)).toEqual([])
    expect(svc.requests).toEqual([])
    // Without the flag, or with it false, the same request is a cloud job.
    await slicer.slice(req)
    expect(svc.requests).toHaveLength(1)
    await slicer.slice(req, { local: false })
    expect(svc.requests).toHaveLength(2)
    expect(sliced).toEqual([req])
  })

  it("keeps the service's warnings as written: any code, and the fields beyond code, message and layer", async () => {
    const { svc, slicer } = setup()
    const body = await slicer.loadParts('Body', [part('Body')])
    svc.warnings = [
      { code: 'objects_overlap', message: 'A overlaps B on layer 1.', layer: 0, objectId: 'a' },
      { code: 'long_bridge', message: 'bridge' },
      { code: 'brand_new_note', message: 'm' },
    ]
    const r = await slicer.slice({ plate: plate([{ id: 'a', name: 'Body', mesh: body.id, transform: T }]), config: {} as never })
    expect(r.warnings).toEqual(svc.warnings)
  })

  it('keeps the plate check the service sends: collisions, their fixes, the plate they are on and the tower', async () => {
    const { svc, slicer } = setup()
    const body = await slicer.loadParts('Body', [part('Body')])
    svc.extra = () => hitOn('a')
    const r = await slicer.slice({ plate: plate([{ id: 'a', name: 'Body', mesh: body.id, transform: T }]), config: {} as never })
    expect(r.collisions).toEqual(hitOn('a').collisions)
    expect(r.collisionFixes).toEqual(hitOn('a').collisionFixes)
    expect(r.collisionPlate).toEqual(hitOn('a').collisionPlate)
    expect(r.primeTower).toEqual(hitOn('a').primeTower)
    // A report from a service without them reads as before.
    delete svc.extra
    const clean = await slicer.slice({ plate: plate([{ id: 'a', name: 'Body', mesh: body.id, transform: T }]), config: {} as never })
    expect(Object.keys(clean).filter((k) => /^collision|^primeTower/.test(k))).toEqual([])
  })

  it("keeps the engine's file name and binary G-code format, the filament map and the chamber cooling", async () => {
    const { svc, slicer } = setup()
    const body = await slicer.loadParts('Body', [part('Body')])
    const req = { plate: plate([{ id: 'a', name: 'Body', mesh: body.id, transform: T }]), config: {} as never }
    const told = {
      gcodeFormat: 'bgcode',
      fileName: 'Body_0.2mm.bgcode',
      filamentMap: { extruders: [1, 2], nozzles: [0, 1], auto: true },
      chamberCooling: { mode: 1, source: 'derived', filaments: ['PLA'], text: 'Weak cooling for PLA.' },
    }
    svc.extra = () => told
    const r = await slicer.slice(req)
    expect(r).toMatchObject(told)
    expect((await slicer.exportGcode(r.id, { kind: 'blob' })).fileName).toBe('Cloud slice.bgcode')
    // A field that is not well formed reads as absent, and the slice still lands.
    svc.extra = () => ({ gcodeFormat: 'zip', fileName: 7, filamentMap: { extruders: 'x' }, chamberCooling: { mode: 'x' } })
    const bad = await slicer.slice(req)
    for (const k of Object.keys(told)) expect(bad).not.toHaveProperty(k)
  })

  it('keeps the filaments each feature printed with, and reads a report that is not well formed as none', async () => {
    const { svc, slicer } = setup()
    const body = await slicer.loadParts('Body', [part('Body')])
    const used = [{ object: 'a', name: 'Body', features: { outerWall: [2], sparseInfill: [1, 2] }, nozzleMm: 0.6 }]
    svc.extra = () => ({ featureFilaments: used })
    const req = { plate: plate([{ id: 'a', name: 'Body', mesh: body.id, transform: T }]), config: {} as never }
    expect((await slicer.slice(req)).featureFilaments).toEqual(used)
    svc.extra = () => ({ featureFilaments: [{ object: 'a', features: { outerWall: ['x'] } }] })
    const bad = await slicer.slice(req)
    expect(bad).not.toHaveProperty('featureFilaments')
    expect(bad.layerCount).toBeGreaterThan(0)
  })

  it('uploads the models the app loaded, painted copy included, and returns the G-code', async () => {
    const { svc, slicer, sliced } = setup()
    // An opened project loads each object's parts; a painted object slices with a copy loaded from its bytes.
    const body = await slicer.loadParts('Body', [part('Body')])
    const paintedBytes = new Uint8Array([0x53, 0x58, 0x4d, 0x50, 1, 2, 3, 4])
    const painted = await slicer.loadModel(paintedBytes.slice().buffer, 'Ears (painted)')
    const r = await slicer.slice({ plate: plate([{ id: 'a', name: 'Body', mesh: body.id, transform: T }, { id: 'b', name: 'Ears', mesh: painted.id, transform: T }]), config: { layer_height: 0.2 } as never, options: { emitGcode: true, emitPreview: true } })
    expect(sliced).toEqual([])
    // Access first, as the service expects, then the uploads, then the job.
    expect(svc.calls[0]).toEqual({ method: 'GET', path: '/v1/access' })
    const puts = svc.calls.filter((c) => c.method === 'PUT').map((c) => c.path)
    const bodySha = await sha256Hex(encodeParts([part('Body')]))
    const paintedSha = await sha256Hex(paintedBytes)
    expect(puts.sort()).toEqual([`/v1/meshes/${bodySha}`, `/v1/meshes/${paintedSha}`].sort())
    const objects = (svc.requests[0]!['plate'] as { objects: { mesh: string }[] }).objects
    expect(objects.map((o) => o.mesh)).toEqual([bodySha, paintedSha])
    expect(r.layerCount).toBe(1)
    const out = await slicer.exportGcode(r.id, { kind: 'blob' })
    expect(await out.blob!.text()).toBe(MOCK_GCODE)
    expect(readPreview(await slicer.getPreview(r.id)).layerCount).toBe(1)
  })

  it('slices on this device when cloud slicing is off, and sends nothing', async () => {
    const { svc, slicer, sliced } = setup(false)
    const h = await slicer.loadParts('Body', [part('Body')])
    await expect(slicer.slice({ plate: plate([{ id: 'a', name: 'Body', mesh: h.id, transform: T }]), config: {} as never })).rejects.toThrow('not meant to slice')
    expect(sliced).toHaveLength(1)
    expect(svc.calls).toEqual([])
  })

  it('uploads the local engine encoding when one is given, so paint goes too', async () => {
    const mine = (parts: MeshPart[]) => new Uint8Array([...encodeParts(parts), 0x53, 0x58, 0x50, 0x54])
    const { svc, slicer } = setup(true, mine)
    const h = await slicer.loadParts('Body', [part('Body')])
    await slicer.slice({ plate: plate([{ id: 'a', name: 'Body', mesh: h.id, transform: T }]), config: {} as never })
    expect([...svc.uploads.values()]).toEqual([mine([part('Body')])])
  })

  it('lets go of a cloud slice without asking the local slicer', async () => {
    const { slicer, released } = setup()
    const h = await slicer.loadParts('Body', [part('Body')])
    const r = await slicer.slice({ plate: plate([{ id: 'a', name: 'Body', mesh: h.id, transform: T }]), config: {} as never })
    slicer.release(r.id)
    expect(released).toEqual([])
    slicer.release(h.id)
    expect(released).toEqual([h.id])
  })
})

describe('a cloud slice afterwards', () => {
  it('gives the G-code line view its lines from the cloud result, downloading the text once', async () => {
    const { svc, slicer } = setup()
    const h = await slicer.loadParts('Body', [part('Body')])
    const r = await slicer.slice({ plate: plate([{ id: 'a', name: 'Body', mesh: h.id, transform: T }]), config: {} as never })
    const starts = await slicer.gcodeLineStarts!(r.id)
    expect([...starts]).toEqual([...lineStarts(new TextEncoder().encode(MOCK_GCODE))])
    expect(starts.length - 1).toBe(3)
    const line2 = await slicer.gcodeBytes!(r.id, starts[1]!, starts[2]!)
    expect(new TextDecoder().decode(line2)).toBe('G28\n')
    await slicer.exportGcode(r.id, { kind: 'blob' })
    expect(svc.calls.filter((c) => c.path.endsWith('/gcode'))).toHaveLength(1)
  })

  it('counts lines as the line view does', () => {
    const enc = (t: string) => [...lineStarts(new TextEncoder().encode(t))]
    expect(enc('a\nb\n')).toEqual([0, 2, 4])
    expect(enc('a\nb')).toEqual([0, 2, 3])
    expect(enc('')).toEqual([0])
  })

  it('names the job, and so the G-code file, after the project and plate, not the objects', async () => {
    const { svc, slicer } = setup()
    const a = await slicer.loadParts('Base', [part('Base')])
    const b = await slicer.loadParts('Lid', [part('Lid')])
    const objects = [{ id: 'a', name: 'Base', mesh: a.id, transform: T }, { id: 'b', name: 'Lid', mesh: b.id, transform: T }]
    const first = await slicer.slice({ plate: plate(objects), config: {} as never, options: { modelName: 'Deck box', plateName: 'Plate 1', plateNumber: 1 } })
    await slicer.slice({ plate: plate(objects), config: {} as never, options: { modelName: 'Deck box', plateName: 'Lids', plateNumber: 2 } })
    await slicer.slice({ plate: plate(objects), config: {} as never, options: { plateName: 'Plate 3', plateNumber: 3 } })
    expect(svc.names).toEqual(['Deck box', 'Deck box Lids', 'Plate 3'])
    expect((await slicer.exportGcode(first.id, { kind: 'blob' })).fileName).toBe('Deck box.gcode')
  })
})

describe('a cloud slice called off', () => {
  /** A slice whose first `method` call to a path starting with `path` waits: `held` settles when it is made, `release` lets it through. */
  async function holding(method: string, path: string) {
    const svc = mockCloudService()
    let release = () => {}
    const gate = new Promise<void>((r) => (release = r))
    let reached = () => {}
    const held = new Promise<void>((r) => (reached = r))
    const fetch = (async (input: string | URL | Request, init: RequestInit = {}) => {
      if (init.method === method && new URL(String(input)).pathname.startsWith(path)) {
        reached()
        await gate
      }
      return svc.fetch(input, init)
    }) as typeof globalThis.fetch
    const cloud = createCloudSlicer({ client: createCloudClient({ baseUrl: 'http://cloud.test', credential: () => 't', fetch }), local: fakeLocal().local, pollMs: 1 })
    const h = await cloud.loadParts('Body', [part('Body')])
    const abort = new AbortController()
    const done = cloud.slice({ plate: plate([{ id: 'a', name: 'Body', mesh: h.id, transform: T }]), config: {} as never }, { signal: abort.signal })
    return { svc, held, release, abort, done }
  }
  const posts = (svc: ReturnType<typeof mockCloudService>) => svc.calls.filter((c) => c.method === 'POST').map((c) => c.path)

  it('queues no job when it is canceled while a model uploads', async () => {
    const { svc, held, release, abort, done } = await holding('PUT', '/v1/meshes/')
    await held
    abort.abort()
    release()
    const err = await done.catch((e: unknown) => e)
    expect(posts(svc)).toEqual([])
    expect(err).toMatchObject({ name: 'AbortError' })
  })

  it('cancels the job when it is canceled while the job is being queued', async () => {
    const { svc, held, release, abort, done } = await holding('POST', '/v1/jobs')
    await held
    abort.abort()
    release()
    const err = await done.catch((e: unknown) => e)
    expect(posts(svc)).toEqual(['/v1/jobs', '/v1/jobs/00000000-0000-4000-8000-000000000001/cancel'])
    expect(err).toMatchObject({ name: 'AbortError' })
  })

  it('asks the service nothing when it was canceled before it started', async () => {
    const { svc, cloud } = setup()
    const h = await cloud.loadParts('Body', [part('Body')])
    const req: SliceRequest = { plate: plate([{ id: 'a', name: 'Body', mesh: h.id, transform: T }]), config: {} as never }
    const err = await cloud.slice(req, { signal: AbortSignal.abort() }).catch((e: unknown) => e)
    expect(svc.calls).toEqual([])
    expect(err).toMatchObject({ name: 'AbortError' })
  })
})

describe('what a cloud slice sends', () => {
  async function sent(options: SliceOptions, object: Partial<SliceRequest['plate']['objects'][number]> = {}, loadVolume = false) {
    const { svc, cloud } = setup()
    const h = await cloud.loadParts('Body', [part('Body')])
    const v = loadVolume ? await cloud.loadParts('Cut', [part('Cut', 4)]) : null
    const obj = { id: 'a', name: 'Body', mesh: h.id, transform: T, ...object, ...(v ? { volumes: [{ name: 'Cut', role: 'negative' as const, mesh: v.id }] } : {}) }
    await cloud.slice({ plate: plate([obj]), config: {} as never, options })
    return { request: svc.requests[0]!, svc }
  }
  const optionsOf = (r: Record<string, unknown>) => r['options'] as Record<string, unknown>
  const objectOf = (r: Record<string, unknown>) => (r['plate'] as { objects: Record<string, unknown>[] }).objects[0]!

  const OPTIONS: [keyof SliceOptions, unknown][] = [
    ['trustedGcode', true],
    ['layerGcode', [{ layer: 3, kind: 'pause' }, { zMm: 4.2, kind: 'custom', gcode: 'M117 band' }]],
    ['printerId', 'bambu-a1'],
    ['heightRanges', [{ zFromMm: 1, zToMm: 2, settings: { nozzle_temperature: 230 } }]],
    ['layerTopsMm', [0.2, 0.4, 0.56]],
    ['layerTopsExact', true],
    ['layerTopsSliced', true],
    ['resumeFromLayer', 12],
    ['resumeZ', { mode: 'declare', zMm: 2.4 }],
    ['machineLimits', { nozzleMaxC: 300, bedMaxC: 110 }],
    ['nowUnix', 1_790_000_000],
    ['nowOffsetMinutes', 600],
    ['plateName', 'Plate 2'],
    ['plateNumber', 2],
    ['modelName', 'Widget'],
    ['flavor', 'klipper'],
    ['shards', 4],
    ['emitGcode', true],
    ['emitPreview', false],
  ]
  it.each(OPTIONS)('forwards the %s option', async (key, value) => {
    const { request } = await sent({ [key]: value } as SliceOptions)
    expect(optionsOf(request)[key]).toEqual(value)
    expect(optionsOf(request)['engine']).toBe('sx')
  })

  it('asks for the v2 preview, which readPreview expands, unless the request names v1', async () => {
    expect(optionsOf((await sent({})).request)['previewFormat']).toBe('v2')
    expect(optionsOf((await sent({ previewFormat: 'v1' })).request)['previewFormat']).toBe('v1')
  })

  it('sends the thumbnail pixels as base64', async () => {
    const { request } = await sent({ thumbnail: { width: 1, height: 1, rgba: new Uint8Array([255, 0, 128, 255]) } })
    expect(optionsOf(request)['thumbnail']).toEqual({ width: 1, height: 1, rgba: '/wCA/w==' })
  })

  it("forwards an object's own settings", async () => {
    const { request } = await sent({}, { settings: { wall_loops: 4, sparse_infill_pattern: 'gyroid' } })
    expect(objectOf(request)['settings']).toEqual({ wall_loops: 4, sparse_infill_pattern: 'gyroid' })
  })

  it("forwards an object's part settings", async () => {
    const { request } = await sent({}, { partSettings: { Body: { wall_loops: 6 } } })
    expect(objectOf(request)['partSettings']).toEqual({ Body: { wall_loops: 6 } })
  })

  it("forwards an object's brim ears", async () => {
    const { request } = await sent({}, { brimPoints: [[1, 2, 0, 3]] })
    expect(objectOf(request)['brimPoints']).toEqual([[1, 2, 0, 3]])
  })

  it("forwards an object's slot overrides", async () => {
    const { request } = await sent({}, { slotOverrides: { Body: 2 } })
    expect(objectOf(request)['slotOverrides']).toEqual({ Body: 2 })
  })

  it("uploads an object's volumes and names them by hash", async () => {
    const { request, svc } = await sent({}, {}, true)
    const cut = await sha256Hex(encodeParts([part('Cut', 4)]))
    expect(objectOf(request)['volumes']).toEqual([{ name: 'Cut', role: 'negative', mesh: cut }])
    expect(svc.uploads.has(cut)).toBe(true)
  })
})

describe('the account check before uploading', () => {
  async function refused(access: Record<string, unknown>, parts = [part('Body')]) {
    const { svc, cloud } = setup()
    svc.access = access
    const h = await cloud.loadParts('Body', parts)
    const err = await cloud.slice({ plate: plate([{ id: 'a', name: 'Body', mesh: h.id, transform: T }]), config: {} as never }).then(() => null, (e: Error) => e.message)
    return { err, svc }
  }

  it('says so when the account is not invited, and uploads nothing', async () => {
    const { err, svc } = await refused({ invited: false })
    expect(err).toBe('This account is not invited to cloud slicing yet. Slice on this device instead.')
    expect(svc.calls).toEqual([{ method: 'GET', path: '/v1/access' }])
  })

  it('says so when the day is used up', async () => {
    const { err, svc } = await refused({ invited: true, jobsPerDay: 5, jobsToday: 5, maxUploadBytes: 1 << 20 })
    expect(err).toBe('This account has used all 5 cloud slices for the last 24 hours. Slice on this device instead.')
    expect(svc.uploads.size).toBe(0)
  })

  it('names the size and the limit when a model is over the upload limit', async () => {
    // About 0.2 MB of random vertices, which hardly compress, against a 0.1 MB limit.
    const positions = new Float32Array(3 * 17_476).map(() => Math.random() * 100)
    const big = { ...part('Body'), positions }
    const { err, svc } = await refused({ invited: true, jobsPerDay: 5, jobsToday: 0, maxUploadBytes: 104_858 }, [big])
    expect(err).toBe("A model on this plate is 0.2 MB (0.2 MB compressed), over this account's cloud upload limit of 0.1 MB. Slice on this device instead.")
    expect(svc.uploads.size).toBe(0)
  })

  it('checks the compressed size against the limit, and uploads compressed', async () => {
    // About 0.6 MB of vertices on a grid, which compress far under the 0.1 MB limit.
    const positions = new Float32Array(3 * 50_000).map((_, i) => i % 3 === 2 ? 0 : (i % 40) * 0.5)
    const { err, svc } = await refused({ invited: true, jobsPerDay: 5, jobsToday: 0, maxUploadBytes: 104_858 }, [{ ...part('Body'), positions }])
    expect(err).toBeNull()
    expect(svc.sent).toHaveLength(1)
    expect(svc.sent[0]!.encoding).toBe('gzip')
    expect(svc.sent[0]!.bytes).toBeLessThan(104_858)
    expect([...svc.uploads.values()][0]!.length).toBeGreaterThan(600_000)
  })

  it('says how big the model is and what to do when the service refuses the upload', async () => {
    const { svc, cloud } = setup()
    svc.refuseUpload = () => new Response('length limit exceeded', { status: 413 })
    const h = await cloud.loadParts('Body', [part('Body')])
    const err = await cloud.slice({ plate: plate([{ id: 'a', name: 'Body', mesh: h.id, transform: T }]), config: {} as never }).then(() => null, (e: Error) => e.message)
    expect(err).toMatch(/^This model is [0-9.]+ (bytes|KB|MB)( \([0-9.]+ (bytes|KB|MB) compressed\))?, over the cloud upload limit\. Slice on this device instead\.$/)
  })
})

describe('a whole project sliced by plate', () => {
  const projectBytes = () => new Uint8Array([0x50, 0x4b, 3, 4, 1, 2, 3, 4]).slice().buffer

  it('keeps the plate check of each plate a project names: collisions, fixes, the plate and the tower', async () => {
    const { svc, slicer } = setup()
    svc.extra = (n) => (n === 2 ? hitOn('p-2') : {})
    const h = await slicer.loadModel(projectBytes(), 'Lantern.3mf')
    const r = await slicer.slice({ plate: plate([{ id: 'p', name: 'Lantern.3mf', mesh: h.id } as never]), config: {} as never, options: { plates: [1, 2] } })
    const [one, two] = r.plates!
    if (one?.status !== 'succeeded' || two?.status !== 'succeeded') throw new Error('both plates slice')
    expect(two.result.collisions).toEqual(hitOn('p-2').collisions)
    expect(two.result.collisionFixes).toEqual(hitOn('p-2').collisionFixes)
    expect(two.result.collisionPlate).toEqual(hitOn('p-2').collisionPlate)
    expect(two.result.primeTower).toEqual(hitOn('p-2').primeTower)
    // Plate 1 is clean: it carries none of them, and neither does the slice, which reads as plate 1.
    for (const res of [one.result, r]) {
      expect(res.collisions).toBeUndefined()
      expect(res.collisionPlate).toBeUndefined()
      expect(res.collisionFixes).toBeUndefined()
    }
  })

  it('sends only the plates named and reads each plate back by its own slice id', async () => {
    const { svc, slicer } = setup()
    svc.failPlates.set(4, 'the project has no plate 4')
    const h = await slicer.loadModel(projectBytes(), 'Lantern.3mf')
    const r = await slicer.slice({ plate: plate([{ id: 'p', name: 'Lantern.3mf', mesh: h.id } as never]), config: {} as never, options: { plates: [3, 1, 4] } })
    expect((svc.requests[0]!['options'] as { plates?: number[] }).plates).toEqual([3, 1, 4])
    expect(r.plates?.map((p) => [p.plate, p.status])).toEqual([[3, 'succeeded'], [1, 'succeeded'], [4, 'failed']])
    const [three, one, four] = r.plates!
    expect(four).toEqual({ plate: 4, status: 'failed', error: 'the project has no plate 4' })
    if (three?.status !== 'succeeded' || one?.status !== 'succeeded') throw new Error('plates 3 and 1 slice')
    // The slice itself reads as its first plate, and each plate reads its own G-code, time and preview.
    expect(r.id).toBe(three.result.id)
    expect(three.result.stats.timeS).toBe(60)
    expect(one.result.stats.timeS).toBe(20)
    expect(await (await slicer.exportGcode(r.id, { kind: 'blob' })).blob!.text()).toBe(mockPlateGcode(3))
    const out = await slicer.exportGcode(one.result.id, { kind: 'blob' })
    expect(await out.blob!.text()).toBe(mockPlateGcode(1))
    expect(out.fileName).toBe('Cloud slice plate 1.gcode')
    expect(readPreview(await slicer.getPreview(one.result.id)).layerCount).toBe(1)
    const starts = await slicer.gcodeLineStarts!(one.result.id)
    expect(starts.length - 1).toBe(mockPlateGcode(1).split(String.fromCharCode(10)).length - 1)
    expect(svc.calls.some((c) => c.path.endsWith('/plates/1/gcode'))).toBe(true)
  })

  /** A sliced project of plates 3, 1 and 4 (4 fails), with each plate's text read so it is kept. */
  async function slicedProject() {
    const s = setup()
    s.svc.failPlates.set(4, 'the project has no plate 4')
    const h = await s.slicer.loadModel(projectBytes(), 'Lantern.3mf')
    const r = await s.slicer.slice({ plate: plate([{ id: 'p', name: 'Lantern.3mf', mesh: h.id } as never]), config: {} as never, options: { plates: [3, 1, 4] } })
    const one = r.plates?.[1]
    if (one?.status !== 'succeeded') throw new Error('plate 1 slices')
    await s.slicer.gcodeLineStarts!(r.id)
    await s.slicer.gcodeLineStarts!(one.result.id)
    return { ...s, r, ids: [r.id, one.result.id] }
  }

  /** Nothing of the job is left: no job to read (jobs), no kept text (texts) and no id routed to the cloud (clouded). */
  async function expectGone({ cloud, slicer, released, svc }: Awaited<ReturnType<typeof slicedProject>>, ids: string[]) {
    const downloads = svc.calls.filter((c) => c.path.endsWith('/gcode')).length
    for (const id of ids) {
      await expect(cloud.getPreview(id)).rejects.toThrow(`no cloud slice ${id}`)
      await expect(cloud.gcodeBytes!(id, 0, 4)).rejects.toThrow(`no cloud slice ${id}`)
      // The routed slicer sends the id to the local slicer once the cloud lets go of it.
      expect((await slicer.getPreview(id)).byteLength).toBe(0)
    }
    expect(svc.calls.filter((c) => c.path.endsWith('/gcode'))).toHaveLength(downloads)
    expect(released).toEqual([])
  }

  it("lets go of the whole job and every plate's text when the slice's own id is released, as the app and phone do", async () => {
    const s = await slicedProject()
    s.slicer.release(s.r.id)
    await expectGone(s, s.ids)
  })

  it("lets go of another plate's text alone, then of the whole job with the slice's own id", async () => {
    const s = await slicedProject()
    const [first, other] = s.ids as [string, string]
    s.slicer.release(other)
    // The other plate's text goes; the slice itself still reads.
    expect((await s.slicer.getPreview(first)).byteLength).toBeGreaterThan(0)
    s.slicer.release(first)
    await expectGone(s, s.ids)
  })

  it('refuses plates the day has no room for before uploading, naming what is left', async () => {
    const { svc, slicer } = setup()
    svc.access = { invited: true, jobsPerDay: 20, jobsToday: 18, maxUploadBytes: 1 << 20 }
    const h = await slicer.loadModel(projectBytes(), 'Lantern.3mf')
    const err = await slicer
      .slice({ plate: plate([{ id: 'p', name: 'Lantern.3mf', mesh: h.id } as never]), config: {} as never, options: { plates: [1, 2, 3] } })
      .then(() => null, (e: Error) => e.message)
    expect(err).toBe('This slice has 3 plates, and this account can slice 2 more plates in the cloud today.')
    expect(svc.uploads.size).toBe(0)
  })
})
