// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Steps on exact solids (packages/brep, the brep.* ops) in a replay that asks for them (ReplayRequest.exact, behind a
// developer flag for now). A solid is a cache of the replay itself: a new body step makes one, the kernel's steps
// carry it, and a solid from anywhere else is never read. A step the kernel has no version of, or whose part has no
// solid, returns null and the mesh path runs it; so does a step the kernel fails, with a note. The mesh each step
// leaves is the solid's tessellation, with the solid's faces and keys.
import type { FaceFrame, FreeShape, MovedFace, Polygon, Shape, Vec2, Vec3 } from './types'
import { placeBody } from './numbering'
import { direction, findTriangle, IDENTITY, invert, multiply, newSlot, point, type HistoryMesh, type Mat4, type PaintLayer, type PaintTarget, type PaintTexts, type PrimitiveSpec, type SkippedEdge, type SolidSpec, type Step, type StepParams } from './model'

export type Call = (op: string, request: unknown) => Promise<unknown>

/** What a push on exact solids tells the replay: the face it moved (world), the key it found the face by, and
 * whether a face is left where it moved to. */
export type Pushed = (moved: MovedFace, faceKey: number, reached: boolean) => void

/** A part as replay carries it. */
export interface ExactPart {
  name: string
  slot: number
  positions: ArrayLike<number>
  indices: ArrayLike<number>
  faces?: NonNullable<HistoryMesh['faces']>
  /** The solid's own corner normals for these triangles (HistoryMesh.normals), from its tessellation. */
  normals?: Int16Array
  paint?: PaintTexts
  smb?: string
  /** The solid as a body number in the kernel, when the replay's engine keeps bodies between calls (the worker). */
  body?: number
  /** With `body`, before the part is tessellated: its faces' keys. Its mesh is empty until a step or the result
   * needs it (meshed). */
  unmeshed?: number[]
  /** The shape Add shape made the part as (HistoryMesh.primitive). */
  primitive?: PrimitiveSpec
  /** The part's paint by face, while it is an exact solid (FacePaint): its triangles' paint is made again from it. */
  facePaint?: FacePaint
  /** The planes, in the part's own frame, a height band split its faces along (imprinted), for the edge steps after it. */
  splitAt?: Plane[]
  /** Faces left bare in a layer (HistoryMesh.unpainted). */
  unpainted?: Partial<Record<PaintLayer, number[]>>
}

/** A plane by a point on it and its normal. */
export interface Plane {
  origin: Vec3
  normal: Vec3
}

/**
 * Paint on an exact part, kept by face: per layer, each face painted whole and its text. A face goes by its key, on
 * every piece when a cut split it (each piece keeps the key); one whose key is 0 (a join cleared it, as the face lay
 * flat with a face of the joined shape) goes by its place, a point on it and the way it faces, as picks do. A keyed face keeps its place too, for when a later step merges it into a face whose key is 0. Every tessellation makes the part's triangles again, so their paint is made again from this (paintOfFaces).
 */
export type FacePaint = Partial<Record<PaintLayer, { key: number; at?: Vec3; normal?: Vec3; text: string }[]>>

/**
 * The part's paint by face, or null when some paint covers part of a face only (brushed), which has no form by face.
 * Null too for paint on a part with no faces.
 */
export function facePaintOf(m: Pick<ExactPart, 'positions' | 'indices' | 'faces' | 'paint'>): FacePaint | null {
  const f = m.faces
  if (!m.paint) return {}
  if (!f) return null
  const triangles = Math.floor(m.indices.length / 3)
  const out: FacePaint = {}
  for (const [layer, texts] of Object.entries(m.paint) as [PaintLayer, Record<number, string>][]) {
    // each face's triangles and the one text they all have, or null when they differ or some are bare
    const byFace = new Map<number, { text: string | null; first: number }>()
    for (let t = 0; t < triangles; t++) {
      const id = f.ids[t]!
      const text = texts[t] ?? ''
      const was = byFace.get(id)
      if (!was) byFace.set(id, { text, first: t })
      else if (was.text !== text) was.text = null
    }
    const list: NonNullable<FacePaint[PaintLayer]> = []
    for (const [id, { text, first }] of byFace) {
      if (text === null) return null
      if (!text) continue
      const key = f.keys?.[id] ?? 0
      const [a, b, c] = [0, 1, 2].map((j) => point(IDENTITY, m.positions, 3 * m.indices[3 * first + j]!))
      const n = cross([b![0] - a![0], b![1] - a![1], b![2] - a![2]], [c![0] - a![0], c![1] - a![1], c![2] - a![2]])
      const l = Math.hypot(...n) || 1
      list.push({ key, at: [(a![0] + b![0] + c![0]) / 3, (a![1] + b![1] + c![1]) / 3, (a![2] + b![2] + c![2]) / 3], normal: [n[0] / l, n[1] / l, n[2] / l], text })
    }
    if (list.length) out[layer] = list
  }
  return out
}

/** The triangles' paint from the part's paint by face: every triangle of a face painted whole gets its text. */
export function paintOfFaces(m: Pick<ExactPart, 'positions' | 'indices' | 'faces'>, fp: FacePaint): PaintTexts {
  return paintedFrom(m, fp).paint ?? {}
}

/** The triangles' paint from paint by face, and the faces left bare because entries gave them different texts. */
export function paintedFrom(m: Pick<ExactPart, 'positions' | 'indices' | 'faces'>, fp: FacePaint): Pick<ExactPart, 'paint' | 'unpainted'> {
  const f = m.faces
  const out: PaintTexts = {}
  const bare: NonNullable<ExactPart['unpainted']> = {}
  if (!f) return {}
  const triangles = Math.floor(m.indices.length / 3)
  for (const [layer, list] of Object.entries(fp) as [PaintLayer, NonNullable<FacePaint[PaintLayer]>][]) {
    // each face's text; null for a face two entries give different texts (a merge of faces painted apart), left bare
    const byFace = new Map<number, string | null>()
    const put = (face: number, text: string) => byFace.set(face, byFace.has(face) && byFace.get(face) !== text ? null : text)
    for (const e of list) {
      // a face with a key wherever it is now; one without, or one whose key a later step merged away, the face under
      // its point, when that face has no key either
      const keyed = e.key ? new Set(Array.from(f.keys ?? []).flatMap((k, id) => (k === e.key ? [id] : []))) : new Set<number>()
      if (keyed.size) for (const id of keyed) put(id, e.text)
      else if (e.at && e.normal) {
        const at = findTriangle(m, IDENTITY, e.at, e.normal)
        const face = at >= 0 ? f.ids[at] : undefined
        if (face !== undefined && !(f.keys?.[face] ?? 0)) put(face, e.text)
      }
    }
    const texts: Record<number, string> = {}
    for (let t = 0; t < triangles; t++) {
      const text = byFace.get(f.ids[t]!)
      if (text) texts[t] = text
    }
    if (Object.keys(texts).length) out[layer] = texts
    const apart = [...byFace].flatMap(([id, text]) => (text === null ? [id] : []))
    if (apart.length) bare[layer] = apart
  }
  return { ...(Object.keys(out).length ? { paint: out } : {}), ...(Object.keys(bare).length ? { unpainted: bare } : {}) }
}

/** The kernel operation that splits a body's faces where planes cross them and leaves its shape as it is. */
/**
 * What a band step says when the split of the faces at the band's edges comes back wrong: two pieces with one key
 * (cause `clash`), or a piece not named with the face it came from (cause `unnamed`, on the error and the step status).
 */
export const IMPRINT_UNCLEAN = "This part's faces could not be split cleanly at the band, so the band was not painted."
/** What an edge step says when its edge runs across where a band split the part's faces: the edge is in pieces now. */
export const EDGE_SPLIT_BY_BAND = 'A paint band now splits this edge in two. Pick the edge again to repair this step.'
/** Why a face named in paint by face is bare in the read-back (HistoryMesh.unpainted). */
export const PIECES_PAINTED_APART = 'its pieces were painted differently before a later step joined them'

