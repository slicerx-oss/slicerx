// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Reads a 3MF project (SlicerX .sx3mf, Bambu Studio or OrcaSlicer) into objects, parts and volumes. The
// part subtypes in the project's settings file decide what a part is: normal parts print (and so does a part of a
// type this version does not know, as the engine reads it), negative parts cut, support blockers and enforcers steer
// support. The archive is untrusted: entry count, sizes and names are capped before anything is inflated.
import type { NamedValue } from '../cad/value-names'
import { parseValues } from './values-file'
import { plansOf, type SavedPlans } from './plans-file'
import type { MeshPart } from '@slicerx/contracts'
import { MarkReadError, readVaultMarks, type VaultMark, type VaultMarks } from '@slicerx/contracts/sx3mf-marks'
import type { Dimension, DimensionAnchor, Feature } from '../geom/cad'
import { historyLost, historyNewer, parseHistories, parseTimeline, type History, type Timeline } from '@slicerx/cad-history'
import type { VolumeRole } from '../state/store'
import { areaOrigin, areaSize } from '../plate/bed-origin'
import { bounds } from '../plate/transform'
import { ProjectReadError, unzipEntries } from './unzip'
import { MARKS_PART, readLayerMarks, type FileMark } from '@slicerx/threemf/layer-marks'
import { LAYER_HEIGHTS_PARTS, readLayerHeights } from '@slicerx/threemf/layer-heights'
import type { Mat, PaintOfPart, ScannedModel, ScannedObject } from './model-scan'
import { scanProject, type ScannedProject } from './project-scan'
import { scanProjectInWorker } from './project-worker-client'
import { geomMatrix, geomPaint, readWithGeom, type GeomProject } from './geom-project'
import { withBambuMissingKeys } from '@slicerx/settings/app-defaults'
import { filePlateBedType, type BedType } from '@slicerx/settings/bed-type'
import { decodeMixes, MAX_MIXES, MIX_LOWEST_ID, MIX_TOP_ID, type MixedFilament } from '@slicerx/settings/mixed'

export { ProjectReadError, unzipEntries, type ZipLimits } from './unzip'
export type { PaintOfPart } from './model-scan'

export interface ImportedVolume {
  name: string
  role: VolumeRole
  /** In the object's coordinates. */
  part: MeshPart
  /** A modifier's settings as the file wrote them (Orca's strings). Untrusted: take them through project-settings.ts. */
  rawSettings?: Record<string, string>
  /** The filament the file prints a modifier's region with, when it gives the modifier one of its own. */
  slot?: number
}


export interface ImportedObject {
  name: string
  parts: MeshPart[]
  /** Paint by part index. */
  paint?: Record<number, PaintOfPart>
  /** False when the project leaves the object out of the print. */
  printable?: boolean
  volumes: ImportedVolume[]
  /** Setting entries a normal part carries in the file, by part name (Orca's strings). Untrusted: take them through project-settings.ts. */
  rawPartSettings?: Record<string, Record<string, string>>
  /** The object's own setting entries in the file, which all of its parts print with (the file's strings). Untrusted: take them through project-settings.ts. */
  rawObjectSettings?: Record<string, string>
  /** Parts the file gives no filament of their own, by name: they read as filament 1 until a spool is picked for them. */
  noSlot?: string[]
  /** 4x4 column-major, mm, on the plate. */
  transform: number[]
  /** Painted brim ears from Metadata/brim_ear_points.txt, [x, y, z, headRadius] in the object's own space. */
  brimPoints?: [number, number, number, number][]
  source?: { modelId?: string; creatorId?: string }
  /** Settings by height from Metadata/layer_config_ranges.xml, as the file has them. Untrusted: take them through plate/layer-ranges.ts. */
  layerRanges?: import('../plate/layer-ranges').LayerRange[]
  /**
   * The object's layer_height_profile (Metadata/layer_heights_profile.txt): [height from its bottom, layer height] in mm
   * as the file has them. Untrusted: take it through plate/layer-profile.ts, which keeps it inside the printer's limits.
   */
  layerProfile?: [number, number][]
  /** The object's id in 3D/3dmodel.model, which kept dimensions refer to. */
  fileId: string
}

export interface ImportedPlate {
  name: string
  /** Absent when the plate follows the project's print sequence. */
  sequence?: 'by-layer' | 'by-object'
  /** A filament map set by hand (`filament_map_mode` Manual): the extruder of each filament, 1 the left. */
  nozzleMap?: number[]
  /** The filaments in the order they print (`first_layer_print_sequence`): of the whole print in our own files, of the first layer in another slicer's. */
  filamentOrder?: number[]
  objects: ImportedObject[]
  /** Pause, color change and custom G-code from Metadata/custom_gcode_per_layer.xml. Untrusted: custom text is checked before it is used. */
  marks?: FileMark[]
  /** The plate's number in the file (Bambu Studio and Orca's plater_id), when it has one. */
  plateNo?: number
  /** The plate's own plate type in the file (`bed_type`), when it names one; it wins over the project's `curr_bed_type`. */
  bedType?: BedType
}

export interface ImportedProject {
  plates: ImportedPlate[]
  /** filament_colour from the project settings. */
  colors: string[]
  /** Metadata/project_settings.config as written, Orca's string values; a PrusaSlicer project's Metadata/Slic3r_PE.config mapped to the same form. Untrusted: go through project-settings.ts. */
  settings: Record<string, unknown>
  /** Which app's config the settings were read from. */
  settingsFrom: 'orca' | 'prusaslicer'
  /** Kept dimensions from Metadata/slicerx_dimensions.json; anchors name objects by `fileId`. */
  dimensions: Dimension[]
  /** CAD histories from Metadata/slicerx_history.json, by `fileId`. */
  histories: Map<string, History>
  /** The design timeline those histories are views of, bodies by `fileId`; rolled back steps are only here. */
  timeline?: Timeline | null
  /** Named values from Metadata/slicerx_values.json. */
  namedValues: NamedValue[]
  /** The mimir plans from Metadata/slicerx_plans.json, designs by `fileId`; absent when the file has none it can read. */
  plans?: SavedPlans
  /** The project's mixed filaments (Metadata/slicerx_mixed_filaments.json). */
  mixes: MixedFilament[]
  /** Why the histories did not open, when a newer SlicerX saved them. */
  historyNote?: string
  /** Why the project's print settings were left out, when its settings file is there but not JSON settings. */
  settingsNote?: string
  /** Why the project's painted brim ears were left out, when they are in a format this version does not read. */
  earsNote?: string
  /** What the reader left out of the file or read another way (readerNoteOf), in one note; none when it read it whole. */
  readerNote?: string
}

/** Text made only of `key = value` lines, with `;` or `#` comments and `[section]` headers between them. */
function looksLikeIni(text: string): boolean {
  let pairs = 0
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim()
    if (line === '' || line.startsWith(';') || line.startsWith('#') || (line.startsWith('[') && line.endsWith(']'))) continue
    const eq = line.indexOf('=')
    if (eq < 0 || !/^[A-Za-z0-9_]+$/.test(line.slice(0, eq).trim())) return false
    pairs++
  }
  return pairs > 0
}

/**
 * Metadata/project_settings.config as settings, as the engine reads it: none when it is missing, empty or only white
 * space, the JSON object when it is one (a byte order mark first is fine), else none with a note saying why.
 */
