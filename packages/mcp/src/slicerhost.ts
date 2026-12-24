// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A SlicerHost for Node, so mimir's skills can slice outside the app. It
// keeps meshes in memory, writes each plate as one STL with the object
// transforms applied, and slices it with the configured engine (the sx CLI
// or the stub). The core centers the combined plate on the bed.
import { createHash, randomUUID } from 'node:crypto'
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { extname, join } from 'node:path'
import type { GcodeExport, GcodeTarget, MeshHandle, MeshPart, PrintConfig, SettingValue, SliceRequest, SliceResult, SliceWarning, SlicerHost } from '@slicerx/contracts'
import { gcode3mf } from './gcode3mf'
import { ToolInputError } from './errors'
import { defaultConfig, sameValue } from '@slicerx/settings'
import { meshStats, readStlPositions, transformPositions, writeBinaryStl } from './mesh'
import type { SliceJobObject, SliceSummary, SlicerBackend } from './slicer'

interface StoredMesh {
  handle: MeshHandle
  positions: Float32Array
  minMm: [number, number, number]
}

interface StoredSlice {
  result: SliceResult
  gcodePath?: string
  previewPath?: string
  /** What the engine reported and the settings it sliced with, for the .gcode.3mf's slice info. */
  summary: SliceSummary
  config: Record<string, SettingValue>
}

export interface NodeSlicerHost extends SlicerHost {
  /** Geometry of a loaded mesh as one part, for orient and cut. */
  parts(meshId: string): MeshPart[]
  /** Lowest bounding box corner, so the project can place objects on the bed. */
  minCorner(meshId: string): [number, number, number]
  /** Size and lowest corner of a mesh after a 4x4 transform (a rotation), for placing it. */
  boundsAfter(meshId: string, transform: number[]): { size: [number, number, number]; min: [number, number, number] }
  /** Paths of the files a slice wrote. */
  files(sliceId: string): { gcodePath?: string; previewPath?: string } | undefined
}

export function positionsFromParts(parts: readonly MeshPart[]): Float32Array {
  const out: number[] = []
  for (const p of parts) for (const i of p.indices) out.push(p.positions[i * 3] ?? 0, p.positions[i * 3 + 1] ?? 0, p.positions[i * 3 + 2] ?? 0)
  return new Float32Array(out)
}

/**
 * Triangles (three positions each, as an STL stores them) as an indexed mesh: corners at the same position
 * share one vertex. Without it every edge looks open, and a mesh check calls a closed STL leaky.
 */
export function weld(soup: Float32Array): { positions: Float32Array; indices: Uint32Array } {
  const index = new Map<string, number>()
  const positions: number[] = []
  const indices = new Uint32Array(soup.length / 3)
  for (let v = 0; v < indices.length; v++) {
    const x = soup[v * 3] ?? 0
    const y = soup[v * 3 + 1] ?? 0
    const z = soup[v * 3 + 2] ?? 0
    const key = `${x},${y},${z}`
    let i = index.get(key)
    if (i === undefined) {
      i = positions.length / 3
      index.set(key, i)
      positions.push(x, y, z)
    }
    indices[v] = i
  }
  return { positions: new Float32Array(positions), indices }
}

/**
 * Millimeters and grams per filament, index 0 for filament 1, as the app's slicer reports them, so a send can tell
 * which filaments a plate prints with. An engine that names no filaments counts everything as filament 1.
 */
export function perFilament(summary: Pick<SliceSummary, 'filament_mm' | 'filament_g' | 'filaments'>): { filamentMm: number[]; filamentG: number[] } {
  const used = summary.filaments.filter((f) => Number.isInteger(f.slot) && f.slot >= 1)
  if (used.length === 0) return { filamentMm: [summary.filament_mm], filamentG: [summary.filament_g] }
  const n = Math.max(...used.map((f) => f.slot))
  const filamentMm = new Array<number>(n).fill(0)
  const filamentG = new Array<number>(n).fill(0)
  // One filament carries the plate's own totals, unrounded.
  if (used.length === 1) {
    filamentMm[n - 1] = summary.filament_mm
    filamentG[n - 1] = summary.filament_g
    return { filamentMm, filamentG }
  }
  for (const f of used) {
    filamentMm[f.slot - 1] = (filamentMm[f.slot - 1] ?? 0) + f.filament_mm
    filamentG[f.slot - 1] = (filamentG[f.slot - 1] ?? 0) + f.filament_g
  }
  return { filamentMm, filamentG }
}