/** Whether the edge from `a` to `b` (an arc about `center` when given) crosses one of the planes, in the same frame. */
export function edgeCrosses(planes: readonly Plane[], a: Vec3, b: Vec3, center?: Vec3): boolean {
  const side = (p: Plane, q: Vec3) => (q[0] - p.origin[0]) * p.normal[0] + (q[1] - p.origin[1]) * p.normal[1] + (q[2] - p.origin[2]) * p.normal[2]
  return planes.some((p) => {
    const [da, db] = [side(p, a), side(p, b)]
    if ((da < -BAND_EDGE_EPS && db > BAND_EDGE_EPS) || (da > BAND_EDGE_EPS && db < -BAND_EDGE_EPS)) return true
    // an arc can cross and come back: its circle crosses when the plane is nearer its center than the circle reaches
    // across it (counted as crossing, as the arc's own span is not known)
    if (!center) return false
    const u: Vec3 = [a[0] - center[0], a[1] - center[1], a[2] - center[2]]
    const w = cross(u, [b[0] - center[0], b[1] - center[1], b[2] - center[2]])
    const lw = Math.hypot(...w)
    if (lw < 1e-12) return false
    const along = (p.normal[0] * w[0] + p.normal[1] * w[1] + p.normal[2] * w[2]) / lw
    const reach = Math.hypot(...u) * Math.sqrt(Math.max(0, 1 - along * along))
    return Math.abs(side(p, center)) < reach - BAND_EDGE_EPS
  })
}

export const EXACT_IMPRINT = 'brep.imprint'

/** How near a band's edge, mm, a face's corner may be and still count as on the edge rather than across it. */
const BAND_EDGE_EPS = 1e-4

/** The heights (world Z, mm) a height band covers: open below or above, or between two heights in either order. */
export function bandOf(t: { below?: number; above?: number; from?: number; to?: number }): { lo: number; hi: number } {
  if (t.below !== undefined) return { lo: -Infinity, hi: t.below }
  if (t.above !== undefined) return { lo: t.above, hi: Infinity }
  const a = t.from ?? 0
  const b = t.to ?? 0
  return { lo: Math.min(a, b), hi: Math.max(a, b) }
}

/** Each face's lowest and highest corner, and its middle height by area, in world Z at `transform`. */
function faceHeights(m: Pick<ExactPart, 'positions' | 'indices' | 'faces'>, transform: Mat4): Map<number, { lo: number; hi: number; area: number; mid: number }> {
  const out = new Map<number, { lo: number; hi: number; area: number; mid: number }>()
  const f = m.faces
  if (!f) return out
  const at = (v: number) => point(transform, m.positions, 3 * v)
  for (let t = 0; t < Math.floor(m.indices.length / 3); t++) {
    const [a, b, c] = [at(m.indices[3 * t]!), at(m.indices[3 * t + 1]!), at(m.indices[3 * t + 2]!)]
    const u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]]
    const w = [c[0] - a[0], c[1] - a[1], c[2] - a[2]]
    const area = Math.hypot(u[1]! * w[2]! - u[2]! * w[1]!, u[2]! * w[0]! - u[0]! * w[2]!, u[0]! * w[1]! - u[1]! * w[0]!) / 2
    const e = out.get(f.ids[t]!) ?? { lo: Infinity, hi: -Infinity, area: 0, mid: 0 }
    e.lo = Math.min(e.lo, a[2], b[2], c[2])
    e.hi = Math.max(e.hi, a[2], b[2], c[2])
    e.mid = (e.mid * e.area + ((a[2] + b[2] + c[2]) / 3) * area) / (e.area + area || 1)
    e.area += area
    out.set(f.ids[t]!, e)
  }
  return out
}

/** One layer's faces painted whole, each with its key (0 for a face that has none), its text and its area in mm2. */
export function paintedFaces(m: Pick<ExactPart, 'positions' | 'indices' | 'faces' | 'paint'>, layer: PaintLayer): { key: number; text: string; areaMm2: number }[] {
  const texts = m.paint?.[layer]
  const f = m.faces
  if (!texts || !f) return []
  const text = new Map<number, string | null>()
  for (let t = 0; t < Math.floor(m.indices.length / 3); t++) {
    const id = f.ids[t]!
    const v = texts[t] ?? ''
    if (!text.has(id)) text.set(id, v)
    else if (text.get(id) !== v) text.set(id, null)
  }
  const out: { key: number; text: string; areaMm2: number }[] = []
  for (const [id, e] of faceHeights(m, IDENTITY)) {
    const v = text.get(id)
    if (v) out.push({ key: f.keys?.[id] ?? 0, text: v, areaMm2: Math.round(e.area * 100) / 100 })
  }
  return out
}

/** One layer's faces left bare though paint by face named them (unpainted), each with its key, area and the reason. */
export function bareFaces(m: Pick<ExactPart, 'positions' | 'indices' | 'faces' | 'unpainted'>, layer: PaintLayer): { key: number; areaMm2: number; reason: string }[] {
  const ids = m.unpainted?.[layer]
  if (!ids?.length) return []
  const at = faceHeights(m, IDENTITY)
  return ids.map((id) => ({ key: m.faces?.keys?.[id] ?? 0, areaMm2: Math.round((at.get(id)?.area ?? 0) * 100) / 100, reason: PIECES_PAINTED_APART }))
}

/** The band's edges (world Z) that some face of the part crosses: the heights its faces must be split at to be painted whole. */
export function bandCrossings(m: Pick<ExactPart, 'positions' | 'indices' | 'faces'>, transform: Mat4, band: { lo: number; hi: number }): number[] {
  const faces = [...faceHeights(m, transform).values()]
  return [band.lo, band.hi].filter((h) => Number.isFinite(h) && faces.some((e) => e.lo < h - BAND_EDGE_EPS && e.hi > h + BAND_EDGE_EPS))
}

/** The faces a band covers on a part none of whose faces cross its edges (bandCrossings): each by its middle height. */
export function bandFaceIds(m: Pick<ExactPart, 'positions' | 'indices' | 'faces'>, transform: Mat4, band: { lo: number; hi: number }): Set<number> {
  const out = new Set<number>()
  for (const [id, e] of faceHeights(m, transform)) if (e.mid >= band.lo - BAND_EDGE_EPS && e.mid <= band.hi + BAND_EDGE_EPS) out.add(id)
  return out
}

/** The way each named direction of a paint target points, in world, as the engine reads them (paint_ops.rs). */
const SIDES: Record<string, Vec3> = { bottom: [0, 0, -1], top: [0, 0, 1], front: [0, -1, 0], back: [0, 1, 0], left: [-1, 0, 0], right: [1, 0, 0] }

/**
 * The faces a direction target paints whole on an exact part: of the faces with a triangle it picked (`picked`), those
 * whose own normal, the mean of their triangles' by area in world at `transform`, is within the target's angle (30
 * degrees when left out, as the engine takes it). A curved face that only partly faces that way is left out.
 */
export function facingFaceIds(m: Pick<ExactPart, 'positions' | 'indices' | 'faces'>, transform: Mat4, t: Extract<PaintTarget, { kind: 'direction' }>, picked: Iterable<number>): Set<number> {
  const f = m.faces
  const out = new Set<number>()
  if (!f) return out
  const d = typeof t.direction === 'string' ? SIDES[t.direction]! : t.direction
  const l = Math.hypot(...d) || 1
  const cos = Math.cos(((t.angleDeg ?? 30) * Math.PI) / 180)
  const touched = new Set([...picked].map((t) => f.ids[t]!))
  const sum = new Map<number, Vec3>()
  const at = (v: number) => point(transform, m.positions, 3 * v)
  for (let k = 0; k < Math.floor(m.indices.length / 3); k++) {
    const id = f.ids[k]!
    if (!touched.has(id)) continue
    const [a, b, c] = [at(m.indices[3 * k]!), at(m.indices[3 * k + 1]!), at(m.indices[3 * k + 2]!)]
    const n = cross([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]])
    const s = sum.get(id) ?? [0, 0, 0]
    sum.set(id, [s[0] + n[0], s[1] + n[1], s[2] + n[2]])
  }
  for (const [id, n] of sum) {
    const len = Math.hypot(...n)
    if (len > 0 && (n[0] * d[0] + n[1] * d[1] + n[2] * d[2]) / (len * l) >= cos - 1e-9) out.add(id)
  }
  return out
}

/** The body a kernel reply makes (`k`): a held number (told to `solids`), or the solid's text when bodies are not held. */
function bodyOf(solids: Solids, r: unknown, k = 'body'): number | string {
  const v = (r as Record<string, unknown>)[solids.keep ? k : `${k}Smb`]
  if (solids.keep ? typeof v !== 'number' : typeof v !== 'string') throw new Error(`brep: no ${k} in the reply`)
  if (typeof v === 'number') solids.made(v)
  return v as number | string
}

/** The part a kernel reply makes (`k`): held, with its faces' keys and no mesh yet, or tessellated from its text. */
async function madePart(call: Call, solids: Solids, like: Pick<ExactPart, 'name' | 'slot'>, r: unknown, k = 'body', tooBig?: (chars: number, limit: number) => void): Promise<ExactPart> {
  const v = bodyOf(solids, r, k)
  if (typeof v === 'string') return fromSolid(call, like, v, tooBig, (await solids.limit?.()) ?? MAX_SOLID_TEXT)
  const keys = (r as Record<string, unknown>)[`${k}Keys`]
  return { name: like.name, slot: like.slot, positions: [], indices: [], body: v, unmeshed: Array.isArray(keys) ? (keys as number[]) : [] }
}