export function projectSettingsOf(bytes: Uint8Array | undefined): { settings?: Record<string, unknown>; note?: string } {
  if (!bytes) return {}
  const text = new TextDecoder().decode(bytes).replace(/^\uFEFF/, '')
  if (/^[ \t\n\r\f]*$/.test(text)) return {}
  try {
    const j: unknown = JSON.parse(text)
    if (j !== null && typeof j === 'object' && !Array.isArray(j)) return { settings: j as Record<string, unknown> }
  } catch {
    // not JSON: said below
  }
  const why = looksLikeIni(text) ? 'they are in an older key = value format' : 'its settings file is damaged'
  return { note: `This project's print settings were left out because ${why}, so it opens with the current settings.` }
}

const isNum = (v: unknown): v is number => typeof v === 'number' && Number.isFinite(v)
const isVec3 = (v: unknown): v is [number, number, number] => Array.isArray(v) && v.length === 3 && v.every(isNum)
const FEATURE_KEYS: Record<Feature['kind'], [string, (v: unknown) => boolean][]> = {
  point: [['at', isVec3]],
  edge: [['a', isVec3], ['b', isVec3]],
  circle: [['center', isVec3], ['axis', isVec3], ['radius', isNum], ['sweepDeg', isNum]],
  plane: [['point', isVec3], ['normal', isVec3], ['areaMm2', isNum]],
  cylinder: [['point', isVec3], ['axis', isVec3], ['radius', isNum]],
  surface: [['at', isVec3], ['normal', isVec3]],
}

function readFeature(v: unknown): Feature | null {
  if (!v || typeof v !== 'object') return null
  const f = v as Record<string, unknown>
  const keys = FEATURE_KEYS[f['kind'] as Feature['kind']]
  if (!keys || !keys.every(([k, ok]) => ok(f[k]))) return null
  // Only the fields the kind has; a plane's triangle hint is dropped.
  return Object.fromEntries([['kind', f['kind']], ...keys.map(([k]) => [k, f[k]])]) as Feature
}

function readAnchor(v: unknown): DimensionAnchor | null {
  if (!v || typeof v !== 'object') return null
  const a = v as Record<string, unknown>
  const pick = a['pick'] as Record<string, unknown> | undefined
  const feature = readFeature(a['feature'])
  if (typeof a['object'] !== 'string' || !pick || !Number.isInteger(pick['triangle']) || (pick['triangle'] as number) < 0 || !isVec3(pick['at']) || !feature) return null
  return { object: a['object'], pick: { triangle: pick['triangle'] as number, at: pick['at'] }, snapMm: isNum(a['snapMm']) ? a['snapMm'] : 0, feature }
}

/**
 * Metadata/slicerx_dimensions.json (docs/cad-engine.md). Untrusted: a version above 1 is ignored,
 * and a dimension with a bad field or an anchor on a missing object is dropped. At most 1000.
 */
export function parseDimensions(bytes: Uint8Array | undefined, objectIds: ReadonlySet<string>): Dimension[] {
  if (!bytes || bytes.length > 8 * 1024 * 1024) return []
  let j: unknown
  try {
    j = JSON.parse(new TextDecoder().decode(bytes))
  } catch {
    return []
  }
  if (!j || typeof j !== 'object' || (j as { version?: unknown }).version !== 1) return []
  const list = (j as { dimensions?: unknown }).dimensions
  if (!Array.isArray(list)) return []
  const kinds = new Set(['distance', 'angle', 'radius', 'diameter', 'length'])
  const out: Dimension[] = []
  const seen = new Set<string>()
  for (const raw of list.slice(0, 1000)) {
    if (!raw || typeof raw !== 'object') continue
    const d = raw as Record<string, unknown>
    const id = d['id']
    const kind = d['kind']
    if (typeof id !== 'string' || !id || id.length > 64 || seen.has(id) || typeof kind !== 'string' || !kinds.has(kind)) continue
    const two = kind === 'distance' || kind === 'angle'
    const a = readAnchor(d['a'])
    const b = two ? readAnchor(d['b']) : null
    if (!a || !objectIds.has(a.object) || (two && (!b || !objectIds.has(b.object)))) continue
    seen.add(id)
    out.push({ id, kind: kind as Dimension['kind'], a, ...(b ? { b } : {}), ...(isNum(d['value']) ? { value: d['value'] } : {}) })
  }
  return out
}

const ROLE: Record<string, VolumeRole> = { negative_part: 'negative', support_blocker: 'support_blocker', support_enforcer: 'support_enforcer', modifier_part: 'modifier' }

/**
 * What a part type names, as the geometry engine reads it: the subtypes of model_settings.config and the volume types
 * of Slic3r_PE_model.config alike, in either file. A type that is neither is not here; the engine and the command line read it as a normal part, and so
 * does the app (partKindOf).
 */
const PART_KIND: Record<string, VolumeRole | 'normal'> = { '': 'normal', normal_part: 'normal', ModelPart: 'normal', ...ROLE, NegativeVolume: 'negative', ParameterModifier: 'modifier', SupportBlocker: 'support_blocker', SupportEnforcer: 'support_enforcer' }

/** A part type as the engine reads it, with whether this version knows it; an unknown one is a normal part. */
function partKindOf(type: string): { kind: VolumeRole | 'normal'; known: boolean } {
  const kind = Object.hasOwn(PART_KIND, type) ? PART_KIND[type] : undefined
  return kind ? { kind, known: true } : { kind: 'normal', known: false }
}

/** Object metadata keys that are not settings. */
const OBJECT_META = new Set(['', 'name', 'extruder', 'module'])

/** Part metadata keys that are not settings. */
const PART_META = new Set(['name', 'matrix', 'extruder', 'volume_type', 'mesh_stat', 'source_file', 'source_object_id', 'source_volume_id', 'source_offset_x', 'source_offset_y', 'source_offset_z', 'source_in_inches', 'source_in_meters'])

function bakeMesh(p: MeshPart, m: Mat | null, name: string, slot: number): MeshPart {
  if (!m) return { ...p, name, slot }
  const out = new Float32Array(p.positions.length)
  for (let i = 0; i + 2 < p.positions.length; i += 3) {
    const x = p.positions[i]!
    const y = p.positions[i + 1]!
    const z = p.positions[i + 2]!
    out[i] = m[0]! * x + m[4]! * y + m[8]! * z + m[12]!
    out[i + 1] = m[1]! * x + m[5]! * y + m[9]! * z + m[13]!
    out[i + 2] = m[2]! * x + m[6]! * y + m[10]! * z + m[14]!
  }
  return { name, slot, positions: out, indices: p.indices }
}

/** The triangles `first` to `last` (inclusive) of a mesh as a part of their own, with only the vertices they use. */
function subMesh(p: MeshPart, first: number, last: number, name: string, slot: number): MeshPart | null {
  const triCount = p.indices.length / 3
  if (!Number.isInteger(first) || !Number.isInteger(last) || first < 0 || last < first || last >= triCount) return null
  const remap = new Map<number, number>()
  const pos: number[] = []
  const idx = new Uint32Array((last - first + 1) * 3)
  for (let t = first, o = 0; t <= last; t++) {
    for (let c = 0; c < 3; c++, o++) {
      const v = p.indices[t * 3 + c]!
      let n = remap.get(v)
      if (n === undefined) {
        n = remap.size
        remap.set(v, n)
        pos.push(p.positions[v * 3]!, p.positions[v * 3 + 1]!, p.positions[v * 3 + 2]!)
      }
      idx[o] = n
    }
  }
  return { name, slot, positions: new Float32Array(pos), indices: idx }
}