/**
 * What profiles and overrides chose, which is all an engine with its own defaults needs: the keys in `chosen`, and
 * every other key that differs from the schema default. A chosen value that equals the default goes too, since the
 * engine does not read every missing key as the schema default (smart_layer, wall_generator, the support gaps).
 */
export function explicitKeys(config: PrintConfig, chosen: ReadonlySet<string> = new Set()): Record<string, SettingValue> {
  const defaults = defaultConfig()
  return Object.fromEntries(Object.entries(config).filter(([k, v]) => chosen.has(k) || !sameValue(defaults[k], v)))
}

/**
 * `trustGcode` says whether a request's custom G-code is the text SlicerX ships, so the engine's normal G-code
 * checks apply instead of the strict ones. Without it every request gets the strict checks. `chosen` gives the keys the
 * open project's profiles and overrides set (explicitKeys).
 */
export function createNodeSlicerHost(backend: SlicerBackend, outDir: string, trustGcode?: (config: Record<string, SettingValue>) => boolean, chosen?: () => ReadonlySet<string>): NodeSlicerHost {
  const meshes = new Map<string, StoredMesh>()
  const slices = new Map<string, StoredSlice>()

  const store = (name: string, positions: Float32Array): MeshHandle => {
    const stats = meshStats(positions)
    const hash = createHash('sha256').update(Buffer.from(positions.buffer, positions.byteOffset, positions.byteLength)).digest('hex')
    const handle: MeshHandle = { id: `mesh-${hash.slice(0, 12)}`, hash, name, triangles: stats.triangles, bboxMm: stats.bboxMm, openEdges: 0, parts: [{ name, slot: 1, triangles: stats.triangles }] }
    meshes.set(handle.id, { handle, positions, minMm: stats.minMm })
    return handle
  }

  /** The filament a whole object prints with, when every part's override names the same one. */
  const oneSlot = (over: Record<string, number> | undefined): { slot?: number } => {
    const slots = [...new Set(Object.values(over ?? {}))]
    return slots.length === 1 && slots[0]! > 1 ? { slot: slots[0]! } : {}
  }
  /** The plate's objects as an engine job takes them: one file per mesh in `dir`, so each keeps its own transform. */
  const jobObjects = (req: SliceRequest, dir: string): SliceJobObject[] => {
    const file = (meshId: string): string => {
      const m = meshes.get(meshId)
      if (!m) throw new Error(`Mesh ${meshId} is not loaded`)
      const path = join(dir, `${meshId}.stl`)
      if (!existsSync(path)) writeFileSync(path, writeBinaryStl(m.positions))
      return path
    }
    return req.plate.objects.map((obj): SliceJobObject => ({
      path: file(obj.mesh),
      name: obj.name,
      id: obj.id,
      transform: obj.transform,
      ...(obj.settings && Object.keys(obj.settings).length ? { settings: obj.settings as Record<string, SettingValue> } : {}),
      ...oneSlot(obj.slotOverrides),
      ...(obj.volumes?.length
        ? { volumes: obj.volumes.map((v) => ({ path: file(v.mesh), role: v.role, ...(v.name ? { name: v.name } : {}), ...(v.transform ? { transform: v.transform } : {}), ...(v.settings ? { settings: v.settings } : {}) })) }
        : {}),
    }))
  }

  return {
    /**
     * heimdall's plate check of the request (sx engine), with the plate's own object ids in it: the engine names them
     * o0, o1 as the request listed them.
     */
    async checkPlate(req: SliceRequest, opts) {
      if (!backend.check) throw new ToolInputError('The plate check needs the sx engine (docs/install.md).', 'engine_unavailable')
      if (opts?.signal?.aborted) throw new DOMException('Plate check canceled', 'AbortError')
      const dir = join(outDir, 'checks', `check-${randomUUID().slice(0, 8)}`)
      mkdirSync(dir, { recursive: true })
      const found = await backend.check({
        plate: { bed: req.plate.bed, objects: jobObjects(req, dir) },
        modelPath: join(dir, 'plate.stl'),
        config: req.config,
        explicitConfig: explicitKeys(req.config, chosen?.()),
        profileNames: [],
        overrides: {},
        outDir: dir,
        emitGcode: false,
        emitPreview: false,
        trustedGcode: trustGcode?.(req.config as unknown as Record<string, SettingValue>) ?? false,
        ...(req.options?.heightRanges?.length ? { heightRanges: req.options.heightRanges } : {}),
      })
      const ids = req.plate.objects.map((o) => o.id)
      const id = (x: string): string => (/^o\d+$/.test(x) ? (ids[Number(x.slice(1))] ?? x) : x)
      return {
        ...found,
        collisions: found.collisions.map((c) => ({ ...c, objectId: id(c.objectId), hitId: id(c.hitId), ...(c.damagedId !== undefined ? { damagedId: id(c.damagedId) } : {}) })),
        collisionFixes: found.collisionFixes.map((f) => ({ ...f, ...(f.order ? { order: f.order.map(id) } : {}), ...(f.objectId !== undefined ? { objectId: id(f.objectId) } : {}) })),
        unchecked: found.unchecked.map((u) => ({ ...u, objectId: id(u.objectId), near: u.near.map(id) })),
        order: found.order.map(id),
      }
    },
    async loadModel(data, fileName) {
      if (extname(fileName).toLowerCase() !== '.stl') {
        throw new ToolInputError(`${fileName}: only STL models (.stl) can be added to a project. To slice a 3MF, .sx3mf or OBJ file, use slicerx_slice_file.`, 'unsupported_format')
      }
      return store(fileName, readStlPositions(Buffer.from(data)))
    },
    async loadParts(name, parts) {
      return store(name, positionsFromParts(parts))
    },
    async slice(req: SliceRequest, opts) {
      if (opts?.signal?.aborted) throw new Error('Canceled')
      const started = performance.now()
      const chunks: Float32Array[] = []
      for (const obj of req.plate.objects) {
        const m = meshes.get(obj.mesh)
        if (!m) throw new Error(`Mesh ${obj.mesh} is not loaded`)
        chunks.push(transformPositions(m.positions, obj.transform))
      }
      if (chunks.length === 0) throw new Error('The plate is empty')
      const total = new Float32Array(chunks.reduce((n, c) => n + c.length, 0))
      let at = 0
      for (const c of chunks) {
        total.set(c, at)
        at += c.length
      }
      const id = `slice-${randomUUID().slice(0, 8)}`
      const dir = join(outDir, 'plates', id)
      mkdirSync(dir, { recursive: true })
      const modelPath = join(dir, 'plate.stl')
      writeFileSync(modelPath, writeBinaryStl(total))
      const objects = jobObjects(req, dir)
      const summary = await backend.slice({
        plate: { bed: req.plate.bed, objects },
        modelPath,
        config: req.config,
        explicitConfig: explicitKeys(req.config, chosen?.()),
        profileNames: [],
        overrides: {},
        outDir: dir,
        emitGcode: req.options?.emitGcode ?? true,
        trustedGcode: trustGcode?.(req.config as unknown as Record<string, SettingValue>) ?? false,
        emitPreview: req.options?.emitPreview ?? false,
        ...(req.options?.heightRanges?.length ? { heightRanges: req.options.heightRanges } : {}),
        ...(req.options?.machineLimits?.chamberMaxC !== undefined ? { machineLimits: { chamberMaxC: req.options.machineLimits.chamberMaxC } } : {}),
      })
      const costPerKg = (() => {
        const v = req.config['filament_cost']
        const x = Array.isArray(v) ? v[0] : v
        return typeof x === 'number' ? x : 20
      })()
      const result: SliceResult = {
        id,
        engine: 'sx',
        layerCount: summary.layer_count,
        layerZ: new Float32Array(0),
        layerTimeS: new Float32Array(0),
        stats: { timeS: summary.time_s, ...perFilament(summary), cost: Math.round((summary.filament_g / 1000) * costPerKg * 100) / 100, toolChanges: 0 },
        stageMicros: {},
        wallMs: performance.now() - started,
        // The engine's codes, layers and object ids when the summary carries them; the plain messages otherwise (the stub, an older sx).
        warnings: [...(summary.warning_details ?? summary.warnings.map((message): NonNullable<SliceSummary['warning_details']>[number] => ({ code: 'unsupported_setting', message }))).map((w): SliceWarning => ({ code: w.code as SliceWarning['code'], message: w.message, ...(w.layer !== undefined ? { layer: w.layer } : {}), ...(w.object_id ? { objectId: w.object_id } : {}) })), ...(summary.note ? [{ code: 'unsupported_setting' as const, message: summary.note }] : [])],
        ...(summary.chamber_cooling ? { chamberCooling: summary.chamber_cooling } : {}),
        ...(summary.filament_map ? { filamentMap: summary.filament_map } : {}),
        ...(summary.feature_filaments?.length ? { featureFilaments: summary.feature_filaments.map((f) => ({ object: f.object ?? f.name, ...(f.engine_object ? { engineObject: f.engine_object } : {}), name: f.name, features: f.features, ...(f.nozzle_mm !== undefined ? { nozzleMm: f.nozzle_mm } : {}) })) } : {}),
      }
      slices.set(id, { result, summary, config: req.config as unknown as Record<string, SettingValue>, ...(summary.gcode_path ? { gcodePath: summary.gcode_path } : {}), ...(summary.preview_path ? { previewPath: summary.preview_path } : {}) })
      opts?.onProgress?.({ stage: 'gcode', fraction: 1 })
      return result
    },
    async getPreview(sliceId) {
      const s = slices.get(sliceId)
      if (!s?.previewPath || !existsSync(s.previewPath)) throw new Error('No preview for this slice. The sx engine writes one when emitPreview is set.')
      const b = readFileSync(s.previewPath)
      return b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength) as ArrayBuffer
    },
    async exportGcode(sliceId, target: GcodeTarget): Promise<GcodeExport> {
      const s = slices.get(sliceId)
      if (!s?.gcodePath) throw new Error(`No G-code for slice ${sliceId}`)
      const bytes = readFileSync(s.gcodePath)
      const sha256 = createHash('sha256').update(bytes).digest('hex')
      const fileName = `${sliceId}.gcode`
      if (target.kind === 'path') {
        copyFileSync(s.gcodePath, target.path)
        return { fileName, bytes: bytes.length, sha256, path: target.path }
      }
      return { fileName, bytes: bytes.length, sha256, blob: new Blob([bytes], { type: 'text/x-gcode' }) }
    },
    async exportGcode3mf(sliceId): Promise<GcodeExport> {
      const s = slices.get(sliceId)
      if (!s?.gcodePath) throw new Error(`No G-code for slice ${sliceId}`)
      const bytes = gcode3mf(readFileSync(s.gcodePath, 'utf8'), s.summary, s.config)
      const sha256 = createHash('sha256').update(bytes).digest('hex')
      return { fileName: `${sliceId}.gcode.3mf`, bytes: bytes.length, sha256, blob: new Blob([new Uint8Array(bytes)], { type: 'model/3mf' }) }
    },
    release(id) {
      meshes.delete(id)
      slices.delete(id)
    },
    parts(meshId) {
      const m = meshes.get(meshId)
      if (!m) return []
      return [{ name: m.handle.name, slot: 1, ...weld(m.positions) }]
    },
    minCorner(meshId) {
      return meshes.get(meshId)?.minMm ?? [0, 0, 0]
    },
    boundsAfter(meshId, transform) {
      const m = meshes.get(meshId)
      if (!m) return { size: [0, 0, 0], min: [0, 0, 0] }
      const stats = meshStats(transformPositions(m.positions, transform))
      return { size: stats.bboxMm, min: stats.minMm }
    },
    files(sliceId) {
      const s = slices.get(sliceId)
      return s ? { ...(s.gcodePath ? { gcodePath: s.gcodePath } : {}), ...(s.previewPath ? { previewPath: s.previewPath } : {}) } : undefined
    },
  }
}