/**
 * The part with its faces split by the kernel where the heights `at` (world Z at `transform`) cross them, its shape
 * unchanged (EXACT_IMPRINT), and tessellated. A face split in pieces is named by the reply's `split` ([piece, face]
 * key pairs), so paint the part kept by face goes on every piece of the face it was on.
 */
export async function imprinted(call: Call, part: ExactPart, transform: Mat4, at: readonly number[], solids: Solids, tooBig?: (chars: number, limit: number) => void): Promise<ExactPart> {
  const inv = invert(transform)
  const planes = at.map((h) => ({ origin: point(inv, [0, 0, h]), normal: direction(inv, [0, 0, 1]) }))
  const body = part.body !== undefined ? part.body : { smb: part.smb }
  const r = (await call(EXACT_IMPRINT, { body, planes, ...(solids.keep ? { withKeys: true } : { save: true }) })) as Record<string, unknown>
  const made = await madePart(call, solids, part, r, 'body', tooBig)
  const pairs = Array.isArray(r['split']) ? (r['split'] as unknown[]).filter((x): x is [number, number] => Array.isArray(x) && x.length === 2 && x.every(Number.isInteger)) : []
  // every face of the result is one the part had, or a piece the reply names with the face it came from, each key once
  const before = new Set(part.unmeshed ?? Array.from(part.faces?.keys ?? []))
  const after = (made.unmeshed ?? Array.from(made.faces?.keys ?? [])).filter((k) => k)
  const pieces = new Map(pairs)
  if (new Set(after).size !== after.length || pieces.size !== pairs.length) throw new ExactBroken(IMPRINT_UNCLEAN, 'clash')
  if (after.some((k) => !before.has(k) && !before.has(pieces.get(k)!)) || pairs.some(([k, from]) => !after.includes(k) || !before.has(from))) throw new ExactBroken(IMPRINT_UNCLEAN, 'unnamed')
  let facePaint: FacePaint | undefined
  if (part.facePaint) {
    facePaint = {}
    for (const [layer, list] of Object.entries(part.facePaint) as [PaintLayer, NonNullable<FacePaint[PaintLayer]>][]) {
      facePaint[layer] = list.flatMap((e) => [e, ...(e.key ? pairs.filter(([, from]) => from === e.key).map(([key]) => ({ key, text: e.text })) : [])])
    }
  }
  const x: ExactPart = { ...made, ...(facePaint ? { facePaint } : {}), splitAt: [...(part.splitAt ?? []), ...planes] }
  if (x.unmeshed) return meshed(call, x)
  return facePaint ? { ...x, ...paintedFrom(x, facePaint) } : x
}

/** How a replay holds its solids: as text through each call, or (`keep`) as kernel bodies, each one `made` told. */
export interface Solids {
  keep: boolean
  /** New-body lofts are asked exact even on a replay that is not (ReplayRequest.exactLofts). */
  lofts?: boolean
  made: (body: number) => void
  /** Whether the engine makes an exact body for this operation itself (exactOps); asked once a replay. */
  has?: (op: string) => Promise<boolean>
  /** The largest solid text a part keeps, as the engine gives it (exactOps); MAX_SOLID_TEXT when not given. */
  limit?: () => Promise<number>
}

/** The engine operation that lists the operations it has an exact path for. */
export const EXACT_OPS = 'exact.ops'

/** What the engine counts of a body it saves as text, past which it refuses to: edges, or control points of its spline curves and surfaces. */
export type SolidMeasure = 'edges' | 'controlPoints'

/** The most of each measure a body the engine saves as text may have (exact.ops `maxSolid`). Held bodies have no such limit. */
export type MaxSolid = Record<SolidMeasure, number>

const isCount = (n: unknown): n is number => typeof n === 'number' && Number.isInteger(n) && n > 0

/**
 * The operations the engine makes exact bodies for, the largest solid text it takes, and how detailed a body it saves
 * as text may be, as it answers EXACT_OPS (`{ ops: [...], maxSolidText, maxSolid: { edges, controlPoints } }`). An
 * engine without the kernel lists none, and one that does not know the question has none either. An engine that
 * gives no text limit has MAX_SOLID_TEXT; one that gives no `maxSolid` counts nothing.
 */
export async function exactOps(call: Call): Promise<{ ops: Set<string>; maxSolidText: number; maxSolid?: MaxSolid }> {
  try {
    const r = (await call(EXACT_OPS, {})) as { ops?: unknown; maxSolidText?: unknown; maxSolid?: { edges?: unknown; controlPoints?: unknown } } | null
    const limit = r?.maxSolidText
    const most = r?.maxSolid
    return {
      ops: new Set(Array.isArray(r?.ops) ? r.ops.filter((o): o is string => typeof o === 'string') : []),
      maxSolidText: isCount(limit) ? limit : MAX_SOLID_TEXT,
      ...(most && isCount(most.edges) && isCount(most.controlPoints) ? { maxSolid: { edges: most.edges, controlPoints: most.controlPoints } } : {}),
    }
  } catch (e) {
    if ((e as { name?: string }).name === 'AbortError') throw e
    return { ops: new Set(), maxSolidText: MAX_SOLID_TEXT }
  }
}

/** The largest solid text kept with a part; a bigger one is dropped and the part goes on on the mesh, and the step says so. */
export const MAX_SOLID_TEXT = 8 * 1024 * 1024

/** `chars` and the limit in millions, to one place, or to as many more as it takes for the two to read apart. */
function inMillions(chars: number, limit: number): [string, string] {
  const m = (n: number, places: number) => (n / 1e6).toFixed(places).replace(/\.?0+$/, '')
  let places = 1
  while (places < 6 && m(chars, places) === m(limit, places)) places++
  return [m(chars, places), m(limit, places)]
}

/** A measure's words in a sentence. */
const MEASURE_WORDS: Record<SolidMeasure, string> = { edges: 'edges', controlPoints: 'control points' }

/** A count as a sentence gives it, with thousands set apart: 3,412. */
const counted = (n: number): string => n.toLocaleString('en-US')

/** A part grown too detailed to stay exact, in a design that need not stay exact: the rest is built as a mesh. `size` ends without a stop. */
const MESH_FROM_HERE = (size: string): string => `This part is now too detailed to stay an exact solid, so from this step on it is built as a mesh. (${size}.)`

/** A step that would make a part too detailed to stay exact, in a design that must stay exact. */
const STAYS_EXACT = (size: string): string => `this step would make the part too detailed to stay an exact solid (${size}).`

/**
 * What a step says when the part's exact solid grew past the limit (`max`): from this step on the part is built as a
 * mesh, or, in a design that must stay exact (`strict`), the step cannot stay exact. Without `measure` the size is the
 * solid's text in characters and `max` the engine's text limit or MAX_SOLID_TEXT; with it, what the engine counted
 * when it refused to save the body as text (TooBig).
 */
export function solidTooBig(size: number, strict: boolean, max = MAX_SOLID_TEXT, measure?: SolidMeasure): string {
  if (measure) {
    const said = `${counted(size)} ${MEASURE_WORDS[measure]}, limit ${counted(max)}`
    return strict ? STAYS_EXACT(said) : MESH_FROM_HERE(said)
  }
  const [now, limit] = inMillions(size, max)
  return strict ? STAYS_EXACT(`size ${now} million, limit ${limit} million`) : MESH_FROM_HERE(`Size ${now} million, limit ${limit} million`)
}

/**
 * The engine's refusal of a body too big for it, as its error reply gives it: `{ error, tooBig: { size, limit,
 * measure } }`. An engine that counts no measure (an older one) gives the size and limit alone.
 */
export interface TooBig {
  size: number
  limit: number
  measure?: SolidMeasure
}

/** The size and limit an engine error carries (withTooBig), or undefined for any other error, an older engine's too. */
export function tooBigOf(e: unknown): TooBig | undefined {
  const t = (e as { tooBig?: { size?: unknown; limit?: unknown; measure?: unknown } } | null)?.tooBig
  if (!t || !Number.isInteger(t.size) || !Number.isInteger(t.limit)) return undefined
  const measure = t.measure === 'edges' || t.measure === 'controlPoints' ? t.measure : undefined
  return { size: t.size as number, limit: t.limit as number, ...(measure ? { measure } : {}) }
}

/** `error` carrying the size and limit of the engine's reply (or answer) when it refused a body too big for it. */
export function withTooBig<E extends Error>(error: E, reply: unknown): E {
  const t = tooBigOf(reply)
  return t ? Object.assign(error, { tooBig: t }) : error
}