/** Volume and object metadata in Slic3r_PE_model.config that is not a setting. */
const PRUSA_META = new Set(['name', 'volume_type', 'modifier', 'matrix', 'extruder', 'source_file', 'source_object_id', 'source_volume_id', 'source_offset_x', 'source_offset_y', 'source_offset_z', 'source_in_inches', 'source_in_meters', 'mesh_stat', 'text_configuration', 'shape_configuration', 'svg', 'cut_id', 'cut_info'])

interface PrusaVolume {
  first: number
  last: number
  name?: string
  type: string
  extruder?: number
  /** Orca-format settings from the volume's Prusa keys. */
  settings: Record<string, string>
}

function xml(text: string): Document {
  const doc = new DOMParser().parseFromString(text, 'application/xml')
  if (doc.getElementsByTagName('parsererror').length) throw new ProjectReadError('The 3MF model file is not valid XML.')
  return doc
}

const kids = (el: Element, tag: string): Element[] => [...el.children].filter((c) => c.localName === tag)

/** Column-major 4x4 product a * b (b applied first); null is the identity. */
function mul(a: Mat | null, b: Mat | null): Mat | null {
  if (!a) return b
  if (!b) return a
  const out = new Array<number>(16)
  for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) out[c * 4 + r] = a[r]! * b[c * 4]! + a[4 + r]! * b[c * 4 + 1]! + a[8 + r]! * b[c * 4 + 2]! + a[12 + r]! * b[c * 4 + 3]!
  return out
}

/** How deep components may nest, and how many meshes one object may place, before the file is refused. */
const MAX_COMPONENT_DEPTH = 32
const MAX_COMPONENT_MESHES = 10_000

/**
 * The meshes an object of components places, however deep its components nest, each with its transform into the
 * object's space (null when nothing along the way moves it) and the id of the object that holds the mesh. A
 * component's object is looked up in the model part its path names, or without a path in the part the component
 * itself is in. A component that names a missing object, contains itself, or nests too deep refuses the file instead
 * of opening part of it.
 */
function meshLeaves(model: ScannedModel, obj: ScannedObject, modelAt: (path: string | undefined, from: ScannedModel) => ScannedModel): { obj: ScannedObject; id: string; matrix: Mat | null }[] {
  const out: { obj: ScannedObject; id: string; matrix: Mat | null }[] = []
  // The objects on the way down, to see a component that contains itself.
  const open = new Set<ScannedObject>([obj])
  const walk = (m: ScannedModel, o: ScannedObject, matrix: Mat | null, depth: number) => {
    if (depth > MAX_COMPONENT_DEPTH) throw new ProjectReadError('The 3MF nests its components too deep.')
    for (const c of o.components) {
      const part = modelAt(c.path, m)
      const child = part.objects.get(c.objectId)
      if (!child) throw new ProjectReadError('The 3MF has a component that points at an object it does not have.')
      if (open.has(child)) throw new ProjectReadError('The 3MF has a component that contains itself.')
      const at = mul(matrix, c.transform)
      if (child.mesh || !child.components.length) {
        out.push({ obj: child, id: c.objectId, matrix: at })
        if (out.length > MAX_COMPONENT_MESHES) throw new ProjectReadError('The 3MF places too many meshes in one object.')
        continue
      }
      open.add(child)
      walk(part, child, at, depth + 1)
      open.delete(child)
    }
  }
  walk(model, obj, null, 0)
  return out
}

function projectOrigin(config: Uint8Array | undefined): readonly [number, number] {
  return areaOrigin(projectArea(config))
}

/** The project's printable_area, as its settings carry it. */
function projectArea(config: Uint8Array | undefined): unknown {
  if (!config) return undefined
  try {
    const j: unknown = JSON.parse(new TextDecoder().decode(config))
    return j !== null && typeof j === 'object' && !Array.isArray(j) ? (j as Record<string, unknown>)['printable_area'] : undefined
  } catch {
    return undefined
  }
}

/**
 * Bambu Studio and Orca keep where a part sits in its object in the component's transform, in the model's own
 * coordinates, so a part can sit far from its object's origin (m.3mf's at 128, 131 with the object at -53, 128). Models
 * here are stored centered on X and Y, so that offset moves into the object's placement: the position fields then read
 * where the object is, and rotate and scale turn it about itself. Where it prints does not change. Returns the offset.
 *
 * The parts are shifted where they lie, not copied: a big project's meshes would otherwise be held twice while it opens.
 * A buffer `uses` counts more than once (shared by parts or objects) is copied, so each user gets its own shift. Each
 * buffer's shift is recorded, so centering the same parts again (a project laid out again) reads them as they came and
 * moves nothing twice.
 */
export function centerObject(parts: MeshPart[], volumes: ImportedVolume[], t: number[], ears: [number, number, number, number][] | undefined, uses: ReadonlyMap<Float32Array, number>): [number, number] | null {
  // the bounds of the parts as they came, before any shift recorded on them
  let b: { min: number[]; max: number[] } | null = null
  for (const p of parts) {
    const pb = bounds([p], [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1])
    if (!pb) continue
    const [sx, sy] = centered.get(p.positions) ?? [0, 0]
    const min = [pb.min[0] + sx, pb.min[1] + sy, pb.min[2]]
    const max = [pb.max[0] + sx, pb.max[1] + sy, pb.max[2]]
    b = b ? { min: b.min.map((v, i) => Math.min(v, min[i]!)), max: b.max.map((v, i) => Math.max(v, max[i]!)) } : { min, max }
  }
  if (!b) return null
  const cx = (b.min[0]! + b.max[0]!) / 2
  const cy = (b.min[1]! + b.max[1]!) / 2
  if (Math.abs(cx) < 1e-3 && Math.abs(cy) < 1e-3) return null
  const shift = (p: MeshPart): MeshPart => {
    const [sx, sy] = centered.get(p.positions) ?? [0, 0]
    if (sx === cx && sy === cy) return p
    const own = sx === 0 && sy === 0 && (uses.get(p.positions) ?? 1) <= 1
    const out = own ? p.positions : new Float32Array(p.positions)
    const dx = cx - sx
    const dy = cy - sy
    for (let i = 0; i + 2 < out.length; i += 3) {
      out[i] = out[i]! - dx
      out[i + 1] = out[i + 1]! - dy
    }
    centered.set(out, [cx, cy])
    return own ? p : { ...p, positions: out }
  }
  parts.splice(0, parts.length, ...parts.map(shift))
  for (const v of volumes) v.part = shift(v.part)
  if (ears) for (const e of ears) {
    e[0] -= cx
    e[1] -= cy
  }
  t[12] = t[12]! + t[0]! * cx + t[4]! * cy
  t[13] = t[13]! + t[1]! * cx + t[5]! * cy
  t[14] = t[14]! + t[2]! * cx + t[6]! * cy
  return [cx, cy]
}

/** The shift centerObject made in each buffer it moved, by buffer. */
const centered = new WeakMap<Float32Array, readonly [number, number]>()

function plateOffset(index: number, count: number, bed: { widthMm: number; depthMm: number }): [number, number] {
  const cols = Math.max(1, Math.ceil(Math.sqrt(count)))
  const gap = 1.2
  return [(index % cols) * bed.widthMm * gap, -Math.floor(index / cols) * bed.depthMm * gap]
}

/**
 * Numbers per ear in Metadata/brim_ear_points.txt by its format line: 4 for format 0 or none, 5 for format 1 (x y z r
 * and one more that is not used here), null for a format this reader does not know.
 */
function brimEarStride(text: string): 4 | 5 | null {
  const m = /^\s*brim_points_format_version=(.*)$/m.exec(text)
  const v = m?.[1]?.trim()
  return v === undefined || v === '0' ? 4 : v === '1' ? 5 : null
}