/**
 * An engine error's own words, without what its host put before them: the command line host's "sx-geom <op>: ", a
 * tool answer's "invalid_input: " and the engine's "brep: ". Each host words the same refusal its own way (the app's
 * native engine drops "brep: ", the served engine keeps it, the command line host adds the op), and a replay that
 * decides by the words reads them the same from every host.
 */
export function engineWords(e: unknown): string {
  const said = e instanceof Error ? e.message : String(e)
  return said.replace(/^sx-geom [a-z.]+: /, '').replace(/^invalid_input: /, '').replace(/^brep: /, '')
}

/** The note on a step the kernel could not do, which then ran on the mesh. */
export const EXACT_FELL_BACK = 'The exact solid could not do this step, so it ran on the mesh.'

/** The note on a step with no exact path that an exact part goes through, once: the part is a mesh from then on. */
export const EXACT_MESH_FROM_HERE = 'This step works on the mesh, so this part is no longer an exact solid from here on.'

/** Thrown for an answer that is the step's real outcome, not a kernel failure (no fallback). */
export class ExactBroken extends Error {
  /** For a developer, never shown: which cause the sentence covers, when it covers more than one (StepStatus.cause). */
  override readonly cause?: string
  constructor(message: string, cause?: string) {
    super(message)
    if (cause) this.cause = cause
  }
}

/** A box, mm: its least corner and its greatest. */
export type Box3 = { lo: Vec3; hi: Vec3 }

/**
 * A join or cut that did not reach the part: a pattern leaves that copy out, as the mesh path does. `shape` is the box
 * the step's shape filled, in world at the step's transform, when the step knows it (missedWhere).
 */
export class ExactMissed extends ExactBroken {
  readonly shape?: Box3
  constructor(message: string, shape?: Box3) {
    super(message)
    if (shape) this.shape = shape
  }
}

/**
 * The engine's answer to brep.tessellate, in either form it comes in. The numbers are lists or typed arrays. `faces`
 * is one entry per face, or the face table with its keys beside it; `faceIds` names each triangle's face. `normals`
 * are packed corner normals, six per triangle, when the engine reads them off the solid. Anything else in the answer
 * is left alone.
 */
export interface Tessellated {
  positions: ArrayLike<number>
  indices: ArrayLike<number>
  faceIds?: ArrayLike<number>
  faces?: { surface: unknown; key?: number; from?: number }[] | { table: unknown[]; keys?: number[]; from?: number[] }
  normals?: ArrayLike<number>
}

/** A part from a solid: its tessellation with faces and keys, and the solid's text unless it is longer than `limit`. */
export async function fromSolid(call: Call, like: Pick<ExactPart, 'name' | 'slot'>, smb: string, tooBig?: (chars: number, limit: number) => void, limit = MAX_SOLID_TEXT): Promise<ExactPart> {
  if (smb.length > limit) tooBig?.(smb.length, limit)
  const t = (await call('brep.tessellate', { body: { smb } })) as Tessellated
  return { name: like.name, slot: like.slot, ...tessellated(t), ...(smb.length <= limit ? { smb } : {}) }
}

/** The part with its body tessellated, when it has not been yet. */
export async function meshed<P extends ExactPart>(call: Call, p: P): Promise<P> {
  if (!p.unmeshed || p.body === undefined) return p
  // normals come from this tessellation or not at all
  const { unmeshed: _keys, normals: _old, paint: _paint, unpainted: _bare, ...rest } = p
  const mesh = tessellated((await call('brep.tessellate', { body: p.body })) as Tessellated)
  // paint kept by face goes on the new triangles
  return { ...rest, ...mesh, ...(p.facePaint ? paintedFrom(mesh, p.facePaint) : {}) } as P
}

/** The part fields a tessellation gives, from either form of the answer. */
export function tessellated(t: Tessellated): Pick<ExactPart, 'positions' | 'indices' | 'faces' | 'normals'> {
  const triangles = Math.floor(t.indices.length / 3)
  // packed normals count only when every triangle corner has its pair
  const normals = t.normals && t.normals.length === triangles * 6 ? (t.normals instanceof Int16Array ? t.normals : Int16Array.from(t.normals)) : undefined
  // positions as every host stores them, in f32: an answer in lists (sx-geom run once per call) carries the kernel's
  // f64 points, whose flat faces sit up to a few 1e-14 mm off their plane, and a later mesh join on such a face leaves
  // slivers that cross once stored
  const positions = t.positions instanceof Float32Array ? t.positions : Float32Array.from(t.positions)
  const mesh = { positions, indices: t.indices, ...(normals ? { normals } : {}) }
  const given = t.faces
  const from = t.faceIds
  if (!given || !from || from.length !== triangles) return mesh
  const table = Array.isArray(given) ? given.map((f) => f.surface) : [...given.table]
  const keys = Array.isArray(given) ? given.map((f) => f.key ?? 0) : table.map((_, i) => given.keys?.[i] ?? 0)
  // the key of the face each face came from, where a join cleared its own
  const came = Array.isArray(given) ? given.map((f) => f.from ?? 0) : table.map((_, i) => given.from?.[i] ?? 0)
  const known = table.length
  const placed = (id: number) => Number.isInteger(id) && id >= 0 && id < known
  let ids = from
  for (let i = 0; i < from.length; i++) {
    if (placed(from[i]!)) continue
    // a triangle the kernel could not place on a face gets a face of its own kind, with no key
    table.push({ kind: 'other' })
    keys.push(0)
    came.push(0)
    ids = Array.from(from, (id) => (placed(id) ? id : known))
    break
  }
  return { ...mesh, faces: { ids, table, ...(keys.some((k) => k) ? { keys } : {}), ...(came.some((k) => k) ? { from: came } : {}) } }
}

const dot = (a: Vec3, b: Vec3) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
const cross = (a: Vec3, b: Vec3): Vec3 => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]

/** How a transform keeps shapes: 1 when it only turns and moves, -1 when it mirrors as well, 0 when it stretches. */
function handOf(m: Mat4): 1 | -1 | 0 {
  const x: Vec3 = [m[0]!, m[1]!, m[2]!]
  const y: Vec3 = [m[4]!, m[5]!, m[6]!]
  const z: Vec3 = [m[8]!, m[9]!, m[10]!]
  const near = (a: number, b: number) => Math.abs(a - b) < 1e-9
  if (!(near(dot(x, x), 1) && near(dot(y, y), 1) && near(dot(z, z), 1) && near(dot(x, y), 0) && near(dot(y, z), 0) && near(dot(x, z), 0))) return 0
  return dot(cross(x, y), z) < 0 ? -1 : 1
}

/** The step's transform as a frame when it only turns and moves (the kernel's ops are rigid), else null. */
export function rigidFrame(m: Mat4): { origin: Vec3; u: Vec3; normal: Vec3 } | null {
  if (handOf(m) !== 1) return null
  return { origin: [m[12]!, m[13]!, m[14]!], u: [m[0]!, m[1]!, m[2]!], normal: [m[8]!, m[9]!, m[10]!] }
}

/** A piece of a kernel loop: a line to `to`, or an arc to it around `center` (sweep counterclockwise positive). */
type Piece = { to: Vec2; center?: Vec2; sweepDeg?: number }
type Ellipse = { center: Vec2; widthMm: number; heightMm: number; angleDeg: number }
type Loop = { points: Vec2[] } | { center: Vec2; diameterMm: number } | Ellipse | { start: Vec2; segments: Piece[] }
type Profile = { outer: Loop; holes: Loop[] }

/** The same loop the other way round, each arc swept back. */
function reversed(start: Vec2, segments: Piece[]): Piece[] {
  const ends = [start, ...segments.map((g) => g.to)]
  return segments.map((_, k) => {
    const i = segments.length - 1 - k
    const g = segments[i]!
    return { to: ends[i]!, ...(g.center ? { center: g.center, sweepDeg: -g.sweepDeg! } : {}) }
  })
}

/** A kernel loop as a ring of points, each arc in pieces of at most 5 degrees. */
function ring(l: Loop): Vec2[] {
  if ('points' in l) return l.points
  if ('widthMm' in l) {
    const [a, b, t] = [l.widthMm / 2, l.heightMm / 2, (l.angleDeg * Math.PI) / 180]
    return Array.from({ length: 72 }, (_, i): Vec2 => {
      const [x, y] = [a * Math.cos((i * Math.PI) / 36), b * Math.sin((i * Math.PI) / 36)]
      return [l.center[0] + x * Math.cos(t) - y * Math.sin(t), l.center[1] + x * Math.sin(t) + y * Math.cos(t)]
    })
  }
  if ('center' in l) {
    const r = l.diameterMm / 2
    return Array.from({ length: 72 }, (_, i): Vec2 => [l.center[0] + r * Math.cos((i * Math.PI) / 36), l.center[1] + r * Math.sin((i * Math.PI) / 36)])
  }
  const out: Vec2[] = []
  let from = l.start
  for (const g of l.segments) {
    out.push(from)
    if (g.center) {
      const [cx, cy] = g.center
      const a0 = Math.atan2(from[1] - cy, from[0] - cx)
      const r = Math.hypot(from[0] - cx, from[1] - cy)
      const n = Math.max(1, Math.ceil(Math.abs(g.sweepDeg!) / 5))
      for (let k = 1; k < n; k++) {
        const a = a0 + (((g.sweepDeg! * k) / n) * Math.PI) / 180
        out.push([cx + r * Math.cos(a), cy + r * Math.sin(a)])
      }
    }
    from = g.to
  }
  return out
}

/** A rectangle's corner radii at its +x (front) and -x (back) ends, as the engine reads them (sx-geom face.rs end_radii). */
export function endRadii(shape: Extract<Shape, { type: 'rectangle' }>): [number, number] {
  const corner = shape.cornerRadiusMm ?? 0
  return [shape.frontRadiusMm ?? corner, shape.backRadiusMm ?? corner]
}

/**
 * A slot or a rounded rectangle as lines and arcs, counterclockwise, centered on the origin. A rectangle's two +x
 * corners take the front radius and its two -x corners the back one (endRadii); a radius of half the height makes that
 * end one half circle, and a side the rounds use up whole is left out.
 */
export function roundedOutline(shape: Shape): Loop | null {
  if (shape.type === 'slot') {
    const r = shape.widthMm / 2
    const x = shape.lengthMm / 2 - r
    if (!(r > 0) || x < 0) return null
    return { start: [-x, -r], segments: [{ to: [x, -r] }, { to: [x, r], center: [x, 0], sweepDeg: 180 }, { to: [-x, r] }, { to: [-x, -r], center: [-x, 0], sweepDeg: 180 }] }
  }
  if (shape.type !== 'rectangle') return null
  const w = shape.widthMm / 2
  const h = shape.heightMm / 2
  const [f, b] = endRadii(shape)
  if (!(w > 0 && h > 0 && f >= 0 && b >= 0 && f + b > 0 && f <= h && b <= h && f + b <= 2 * w)) return null
  const segments: Piece[] = []
  let at: Vec2 = [w, -h + f]
  const line = (to: Vec2): void => {
    if (Math.hypot(to[0] - at[0], to[1] - at[1]) > 1e-9) segments.push({ to })
    at = to
  }
  const round = (to: Vec2, center: Vec2, r: number): void => {
    if (!(r > 0)) return
    const last = segments.at(-1)
    // two rounds about one center (an end of half the height) are one half circle
    if (last?.center && last.center[0] === center[0] && last.center[1] === center[1]) {
      last.to = to
      last.sweepDeg! += 90
    } else segments.push({ to, center, sweepDeg: 90 })
    at = to
  }
  const start = at
  line([w, h - f])
  round([w - f, h], [w - f, h - f], f)
  line([-w + b, h])
  round([-w, h - b], [-w + b, h - b], b)
  line([-w, -h + b])
  round([-w + b, -h], [-w + b, -h + b], b)
  line([w - f, -h])
  round(start, [w - f, -h + f], f)
  // a front end of half the height starts the loop on its half circle: the loop starts where that half circle does
  const [first, last] = [segments[0]!, segments.at(-1)!]
  if (segments.length > 2 && first.center && last.center && first.center[0] === last.center[0] && first.center[1] === last.center[1]) {
    segments.pop()
    first.sweepDeg! += last.sweepDeg!
    return { start: segments.at(-1)!.to, segments }
  }
  return { start, segments }
}

/**
 * A new body's outline as the kernel's loops, in the frame, or null for one only the mesh path draws. A sketch's
 * loops come from the engine (sketch.curves), nested and exact. A problem the sketch's own check finds (loops that
 * cross, a loop left open) is the step's on either path, so it throws as the mesh path says it, before any "not
 * supported"; a sketch that is fine but has no exact version yet (a spline) goes to the mesh path.
 */
async function loops(call: Call, shape: Shape | FreeShape, placement: { center?: Vec2; rotationDeg?: number }, flipV: boolean): Promise<Profile[] | null> {
  const [cx, cy] = placement.center ?? [0, 0]
  const a = ((placement.rotationDeg ?? 0) * Math.PI) / 180
  const c = Math.cos(a)
  const s = Math.sin(a)
  // as the engine places a shape (sx-geom face.rs): turned about its center, then moved
  const at = (p: Vec2): Vec2 => {
    const q: Vec2 = [cx + c * p[0] - s * p[1], cy + s * p[0] + c * p[1]]
    return flipV ? [q[0], -q[1]] : q
  }
  // placed in the frame and kept counterclockwise there, as the kernel wants
  const placed = (l: Loop): Loop => {
    if ('points' in l) {
      const ring = l.points.map(at)
      return { points: flipV ? ring.reverse() : ring }
    }
    if ('start' in l) {
      const start = at(l.start)
      const segments = l.segments.map((g) => ({ to: at(g.to), ...(g.center ? { center: at(g.center), sweepDeg: flipV ? -g.sweepDeg! : g.sweepDeg! } : {}) }))
      return { start, segments: flipV ? reversed(start, segments) : segments }
    }
    // turned with the placement, and mirrored with the frame
    if ('widthMm' in l) return { center: at(l.center), widthMm: l.widthMm, heightMm: l.heightMm, angleDeg: (flipV ? -1 : 1) * (l.angleDeg + (placement.rotationDeg ?? 0)) }
    return { center: at(l.center), diameterMm: l.diameterMm }
  }
  let profiles: Profile[]
  if (shape.type === 'sketch') {
    try {
      profiles = (await call('sketch.curves', { loops: shape.loops })) as Profile[]
    } catch (e) {
      // the same check the mesh path runs on the sketch first (sx-geom sketch.rs), and the same sentence: its first issue
      const c = (await call('sketch.check', { loops: shape.loops }).catch(() => null)) as { issues?: unknown[] } | null
      if (c?.issues?.length) throw new ExactBroken(e instanceof Error ? e.message : String(e))
      return null
    }
  } else if (shape.type === 'circle') {
    profiles = [{ outer: { center: [0, 0], diameterMm: shape.diameterMm }, holes: [] }]
  } else if (shape.type === 'ellipse') {
    profiles = [{ outer: { center: [0, 0], widthMm: shape.widthMm, heightMm: shape.heightMm, angleDeg: 0 }, holes: [] }]
  } else if (shape.type === 'rectangle' && !endRadii(shape).some((r) => r > 0)) {
    const w = shape.widthMm / 2
    const h = shape.heightMm / 2
    profiles = [{ outer: { points: [[-w, -h], [w, -h], [w, h], [-w, h]] }, holes: [] }]
  } else if (shape.type === 'polygon') {
    const n = shape.sides
    const apothem = shape.fit === 'circumscribed' ? shape.diameterMm / 2 : (shape.diameterMm / 2) * Math.cos(Math.PI / n)
    const r = apothem / Math.cos(Math.PI / n)
    const start = -Math.PI / 2 - Math.PI / n
    profiles = [{ outer: { points: Array.from({ length: n }, (_, i): Vec2 => [r * Math.cos(start + (2 * Math.PI * i) / n), r * Math.sin(start + (2 * Math.PI * i) / n)]) }, holes: [] }]
  } else {
    const l = roundedOutline(shape as Shape)
    if (!l) return null
    profiles = [{ outer: l, holes: [] }]
  }
  return profiles.map((p) => ({ outer: placed(p.outer), holes: p.holes.map(placed) }))
}

/** The box outlines in a frame fill, run from `z[0]` to `z[1]` along its normal, in world at `t`. */
function filled(t: Mat4, f: { origin: Vec3; u: Vec3; normal: Vec3 }, polygons: readonly Profile[], z: readonly [number, number]): Box3 {
  const v = cross(f.normal, f.u)
  const lo: Vec3 = [Infinity, Infinity, Infinity]
  const hi: Vec3 = [-Infinity, -Infinity, -Infinity]
  for (const q of polygons)
    for (const [a, b] of ring(q.outer))
      for (const h of z) {
        const w = point(t, [0, 1, 2].map((k) => f.origin[k]! + a * f.u[k]! + b * v[k]! + h * f.normal[k]!) as Vec3)
        for (let k = 0; k < 3; k++) {
          lo[k] = Math.min(lo[k]!, w[k]!)
          hi[k] = Math.max(hi[k]!, w[k]!)
        }
      }
  return { lo, hi }
}