/** The note for brim ears in a format this reader does not know, which are left out; undefined otherwise. */
export function brimEarsNote(bytes: Uint8Array | undefined): string | undefined {
  if (!bytes || brimEarStride(new TextDecoder().decode(bytes)) !== null) return undefined
  return "The project's painted brim ears are in a format this version does not read, so they are left out."
}

/**
 * Metadata/brim_ear_points.txt: an optional `brim_points_format_version=` line, then `object_id=N|...` per object
 * (from 1, in the order the build first places them), four numbers per ear (x y z r) in format 0 and five in format 1. Untrusted: an ear with a bad number or a
 * radius outside (0, 50] is dropped on its own, huge lists are cut, and a format this reader does not know gives none.
 */
export function parseBrimEars(bytes: Uint8Array | undefined): Map<number, [number, number, number, number][]> {
  const out = new Map<number, [number, number, number, number][]>()
  if (!bytes) return out
  const text = new TextDecoder().decode(bytes)
  const stride = brimEarStride(text)
  if (stride === null) return out
  for (const line of text.split(/\r?\n/)) {
    const bar = line.indexOf('|')
    const m = /^object_id=(\d+)$/.exec(bar < 0 ? '' : line.slice(0, bar).trim())
    if (!m) continue
    const nums = line.slice(bar + 1).trim().split(/\s+/).map(Number)
    const pts: [number, number, number, number][] = []
    for (let i = 0; i + stride - 1 < nums.length && pts.length < 2000; i += stride) {
      const q = nums.slice(i, i + 4) as [number, number, number, number]
      if (q.every(Number.isFinite) && q[3] > 0 && q[3] <= 50) pts.push(q)
    }
    if (pts.length) out.set(Number(m[1]), pts)
  }
  return out
}

/** Reads project bytes. Throws ProjectReadError with a plain message for anything it cannot use. */
/** Where the Vault marks are: every model part (a mark there covers the whole file) and the per object settings files. */
const MARKED_SETTINGS = ['Metadata/model_settings.config', 'Metadata/Slic3r_PE_model.config']

/**
 * The Vault marks of an unzipped 3MF, read as XML (packages/contracts/src/sx3mf-marks.ts), not by pattern. A mark in
 * any model part is a root mark; one in a settings file belongs to its object.
 */
export function vaultMarksOf(files: ReadonlyMap<string, Uint8Array>, modelRoot?: VaultMark): VaultMarks {
  // The marks of model parts read already (the project worker's), which `files` then leaves out.
  const out: VaultMarks = { root: { ...modelRoot }, objects: new Map() }
  const merge = (to: VaultMark, from: VaultMark) => {
    if (from.listing && !to.listing) to.listing = from.listing
    if (from.creator && !to.creator) to.creator = from.creator
  }
  const dec = new TextDecoder()
  try {
    for (const [name, bytes] of files) {
      if (!/\.model$/i.test(name)) continue
      merge(out.root, readVaultMarks(dec.decode(bytes)).root)
    }
    for (const name of MARKED_SETTINGS) {
      const bytes = files.get(name)
      if (!bytes) continue
      const m = readVaultMarks(dec.decode(bytes), true)
      merge(out.root, m.root)
      for (const [id, mark] of m.objects) {
        const to = out.objects.get(id) ?? {}
        merge(to, mark)
        out.objects.set(id, to)
      }
    }
  } catch (e) {
    if (e instanceof MarkReadError) throw new ProjectReadError(e.message)
    throw e
  }
  return out
}

function sourceOf(m: VaultMark): { modelId?: string; creatorId?: string } | undefined {
  return m.listing || m.creator ? { ...(m.listing ? { modelId: m.listing } : {}), ...(m.creator ? { creatorId: m.creator } : {}) } : undefined
}

/** The listing a 3MF names, for a file the engine opens itself: its root mark, or the first object's. Undefined when it names none or does not unzip. */
export async function vaultSourceOf(bytes: Uint8Array): Promise<{ modelId?: string; creatorId?: string } | undefined> {
  let files
  try {
    files = await unzipEntries(bytes)
  } catch {
    return undefined
  }
  const marks = vaultMarksOf(files)
  if (marks.root.listing) return sourceOf(marks.root)
  const first = [...marks.objects.values()].find((m) => m.listing)
  return first ? sourceOf({ ...marks.root, ...first }) : undefined
}

/**
 * Centers the objects, as one group, on the bed, and sets the group down on it: each object keeps its height in the
 * group, so parts stacked as separate objects (the bands of a two color model) stay stacked.
 */
function placeOnBed(objects: { parts: MeshPart[]; transform: number[] }[], bed: { widthMm: number; depthMm: number }): void {
  const all = objects.map((o) => bounds(o.parts, o.transform)).filter((b): b is NonNullable<typeof b> => b !== null)
  if (all.length === 0) return
  const lo = [Math.min(...all.map((b) => b.min[0])), Math.min(...all.map((b) => b.min[1])), Math.min(...all.map((b) => b.min[2]))]
  const hi = [Math.max(...all.map((b) => b.max[0])), Math.max(...all.map((b) => b.max[1]))]
  const dx = bed.widthMm / 2 - (lo[0]! + hi[0]!) / 2
  const dy = bed.depthMm / 2 - (lo[1]! + hi[1]!) / 2
  for (const o of objects) {
    o.transform[12] = o.transform[12]! + dx
    o.transform[13] = o.transform[13]! + dy
    o.transform[14] = o.transform[14]! - lo[2]!
  }
}

/**
 * How far under the bed a slicer project's object may sit and still be one resting on it. Bambu Studio writes
 * transforms to three decimals, so a part turned on its side lands a few thousandths of a mm off (tangela's ring
 * part at -0.002 mm, from a rotation written as "0.001" instead of 0), and the slice would warn that part of the
 * plate is cut off at z = 0. An object set lower than this on purpose (sunk into the bed) stays where it is.
 */
const SETTLE_MM = 0.05

/** Sets an object that sits a hair under the bed, from the file's rounding, down on it. */
function settleOnBed(o: { parts: MeshPart[]; transform: number[] }): void {
  const b = bounds(o.parts, o.transform)
  if (b && b.min[2] < 0 && b.min[2] > -SETTLE_MM) o.transform[14] = o.transform[14]! - b.min[2]
}

/**
 * Inflates and scans a 3MF project: in the project worker when the page can start one, else here. The caller keeps
 * its bytes (the worker gets a copy).
 */
export async function scanProjectFile(bytes: Uint8Array): Promise<ScannedProject & { parsedIn: 'geom' | 'worker' | 'page' }> {
  const viaGeom = await scanWithGeom(bytes)
  if (viaGeom) return { ...viaGeom, parsedIn: 'geom' as const }
  if (typeof Worker === 'undefined') return scanProject(bytes).then((p) => ({ ...p, parsedIn: 'page' as const }))
  return scanProjectInWorker(bytes).then((p) => ({ ...p, parsedIn: 'worker' as const }))
}

/** Whether projects are read by the geometry engine when it is there (tests turn it off to read them in TypeScript). */
let geomReads = true

export function readProjectsWithGeom(on: boolean): void {
  geomReads = on
}

/**
 * A project read by the geometry engine, with the archive's other entries (settings, history, thumbnails) inflated
 * here. Undefined when there is no engine or it could not read the file: the TypeScript reader then reads it, and
 * words any refusal the way it always has.
 */