/** Where a new body runs along the frame's normal, as the engine reads the spec (sx-geom face.rs). */
function range(spec: Extract<StepParams, { op: 'shape.extrude' }>['spec']): [number, number] | null {
  const d = spec.distanceMm
  // a cut goes into the face, as in sx-geom face.rs
  const sign = (spec.operation === 'cut' ? -1 : 1) * (spec.flip ? -1 : 1) * (d < 0 ? -1 : 1)
  const m = Math.abs(d)
  const extent = spec.extent ?? 'oneSide'
  const [a, b] = extent === 'symmetric' ? [-m, m] : extent === 'twoSides' ? [-sign * (spec.distance2Mm ?? 0), sign * m] : [0, sign * m]
  return a < b ? [a, b] : [b, a]
}

/** A frame given in world at the step's transform, in the part's own coordinates. */
function localFrame(s: Step, f: FaceFrame): { origin: Vec3; u: Vec3; normal: Vec3 } {
  const inv = invert(s.transform)
  return { origin: point(inv, f.origin), u: direction(inv, f.u), normal: direction(inv, f.normal) }
}

/**
 * Whether a part's triangles are still the shape Add shape made: a closed mesh whose every vertex sits on the shape
 * (a box's corners, a cylinder's or cone's rims and axis ends, a sphere's surface) and that reaches its full size.
 * A part that was edited, scaled or turned since stays on the mesh. Within a millionth of the part's size, as an f32
 * position is stored, plus a hundred thousandth of the size.
 */
export function fits(spec: PrimitiveSpec, positions: ArrayLike<number>, indices: ArrayLike<number>): boolean {
  const { origin: o, u, normal: n } = spec.frame
  const v = cross(n, u)
  const size = spec.type === 'box' ? Math.max(...spec.sizeMm) : spec.type === 'sphere' ? spec.diameterMm : Math.max(spec.diameterMm, spec.heightMm)
  const far = Math.max(...o.map(Math.abs)) + size
  const tol = 1e-5 * size + 1e-6 * far
  const near = (a: number, b: number) => Math.abs(a - b) <= tol
  if (positions.length < 12 || indices.length < 12) return false
  const lo = [Infinity, Infinity, Infinity]
  const hi = [-Infinity, -Infinity, -Infinity]
  for (let i = 0; i + 2 < positions.length; i += 3) {
    const d: Vec3 = [positions[i]! - o[0], positions[i + 1]! - o[1], positions[i + 2]! - o[2]]
    const q = [dot(d, u), dot(d, v), dot(d, n)]
    for (let k = 0; k < 3; k++) {
      lo[k] = Math.min(lo[k]!, q[k]!)
      hi[k] = Math.max(hi[k]!, q[k]!)
    }
    const [x, y, z] = q as [number, number, number]
    const rho = Math.hypot(x, y)
    if (spec.type === 'box') {
      const [w, dp, h] = spec.sizeMm
      if (!(near(Math.abs(x), w / 2) && near(Math.abs(y), dp / 2) && (near(z, 0) || near(z, h)))) return false
    } else if (spec.type === 'sphere') {
      const r = spec.diameterMm / 2
      if (!near(Math.hypot(x, y, z - r), r)) return false
    } else {
      const h = spec.heightMm
      const top = spec.type === 'cone' ? spec.topDiameterMm / 2 : spec.diameterMm / 2
      const rim = near(z, 0) ? spec.diameterMm / 2 : near(z, h) ? top : NaN
      if (!(near(rho, rim) || (near(rho, 0) && (near(z, 0) || near(z, h))))) return false
    }
  }
  const [ex, ey, ez] = spec.type === 'box' ? [spec.sizeMm[0] / 2, spec.sizeMm[1] / 2, spec.sizeMm[2]] : spec.type === 'sphere' ? [spec.diameterMm / 2, spec.diameterMm / 2, spec.diameterMm] : [spec.diameterMm / 2, spec.diameterMm / 2, spec.heightMm]
  if (!(near(lo[2]!, 0) && near(hi[2]!, ez) && near(hi[0]!, ex) && near(-lo[0]!, ex) && near(hi[1]!, ey) && near(-lo[1]!, ey))) {
    // a round rim's sides need not have a vertex on every axis; its height and widest point must still be there
    if (spec.type === 'box' || !(near(lo[2]!, 0) && near(hi[2]!, ez))) return false
  }
  // closed: each edge used an even number of times, corners welded to 1 um so split vertices count once
  const weld = new Map<string, number>()
  const id: number[] = []
  for (let i = 0; i + 2 < positions.length; i += 3) {
    const key = `${Math.round(positions[i]! * 1000)},${Math.round(positions[i + 1]! * 1000)},${Math.round(positions[i + 2]! * 1000)}`
    if (!weld.has(key)) weld.set(key, weld.size)
    id.push(weld.get(key)!)
  }
  const edges = new Map<number, number>()
  const nv = weld.size
  for (let t = 0; t + 2 < indices.length; t += 3) {
    for (let k = 0; k < 3; k++) {
      const a = id[indices[t + k]!]!
      const b = id[indices[t + ((k + 1) % 3)]!]!
      if (a === b) continue
      const key = Math.min(a, b) * nv + Math.max(a, b)
      edges.set(key, (edges.get(key) ?? 0) + 1)
    }
  }
  for (const c of edges.values()) if (c % 2 !== 0) return false
  return true
}

/** A kernel loop moved by (dx, dy) in its frame. */
function shiftLoop(l: Loop, dx: number, dy: number): Loop {
  const at = (q: Vec2): Vec2 => [q[0] + dx, q[1] + dy]
  if ('points' in l) return { points: l.points.map(at) }
  if ('start' in l) return { start: at(l.start), segments: l.segments.map((g) => ({ ...g, to: at(g.to), ...(g.center ? { center: at(g.center) } : {}) })) }
  return { ...l, center: at(l.center) }
}

/**
 * The copies (from 0) whose every tool the kernel names in its reply's `missed` (indices of the outlines or cutters,
 * in request order, each copy `per` of them in a row), or null when the reply has no `missed` list.
 */
function missedCopies(r: unknown, per: number, count: number): number[] | null {
  const m = (r as { missed?: unknown }).missed
  if (!Array.isArray(m) || !m.every((k) => Number.isInteger(k))) return null
  const gone = new Set(m as number[])
  return Array.from({ length: count }, (_, j) => j).filter((j) => Array.from({ length: per }, (_, t) => j * per + t).every((k) => gone.has(k)))
}

/** How close a pattern's copy move must come to a plain shift (no turn) to be laid in one exact call, unitless. */
const SHIFT_ONLY = 1e-9

/** The shift of a move with no turn in it, or null when it turns or mirrors. */
function shiftOf(m: Mat4): Vec3 | null {
  const id = [1, 0, 0, 0, 1, 0, 0, 0, 1]
  const r = [m[0]!, m[1]!, m[2]!, m[4]!, m[5]!, m[6]!, m[8]!, m[9]!, m[10]!]
  return r.every((v, i) => Math.abs(v - id[i]!) < SHIFT_ONLY) ? [m[12]!, m[13]!, m[14]!] : null
}

/** Each axis's sign under a move that keeps every axis on itself (a shift, or a mirror across an axis), else null. */
function axisSigns(m: Mat4): Vec3 | null {
  const r = [m[0]!, m[1]!, m[2]!, m[4]!, m[5]!, m[6]!, m[8]!, m[9]!, m[10]!]
  const s: Vec3 = [Math.sign(r[0]!), Math.sign(r[4]!), Math.sign(r[8]!)]
  return r.every((v, i) => Math.abs(v - (i % 4 === 0 ? s[i / 4]! : 0)) < SHIFT_ONLY) ? s : null
}

/** A cutter solid given in world at a step's transform `t`, moved by `m` in the part's own coordinates, or null for a box a turn would tip. */
function movedSolid(x: SolidSpec, t: Mat4, m: Mat4): SolidSpec | null {
  const w = multiply(t, multiply(m, invert(t)))
  if (x.type === 'cylinder') return { ...x, origin: point(w, x.origin), axis: direction(w, x.axis) }
  // a mirror across an axis keeps the box on the world's axes: each axis's ends trade places when it is reversed
  const s = axisSigns(w)
  if (!s) return null
  const end = (k: number, v: number) => s[k]! * v + w[12 + k]! + 0
  const min: Vec3 = [0, 1, 2].map((k) => Math.min(end(k, x.min[k]!), end(k, x.max[k]!))) as Vec3
  const max: Vec3 = [0, 1, 2].map((k) => Math.max(end(k, x.min[k]!), end(k, x.max[k]!))) as Vec3
  return { type: 'box', min, max }
}

/**
 * The parts an add makes, as the kernel's solids of the shapes they were made as, or null when a part has none the
 * kernel starts from (a mesh, a sphere, or a shape the part no longer fits). Each added part is its own solid.
 */
export async function addedSolids(call: Call, added: readonly HistoryMesh[], solids: Solids = { keep: false, made: () => {} }): Promise<ExactPart[] | null> {
  if (!added.length || !added.every((x) => x.primitive && x.primitive.type !== 'sphere' && fits(x.primitive, x.positions, x.indices))) return null
  const out: ExactPart[] = []
  for (const x of added) {
    const r = (await call('brep.primitive', { ...x.primitive!, ...(solids.keep ? { withKeys: true } : { save: true }) })) as Record<string, unknown>
    if (solids.keep) {
      if (typeof r['body'] !== 'number') throw new Error('brep: no body in the reply')
      solids.made(r['body'])
      out.push({ name: x.name, slot: x.slot, positions: [], indices: [], body: r['body'], unmeshed: Array.isArray(r['bodyKeys']) ? (r['bodyKeys'] as number[]) : [] })
    } else {
      if (typeof r['bodySmb'] !== 'string') throw new Error('brep: no bodySmb in the reply')
      out.push(await fromSolid(call, x, r['bodySmb'], undefined, (await solids.limit?.()) ?? MAX_SOLID_TEXT))
    }
  }
  return out
}

/** The steps exactStep has a version of on exact solids. */
const EXACT_STEPS: ReadonlySet<StepParams['op']> = new Set(['face.push', 'hole.apply', 'shape.extrude', 'subtract', 'boolean', 'edge.fillet', 'edge.chamfer', 'plane.cut', 'shell'])

/** The engine operation that shells an exact solid, which only some engines have (exactOps lists it). */
export const EXACT_SHELL = 'brep.shell'

/**
 * The parts after step `s` on exact solids, or null when the mesh path should run it. Kernel failures come back as
 * null too, with `fellBack` told; an answer that is the step's real result (a plane that misses) throws ExactBroken.
 * With `copies` (a pattern's moves, in the part's own coordinates) the step's cut or join is made once more at each
 * move instead of where it is, all in one kernel call: the extrude's outlines shifted in its plane, or the subtract's
 * cutters moved; null when a move would take the outline off its plane or tip a box, for the pattern to run copy by copy.
 * `missed` is told which copies (from 0, in `copies` order) left no face of their own in the result, from the kernel's
 * `missed` list of outlines or cutters, or null when the kernel's reply does not say (an engine from before it did).
 * `opened` is told the key of each face a shell left open, as it found them (0 for one without).
 * `leftOut` is told the edges a round or bevel that may leave some out left as they were (edgesLeftOut), when it left
 * some or the step was saved leaving some.
 */