async function scanWithGeom(bytes: Uint8Array): Promise<ScannedProject | undefined> {
  if (!geomReads) return undefined
  let g: GeomProject
  try {
    g = await readWithGeom(bytes)
  } catch {
    return undefined
  }
  // A provider that is not the engine (a test's stand-in) answers something else.
  if (!g || !Array.isArray(g.objects) || !Array.isArray(g.plates)) return undefined
  const unzippedAt = performance.timeOrigin + performance.now()
  const files = await unzipEntries(bytes, undefined, (name) => !/\.model$/i.test(name))
  const meta = new Map(g.metadata)
  const marks: VaultMark = { ...(meta.get('sx:Listing') ? { listing: meta.get('sx:Listing')! } : {}), ...(meta.get('sx:Creator') ? { creator: meta.get('sx:Creator')! } : {}) }
  return {
    files,
    models: new Map(),
    marks,
    ...(meta.get('Application')?.trim() ? { application: meta.get('Application')!.trim() } : {}),
    ...(g.doctype ? { markError: 'The 3MF declares a DTD, which is unsafe and not allowed in a 3MF package.' } : {}),
    geom: g,
    unzippedAt,
    scannedAt: performance.timeOrigin + performance.now(),
  }
}

export async function readProject(bytes: Uint8Array, bed: { widthMm: number; depthMm: number }): Promise<ImportedProject> {
  return projectOf(await scanProjectFile(bytes), bed)
}

/**
 * Puts a scanned project together for a bed: objects, parts and volumes from the model parts with the settings files,
 * plates laid out by the bed's size. Cheap next to the scan, so a project is laid out again for another bed without
 * reading it again.
 */
/** One build item's object as a reader put it together, before it is laid out on its plate. */
interface Assembled {
  objectId: string
  /** The plate that lists this instance of the object, by its place in the file; the first that lists the object without. */
  plate?: number
  name: string
  parts: MeshPart[]
  paint: Record<number, PaintOfPart>
  volumes: ImportedVolume[]
  rawPartSettings: Record<string, Record<string, string>>
  rawObjectSettings: Record<string, string>
  /** Normal parts with no filament in the file. */
  noSlot: string[]
  transform: Mat | null
  printable: boolean
  /** Components placed its parts, which may then sit far from the object's origin (centerObject). */
  placed: boolean
}

interface PlateCfg {
  name: string
  plateNo?: number
  bedType?: BedType
  sequence?: 'by-layer' | 'by-object'
  nozzleMap?: number[]
  filamentOrder?: number[]
  objectIds: string[]
}

/** The mixes a list of `mixed_filaments` entries gives, keeping only what a slice can use. */
function usableMixes(v: unknown): MixedFilament[] {
  if (!Array.isArray(v)) return []
  // Mixes on the numbers mixes take, of two different filaments that are not mixes, four at most, one per number.
  const all = decodeMixes(v.filter((e): e is string => typeof e === 'string'))
  const ok = all.filter((m) => m.id >= MIX_LOWEST_ID && m.id <= MIX_TOP_ID && m.components.every((c) => c < MIX_LOWEST_ID) && m.components[0] !== m.components[1] && !m.components.some((c) => all.some((o) => o.id === c)))
  return ok.filter((m, i) => ok.findIndex((o) => o.id === m.id) === i).slice(0, MAX_MIXES)
}

/** The project's mixes from Metadata/slicerx_mixed_filaments.json (`{ "version": 1, "mixes": [...] }`). */
export function projectMixesOf(bytes: Uint8Array | undefined): MixedFilament[] {
  if (!bytes) return []
  try {
    const v = JSON.parse(new TextDecoder().decode(bytes)) as { mixes?: unknown }
    return usableMixes(v?.mixes)
  } catch {
    return []
  }
}

/** A plate's settings from Bambu Studio and Orca's model_settings.config, as both readers give them. */
function plateCfgOf(name: string, index: number, m: Record<string, string>, objectIds: string[], no?: number): PlateCfg {
  // Bambu Studio's per plate filament map: kept when it was set by hand; an automatic one the slicer picks again.
  const maps = (m['filament_maps'] ?? '').split(/[\s,]+/).map(Number).filter((n) => n === 1 || n === 2)
  const manual = (m['filament_map_mode'] === 'Manual' || m['filament_map_mode'] === 'Nozzle Manual') && maps.length > 0
  const order = (m['first_layer_print_sequence'] ?? '').split(/[\s,]+/).map(Number)
  const ordered = order.length > 1 && order.every((n) => Number.isInteger(n) && n > 0) && new Set(order).size === order.length
  const plateNo = no ?? Number(m['plater_id'])
  const bedType = filePlateBedType(m)
  return { name: name || `Plate ${index + 1}`, ...(Number.isInteger(plateNo) && plateNo > 0 ? { plateNo } : {}), ...(bedType ? { bedType } : {}), ...(m['print_sequence'] === 'by object' ? { sequence: 'by-object' as const } : m['print_sequence'] === 'by layer' ? { sequence: 'by-layer' as const } : {}), ...(ordered ? { filamentOrder: order } : {}), ...(manual ? { nozzleMap: maps } : {}), objectIds }
}

/**
 * The objects of a project the geometry engine read (geom-project.ts). The engine gives part types, slots, settings and
 * paint as the file has them, for Bambu Studio, Orca and PrusaSlicer alike; PrusaSlicer's settings are mapped to Orca's
 * keys here, as the app reads them everywhere else. A part of a type the engine does not know is read as a normal
 * part, as the engine and the command line read and slice it, and named for the open note.
 */
async function assembleGeom(g: GeomProject, prusaConfig?: Uint8Array): Promise<Assembly> {
  const plateCfg = g.plates.map((p, i) => plateCfgOf(p.name, i, Object.fromEntries(p.settings), p.objects.map(String), p.id))
  const prusaOverrides = g.layout === 'prusa' ? (await import('@slicerx/settings')).prusaOverrides : null
  const raw = (list: [string, string][]): Record<string, string> => (prusaOverrides ? prusaOverrides(Object.fromEntries(list)) : Object.fromEntries(list))
  // An object's width percents are of its own layer height, read with the project's settings (prusaObjectOverrides).
  const prusaObject = g.layout === 'prusa' ? (await import('@slicerx/settings')).prusaObjectOverrides : null
  const prusaText = prusaConfig ? new TextDecoder().decode(prusaConfig) : undefined
  const objectRaw = (list: [string, string][]): Record<string, string> => (prusaObject ? prusaObject(Object.fromEntries(list), prusaText) : raw(list))
  // A part's width percents are of its object's layer height (prusaPartOverrides).
  const prusaPart = g.layout === 'prusa' ? (await import('@slicerx/settings')).prusaPartOverrides : null
  const partRaw = (list: [string, string][], object: [string, string][]): Record<string, string> => (prusaPart ? prusaPart(Object.fromEntries(list), Object.fromEntries(object), prusaText) : raw(list))
  const items: Assembled[] = []
  const unknownType: string[] = []
  // The engine's note for a part type it does not know names the file's type text; the open note says it in plain
  // words instead (readerNoteOf), so the engine's line is dropped.
  const typeNotes = new Set<string>()
  for (const o of g.objects) {
    const parts: MeshPart[] = []
    const paint: Record<number, PaintOfPart> = {}
    const volumes: ImportedVolume[] = []
    const rawPartSettings: Record<string, Record<string, string>> = {}
    const noSlot: string[] = []
    for (const p of o.parts) {
      const name = p.name || o.name || 'Part'
      if (p.kindText !== null) {
        unknownType.push(name)
        typeNotes.add(`${p.name}: part type ${p.kindText} is not one this reader knows; read as a normal part`)
      }
      const part: MeshPart = { name, slot: p.slot ?? o.slot ?? 1, positions: p.positions, indices: p.indices }
      const own = partRaw(p.settings, o.settings)
      if (p.kind !== 'normal') {
        const role: VolumeRole = p.kind
        volumes.push({ name, role, part, ...(role === 'modifier' && Object.keys(own).length ? { rawSettings: own } : {}), ...(role === 'modifier' && p.slot ? { slot: p.slot } : {}) })
        continue
      }
      const layers: PaintOfPart = geomPaint(p.paint)
      if (Object.keys(layers).length) paint[parts.length] = layers
      // PrusaSlicer's object settings apply to each of its parts; a part's own settings win.
      const settings = prusaOverrides ? { ...objectRaw(o.settings), ...own } : own
      if (Object.keys(settings).length) rawPartSettings[name] = settings
      if (p.slot == null && o.slot == null) noSlot.push(name)
      parts.push(part)
    }
    const plate = g.plates.findIndex((p) => p.id === o.plate && p.objects.includes(o.id))
    items.push({
      objectId: String(o.id),
      ...(plate >= 0 ? { plate } : {}),
      name: o.name || parts[0]?.name || 'Part',
      parts,
      paint,
      volumes,
      rawPartSettings,
      rawObjectSettings: objectRaw(o.settings),
      noSlot,
      transform: geomMatrix(o.transform, g.unitScale),
      printable: o.printable,
      placed: o.parts.some((p) => p.transformed),
    })
  }
  return { plateCfg, items, unknownType, notes: (g.notes ?? []).filter((n) => !typeNotes.has(n)) }
}