export async function exactStep(call: Call, s: Step, given: ExactPart[], fellBack: (error?: unknown) => void, solids: Solids = { keep: false, made: () => {} }, pushed: Pushed = () => {}, copies?: readonly Mat4[], tooBig?: (chars: number, limit: number) => void, missed?: (copies: number[] | null) => void, opened?: (keys: number[]) => void, leftOut?: (edges: SkippedEdge[]) => void): Promise<ExactPart[] | null> {
  const p = s.params
  let parts = given
  const frame = rigidFrame(s.transform)
  // a join or cut mirrored where it sits (a mirror of steps) goes to the kernel as its outline in the mirrored frame:
  // the kernel's v is normal x u, so the outline flips in v there, as for a frame given the other way round
  const mirrored = p.op === 'shape.extrude' && (p.spec.operation ?? 'new') !== 'new' && handOf(s.transform) === -1
  if (!frame && !mirrored) return null
  const solid =(b: ExactPart | undefined) => (b?.body !== undefined ? b.body : b?.smb ? { smb: b.smb } : null)
  // kept bodies come back by number with their faces' keys, text ones as text
  const kept = solids.keep ? { withKeys: true } : { save: true }
  const reply = (r: unknown, k = 'body') => bodyOf(solids, r, k)
  const part = (like: Pick<ExactPart, 'name' | 'slot'>, r: unknown, k = 'body'): Promise<ExactPart> => madePart(call, solids, like, r, k, tooBig)
  // a step with no exact version runs on the mesh, before any part is made a solid for it
  if (!EXACT_STEPS.has(p.op)) return null
  // a shell runs on the kernel only where the engine has it; elsewhere on the mesh, as before there was one
  if (p.op === 'shell' && !(await solids.has?.(EXACT_SHELL))) return null
  if (copies && !(copies.length && (p.op === 'subtract' || (p.op === 'shape.extrude' && (p.spec.operation ?? 'new') !== 'new')))) return null
  try {
    // the parts the step works on that Add shape made, and still fit the shape, start as the kernel's solid of it;
    // not a sphere yet, whose triangles at the mesh's resolution take the kernel over 20 ms
    const used = new Set([s.part, ...(p.op === 'boolean' ? p.with : [])])
    const every = s.part === -1 && p.op === 'subtract'
    parts = await Promise.all(parts.map(async (x, i) => ((every || used.has(i)) && x.primitive && x.primitive.type !== 'sphere' && solid(x) === null && fits(x.primitive, x.positions, x.indices) ? part(x, await call('brep.primitive', { ...x.primitive, ...kept })) : x)))
    const target = parts[s.part]
    const out = parts.slice()
    switch (p.op) {
      case 'face.push': {
        const b = solid(target)
        if (b === null || !target) return null
        // the face in the part's own coordinates; a missing or ambiguous key requires repair
        const inv = invert(s.transform)
        const n = direction(inv, p.normal)
        const l = Math.hypot(...n) || 1
        const r = (await call('brep.push', { body: b, at: point(inv, p.at), normal: [n[0] / l, n[1] / l, n[2] / l], distanceMm: p.distanceMm, ...(p.faceKey ? { faceKey: p.faceKey } : {}), ...kept })) as { frame: FaceFrame; polygons: Profile[]; faceKey: number; reached: boolean }
        out[s.part] = await part(target, r)
        // the face it moved, in world at the step's transform, its outline in the face's frame
        const f = r.frame
        const normal = direction(s.transform, f.normal)
        const u = direction(s.transform, f.u)
        const outline: Polygon[] = r.polygons.map((q) => ({ outer: ring(q.outer), holes: q.holes.map(ring) }))
        pushed({ frame: { origin: point(s.transform, f.origin), normal, u, v: cross(normal, u) }, outline, distanceMm: p.distanceMm }, r.faceKey, r.reached)
        return out
      }
      case 'shell': {
        const b = solid(target)
        if (b === null || !target) return null
        // the open faces in the part's own coordinates, found again by their keys or by their place, as the mesh
        // shell finds them; the wall is a length, which a rigid placement keeps
        const inv = invert(s.transform)
        const open = p.open.map((o) => {
          const n = direction(inv, o.normal)
          const l = Math.hypot(...n) || 1
          return { at: point(inv, o.at), normal: [n[0] / l, n[1] / l, n[2] / l], ...(o.key ? { key: o.key } : {}) }
        })
        const r = (await call(EXACT_SHELL, { body: b, open, wallMm: p.wallMm, ...kept })) as Record<string, unknown>
        out[s.part] = await part(target, r)
        opened?.(Array.isArray(r['openKeys']) ? (r['openKeys'] as number[]) : [])
        return out
      }
      case 'hole.apply': {
        const b = solid(target)
        if (b === null || !target) return null
        // the hole in the part's own coordinates; the kernel finds it again as the part is now
        const inv = invert(s.transform)
        const a = direction(inv, p.hole.axis)
        const l = Math.hypot(...a) || 1
        const hole = { ...p.hole, entry: point(inv, p.hole.entry), axis: [a[0] / l, a[1] / l, a[2] / l] }
        out[s.part] = await part(target, await call('brep.hole', { body: b, hole, spec: p.spec, ...kept }))
        return out
      }
      case 'shape.extrude': {
        const op = p.spec.operation ?? 'new'
        if (p.pattern || !('type' in p.shape)) return null
        const into = op === 'new' ? null : solid(target)
        if (op !== 'new' && (into === null || !target)) return null
        const sourceFrame: FaceFrame = p.frame ?? { origin: [0, 0, 0], normal: [0, 0, 1], u: [1, 0, 0], v: [0, 1, 0] }
        const f = localFrame(s, sourceFrame)
        // the kernel's frame has v = normal x u; the step's may be the other way round
        const flipV = dot(cross(f.normal, f.u), direction(invert(s.transform), sourceFrame.v)) < 0
        const own = await loops(call, p.shape, p.placement ?? {}, flipV)
        const z = range(p.spec)
        if (!own || !z) return null
        let polygons = own
        if (copies) {
          // each copy's outline is the step's own, shifted in the plane by the copy's move
          const v = cross(f.normal, f.u)
          const shifts: [number, number][] = []
          for (const m of copies) {
            const d = shiftOf(m)
            if (!d || Math.abs(dot(d, f.normal)) > 1e-6 * (1 + Math.hypot(...d))) return null
            shifts.push([dot(d, f.u), dot(d, v)])
          }
          polygons = shifts.flatMap(([dx, dy]) => own.map((q) => ({ outer: shiftLoop(q.outer, dx, dy), holes: q.holes.map((h) => shiftLoop(h, dx, dy)) })))
        }
        const r = await call('brep.extrude', { frame: f, polygons, fromMm: z[0], toMm: z[1], ...(p.spec.taperDeg ? { taperDeg: p.spec.taperDeg } : {}), ...(into === null ? {} : { target: into, operation: op }), ...kept })
        if (into !== null) {
          // a join or cut that misses changes nothing; the kernel makes no body then
          if (!(r as { touches?: boolean }).touches) throw new ExactMissed('The shape no longer reaches the part.', copies ? undefined : filled(s.transform, f, own, z))
          if (copies) missed?.(missedCopies(r, own.length, copies.length))
          out[s.part] = await part(target!, r)
          return out
        }
        const body = await part({ name: p.name ?? 'Body', slot: newSlot(p) ?? out[s.part]?.slot ?? 1 }, r)
        placeBody(out, s.part, body)
        return out
      }
      case 'subtract': {
        // on every part (-1): each part with a solid is cut with the same cutters; a mesh part beside them is left
        // for the mesh path (runStep, or a pattern's copies of it)
        const on = every ? parts.flatMap((x, i) => (solid(x) === null ? [] : [i])) : [s.part]
        if (!on.length || on.some((i) => solid(parts[i]) === null)) return null
        let cutters: SolidSpec[] = p.solids
        if (copies) {
          const moved = copies.flatMap((m) => p.solids.map((x) => movedSolid(x, s.transform, m)))
          if (moved.some((x) => x === null)) return null
          cutters = moved as SolidSpec[]
        }
        const left: (number[] | null)[] = []
        let reached = false
        for (const i of on) {
          const r = await call('brep.subtract', { body: solid(parts[i]), solids: cutters, frame, ...kept })
          if (copies) left.push(missedCopies(r, p.solids.length, copies.length))
          const made = await part(parts[i]!, r)
          // cutters that all miss a part come back as an unchanged copy with every cutter in `missed`: on every part,
          // that part is kept as it is (a body cut away whole has no faces, and is not a miss)
          if (every && missedCopies(r, cutters.length, 1)?.length && (made.unmeshed?.length || made.indices.length)) continue
          reached = true
          out[i] = made
        }
        // a copy missed when it missed every part; unknown when any reply does not say
        if (copies) missed?.(left.some((m) => m === null) ? null : (left[0] as number[]).filter((j) => left.every((m) => m!.includes(j))))
        // every part missed, with no mesh part left to cut: the step reaches nothing, as on the mesh
        if (every && !copies && !reached && on.length === parts.length) throw new ExactMissed('The shape no longer reaches the part.')
        return out
      }
      case 'boolean': {
        const others = p.with.map((i) => parts[i])
        const all = [target, ...others]
        if (!others.length || p.with.includes(s.part) || all.some((x) => solid(x) === null)) return null
        // pairwise, in the parts' own coordinates (one object, one transform)
        let r: unknown = null
        const fold = async (op: string, first: unknown, rest: unknown[]) => {
          let acc = first
          for (const b of rest) {
            r = await call('brep.boolean', { op, a: acc, b, ...kept })
            if ((r as { body?: unknown }).body === null) throw new ExactBroken('Nothing is left of the part after this step.')
            const v = reply(r)
            acc = typeof v === 'number' ? v : { smb: v }
          }
          return acc
        }
        // as the mesh boolean does: an intersection keeps what every part shares
        const acc = await fold(p.kind, solid(target), others.map(solid))
        out[s.part] = typeof acc === 'number' ? await part(target!, r) : await fromSolid(call, target!, (acc as { smb: string }).smb, tooBig, (await solids.limit?.()) ?? MAX_SOLID_TEXT)
        return out.filter((_, i) => !p.with.includes(i))
      }
      case 'edge.fillet':
      case 'edge.chamfer': {
        const b = solid(target)
        if (b === null || !target) return null
        // the edges in the part's own coordinates; the kernel finds each by its faces' keys, then by place
        const inv = invert(s.transform)
        const edges = p.edges.map((e) => ({ a: point(inv, e.a), b: point(inv, e.b), ...(e.center ? { center: point(inv, e.center) } : {}), ...(e.keys ? { keys: e.keys } : {}) }))
        // an edge a band split in pieces would be found by its place as one of them: never a part of the edge in silence
        if (target.splitAt?.length && edges.some((e) => edgeCrosses(target.splitAt!, e.a, e.b, e.center))) throw new ExactBroken(EDGE_SPLIT_BY_BAND)
        // a step that may leave edges out leaves out those a key no longer names one face by, as the mesh path does
        const left = edgesLeftOut(p.edges, target.faces?.keys?.length ? target.faces.keys : target.unmeshed, p.allOrNothing)
        const asked = left.length ? edges.filter((_, i) => !left.some((x) => x.index === i)) : edges
        const size = p.op === 'edge.fillet' ? { radiusMm: p.radiusMm } : { distanceMm: p.distanceMm, ...(p.distance2Mm !== undefined ? { distance2Mm: p.distance2Mm } : {}) }
        // an edge that bends or runs along a curved face has no mesh path to fall back on: the kernel's answer is final
        const bends = p.edges.some((e) => e.curved)
        const r = await call(p.op === 'edge.fillet' ? 'brep.fillet' : 'brep.chamfer', { body: b, edges: asked, ...size, ...kept }).catch((e: unknown) => {
          throw bends && (e as { name?: string }).name !== 'AbortError' ? new ExactBroken(engineWords(e)) : e
        })
        out[s.part] = await part(target, r)
        if (p.allOrNothing === false && (left.length || p.skipped?.length)) leftOut?.(left)
        return out
      }
      case 'plane.cut': {
        const b = solid(target)
        if (b === null || !target) return null
        const inv = invert(s.transform)
        const n = direction(inv, p.plane.normal)
        const l = Math.hypot(...n) || 1
        const plane = { point: point(inv, p.plane.point), normal: [n[0] / l, n[1] / l, n[2] / l] }
        const r = (await call('brep.cut', { body: b, plane, ...kept })) as Record<string, unknown>
        // both sides are made, kept or not; a side the plane misses comes back null
        for (const k of ['below', 'above']) if (solids.keep && typeof r[k] === 'number') solids.made(r[k] as number)
        if (r['below'] === null || r['above'] === null) throw new ExactBroken('The plane no longer crosses the part.')
        const below = () => part(target, r, 'below')
        const above = async () => ({ ...(await part(target, r, 'above')), name: p.name ?? `${target.name} top` })
        if (p.keep === 'below') out[s.part] = await below()
        else if (p.keep === 'above') out[s.part] = { ...(await above()), name: target.name }
        else out.splice(s.part, 1, await below(), await above())
        return out
      }
      default:
        return null
    }
  } catch (e) {
    if (e instanceof ExactBroken || (e as { name?: string }).name === 'AbortError') throw e
    if (e instanceof Error && /^faceReference:/.test(engineWords(e))) throw new ExactBroken(e.message)
    fellBack(e)
    return null
  }
}

/** What the mesh path says of a saved key that names no face of the part, and of one that names more than one. */
const KEY_MISSING = 'the face reference is missing; repair the reference before editing'
const KEY_SPLIT = 'the face reference was split; repair the reference before editing'

/**
 * The edges of a round or bevel that may leave some out (`allOrNothing` false) that one of their keys no longer names
 * exactly one face of the part by (`keys`, one per face), by their place in `edges`, each as the mesh path leaves it
 * out: code face_reference, in its words for the first key that fails. None for a step that must do all or none, a
 * part whose keys are not known, or when every edge would be left out: the kernel then refuses the step as before.
 */
export function edgesLeftOut(edges: readonly { keys?: readonly [number, number] }[], keys: readonly number[] | undefined, allOrNothing: boolean | undefined): SkippedEdge[] {
  if (allOrNothing !== false || !keys?.length) return []
  const named = (k: number) => keys.filter((x) => x === k).length
  const left: SkippedEdge[] = []
  edges.forEach((e, index) => {
    const n = e.keys?.map(named).find((c) => c !== 1)
    if (n !== undefined) left.push({ index, code: 'face_reference', message: n ? KEY_SPLIT : KEY_MISSING })
  })
  return left.length === edges.length ? [] : left
}