/** A project's objects as a reader put them together, with what it read another way or left out. */
interface Assembly {
  plateCfg: PlateCfg[]
  items: Assembled[]
  /** Parts of a type this version does not know, read as normal parts, by name. */
  unknownType: string[]
  /** The geometry engine's own notes on what it skipped or read another way. */
  notes: string[]
}

/** Names in a line: "A", "A and B", "A, B and C", the first five and how many more. */
function namesLine(names: readonly string[]): string {
  if (names.length > 5) return `${names.slice(0, 5).join(', ')} and ${names.length - 5} more`
  return names.length > 1 ? `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}` : (names[0] ?? '')
}

/**
 * One note for what a reader left out of a file or read another way: the geometry engine's notes, each said once, and
 * the parts of a type this version does not know, by name, which were read as normal parts. An engine note that is a
 * whole sentence (a capital first, a period last) is said as it is; the others are joined after "Not everything in
 * this file was read:". The file's own part type text is never shown. Undefined when it read the file whole.
 */
export function readerNoteOf(unknownType: readonly string[], notes: readonly string[]): string | undefined {
  const sentences: string[] = []
  const lines: string[] = []
  const whole: string[] = []
  for (const n of notes) {
    const t = n.trim()
    if (/^[A-Z].*[.!?]$/s.test(t)) {
      if (!whole.includes(t)) whole.push(t)
      continue
    }
    const line = t.replace(/[.;\s]+$/, '')
    if (line && !lines.includes(line)) lines.push(line)
  }
  if (lines.length) sentences.push(`Not everything in this file was read: ${lines.join('; ')}.`)
  sentences.push(...whole)
  const names = [...new Set(unknownType)]
  if (names.length === 1) sentences.push(`${names[0]} is a part of a type this version doesn't know, so it was read as a normal part.`)
  else if (names.length) sentences.push(`${namesLine(names)} are parts of a type this version doesn't know, so they were read as normal parts.`)
  return sentences.length ? sentences.join(' ') : undefined
}

// The maker's app's reading of the keys its project lacks, shared with the MCP server's project slices.
export { withBambuMissingKeys }

/** The objects of a project scanned in TypeScript (project-scan.ts), for hosts without the geometry engine. */
async function assembleScanned(scanned: ScannedProject): Promise<Assembly> {
  const { files } = scanned
  const modelOf = (key: string): ScannedModel => {
    const m = scanned.models.get(key)
    if (!m) throw new ProjectReadError(key === '3D/3dmodel.model' ? 'The 3MF has no model file.' : `The 3MF points at ${key}, which is not in the file.`)
    if ('error' in m) throw new ProjectReadError(m.error)
    return m
  }
  const main = modelOf('3D/3dmodel.model')
  const dec = new TextDecoder()
  // Bambu Studio and Orca keep each object's mesh in its own file, named by the component's p:path.
  // A component without a path points into the model part it is in.
  const modelAt = (path: string | undefined, from: ScannedModel = main): ScannedModel => (path ? modelOf(path.replace(/^\/+/, '')) : from)

  // Object names, part subtypes and slots from Bambu and Orca's settings file.
  const settingsText = files.get('Metadata/model_settings.config')
  interface PartInfo {
    name?: string
    subtype?: string
    extruder?: number
    raw?: Record<string, string>
  }
  const meta = new Map<string, { name?: string; extruder?: number; raw: Record<string, string>; parts: Map<string, PartInfo> }>()
  const plateCfg: PlateCfg[] = []
  // The plate of each instance a plate lists: `instance_id` is its place among the object's build items.
  const plateOfInstance = new Map<string, number>()
  if (settingsText) {
    const cfg = xml(dec.decode(settingsText)).documentElement
    const md = (el: Element) => Object.fromEntries(kids(el, 'metadata').map((m) => [m.getAttribute('key') ?? '', m.getAttribute('value') ?? '']))
    for (const o of kids(cfg, 'object')) {
      const m = md(o)
      const id = o.getAttribute('id') ?? ''
      const parts = new Map<string, PartInfo>()
      for (const p of kids(o, 'part')) {
        const pm = md(p)
        const ext = Number(pm['extruder'])
        const raw = Object.fromEntries(Object.entries(pm).filter(([k]) => k !== '' && !PART_META.has(k)))
        parts.set(p.getAttribute('id') ?? '', { ...(pm['name'] ? { name: pm['name'] } : {}), ...(p.getAttribute('subtype') ? { subtype: p.getAttribute('subtype')! } : {}), ...(Number.isInteger(ext) && ext > 0 ? { extruder: ext } : {}), ...(Object.keys(raw).length ? { raw } : {}) })
      }
      const objExt = Number(m['extruder'])
      const raw = Object.fromEntries(Object.entries(m).filter(([k]) => !OBJECT_META.has(k)))
      meta.set(id, { ...(m['name'] ? { name: m['name'] } : {}), ...(Number.isInteger(objExt) && objExt > 0 ? { extruder: objExt } : {}), raw, parts })
    }
    for (const p of kids(cfg, 'plate')) {
      const m = md(p)
      const listed = kids(p, 'model_instance').map(md)
      for (const i of listed) {
        const key = `${i['object_id']}/${i['instance_id']}`
        if (!plateOfInstance.has(key)) plateOfInstance.set(key, plateCfg.length)
      }
      plateCfg.push(plateCfgOf(m['plater_name'] ?? '', plateCfg.length, m, listed.map((i) => i['object_id'] ?? '')))
    }
  }

  // PrusaSlicer keeps every volume of an object in one mesh; Slic3r_PE_model.config gives each volume's triangle range,
  // type and settings, and the object's own settings, all in Prusa's keys.
  const prusaText = settingsText ? undefined : files.get('Metadata/Slic3r_PE_model.config')
  const prusa = new Map<string, { name?: string; extruder?: number; settings: Record<string, string>; volumes: PrusaVolume[] }>()
  if (prusaText) {
    const { prusaObjectOverrides, prusaPartOverrides } = await import('@slicerx/settings')
    const peConfig = files.get('Metadata/Slic3r_PE.config')
    const peText = peConfig ? dec.decode(peConfig) : undefined
    const cfg = xml(dec.decode(prusaText)).documentElement
    const md = (el: Element) => Object.fromEntries(kids(el, 'metadata').map((m) => [m.getAttribute('key') ?? '', m.getAttribute('value') ?? '']))
    const settingsOnly = (m: Record<string, string>) => Object.fromEntries(Object.entries(m).filter(([k]) => k !== '' && !PRUSA_META.has(k)))
    const slot = (v: string | undefined) => {
      const n = Number(v)
      return Number.isInteger(n) && n > 0 ? n : undefined
    }
    for (const o of kids(cfg, 'object')) {
      const om = md(o)
      // A part's width percents are of its object's layer height (prusaPartOverrides).
      const settingsOf = (vm: Record<string, string>) => prusaPartOverrides(settingsOnly(vm), settingsOnly(om), peText)
      const volumes: PrusaVolume[] = kids(o, 'volume').map((v) => {
        const vm = md(v)
        const ext = slot(vm['extruder'])
        return { first: Number(v.getAttribute('firstid')), last: Number(v.getAttribute('lastid')), ...(vm['name'] ? { name: vm['name'] } : {}), type: vm['volume_type'] ?? (vm['modifier'] === '1' ? 'ParameterModifier' : 'ModelPart'), ...(ext ? { extruder: ext } : {}), settings: settingsOf(vm) }
      })
      const ext = slot(om['extruder'])
      const objectSettings = prusaObjectOverrides(settingsOnly(om), peText)
      prusa.set(o.getAttribute('id') ?? '', { ...(om['name'] ? { name: om['name'] } : {}), ...(ext ? { extruder: ext } : {}), settings: objectSettings, volumes })
    }
  }

  const items: Assembled[] = []
  const unknownType: string[] = []
  const placed = new Map<string, number>()
  for (const item of main.items) {
    const instance = placed.get(item.objectId) ?? 0
    placed.set(item.objectId, instance + 1)
    const plate = plateOfInstance.get(`${item.objectId}/${instance}`)
    const own = main.objects.get(item.objectId)
    if (!own) continue
    // PrusaSlicer writes a further copy of an object as one component that is the first, and lists only the first.
    const only = own.components.length === 1 && !own.mesh ? own.components[0]! : undefined
    const first = only && !only.path && !only.transform && prusa.has(only.objectId) && !prusa.has(item.objectId) ? main.objects.get(only.objectId) : undefined
    const obj = first ?? own
    const info = meta.get(item.objectId)
    const parts: MeshPart[] = []
    const paintByPart: Record<number, PaintOfPart> = {}
    const volumes: ImportedVolume[] = []
    const rawPartSettings: Record<string, Record<string, string>> = {}
    const noSlot: string[] = []
    const pz = prusa.get(first ? only!.objectId : item.objectId)
    const sources: { obj: ScannedObject | undefined; id: string; matrix: Mat | null }[] = pz?.volumes.length && obj.mesh
      ? []
      : obj.components.length
        ? meshLeaves(main, obj, modelAt)
        : [{ obj, id: item.objectId, matrix: null }]
    if (pz?.volumes.length && obj.mesh) {
      // The vertices are stored in the object's space already; a volume's matrix only says how to get its own mesh back.
      for (const v of pz.volumes) {
        const name = v.name ?? pz.name ?? obj.name ?? 'Part'
        const part = subMesh(obj.mesh, v.first, v.last, name, v.extruder ?? pz.extruder ?? 1)
        if (!part) throw new ProjectReadError('The 3MF names a volume outside its object\'s mesh.')
        // A volume type the engine does not know is a normal part, as it slices it.
        const { kind, known } = partKindOf(v.type)
        if (kind !== 'normal') volumes.push({ name, role: kind, part, ...(kind === 'modifier' && Object.keys(v.settings).length ? { rawSettings: v.settings } : {}), ...(kind === 'modifier' && v.extruder ? { slot: v.extruder } : {}) })
        else {
          if (!known) unknownType.push(name)
          // The object's settings apply to each of its parts; a part's own settings win.
          const raw = { ...pz.settings, ...v.settings }
          if (Object.keys(raw).length) rawPartSettings[name] = raw
          if (v.extruder == null && pz.extruder == null) noSlot.push(name)
          parts.push(part)
        }
      }
    }
    for (const src of sources) {
      const mesh = src.obj?.mesh
      if (!mesh) continue
      const pi = info?.parts.get(src.id)
      const { kind, known } = partKindOf(pi?.subtype ?? '')
      const role = kind === 'normal' ? undefined : kind
      const name = pi?.name ?? src.obj?.name ?? info?.name ?? 'Part'
      // A subtype the engine does not know is a normal part, as it slices it; the open note names it.
      if (!known) unknownType.push(name)
      const baked = bakeMesh(mesh, src.matrix, name, pi?.extruder ?? info?.extruder ?? 1)
      if (role) volumes.push({ name, role, part: baked, ...(role === 'modifier' && pi?.raw ? { rawSettings: pi.raw } : {}), ...(role === 'modifier' && pi?.extruder ? { slot: pi.extruder } : {}) })
      else {
        if (mesh.paint) paintByPart[parts.length] = mesh.paint
        if (pi?.raw) rawPartSettings[name] = pi.raw
        if (pi?.extruder == null && info?.extruder == null) noSlot.push(name)
        parts.push(baked)
      }
    }
    items.push({ objectId: item.objectId, ...(plate !== undefined ? { plate } : {}), name: info?.name ?? pz?.name ?? obj.name ?? parts[0]?.name ?? 'Part', parts, paint: paintByPart, volumes, rawPartSettings, rawObjectSettings: info?.raw ?? pz?.settings ?? {}, noSlot, transform: item.transform, printable: item.printable, placed: sources.some((s) => s.matrix) })
  }
  return { plateCfg, items, unknownType, notes: [] }
}

/**
 * Puts a scanned project together for a bed: objects, parts and volumes from the model parts with the settings files,
 * plates laid out by the bed's size. Cheap next to the scan, so a project is laid out again for another bed without
 * reading it again.
 */
export async function projectOf(scanned: ScannedProject, bed: { widthMm: number; depthMm: number }): Promise<ImportedProject> {
  const { files } = scanned
  if (scanned.markError) throw new ProjectReadError(scanned.markError)
  const dec = new TextDecoder()
  // The library stamps sx:Listing and sx:Creator on the root model; they apply to every object without its own.
  const marks = vaultMarksOf(files, scanned.marks)
  const rootSource = sourceOf(marks.root)
  const { plateCfg, items, unknownType, notes: engineNotes } = scanned.geom ? await assembleGeom(scanned.geom, files.get('Metadata/Slic3r_PE.config')) : await assembleScanned(scanned)
  const readerNote = readerNoteOf(unknownType, engineNotes)
  const plateOf = (objectId: string): number => Math.max(0, plateCfg.findIndex((p) => p.objectIds.includes(objectId)))
  const plates: ImportedPlate[] = (plateCfg.length ? plateCfg : [{ name: 'Plate 1', objectIds: [] }]).map((p) => ({ name: p.name, ...(p.sequence ? { sequence: p.sequence } : {}), ...(p.nozzleMap ? { nozzleMap: p.nozzleMap } : {}), ...(p.filamentOrder ? { filamentOrder: p.filamentOrder } : {}), ...(p.plateNo ? { plateNo: p.plateNo } : {}), ...(p.bedType ? { bedType: p.bedType } : {}), objects: [] }))
  const ears = parseBrimEars(files.get('Metadata/brim_ear_points.txt'))
  const earsNote = brimEarsNote(files.get('Metadata/brim_ear_points.txt'))
  // Orca places objects on the machine; the plate counts from the printable area's front left corner.
  const [ax, ay] = projectOrigin(files.get('Metadata/project_settings.config'))
  // Plates after the first sit to the side of it by the size of the bed the project was laid out on.
  const layoutBed = areaSize(projectArea(files.get('Metadata/project_settings.config'))) ?? bed
  // How many parts and volumes use each positions buffer: centerObject copies a shared one rather than moving it.
  const uses = new Map<Float32Array, number>()
  for (const a of items) for (const p of [...a.parts, ...a.volumes.map((v) => v.part)]) uses.set(p.positions, (uses.get(p.positions) ?? 0) + 1)
  // The file numbers objects from 1 in the order the build first places them, each once however many copies it has: the
  // brim ears here, and the layer height profiles and height ranges below.
  const order = [...new Set(items.map((i) => i.objectId))]
  for (const a of items) {
    const { parts, volumes } = a
    if (parts.length === 0) continue
    const pIndex = a.plate ?? plateOf(a.objectId)
    const [ox, oy] = plateOffset(pIndex, plates.length, layoutBed)
    const t = a.transform ? [...a.transform] : [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
    t[12] = t[12]! - ox - ax
    t[13] = t[13]! - oy - ay
    const itemEars = ears.get(order.indexOf(a.objectId) + 1)?.map((e) => [...e] as [number, number, number, number])
    if (a.placed) centerObject(parts, volumes, t, itemEars, uses)
    const own = marks.objects.get(a.objectId)
    const source = own ? sourceOf({ ...marks.root, ...own }) : rootSource
    ;(plates[pIndex] ?? plates[0]!).objects.push({ name: a.name, parts, volumes, transform: t, ...(Object.keys(a.rawPartSettings).length ? { rawPartSettings: a.rawPartSettings } : {}), ...(Object.keys(a.rawObjectSettings).length ? { rawObjectSettings: a.rawObjectSettings } : {}), ...(a.noSlot.length ? { noSlot: a.noSlot } : {}), ...(Object.keys(a.paint).length ? { paint: a.paint } : {}), ...(a.printable ? {} : { printable: false }), ...(itemEars ? { brimPoints: itemEars } : {}), ...(source ? { source } : {}), fileId: a.objectId })
  }
  // Marks from a slicer project's layer slider (@slicerx/threemf/layer-marks, the reader the MCP server's mark tools use).
  const marksText = files.get(MARKS_PART)
  if (marksText) {
    for (const [i, marks] of Object.entries(readLayerMarks(dec.decode(marksText)))) {
      const target = plates[Number(i)]
      if (target) target.marks = marks
    }
  }
  if (plates.every((p) => p.objects.length === 0)) throw new ProjectReadError('The 3MF has nothing to print.')
  // Each object's layer height profile.
  const profilesPart = LAYER_HEIGHTS_PARTS.map((n) => files.get(n)).find((b) => b !== undefined)
  if (profilesPart) {
    const profiles = readLayerHeights(dec.decode(profilesPart))
    for (const pl of plates) {
      for (const o of pl.objects) {
        const own = profiles.get(order.indexOf(o.fileId) + 1)
        if (own?.length) o.layerProfile = own
      }
    }
  }
  // An empty settings file is as if there were none; one that is not JSON settings is left out with a note.
  const read = projectSettingsOf(files.get('Metadata/project_settings.config'))
  // Settings by height, by object (Orca and Bambu Studio's height range modifiers).
  const rangesText = files.get('Metadata/layer_config_ranges.xml')
  if (rangesText) {
    try {
      const { importProject } = await import('@slicerx/settings')
      const ranges = importProject({ projectSettings: read.settings ?? {}, layerRanges: dec.decode(rangesText) }).layerRanges
      for (const pl of plates) {
        for (const o of pl.objects) {
          const index = String(order.indexOf(o.fileId) + 1)
          const own = ranges.filter((r) => r.objectId === index).map((r) => ({ minZ: r.minZ, maxZ: r.maxZ, settings: r.overrides as Record<string, import('@slicerx/contracts').SettingValue> }))
          if (own.length) o.layerRanges = own
        }
      }
    } catch {
      // A damaged ranges file leaves the objects without ranges; the rest still opens.
    }
  }
  let colors: string[] = []
  let settings: Record<string, unknown> = {}
  let settingsFrom: ImportedProject['settingsFrom'] = 'orca'
  let prusaNote: string | undefined
  const ps = read.settings || read.note ? read : undefined
  const pe = ps ? undefined : files.get('Metadata/Slic3r_PE.config')
  if (pe) {
    // A PrusaSlicer project: its config, mapped to the Orca keys and value forms an Orca project carries.
    const { prusaProjectSettings, settingDef } = await import('@slicerx/settings')
    const mapped = prusaProjectSettings(dec.decode(pe))
    settings = mapped.values
    settingsFrom = 'prusaslicer'
    // Values SlicerX reads differently (a shrinkage it would not size the same) are left out, and the open says so.
    const labels = [...new Set(mapped.notApplied.map((d) => settingDef(d.target ?? d.key)?.label).filter((l): l is string => !!l))]
    if (labels.length) prusaNote = `Not applied from its settings: ${labels.map((l) => l.charAt(0).toLowerCase() + l.slice(1)).join(', ')}.`
    if (Array.isArray(settings['filament_colour'])) colors = settings['filament_colour'].filter((c): c is string => typeof c === 'string')
  }
  if (read.settings) {
    settings = withBambuMissingKeys(read.settings, scanned.application)
    if (Array.isArray(settings['filament_colour'])) colors = settings['filament_colour'].filter((c): c is string => typeof c === 'string')
  }
  // A 3MF that is no slicer's project (no project settings: a CAD export, a downloaded model) is placed the way Orca
  // places one (Plater::priv::load_files: center_instances_around_point, then ensure_on_bed): its objects, as one
  // group, centered on the bed and resting on it. Objects at different heights are parts of one model to Orca
  // (looks_like_multipart_object), so the group goes down whole and each keeps its height in it.
  if (!ps && !pe) for (const p of plates) placeOnBed(p.objects, bed)
  else for (const p of plates) for (const o of p.objects) settleOnBed(o)
  const dimensions = parseDimensions(files.get('Metadata/slicerx_dimensions.json'), new Set(plates.flatMap((p) => p.objects.map((o) => o.fileId))))
  const fileIds = new Set(plates.flatMap((p) => p.objects.map((o) => o.fileId)))
  const histories = parseHistories(files, fileIds)
  const note = historyNewer(files) ?? historyLost(files, fileIds, histories)
  // where each object stands as the project opens: a file from before sketches moved with their bodies opens with each
  // sketch where that app showed it
  const standing = new Map(plates.flatMap((p) => p.objects.map((o) => [o.fileId, o.transform] as const)))
  const timeline = parseTimeline(files, fileIds, (id) => standing.get(id))
  // Paint is checked by the open (open-project.ts), against the filaments the project has once it is open.
  return { plates, colors, settings, settingsFrom, dimensions, histories, timeline, namedValues: parseValues(files), mixes: projectMixesOf(files.get('Metadata/slicerx_mixed_filaments.json')), ...plansOf(files, fileIds), ...(note ? { historyNote: note } : {}), ...(read.note ? { settingsNote: read.note } : prusaNote ? { settingsNote: prusaNote } : {}), ...(earsNote ? { earsNote } : {}), ...(readerNote ? { readerNote } : {}) }
}
