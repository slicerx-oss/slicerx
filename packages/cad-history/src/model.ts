// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The CAD history of an object as data (docs/cad-history.md): the parts it started from and the
// ordered steps done to it since. A step keeps the engine request it ran, in world millimeters as
// they were when it ran, plus the object's transform at that moment; replaying it with the current
// local mesh and that transform gives the same result wherever the object has moved since. No
// React, no store and no engine calls in here, so the geometry worker can load it too.
import type { PrimitiveSpec } from '@slicerx/contracts'
import { copyCount, MAX_STEP_COPIES, stepCopyCount, type Pattern, type StepPattern } from './pattern'
import { makesBody, numbering, placeBody, stepParts, turnedOff, type Numbering } from './numbering'
import type { ArraySpec, EdgeRef, ExtrudeSpec, FaceFrame, FreeShape, Hole, HoleSpec, Mat4, MovedFace, OpenFace, Placement, Polygon, Shape, SketchConstraint, SketchLoop, ThreadPlace, ThreadSpec, Vec2, Vec3 } from './types'

export type { EdgeRef, Mat4, PrimitiveSpec }

/** A mesh in the engine's flat form, with the part's name and filament slot. */
/** A paint layer, as the app and a 3MF name them. */
export type PaintLayer = 'color' | 'seam' | 'support' | 'fuzzy'

/** Paint by layer: each painted triangle's text, by triangle index, as a 3MF stores it per triangle. */
export type PaintTexts = Partial<Record<PaintLayer, Record<number, string>>>

/**
 * What a paint step paints, in words a person uses, found again on every replay (sx-geom `paint.select`): the whole
 * part; the faces facing a direction (with a pick among the regions they make); a height band; region growing from a
 * point (smart fill across gentle edges, or a bucket over one state), the point's face kept by its key as push steps
 * keep theirs; one state for another; or the faces the steps of one plan feature made, by its name (provenance.ts
 * featureSteps, found from the face keys as replay goes). World values at the step's transform.
 */
export type PaintTarget =
  | { kind: 'part' }
  | { kind: 'direction'; direction: 'bottom' | 'top' | 'front' | 'back' | 'left' | 'right' | Vec3; angleDeg?: number; pick?: 'all' | 'largest' | { nearest: Vec3 } }
  | { kind: 'height'; below?: number; above?: number; from?: number; to?: number }
  | { kind: 'seed'; point: Vec3; faceKey?: number; angleDeg?: number; mode?: 'smart' | 'bucket' }
  | { kind: 'replace'; from: number }
  | { kind: 'feature'; feature: string }

export interface HistoryMesh {
  name: string
  slot: number
  positions: ArrayLike<number>
  indices: ArrayLike<number>
  /** Paint on the part; a step that changes its triangles drops it (with a note on the step). */
  paint?: PaintTexts
  /** The engine's faces, with the keys steps name them by (docs/cad-history.md, "Face keys"); a replay keeps them. */
  faces?: { ids: ArrayLike<number>; table: unknown[]; keys?: number[]; from?: number[] }
  /** The shape Add shape made the part as; exact replays build it from this when the triangles still fit it. */
  primitive?: PrimitiveSpec
  /**
   * Exact corner normals from the solid the triangles were read from, packed as MeshPart.normals: six numbers per
   * triangle. Only a part that still is its solid's tessellation has them; a step that changes the triangles drops
   * them, and a project never stores them.
   */
  normals?: Int16Array
  /**
   * Faces (ids in `faces`) left bare in a layer though paint by face named them: pieces painted differently that a later
   * step joined into one face. The read-back lists them, so the missing paint is never silent. Never saved.
   */
  unpainted?: Partial<Record<PaintLayer, number[]>>
}

export type StepParams =
  | { op: 'face.push'; at: Vec3; normal: Vec3; distanceMm: number; faceKey?: number }
  | { op: 'shape.extrude'; frame?: FaceFrame; shape: Shape | FreeShape; placement?: Placement; spec: ExtrudeSpec; font?: string; name?: string; pattern?: Pattern; slot?: number }
  | { op: 'sketch.revolve'; frame?: FaceFrame; loops: SketchLoop[]; constraints?: SketchConstraint[]; axis: { point: Vec2; direction: Vec2 }; angleDeg?: number; operation?: 'new' | 'join' | 'cut'; name?: string; slot?: number }
  /**
   * A solid through sketch profiles in order, each one loop on its own plane (the bed when frame is absent): smooth sides
   * through them, the last joined back to the first when closed, and the sides made a shell with thicken (which open
   * profiles need).
   */
  | { op: 'sketch.loft'; profiles: LoftProfile[]; smooth?: boolean; closed?: boolean; thicken?: Thicken; operation?: 'new' | 'join' | 'cut'; name?: string; slot?: number }
  /**
   * A solid swept from one sketch profile along an open path, the profile keeping its turn relative to the path; an open
   * profile is thickened into a shell. scaleEnd and twistDeg taper and turn it by length along the path, and endProfile
   * is the section it turns into by the end, all eased by ease.
   */
  | { op: 'sketch.sweep'; profile: LoftProfile; path: SweepPath; thicken?: Thicken; scaleEnd?: number | [number, number]; twistDeg?: number; ease?: 'linear' | 'smooth'; endProfile?: SweepEnd; operation?: 'new' | 'join' | 'cut'; name?: string; slot?: number }
  | { op: 'subtract'; solids: SolidSpec[]; label: string }
  | { op: 'hollow'; wallMm: number }
  | { op: 'repair' }
  | { op: 'simplify'; targetRatio: number }
  | { op: 'array.merged'; spec: ArraySpec }
  /**
   * Parts added; `arrayOf` when an array of separate copies made them: the name of the part copied, parts[k] being its
   * copy k + 2 (the part itself is copy 1). `copyOf` is the part copied, by its index before the step, and each copy's
   * move from it in the object's own frame: parts[k] is that part's mesh moved by moves[k].
   */
  | { op: 'parts.add'; parts: HistoryMesh[]; label: string; arrayOf?: string; copyOf?: CopyOf }
  /** The parts put in a new order, no geometry changed: part i after the step is part `order[i]` before it. */
  | { op: 'parts.order'; order: number[] }
  /** The part prints in filament `slot` (from 1) from here on, its shape as it is; `name` is the part's when the step was made. */
  | { op: 'parts.slot'; slot: number; name: string }
  /** The part is called `name` from here on, its shape as it is; `was` is its name when the step was made. */
  | { op: 'parts.name'; name: string; was: string }
  | { op: 'edge.fillet'; edges: EdgeRef[]; radiusMm: number; toleranceMm?: number; allOrNothing?: boolean; skipped?: number[] }
  | { op: 'edge.chamfer'; edges: EdgeRef[]; distanceMm: number; distance2Mm?: number; allOrNothing?: boolean; skipped?: number[] }
  | { op: 'hole.apply'; hole: Hole; spec: HoleSpec; label: string }
  | { op: 'thread.apply'; thread: ThreadPlace; spec: ThreadSpec; label: string }
  | { op: 'shell'; open: OpenFace[]; wallMm: number }
  /** The part combined with others, which go: union keeps both, difference takes them away, intersection keeps what they share. */
  | { op: 'boolean'; kind: 'union' | 'difference' | 'intersection'; with: number[] }
  /** The part cut by a plane (world at the step's transform); both keeps the piece above as a new part after it. */
  /** `name`: the upper piece's when both are kept; without one it is the part's name and "top". */
  | { op: 'plane.cut'; plane: { point: Vec3; normal: Vec3 }; keep: 'both' | 'below' | 'above'; name?: string }
  /** The part split into pieces that each fit a build volume, the first in its place and the rest after it. */
  | { op: 'split'; buildVolumeMm: Vec3; marginMm?: number }
  /** The part mirrored through a plane (world at the step's transform); copy keeps it and joins the mirror image to it. */
  | { op: 'mirror'; plane: { point: Vec3; normal: Vec3 }; copy: boolean }
  | { op: 'paint'; layer: PaintLayer; state: number; target: PaintTarget; maxDepth?: number }
  /**
   * Earlier steps on the part done again elsewhere on it, as one step (pattern.ts): in a row or grid, around an axis,
   * or as their mirror image through a plane (world at the step's transform). `steps` are their ids, in the order
   * they run; each copy runs every one of them again, moved.
   */
  | { op: 'pattern'; steps: string[]; spec: StepPattern }

export type StepOp = StepParams['op']

/** One section of a loft: one sketch loop on a plane, closed, or an open chain when open is set. */
export interface LoftProfile {
  frame?: FaceFrame
  loops: SketchLoop[]
  open?: boolean
  /** Points on the profile that match the same points on every other profile, in order along it. */
  landmarks?: Vec2[]
}

/** A surface made a shell this thick, to the side its outside faces, the other side or half each way. */
export interface Thicken {
  thicknessMm: number
  side?: 'outward' | 'inward' | 'center'
}

/** The section a sweep turns into by its end: one loop on the profile's own plane, closed or open as the profile is. */
export interface SweepEnd {
  loops: SketchLoop[]
  open?: boolean
}

/** The path of a sweep: one open chain of lines, arcs and splines on a plane (the bed when frame is absent), or points in space. */
export interface SweepPath {
  frame?: FaceFrame
  loops?: SketchLoop[]
  points?: Vec3[]
  /** points only: a smooth curve through them */
  smooth?: boolean
}

export type SolidSpec =
  | { type: 'cylinder'; origin: Vec3; axis: Vec3; diameterMm: number; heightMm: number }
  | { type: 'box'; min: Vec3; max: Vec3 }

/**
 * References that sat on the end face of an earlier push or extrude, which was then `distanceMm` long.
 * `points` are the indices of those references (an edge has two, `a` then `b`); every one when absent.
 */
export interface Follow {
  step: string
  distanceMm: number
  points?: number[]
}

export interface Step {
  id: string
  /** The part index the step works on, or -1 for every part. */
  part: number
  /** The object's transform when the step ran: the frame of the world values in `params`. */
  transform: Mat4
  params: StepParams
  /** The end faces the references sat on; an edge step can sit on several, such as the top and the front. */
  follow?: Follow | Follow[]
  suppressed?: boolean
  /** The plain sentence from the last replay when the step failed there. */
  broken?: string
  /** What the last replay noticed about a step that went through, such as a face found by its larger part. */
  note?: string
  /** The expression over named values the step's main number follows (`height + 2`); see cad/values.ts. */
  bind?: string
  /** A name the person gave the step, shown instead of the one made from its numbers. */
  label?: string
  /** The planned feature the step builds, by its name in the plan, as the tool that made it was told (design.check). */
  feature?: string
  /** The timeline sketch an extrude or revolve draws on, by id; its plane and loops are copied into params. */
  sketch?: string
  /**
   * The timeline sketches a loft or sweep copied its profiles and path from, by id. They hide while the step is live,
   * as a sketch an extrude draws on does; nothing else links them, since the step keeps its own copy of the loops.
   */
  uses?: string[]
  /** What the step made leans this way, turned about its foot (tilt.ts); laid on params as the step replays. */
  tilt?: StepTilt
  /**
   * The planned features, by name, that a change of this step carried out: a tilt or a move the plan names as a feature
   * of its own, which builds no step (design.edit_step records them, design.check counts them as built).
   */
  edits?: string[]
  /**
   * The steps one call made share a group (a rail's posts and bar): undo takes the whole
   * group off the end of the history, and redo puts it back. A step with none undoes alone, as every step did before.
   */
  group?: string
}

/** A step's lean: `up` (the step's own up when it was given) turned toward `toward` by `degrees`, both in params' frame. */
export interface StepTilt {
  degrees: number
  up: Vec3
  toward: Vec3
  /** The point it turns about when another step's lean carries it; its own foot when absent. */
  about?: Vec3
  /**
   * When it is an added part carried by a step of separate pieces (uprights in a row): the feet of those pieces. Each
   * piece of this step turns about the one it stands over, the nearest across `up`, in place of `about`.
   */
  feet?: Vec3[]
}

export interface History {
  version: 1
  /** Requires exact replay; unsupported steps stop instead of changing representation. */
  exact?: true
  /** The parts before the first step. Empty for a body a step made. */
  base: HistoryMesh[]
  steps: Step[]
  /** Why an earlier history ended, shown above the list: "History ends here: ..." */
  ended?: string
  /**
   * How far the design hosts moved the object on the plate to land it, mm in X and Y, and up in Z when a landing lifted
   * it onto the bed (landing.ts). The design's own frame, the one the design tools give and read points in, is the
   * object's transform moved back by this, so steps given in the frame it was built in still meet its body. Steps are
   * stored in plate coordinates either way.
   */
  placed?: Placed
}

/**
 * A design's landing moves, mm: X, Y and the lift in Z. A design never lifted keeps two numbers, as a file written
 * before lifts holds them, and reads as no lift.
 */
export type Placed = [dx: number, dy: number, dz?: number]

export type StepState = 'done' | 'broken' | 'skipped' | 'suppressed'

/** An edge a fillet or chamfer step left as it was, by its place in the step's edges, and why. */
export interface SkippedEdge {
  index: number
  code: string
  message: string
}

export interface StepStatus {
  state: StepState
  message?: string
  /** A nonfatal note from a completed step. */
  note?: string
  /** A pattern that repeats steps: which of its copies landed (copiesLanded), as its note words them. */
  copies?: PatternCopies
  /** The edges a step that may leave some out left as they were on this replay; empty when it did them all. */
  skipped?: SkippedEdge[]
  /** For a developer, never shown: which of the causes a broken step's one sentence covers it was (ExactBroken.cause). */
  cause?: string
}

/**
 * The copies of a pattern of steps, numbered from 1 as the step's note numbers them (copy 1 is the steps themselves):
 * how many there are, how many were kept, and the numbers left out because they missed the part or, in a row along a
 * curved side, found no side where they land.
 */
export interface PatternCopies {
  total: number
  kept: number
  missed: number[]
}

export interface ReplayResult {
  parts: HistoryMesh[]
  status: StepStatus[]
  /** The face each push step moved on this replay, by step id (world at that step's transform). */
  moved: Record<string, MovedFace>
  /** The face keys steps found their faces by on this replay, by step id, for steps to keep (a step saved
   * without them, from a version 1 file, gets them this way). */
  found?: Record<string, { faceKey?: number; openKeys?: number[]; edgeKeys?: ([number, number] | null)[]; skipped?: SkippedEdge[] }>
  /** The step that made each face of the result, by face key (provenance.ts); base faces are left out. */
  madeBy?: Record<number, string>
  /** Steps the exact kernel failed on in this replay, which ran on the mesh instead (exact.ts). */
  exactFellBack?: string[]
  /** On a replay with exact solids or exact lofts: the parts that are meshes, by index, beside the exact ones (an added
   * mesh part, a part a step took to the mesh, or a loft the engine made no body for). */
  meshParts?: number[]
  /**
   * New-body lofts asked exact by `exactLofts` alone that the engine made no body for, which are today's mesh lofts
   * with no note: each step with the engine's reason, for the debug console only. A warm replay lists none again.
   */
  exactLoftsQuiet?: { step: string; why: string }[]
}

export const HISTORY_VERSION = 1

/**
 * Whether a parts.add step can record `arrayOf` as this name: the project file keeps only a name a part could have,
 * not blank and at most the 120 characters the tools take, so a longer one (an imported file's part) is left out when
 * the step is written as well as when it is read.
 */
export const keepsArrayOf = (name: unknown): name is string => typeof name === 'string' && name.trim() !== '' && name.length <= 120

/** The highest filament slot a part may print in, as the tools that make and set parts take it. */
export const MAX_PART_SLOT = 32

/** The longest name a part may be given, as the project file keeps an array's part name (keepsArrayOf). */
export const MAX_PART_NAME = 120

/** A part name as a person or a tool gives it, plain: no space at either end, and each run of spaces, tabs or line breaks one space. */
export const plainPartName = (name: string): string => name.replace(/\s+/g, ' ').trim()

/**
 * Why part `index` cannot be called `name` (taken plain), as a sentence that starts lower case for a tool's field to
 * lead; null when it can. `names` are the parts' names now, by index. Another part with the name, in any case, is
 * refused: two parts called alike cannot be told apart in a list, a plan's pieces or the per-part settings.
 */
export function partNameProblem(name: string, names: readonly string[], index: number): string | null {
  const plain = plainPartName(name)
  if (!plain) return 'give the part a name'
  if (plain.length > MAX_PART_NAME) return `keep the name to ${MAX_PART_NAME} characters (this one has ${plain.length})`
  const key = plain.toLowerCase()
  const other = names.findIndex((n, i) => i !== index && plainPartName(n).toLowerCase() === key)
  if (other >= 0) return `part ${other} is already called ${names[other]}; give this one a name no other part has`
  return null
}

/** The part an array of separate copies copied, and each copy's move from it (a parts.add step's `copyOf`). */
export interface CopyOf {
  part: number
  moves: Mat4[]
}

/**
 * A parts.add step's `copyOf` as the project file may keep it: a part index and one move of 16 numbers for each of the
 * step's `count` parts; undefined for anything else, which the step then goes without.
 */
export function keptCopyOf(v: unknown, count: number): CopyOf | undefined {
  if (typeof v !== 'object' || v === null) return undefined
  const { part, moves } = v as Record<string, unknown>
  if (!Number.isInteger(part) || (part as number) < 0 || !Array.isArray(moves) || moves.length !== count) return undefined
  if (!moves.every((m) => Array.isArray(m) && m.length === 16 && m.every((x) => typeof x === 'number' && Number.isFinite(x)))) return undefined
  return { part: part as number, moves: moves.map((m) => [...(m as number[])]) }
}

let seq = 0
// the counter is decimal so every id holds a digit: tools and replays that pick ids out of text tell an id from a word by its digit
export const stepId = (): string => `s${Date.now().toString(36)}${++seq}`
/** A new group for the steps one call makes (Step.group). */
export const groupId = (): string => `g${Date.now().toString(36)}${++seq}`

/**
 * The steps at the end of `steps` that undo as one: the last step and the steps before it in its group, or the last
 * step alone when it has no group.
 */
export function lastGroup(steps: readonly Step[]): Step[] {
  const last = steps[steps.length - 1]
  if (!last) return []
  if (!last.group) return [last]
  let k = steps.length - 1
  while (k > 0 && steps[k - 1]!.group === last.group) k--
  return steps.slice(k)
}

// Small matrix and vector helpers (column-major, like three.js).

export const IDENTITY: Mat4 = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]

export function point(m: Mat4, p: ArrayLike<number>, i = 0): Vec3 {
  const x = p[i] ?? 0
  const y = p[i + 1] ?? 0
  const z = p[i + 2] ?? 0
  return [m[0]! * x + m[4]! * y + m[8]! * z + m[12]!, m[1]! * x + m[5]! * y + m[9]! * z + m[13]!, m[2]! * x + m[6]! * y + m[10]! * z + m[14]!]
}

export function direction(m: Mat4, d: Vec3): Vec3 {
  return [m[0]! * d[0] + m[4]! * d[1] + m[8]! * d[2], m[1]! * d[0] + m[5]! * d[1] + m[9]! * d[2], m[2]! * d[0] + m[6]! * d[1] + m[10]! * d[2]]
}

export function invert(m: Mat4): Mat4 {
  const a = (r: number, c: number) => m[c * 4 + r] ?? 0
  const det = a(0, 0) * (a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1)) - a(0, 1) * (a(1, 0) * a(2, 2) - a(1, 2) * a(2, 0)) + a(0, 2) * (a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0))
  if (Math.abs(det) < 1e-12) return [...IDENTITY]
  const out = [...IDENTITY]
  for (let r = 0; r < 3; r++)
    for (let c = 0; c < 3; c++) {
      const rows = [0, 1, 2].filter((x) => x !== c)
      const cols = [0, 1, 2].filter((x) => x !== r)
      const minor = a(rows[0]!, cols[0]!) * a(rows[1]!, cols[1]!) - a(rows[0]!, cols[1]!) * a(rows[1]!, cols[0]!)
      out[c * 4 + r] = (((r + c) % 2 === 0 ? 1 : -1) * minor) / det
    }
  for (let r = 0; r < 3; r++) out[12 + r] = -(out[r]! * (m[12] ?? 0) + out[4 + r]! * (m[13] ?? 0) + out[8 + r]! * (m[14] ?? 0))
  return out
}

export function multiply(a: Mat4, b: Mat4): Mat4 {
  const out = new Array<number>(16).fill(0)
  for (let c = 0; c < 4; c++)
    for (let r = 0; r < 4; r++) {
      let v = 0
      for (let k = 0; k < 4; k++) v += a[k * 4 + r]! * b[c * 4 + k]!
      out[c * 4 + r] = v
    }
  return out
}

const dot = (a: Vec3, b: Vec3) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
const unit = (v: Vec3): Vec3 => {
  const l = Math.hypot(v[0], v[1], v[2]) || 1
  return [v[0] / l, v[1] / l, v[2] / l]
}

/** Positions baked through a transform; a mirroring transform also turns the triangles back. */
export function bakeMesh(m: HistoryMesh, t: Mat4): HistoryMesh {
  const positions = new Array<number>(m.positions.length)
  for (let i = 0; i + 2 < m.positions.length; i += 3) {
    const w = point(t, m.positions, i)
    positions[i] = w[0]
    positions[i + 1] = w[1]
    positions[i + 2] = w[2]
  }
  const det = t[0]! * (t[5]! * t[10]! - t[9]! * t[6]!) - t[4]! * (t[1]! * t[10]! - t[9]! * t[2]!) + t[8]! * (t[1]! * t[6]! - t[5]! * t[2]!)
  let indices = Array.from(m.indices)
  if (det < 0) {
    indices = indices.slice()
    for (let k = 0; k + 2 < indices.length; k += 3) [indices[k + 1], indices[k + 2]] = [indices[k + 2]!, indices[k + 1]!]
  }
  return { name: m.name, slot: m.slot, positions, indices }
}

const cross = (a: Vec3, b: Vec3): Vec3 => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
// sqrt, not hypot: it rounds the same on every platform, so a request built from it has one digest
const along = (v: Vec3): Vec3 | null => {
  const l = Math.sqrt(dot(v, v))
  return l > 1e-12 ? [v[0] / l, v[1] / l, v[2] / l] : null
}
const isVec3 = (v: unknown): v is Vec3 => Array.isArray(v) && v.length === 3 && v.every((x) => typeof x === 'number')

/**
 * A face table's surfaces seen through `t`, as the engine moves them (faces.rs Surface::transformed): a plane through
 * two of its directions, so a stretch or a mirror keeps it true; a round only through a turn, a move or an even
 * scale, and a surface with no known form otherwise.
 */
export function movedSurfaces(table: readonly unknown[], t: Mat4): unknown[] {
  if (t.every((v, k) => v === IDENTITY[k])) return table.slice()
  const det = t[0]! * (t[5]! * t[10]! - t[9]! * t[6]!) - t[4]! * (t[1]! * t[10]! - t[9]! * t[2]!) + t[8]! * (t[1]! * t[6]! - t[5]! * t[2]!)
  const cols: Vec3[] = [direction(t, [1, 0, 0]), direction(t, [0, 1, 0]), direction(t, [0, 0, 1])]
  const s = Math.sqrt(dot(cols[0]!, cols[0]!))
  const even = s > 1e-12 && cols.every((c, i) => Math.abs(Math.sqrt(dot(c, c)) - s) <= 1e-9 * s && cols.every((d, j) => j <= i || Math.abs(dot(c, d)) <= 1e-9 * s * s))
  const other = { kind: 'other' }
  return table.map((f) => {
    const x = f as Record<string, unknown>
    if (x['kind'] === 'plane' && isVec3(x['normal']) && typeof x['offset'] === 'number') {
      const n = x['normal']
      const side: Vec3 = Math.abs(n[0]) <= Math.abs(n[1]) && Math.abs(n[0]) <= Math.abs(n[2]) ? [1, 0, 0] : Math.abs(n[1]) <= Math.abs(n[2]) ? [0, 1, 0] : [0, 0, 1]
      const t1 = cross(n, side)
      const m = along(cross(direction(t, t1), direction(t, cross(n, t1))))
      if (!m) return other
      const normal: Vec3 = det < 0 ? [-m[0], -m[1], -m[2]] : m
      return { kind: 'plane', normal, offset: dot(normal, point(t, [n[0] * x['offset'], n[1] * x['offset'], n[2] * x['offset']])) }
    }
    if (!even) return other
    const axis = isVec3(x['axis']) ? along(direction(t, x['axis'])) : null
    if (x['kind'] === 'cylinder' && isVec3(x['origin']) && axis && typeof x['radius'] === 'number') return { kind: 'cylinder', origin: point(t, x['origin']), axis, radius: x['radius'] * s }
    if (x['kind'] === 'cone' && isVec3(x['apex']) && axis && typeof x['halfAngle'] === 'number') return { kind: 'cone', apex: point(t, x['apex']), axis, halfAngle: x['halfAngle'] }
    if (x['kind'] === 'sphere' && isVec3(x['center']) && typeof x['radius'] === 'number') return { kind: 'sphere', center: point(t, x['center']), radius: x['radius'] * s }
    return other
  })
}

/** The key of face of triangle `t`, or 0 when the mesh's faces have no keys. */
export function keyOfTriangle(mesh: Pick<HistoryMesh, 'faces'>, t: number): number {
  const f = mesh.faces
  if (!f?.keys?.length || t < 0) return 0
  return f.keys[f.ids[t] ?? -1] ?? 0
}

/**
 * The key that says which step made the face of triangle `t`: the face's own key, or for a face without one (a piece
 * of a face a cut split, or a face whose key a join cleared) the key of the face it came from (`faces.from`). 0 when
 * neither is known. Only for what made a face: a reference goes by the face's own key alone.
 */
export function madeKeyOfTriangle(mesh: Pick<HistoryMesh, 'faces'>, t: number): number {
  const f = mesh.faces
  const face = t < 0 ? -1 : (f?.ids[t] ?? -1)
  return f?.keys?.[face] || f?.from?.[face] || 0
}

/** The key of the face that holds the world point `at` facing `normal` (findTriangle), or undefined. */
export function faceKeyAt(mesh: Pick<HistoryMesh, 'positions' | 'indices' | 'faces'>, t: Mat4, at: Vec3, normal: Vec3): number | undefined {
  const k = keyOfTriangle(mesh, findTriangle(mesh, t, at, normal))
  return k > 0 ? k : undefined
}

/**
 * The face with key `key`, found again on a mesh an earlier step changed: a triangle of it nearest the world
 * point `at` and a point on that triangle. Multiple faces or disconnected regions return `split` with
 * no triangle. Null when no face has the key; callers must require repair in either case.
 */
export function findByKey(mesh: Pick<HistoryMesh, 'positions' | 'indices' | 'faces'>, t: Mat4, key: number, at: Vec3): { triangle: number; at: Vec3; split: boolean } | null {
  const f = mesh.faces
  if (!f?.keys?.length || !key) return null
  const p = mesh.positions
  const ix = mesh.indices
  const tris: number[] = []
  for (let k = 0; k < ix.length / 3; k++) if (f.keys[f.ids[k] ?? -1] === key) tris.push(k)
  if (!tris.length) return null
  // The parts of the face: triangles joined across edges, not only at a point.
  const parent = new Map<number, number>()
  const edges = new Map<string, number>()
  const root = (v: number): number => {
    let r = v
    while (parent.has(r) && parent.get(r) !== r) r = parent.get(r)!
    return r
  }
  for (const k of tris) {
    const [a, b, c] = [ix[3 * k]!, ix[3 * k + 1]!, ix[3 * k + 2]!]
    if (!parent.has(k)) parent.set(k, k)
    for (const [u, v] of [[a, b], [b, c], [c, a]] as [number, number][]) {
      const edge = `${Math.min(u, v)},${Math.max(u, v)}`
      const other = edges.get(edge)
      if (other !== undefined) parent.set(root(k), root(other))
      else edges.set(edge, k)
    }
  }
  const components = new Set(tris.map(root))
  const faces = new Set(tris.map((k) => f.ids[k]))
  if (components.size > 1 || faces.size > 1) return { triangle: -1, at, split: true }
  const corners = (k: number) => [0, 1, 2].map((j) => point(t, p, 3 * ix[3 * k + j]!)) as [Vec3, Vec3, Vec3]
  let best = -1
  let bestD = Infinity
  let bestAt: Vec3 = at
  for (const k of tris) {
    const [a, b, c] = corners(k)
    const m: Vec3 = [(a[0] + b[0] + c[0]) / 3, (a[1] + b[1] + c[1]) / 3, (a[2] + b[2] + c[2]) / 3]
    const d = Math.hypot(m[0] - at[0], m[1] - at[1], m[2] - at[2])
    if (d < bestD) [best, bestD, bestAt] = [k, d, m]
  }
  return best < 0 ? null : { triangle: best, at: bestAt, split: false }
}

/** How far a seed's stored point may lie from a face for the face to be the one under it, in mm (about a nozzle width). */
export const SEED_FACE_MM = 0.4

/** The point of triangle `a b c` nearest `p`. */
function nearestOn(p: Vec3, a: Vec3, b: Vec3, c: Vec3): Vec3 {
  const ab: Vec3 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]]
  const ac: Vec3 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]]
  const at = (u: number, v: number): Vec3 => [a[0] + u * ab[0] + v * ac[0], a[1] + u * ab[1] + v * ac[1], a[2] + u * ab[2] + v * ac[2]]
  const ap: Vec3 = [p[0] - a[0], p[1] - a[1], p[2] - a[2]]
  const d1 = dot(ab, ap)
  const d2 = dot(ac, ap)
  if (d1 <= 0 && d2 <= 0) return a
  const bp: Vec3 = [p[0] - b[0], p[1] - b[1], p[2] - b[2]]
  const d3 = dot(ab, bp)
  const d4 = dot(ac, bp)
  if (d3 >= 0 && d4 <= d3) return b
  const vc = d1 * d4 - d3 * d2
  if (vc <= 0 && d1 >= 0 && d3 <= 0) return at(d1 / (d1 - d3), 0)
  const cp: Vec3 = [p[0] - c[0], p[1] - c[1], p[2] - c[2]]
  const d5 = dot(ab, cp)
  const d6 = dot(ac, cp)
  if (d6 >= 0 && d5 <= d6) return c
  const vb = d5 * d2 - d1 * d6
  if (vb <= 0 && d2 >= 0 && d6 <= 0) return at(0, d2 / (d2 - d6))
  const va = d3 * d6 - d5 * d4
  if (va <= 0 && d4 - d3 >= 0 && d5 - d6 >= 0) {
    const w = (d4 - d3) / (d4 - d3 + (d5 - d6))
    return [b[0] + w * (c[0] - b[0]), b[1] + w * (c[1] - b[1]), b[2] + w * (c[2] - b[2])]
  }
  const den = va + vb + vc
  return at(vb / den, vc / den)
}

/**
 * The triangle of a mesh (local, shown through `t`) nearest the world point `at`, measured to its nearest point, and
 * how far that is; with `key`, only the triangles of the face with that key. The nearest triangle is the one
 * paint.select starts a seed's fill from (the first of equally near ones). Null when there is none.
 */
export function nearestTriangle(mesh: Pick<HistoryMesh, 'positions' | 'indices' | 'faces'>, t: Mat4, at: Vec3, key?: number): { triangle: number; distance: number } | null {
  const f = mesh.faces
  const p = mesh.positions
  const ix = mesh.indices
  let best: { triangle: number; distance: number } | null = null
  for (let k = 0; k + 2 < ix.length; k += 3) {
    if (key !== undefined && f?.keys?.[f.ids[k / 3] ?? -1] !== key) continue
    const q = nearestOn(at, point(t, p, 3 * ix[k]!), point(t, p, 3 * ix[k + 1]!), point(t, p, 3 * ix[k + 2]!))
    const d = Math.hypot(q[0] - at[0], q[1] - at[1], q[2] - at[2])
    if (!best || d < best.distance) best = { triangle: k / 3, distance: d }
  }
  return best
}

/**
 * The triangle of a mesh (local, shown through `t`) that holds the world point `at` on a face facing
 * `normal`: on its plane within 0.01 mm, normal within 0.01 degrees, inside it within 0.01 mm. The
 * face a step picked, found again on a mesh an earlier step changed. -1 when it is gone.
 */
export function findTriangle(mesh: Pick<HistoryMesh, 'positions' | 'indices'>, t: Mat4, at: Vec3, normal: Vec3): number {
  const n = unit(normal)
  const cosTol = Math.cos((0.01 * Math.PI) / 180)
  const p = mesh.positions
  const ix = mesh.indices
  let best = -1
  let bestOut = 0.01
  for (let k = 0; k + 2 < ix.length; k += 3) {
    const a = point(t, p, 3 * ix[k]!)
    const b = point(t, p, 3 * ix[k + 1]!)
    const c = point(t, p, 3 * ix[k + 2]!)
    const e1: Vec3 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]]
    const e2: Vec3 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]]
    const cr: Vec3 = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]]
    const area2 = Math.hypot(cr[0], cr[1], cr[2])
    if (area2 < 1e-12) continue
    const tn: Vec3 = [cr[0] / area2, cr[1] / area2, cr[2] / area2]
    if (dot(tn, n) < cosTol) continue
    const d: Vec3 = [at[0] - a[0], at[1] - a[1], at[2] - a[2]]
    if (Math.abs(dot(d, tn)) > 0.01) continue
    // How far outside the triangle the point lies, along the plane (0 inside).
    let out = 0
    for (const [p0, p1] of [[a, b], [b, c], [c, a]] as [Vec3, Vec3][]) {
      const e: Vec3 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]]
      const inward = unit([tn[1] * e[2] - tn[2] * e[1], tn[2] * e[0] - tn[0] * e[2], tn[0] * e[1] - tn[1] * e[0]])
      const s = dot([at[0] - p0[0], at[1] - p0[1], at[2] - p0[2]], inward)
      if (-s > out) out = -s
    }
    if (out === 0) return k / 3
    if (out <= bestOut) {
      bestOut = out
      best = k / 3
    }
  }
  return best
}

/** Whether any face of a mesh (local, shown through `t`) lies on the plane through `at` facing `normal`, within 0.01 mm and 0.01 degrees. */
export function hasFaceOn(mesh: Pick<HistoryMesh, 'positions' | 'indices'>, t: Mat4, at: Vec3, normal: Vec3): boolean {
  const n = unit(normal)
  const cosTol = Math.cos((0.01 * Math.PI) / 180)
  const p = mesh.positions
  const ix = mesh.indices
  for (let k = 0; k + 2 < ix.length; k += 3) {
    const a = point(t, p, 3 * ix[k]!)
    const b = point(t, p, 3 * ix[k + 1]!)
    const c = point(t, p, 3 * ix[k + 2]!)
    const cr: Vec3 = [(b[1] - a[1]) * (c[2] - a[2]) - (b[2] - a[2]) * (c[1] - a[1]), (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2]), (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])]
    const area2 = Math.hypot(cr[0], cr[1], cr[2])
    if (area2 < 1e-12 || dot(cr, n) / area2 < cosTol) continue
    if (Math.abs(dot([at[0] - a[0], at[1] - a[1], at[2] - a[2]], n)) <= 0.01) return true
  }
  return false
}

/** The plane a shape with no frame is drawn on: the bed, in world coordinates. */
export const BED_FRAME: FaceFrame = { origin: [0, 0, 0], normal: [0, 0, 1], u: [1, 0, 0], v: [0, 1, 0] }

/**
 * The end face a step leaves, in the part's local frame: the moved face of a push, the far cap of a
 * one-sided extrude. Later steps that were placed on it follow it when this step's distance changes.
 */
export function capOf(s: Step): { point: Vec3; normal: Vec3; distanceMm: number; sign: number } | null {
  const inv = invert(s.transform)
  const p = s.params
  if (p.op === 'face.push') {
    const n = unit(p.normal)
    return { point: point(inv, [p.at[0] + n[0] * p.distanceMm, p.at[1] + n[1] * p.distanceMm, p.at[2] + n[2] * p.distanceMm]), normal: unit(direction(inv, n)), distanceMm: p.distanceMm, sign: 1 }
  }
  if (p.op === 'shape.extrude' && (p.spec.extent ?? 'oneSide') === 'oneSide') {
    // with no frame the shape stands on the bed, as a design's first body does
    const f = p.frame ?? BED_FRAME
    const sign = (p.spec.operation === 'cut') !== Boolean(p.spec.flip) ? -1 : 1
    const n = unit(f.normal)
    const d = sign * p.spec.distanceMm
    return { point: point(inv, [f.origin[0] + n[0] * d, f.origin[1] + n[1] * d, f.origin[2] + n[2] * d]), normal: unit(direction(inv, n)), distanceMm: p.spec.distanceMm, sign }
  }
  return null
}

/**
 * The 2D points that outline a loop as stored in a step: its points, a circle's four extremes, or a chain's start and
 * each segment's end. A loop of another form gives none.
 */
export function loopPoints(l: Record<string, unknown>): number[][] {
  if (Array.isArray(l['points'])) return l['points'] as number[][]
  if (l['type'] === 'circle' && Array.isArray(l['center']) && typeof l['diameterMm'] === 'number') {
    const [x, y] = l['center'] as number[]
    const r = (l['diameterMm'] as number) / 2
    return [[x! - r, y!], [x! + r, y!], [x!, y! - r], [x!, y! + r]]
  }
  if (Array.isArray(l['start']) && Array.isArray(l['segments']))
    return [l['start'] as number[], ...(l['segments'] as Record<string, unknown>[]).flatMap((g) => (Array.isArray(g['to']) ? [g['to'] as number[]] : []))]
  return []
}

/** A loop's points for a height range: loopPoints, and the corners of an ellipse's box turned by its angle. */
function rangePoints(l: SketchLoop): number[][] {
  const e = l as Record<string, unknown>
  if (e['type'] !== 'ellipse') return loopPoints(e)
  const { center, widthMm, heightMm, angleDeg } = l as { center: Vec2; widthMm: number; heightMm: number; angleDeg?: number }
  const t = ((angleDeg ?? 0) * Math.PI) / 180
  const [a, b] = [widthMm / 2, heightMm / 2]
  const hx = Math.hypot(a * Math.cos(t), b * Math.sin(t))
  const hy = Math.hypot(a * Math.sin(t), b * Math.cos(t))
  return [[center[0] - hx, center[1] - hy], [center[0] + hx, center[1] - hy], [center[0] - hx, center[1] + hy], [center[0] + hx, center[1] + hy]]
}

/** The height range a step's solid takes up, world mm; `loose` when it is a bound around the solid rather than its own range. */
export interface StepRange {
  lo: number
  hi: number
  loose?: true
}

/** A range copied by an array or pattern: in a row, moved by each copy's rise; about an upright axis, as it is; else null. */
function copiedRange(base: StepRange, spec: ArraySpec, inv: Mat4): StepRange | null {
  if (spec.kind === 'circular') return Math.abs(unit(direction(inv, spec.axis ?? [0, 0, 1]))[2]) < 0.999 ? null : base
  const rise = (v: Vec3 | undefined): number => (v ? direction(inv, v)[2] : 0)
  const rises = [...Array(spec.count).keys()].flatMap((i) => [...Array(spec.count2 ?? 1).keys()].map((j) => i * rise(spec.step) + j * rise(spec.step2)))
  return { ...base, lo: base.lo + Math.min(...rises), hi: base.hi + Math.max(...rises) }
}

/** Two ranges as one, loose when either is. */
const joinedRange = (a: StepRange, b: StepRange): StepRange => ({ lo: Math.min(a.lo, b.lo), hi: Math.max(a.hi, b.hi), ...(a.loose || b.loose ? { loose: true as const } : {}) })

/**
 * A step that only takes solid away, or reshapes the part within where it already is, so the part's height range is
 * never wider after it: a cut, a hole or thread cut, a round or bevel, a shell, a filament or paint change, a mirror
 * through an upright plane, and a pattern of such steps.
 */
function keepsRange(s: Step, stepById?: (id: string) => Step | undefined): boolean {
  const p = s.params
  switch (p.op) {
    case 'shape.extrude':
      return p.spec.operation === 'cut'
    case 'sketch.revolve':
    case 'sketch.loft':
    case 'sketch.sweep':
      return p.operation === 'cut'
    case 'subtract':
    case 'hollow':
    case 'repair':
    case 'simplify':
    case 'hole.apply':
    case 'edge.fillet':
    case 'edge.chamfer':
    case 'shell':
    case 'parts.slot':
    case 'paint':
      return true
    case 'mirror':
      return Math.abs(unit(direction(invert(s.transform), p.plane.normal))[2]) < 0.001
    case 'pattern':
      return !!stepById && p.steps.every((id) => {
        const t = stepById(id)
        return !!t && keepsRange(t, stepById)
      })
    default:
      return false
  }
}

/**
 * Each part's height range after the first `upTo` steps of `history` (the steps replay walked, in order, turned-off
 * ones among them), read from the steps alone and numbered as replay numbers the parts (numbering.ts): `base` parts
 * before the first step, a turned-off step keeping the parts it would have taken away after the numbered ones, a new
 * body placed as replay places it and added parts after every part. A new body starts a part's range, each later step
 * on it widens it by its own range or keeps it (keepsRange), and a merged array copies it. A part is null once a step
 * on it adds solid no range is read for (a face push, a joined boolean, a cut by a plane, a tilted extrude), for a
 * part of the base and for mesh parts a step added; the whole answer is null after a split, whose piece count only the
 * engine knows.
 */
export function partRanges(history: readonly Step[], upTo: number, stepById?: (id: string) => Step | undefined, base = 0): (StepRange | null)[] | null {
  let at: Numbering<StepRange | null> = numbering(Array.from({ length: base }, () => null))
  for (const s of history.slice(0, upTo)) {
    if (s.suppressed) {
      at = turnedOff(s, at)
      continue
    }
    const p = s.params
    if (p.op === 'split') return null
    const on = stepParts(s, at)
    let out = on.parts.slice()
    const targets = s.part === -1 ? out.map((_, k) => k) : s.part < out.length ? [s.part] : []
    if (p.op === 'parts.add') out.push(...p.parts.map(() => null))
    else if (p.op === 'parts.order') out = p.order.map((k) => out[k] ?? null)
    else if (makesBody(p)) placeBody(out, s.part, rangeOf(s, stepById))
    else if (p.op === 'boolean') {
      for (const k of targets) if (p.kind === 'union') out[k] = null
      out = out.filter((_, k) => !p.with.includes(k))
    } else if (p.op === 'plane.cut') {
      for (const k of targets) out[k] = null
      if (p.keep === 'both' && s.part >= 0) out.splice(s.part + 1, 0, null)
    } else if (p.op === 'array.merged') {
      const inv = invert(s.transform)
      for (const k of targets) out[k] = out[k] ? copiedRange(out[k]!, p.spec, inv) : null
    } else if (!keepsRange(s, stepById)) {
      const r = rangeOf(s, stepById)
      for (const k of targets) out[k] = r && out[k] ? joinedRange(out[k]!, r) : null
    }
    at = on.after(out)
  }
  return at.parts
}

/**
 * The height range a step adds solid over, read from the step's own numbers alone, no engine and no mesh: a one-sided
 * extrude that rises straight up (and its copies, which stay in its plane); a loft, over every point of its sections,
 * each placed by its frame; a revolve about an upright axis, over its profile; a sweep, over its path widened by its
 * profile's reach, as a loose bound; a step pattern in a row, its steps' range moved by each copy's rise, or turned
 * about an upright axis, unchanged; and a merged array of a whole part, the same way over the range the part's own
 * steps give it (partRanges), which needs `history`, the steps replay walked with this one among them, turned-off
 * ones included, and `base`, the parts before the first step. Null for a cut and for every other step (a revolve on a
 * tilted axis, a boolean, separate copies of a part, a mesh step), for a pattern when `stepById` cannot give its steps
 * or one of them has none, and for an array when a part it copies has none.
 */
export function rangeOf(s: Step, stepById?: (id: string) => Step | undefined, history?: readonly Step[], base = 0): StepRange | null {
  const p = s.params
  // the step's own frame, read only by the cases that need it, so a step of any other kind is never asked for one
  let frame: Mat4 | undefined
  const inv = (): Mat4 => (frame ??= invert(s.transform))
  const zAt = (f: FaceFrame, q: readonly number[]): number => point(inv(), [0, 1, 2].map((k) => f.origin[k]! + f.u[k]! * (q[0] ?? 0) + f.v[k]! * (q[1] ?? 0)))[2]
  const over = (zs: number[]): StepRange | null => (zs.length ? { lo: Math.min(...zs), hi: Math.max(...zs) } : null)
  const zsOf = (f: FaceFrame, loops: readonly SketchLoop[]): number[] => loops.filter((l) => !l.construction).flatMap((l) => rangePoints(l).map((q) => zAt(f, q)))
  switch (p.op) {
    case 'shape.extrude': {
      const cap = p.spec.operation === 'cut' ? null : capOf(s)
      if (!cap || cap.sign < 0 || cap.normal[2] < 0.999) return null
      return { lo: cap.point[2] - cap.distanceMm * cap.normal[2], hi: cap.point[2] }
    }
    case 'sketch.loft':
      return p.operation === 'cut' ? null : over(p.profiles.flatMap((pr) => zsOf(pr.frame ?? BED_FRAME, pr.loops)))
    case 'sketch.revolve': {
      if (p.operation === 'cut') return null
      const f = p.frame ?? BED_FRAME
      const d = p.axis.direction
      const axis = unit(direction(inv(), [0, 1, 2].map((k) => f.u[k]! * d[0] + f.v[k]! * d[1]) as Vec3))
      return Math.abs(axis[2]) < 0.999 ? null : over(zsOf(f, p.loops))
    }
    case 'sketch.sweep': {
      if (p.operation === 'cut') return null
      const path = p.path.points ? p.path.points.map((q) => point(inv(), q)[2]) : zsOf(p.path.frame ?? BED_FRAME, p.path.loops ?? [])
      const reach = Math.max(0, ...p.profile.loops.filter((l) => !l.construction).flatMap((l) => rangePoints(l).map((q) => Math.hypot(q[0] ?? 0, q[1] ?? 0))))
      const r = over(path)
      return r ? { lo: r.lo - reach, hi: r.hi + reach, loose: true } : null
    }
    case 'pattern': {
      const spec = p.spec
      if (!stepById || spec.kind === 'mirror' || spec.onSurface) return null
      const from = p.steps.map((id) => stepById(id))
      const ranges = from.map((t) => (t ? rangeOf(t, stepById) : null))
      if (!ranges.length || ranges.some((r) => !r)) return null
      return copiedRange(ranges.reduce((a, b) => joinedRange(a!, b!))!, spec, inv())
    }
    case 'array.merged': {
      const at = history ? history.findIndex((t) => t.id === s.id) : -1
      const parts = at >= 0 ? partRanges(history!, at, stepById, base) : null
      const copied = (parts ? (s.part === -1 ? parts : [parts[s.part] ?? null]) : []).map((r) => (r ? copiedRange(r, p.spec, inv()) : null))
      return copied.length && copied.every((r) => r) ? copied.reduce((a, b) => joinedRange(a!, b!)) : null
    }
    default:
      return null
  }
}

/**
 * A support's top along its length, world mm: each section's highest point, by where it stands on x or y, in order,
 * and on a smooth loft the points between them that its top follows (deckCurve).
 */
export interface Deck {
  axis: 'x' | 'y'
  at: [number, number][]
}

/**
 * The top along its length of a loft through upright sections that each stand across x or y, read from the step's own
 * numbers as rangeOf reads its height: each section's highest point and where along the axis it stands, in order, and
 * on an open smooth loft whose sections each have their highest point at the same drawn point, the curve the loft
 * runs that point along between them (deckCurve). Null for a cut, for sections that lean or that do not run one way
 * along the axis, and for a loft whose sections' tops are all one height, as its top is then its highest point
 * everywhere.
 */
export function deckOf(s: Step): Deck | null {
  const p = s.params
  if (p.op !== 'sketch.loft' || p.operation === 'cut') return null
  const inv = invert(s.transform)
  // each section's points in the step's own frame, as the engine is given them
  const drawn = p.profiles.map((pr) => {
    const f = pr.frame ?? BED_FRAME
    return pr.loops.filter((l) => !l.construction).flatMap((l) => rangePoints(l).map((q): Vec3 => [0, 1, 2].map((k) => f.origin[k]! + f.u[k]! * (q[0] ?? 0) + f.v[k]! * (q[1] ?? 0)) as Vec3))
  })
  const sections = drawn.map((pts) => pts.map((q) => point(inv, q)))
  if (sections.length < 2 || sections.some((pts) => !pts.length)) return null
  for (const k of [0, 1] as const) {
    const at = sections.map((pts) => [pts[0]![k], Math.max(...pts.map((q) => q[2]))] as [number, number])
    // each section upright across the axis, at one place along it
    if (!sections.every((pts, i) => pts.every((q) => Math.abs(q[k] - at[i]![0]) <= 1e-9))) continue
    const rises = at.every((a, i) => i === 0 || a[0] > at[i - 1]![0])
    if (!rises && !at.every((a, i) => i === 0 || a[0] < at[i - 1]![0])) return null
    const tops = at.map((a) => a[1])
    if (Math.max(...tops) - Math.min(...tops) <= 1e-9) return null
    // the highest drawn point of each section, when it is the same one on all
    const top = sections.map((pts, i) => pts.findIndex((q) => q[2] === at[i]![1]))
    const f = p.profiles[0]!.frame ?? BED_FRAME
    const curve = p.smooth && !p.closed && top.every((t, i) => t === top[0] && drawn[i]!.length === drawn[0]!.length)
      ? deckCurve(drawn.map((pts, i) => pts[top[i]!]!), [f.u, f.v, f.normal]).map((q) => point(inv, q)).map((q) => [q[k], q[2]] as [number, number])
      : at
    return { axis: k === 0 ? 'x' : 'y', at: rises ? curve : curve.reverse() }
  }
  return null
}

// The engine's smooth loft (packages/geom/src/sketch_loft.rs: span_curves, kept_span, span, knot, steps and
// SMOOTH_TOL_MM), for one point of each section. The deck test in packages/mcp/test/design-check.test.ts holds this
// against the engine's own hull, so a change to either shows there.
const SMOOTH_TOL_MM = 0.005
const sub = (a: Vec3, b: Vec3): Vec3 => [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
const knot = (a: Vec3, b: Vec3): number => Math.max(Math.sqrt(Math.sqrt(dot(sub(b, a), sub(b, a)))), 1e-12)

/** The cubic Bezier the loft runs a point along from `p1` to `p2`, held so it does not run past them (kept_span). */
function keptSpan(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, axes: readonly Vec3[]): Vec3[] {
  const [h0, h1, h2] = [knot(p0, p1), knot(p1, p2), knot(p2, p3)]
  // the centripetal Catmull-Rom slopes at the ends (span), per knot step
  const s1 = [0, 1, 2].map((i) => (p2[i]! - p1[i]! + h1 * ((p1[i]! - p0[i]!) / h0 - (p2[i]! - p0[i]!) / (h0 + h1))) / h1) as Vec3
  const s2 = [0, 1, 2].map((i) => (p2[i]! - p1[i]! + h1 * ((p3[i]! - p2[i]!) / h2 - (p3[i]! - p1[i]!) / (h1 + h2))) / h1) as Vec3
  const held = (da: number, db: number, ha: number, hb: number, s: number): number => {
    if (Math.abs(da) <= SMOOTH_TOL_MM || Math.abs(db) <= SMOOTH_TOL_MM) return 0
    const [a, b] = [da / ha, db / hb]
    const most = 3 * Math.min(Math.abs(a), Math.abs(b))
    if (a * b > 0) return Math.min(Math.max(s * Math.sign(a), 0), most) * Math.sign(a)
    const r = Math.min(ha, hb) / Math.max(ha, hb)
    return Math.min(Math.max(s, -most * r * r), most * r * r)
  }
  const [m1, m2]: [Vec3, Vec3] = [[0, 0, 0], [0, 0, 0]]
  for (const e of axes) {
    const [d0, d1, d2] = [dot(sub(p1, p0), e), dot(sub(p2, p1), e), dot(sub(p3, p2), e)]
    const [a, b] = [held(d0, d1, h0, h1, dot(s1, e)) * h1, held(d1, d2, h1, h2, dot(s2, e)) * h1]
    for (const i of [0, 1, 2]) [m1[i], m2[i]] = [m1[i]! + e[i]! * a, m2[i]! + e[i]! * b]
  }
  return [p1, p1.map((v, i) => v + m1[i]! / 3) as Vec3, p2.map((v, i) => v - m2[i]! / 3) as Vec3, p2]
}

/**
 * The points an open smooth loft runs one point of each section through, in the step's own frame: each span's curve
 * (keptSpan, held along the first section's axes, its ends mirrored from their neighbors as span_curves does) cut
 * into as many pieces as keep it within SMOOTH_TOL_MM (steps).
 */
function deckCurve(pts: readonly Vec3[], axes: readonly Vec3[]): Vec3[] {
  const n = pts.length
  const pt = (k: number): Vec3 => (k < 0 ? sub(pts[0]!, sub(pts[1]!, pts[0]!)) : k >= n ? sub(pts[n - 1]!, sub(pts[n - 2]!, pts[n - 1]!)) : pts[k]!)
  const out: Vec3[] = []
  for (let k = 0; k + 1 < n; k++) {
    const b = keptSpan(pt(k - 1), pt(k), pt(k + 1), pt(k + 2), axes)
    const dd = (i: number, j: number, l: number): number => {
      const d = [0, 1, 2].map((c) => b[i]![c]! - 2 * b[j]![c]! + b[l]![c]!) as Vec3
      return Math.sqrt(dot(d, d))
    }
    const m = Math.max(Math.ceil(Math.sqrt((6 * Math.max(dd(0, 1, 2), dd(1, 2, 3))) / (8 * SMOOTH_TOL_MM))), 1)
    for (let j = 0; j < m; j++) {
      const [t, u] = [j / m, 1 - j / m]
      const w = [u * u * u, 3 * u * u * t, 3 * u * t * t, t * t * t]
      out.push([0, 1, 2].map((c) => b.reduce((sum, q, i) => sum + q[c]! * w[i]!, 0)) as Vec3)
    }
  }
  return [...out, pts[n - 1]!]
}

/** Where a part stands across the bed, world mm: its lowest and highest x and y. */
export interface Footprint {
  x: [number, number]
  y: [number, number]
}

/** Half a shape's size along its placement's x and y, turned by its rotation, or the radius of a round one; null for text. */
function halfSize(shape: Shape | FreeShape, deg: number): { w: number; h: number } | { r: number } | null {
  // no turn reads the sizes as they are, with no rounding from a sine or cosine
  const [c, n] = deg % 360 === 0 ? [1, 0] : [Math.abs(Math.cos((deg * Math.PI) / 180)), Math.abs(Math.sin((deg * Math.PI) / 180))]
  const box = (a: number, b: number) => ({ w: c * a + n * b, h: n * a + c * b })
  switch (shape.type) {
    case 'rectangle':
      return box(shape.widthMm / 2, shape.heightMm / 2)
    case 'slot':
      return box(shape.lengthMm / 2, shape.widthMm / 2)
    case 'ellipse': {
      const [a, b] = [shape.widthMm / 2, shape.heightMm / 2]
      return { w: Math.hypot(a * c, b * n), h: Math.hypot(a * n, b * c) }
    }
    case 'circle':
      return { r: shape.diameterMm / 2 }
    case 'polygon':
      return { r: shape.fit === 'circumscribed' ? shape.diameterMm / 2 / Math.cos(Math.PI / shape.sides) : shape.diameterMm / 2 }
    default:
      return null
  }
}

/**
 * Where an extrude that rises straight up stands across the bed, from the step's own numbers: its shape's reach about
 * its placement, on its frame, at the step's transform. Null for a cut, for an extrude that does not rise straight up
 * (rangeOf reads none), for one with copies, and for text, sketch and artwork outlines.
 */
export function footOf(s: Step): Footprint | null {
  const p = s.params
  if (p.op !== 'shape.extrude' || p.pattern || !rangeOf(s)) return null
  const f = p.frame ?? BED_FRAME
  const half = halfSize(p.shape, p.placement?.rotationDeg ?? 0)
  if (!half || !f.u || !f.v) return null
  const inv = invert(s.transform)
  const c = p.placement?.center ?? [0, 0]
  const at = point(inv, [0, 1, 2].map((k) => f.origin[k]! + f.u[k]! * c[0] + f.v[k]! * c[1]))
  const [u, v] = [direction(inv, f.u), direction(inv, f.v)]
  const reach = (k: 0 | 1): number => ('r' in half ? half.r * Math.hypot(u[k], v[k]) : Math.abs(u[k]) * half.w + Math.abs(v[k]) * half.h)
  return { x: [at[0] - reach(0), at[0] + reach(0)], y: [at[1] - reach(1), at[1] + reach(1)] }
}

/** The points a step refers to, world at its transform, for following an earlier cap. Two per edge, `a` then `b`. */
export function refPoints(p: StepParams): Vec3[] {
  if (p.op === 'face.push') return [p.at]
  if ((p.op === 'shape.extrude' || p.op === 'sketch.revolve') && p.frame) return [p.frame.origin]
  if (p.op === 'edge.fillet' || p.op === 'edge.chamfer') return p.edges.flatMap((e) => [e.a, e.b])
  return []
}

/** The faces a step follows, as a list. */
export const followsOf = (s: Pick<Step, 'follow'>): Follow[] => (s.follow === undefined ? [] : Array.isArray(s.follow) ? s.follow : [s.follow])

/** The follow field of a step for a list of follows: none, the one, or the list. */
export function followField(list: readonly Follow[]): Pick<Step, 'follow'> {
  return list.length === 0 ? {} : { follow: list.length === 1 ? list[0]! : [...list] }
}

const parallel = (a: Vec3, b: Vec3) => Math.abs(dot(a, b)) > 0.999

/**
 * Part `part` as the step at `from` names it, in the index space of the step at `to` (later, or `steps.length` for
 * the parts as they are now): carried through the parts.order steps between them. -1 (every part) stays -1.
 */
export function partThrough(steps: readonly Step[], from: number, to: number, part: number): number {
  let k = part
  for (let i = Math.max(0, from); i < Math.min(to, steps.length) && k >= 0; i++) {
    const s = steps[i]!
    if (s.suppressed || s.params.op !== 'parts.order') continue
    const at = s.params.order.indexOf(k)
    if (at >= 0) k = at
  }
  return k
}

/** Whether two steps work on the same part (or one works on every part), each step's index read in its own place. */
export function samePart(steps: readonly Step[], a: Step, b: Step): boolean {
  if (a.part === -1 || b.part === -1) return true
  const at = (s: Step) => {
    const i = steps.findIndex((x) => x.id === s.id)
    return i < 0 ? steps.length : i
  }
  const [ia, ib] = [at(a), at(b)]
  return ia <= ib ? partThrough(steps, ia, ib, a.part) === b.part : partThrough(steps, ib, ia, b.part) === a.part
}

/**
 * Which end faces of earlier steps on the same part a new step's references lie on, so replays move
 * them when those steps change. A push or a sketch follows the latest one its reference lies on. An
 * edge follows every one an end lies on (the top and the front of a block, say), one per direction:
 * an end that lies on the cap of a later step of the same direction follows that one alone.
 */
export function followFor(steps: readonly Step[], s: Step): Step['follow'] | undefined {
  const pts = refPoints(s.params)
  if (!pts.length) return undefined
  const inv = invert(s.transform)
  const local = pts.map((q) => point(inv, q))
  const edges = s.params.op === 'edge.fillet' || s.params.op === 'edge.chamfer'
  const taken: Vec3[][] = pts.map(() => [])
  const out: Follow[] = []
  for (let i = steps.length - 1; i >= 0; i--) {
    const prev = steps[i]!
    if (prev.suppressed || (s.part !== -1 && prev.part !== -1 && partThrough(steps, i, steps.length, prev.part) !== s.part)) continue
    const cap = capOf(followed(prev, steps))
    if (!cap) continue
    const on = local.flatMap((q, k) => (Math.abs(dot([q[0] - cap.point[0], q[1] - cap.point[1], q[2] - cap.point[2]], cap.normal)) < 0.01 && !taken[k]!.some((n) => parallel(n, cap.normal)) ? [k] : []))
    if (!edges) {
      if (on.length === pts.length) return { step: prev.id, distanceMm: cap.distanceMm }
      continue
    }
    if (!on.length) continue
    for (const k of on) taken[k]!.push(cap.normal)
    out.push(on.length === pts.length ? { step: prev.id, distanceMm: cap.distanceMm } : { step: prev.id, distanceMm: cap.distanceMm, points: on })
  }
  return followField(out).follow
}

/** How far one followed face has moved in the part's frame: its step's own move plus the change of its distance, and its normal. */
function leadShift(f: Follow, steps: readonly Step[], depth: number): { v: Vec3; normal: Vec3 } | null {
  const lead = steps.find((x) => x.id === f.step)
  const cap = lead && !lead.suppressed ? capOf(lead) : null
  if (!lead || !cap) return null
  const base = shiftOf(lead, 0, steps, depth + 1)
  const delta = cap.sign * (cap.distanceMm - f.distanceMm)
  return { v: [base[0] + cap.normal[0] * delta, base[1] + cap.normal[1] * delta, base[2] + cap.normal[2] * delta], normal: cap.normal }
}

/** How far reference `k` of a step has moved in the part's frame, through every face it follows. */
function shiftOf(s: Step, k: number, steps: readonly Step[], depth: number): Vec3 {
  const out: Vec3 = [0, 0, 0]
  if (depth > 50) return out
  for (const f of followsOf(s)) {
    if (f.points && !f.points.includes(k)) continue
    const m = leadShift(f, steps, depth)
    if (!m) continue
    out[0] += m.v[0]
    out[1] += m.v[1]
    out[2] += m.v[2]
  }
  return out
}

/**
 * The step with its references moved along the caps it follows, by how much their distances changed.
 * An edge with both ends on a moved face moves with it; an edge with one end there (it runs into the
 * face) keeps its line and that end slides along it, so a push in shortens it and a pull lengthens it.
 */
export function followed(s: Step, steps: readonly Step[]): Step {
  if (!s.follow) return s
  const p = s.params
  const mv = (q: Vec3, v: Vec3): Vec3 => [q[0] + v[0], q[1] + v[1], q[2] + v[2]]
  if (p.op === 'edge.fillet' || p.op === 'edge.chamfer') {
    const inv = invert(s.transform)
    let any = false
    const edges = p.edges.map((e, i) => {
      const sa: Vec3 = [0, 0, 0]
      const sb: Vec3 = [0, 0, 0]
      for (const f of followsOf(s)) {
        const onA = !f.points || f.points.includes(2 * i)
        const onB = !f.points || f.points.includes(2 * i + 1)
        const m = onA || onB ? leadShift(f, steps, 0) : null
        if (!m) continue
        let va = m.v
        let vb = m.v
        if (onA !== onB) {
          // the end on the face slides along the edge to the face's new place
          const from = point(inv, onA ? e.b : e.a)
          const to = point(inv, onA ? e.a : e.b)
          const along = unit([to[0] - from[0], to[1] - from[1], to[2] - from[2]])
          const k = dot(along, m.normal)
          const t = dot(m.v, m.normal) / k
          const v: Vec3 = Math.abs(k) > 0.05 ? [along[0] * t, along[1] * t, along[2] * t] : m.v
          va = onA ? v : [0, 0, 0]
          vb = onB ? v : [0, 0, 0]
        }
        sa[0] += va[0]
        sa[1] += va[1]
        sa[2] += va[2]
        sb[0] += vb[0]
        sb[1] += vb[1]
        sb[2] += vb[2]
      }
      const da = Math.hypot(sa[0], sa[1], sa[2]) >= 1e-9
      const db = Math.hypot(sb[0], sb[1], sb[2]) >= 1e-9
      if (!da && !db) return e
      any = true
      const a = da ? mv(e.a, direction(s.transform, sa)) : e.a
      const b = db ? mv(e.b, direction(s.transform, sb)) : e.b
      // A round edge's circle moves with its corner.
      const center = e.center && da ? { center: mv(e.center, direction(s.transform, sa)) } : {}
      return { ...e, a, b, ...center, moved: true }
    })
    return any ? { ...s, params: { ...p, edges } } : s
  }
  const shift = shiftOf(s, 0, steps, 0)
  if (Math.hypot(shift[0], shift[1], shift[2]) < 1e-9) return s
  // The move, from the part's frame into this step's world.
  const v = direction(s.transform, shift)
  let params: StepParams = p
  if (p.op === 'face.push') params = { ...p, at: mv(p.at, v) }
  else if ((p.op === 'shape.extrude' || p.op === 'sketch.revolve') && p.frame) params = { ...p, frame: { ...p.frame, origin: mv(p.frame.origin, v) } }
  return { ...s, params }
}

/** A flat face as face.pick gives it: the frame and the outline in frame coordinates (world). */
export interface FlatFace {
  frame: FaceFrame
  outline: Polygon[]
}

function inRing(q: Vec2, ring: readonly Vec2[]): boolean {
  let inside = false
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i++) {
    const a = ring[i]!
    const b = ring[j]!
    if (a[1] > q[1] !== b[1] > q[1] && q[0] < ((b[0] - a[0]) * (q[1] - a[1])) / (b[1] - a[1]) + a[0]) inside = !inside
  }
  return inside
}

function toRing(q: Vec2, ring: readonly Vec2[]): number {
  let best = Infinity
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i++) {
    const a = ring[j]!
    const b = ring[i]!
    const e: Vec2 = [b[0] - a[0], b[1] - a[1]]
    const l2 = e[0] * e[0] + e[1] * e[1]
    const t = l2 > 0 ? Math.max(0, Math.min(1, ((q[0] - a[0]) * e[0] + (q[1] - a[1]) * e[1]) / l2)) : 0
    best = Math.min(best, Math.hypot(q[0] - a[0] - e[0] * t, q[1] - a[1] - e[1] * t))
  }
  return best
}

/** Where a world point lies against a flat face: on its plane, and inside its outline or on its rim, within `tol` mm. */
export function onFlatFace(p: Vec3, face: FlatFace, tol = 0.01): { inside: boolean; rim: boolean } {
  const f = face.frame
  const d: Vec3 = [p[0] - f.origin[0], p[1] - f.origin[1], p[2] - f.origin[2]]
  if (Math.abs(dot(d, f.normal)) > tol) return { inside: false, rim: false }
  const q: Vec2 = [dot(d, f.u), dot(d, f.v)]
  const rings = face.outline.flatMap((poly) => [poly.outer, ...poly.holes])
  const rim = rings.some((r) => toRing(q, r) < tol)
  const inside = rim || face.outline.some((poly) => inRing(q, poly.outer) && !poly.holes.some((h) => inRing(q, h)))
  return { inside, rim }
}

const n2 = (v: number) => String(Math.round(v * 100) / 100)

const SHAPE_WORDS: Record<string, string> = { rectangle: 'Rectangle', circle: 'Circle', slot: 'Slot', ellipse: 'Ellipse', polygon: 'Polygon', text: 'Text', svg: 'SVG outline', sketch: 'Sketch' }

/** A step in a few plain words, such as "Pull 5 mm", "Hole 6 mm" or "Sketch extrude 12 mm". */
/** A step's name: the one the person gave it, or one made from what it does. */
export function stepName(s: Pick<Step, 'params'> & { label?: string | undefined }, len: LengthWords = mmWords): string {
  const own = s.label?.trim()
  return own ? own : madeName(s, len)
}

/** A length in mm as words with its unit, "5 mm"; the app passes its display unit. */
export type LengthWords = (mm: number) => string
const mmWords: LengthWords = (v) => `${n2(v)} mm`

/** The name a step's numbers give it ("Pull 5 mm"). */
export function madeName(s: Pick<Step, 'params'>, len: LengthWords = mmWords): string {
  const p = s.params
  switch (p.op) {
    case 'face.push':
      return p.distanceMm >= 0 ? `Pull ${len(p.distanceMm)}` : `Push ${len(-p.distanceMm)}`
    case 'shape.extrude': {
      const op = p.spec.operation ?? 'new'
      const d = `${len(p.spec.distanceMm)}`
      const copies = p.pattern ? `, ${copyCount(p.pattern)} copies` : ''
      if (p.shape.type === 'circle' && op === 'cut') return `Hole ${len(p.shape.diameterMm)}${copies}`
      if (p.shape.type === 'sketch') return `${op === 'cut' ? `Sketch cut ${d}` : `Sketch extrude ${d}`}${copies}`
      if (p.shape.type === 'text') return `Text "${p.shape.text.length > 16 ? `${p.shape.text.slice(0, 15)}...` : p.shape.text}" ${op === 'cut' ? 'cut' : 'raised'} ${d}${copies}`
      return `${SHAPE_WORDS[p.shape.type] ?? 'Shape'} ${op === 'cut' ? 'cut' : 'extrude'} ${d}${copies}`
    }
    case 'sketch.revolve':
      return `Sketch revolve ${n2(p.angleDeg ?? 360)}°`
    case 'sketch.loft':
      return `${p.operation === 'cut' ? 'Loft cut' : p.smooth ? 'Smooth loft' : 'Loft'}${p.closed ? ' ring' : ''}, ${p.profiles.length} profiles${p.thicken ? `, ${len(p.thicken.thicknessMm)} shell` : ''}`
    case 'sketch.sweep':
      return `${p.operation === 'cut' ? 'Sweep cut' : 'Sweep'}${p.scaleEnd !== undefined ? ', tapered' : ''}${p.twistDeg ? ', twisted' : ''}${p.endProfile ? ', changing shape' : ''}${p.thicken ? `, ${len(p.thicken.thicknessMm)} shell` : ''}`
    case 'subtract':
      return p.label
    case 'hollow':
      return `Hollow, ${len(p.wallMm)} walls`
    case 'shell':
      return `Shell, ${len(p.wallMm)} walls${p.open.length ? `, ${p.open.length} open face${p.open.length === 1 ? '' : 's'}` : ''}`
    case 'repair':
      return 'Repair'
    case 'simplify':
      return `Simplify to ${Math.round(p.targetRatio * 100)} %`
    case 'array.merged':
      return `Array of ${p.spec.kind === 'linear' ? p.spec.count * (p.spec.count2 ?? 1) : p.spec.count}, merged`
    case 'parts.add':
      return p.label
    case 'parts.order':
      return 'Reorder parts'
    case 'parts.slot':
      return `Filament ${p.slot} for ${p.name}`
    case 'parts.name':
      return `Rename ${p.was} to ${p.name}`
    case 'edge.fillet':
      return `Fillet ${len(p.radiusMm)}${p.edges.length > 1 ? `, ${p.edges.length} edges` : ''}`
    case 'edge.chamfer':
      return `Chamfer ${len(p.distanceMm)}${p.edges.length > 1 ? `, ${p.edges.length} edges` : ''}`
    case 'hole.apply':
    case 'thread.apply':
      return p.label
    case 'boolean': {
      const n = `${p.with.length} part${p.with.length === 1 ? '' : 's'}`
      return p.kind === 'union' ? `Join ${n}` : p.kind === 'difference' ? `Subtract ${n}` : `Intersect with ${n}`
    }
    case 'plane.cut':
      return p.keep === 'both' ? 'Cut in two' : `Cut, keep ${p.keep}`
    case 'split':
      return `Split to fit ${p.buildVolumeMm.map(n2).join(' x ')} mm`
    case 'mirror':
      return p.copy ? 'Mirror copy' : 'Mirror'
    case 'paint':
      return paintName(p)
    case 'pattern': {
      const n = `${p.steps.length} step${p.steps.length === 1 ? '' : 's'}`
      return p.spec.kind === 'mirror' ? `Mirror of ${n}` : `Pattern of ${stepCopyCount(p.spec)}, ${n}`
    }
  }
}

const SIDE_WORDS: Record<string, string> = { bottom: 'the bottom', top: 'the top', front: 'the front', back: 'the back', left: 'the left side', right: 'the right side' }

/**
 * "Paint the bottom filament 2", "Clear paint below 10 mm", "Seam from a point". A paint step that reads with no target
 * (a saved history written by hand or by an older build) is named without the place, "Paint filament 2" or "Paint".
 */
function paintName(p: Extract<StepParams, { op: 'paint' }>): string {
  const t = p.target as PaintTarget | undefined
  const state = typeof p.state === 'number' ? p.state : undefined
  const where = !t || typeof t !== 'object'
    ? ''
    : t.kind === 'part'
      ? 'the part'
      : t.kind === 'direction'
        ? typeof t.direction === 'string'
          ? (SIDE_WORDS[t.direction] ?? 'faces')
          : 'faces in a direction'
        : t.kind === 'height'
          ? t.from !== undefined && t.to !== undefined
            ? `${n2(t.from)} to ${n2(t.to)} mm`
            : t.below !== undefined
              ? `below ${n2(t.below)} mm`
              : `above ${n2(t.above ?? 0)} mm`
          : t.kind === 'seed'
            ? t.mode === 'bucket'
              ? 'a filled area'
              : 'from a point'
            : t.kind === 'feature'
              ? t.feature
              : 'state ' + String(t.from)
  const at = where ? ` ${where}` : ''
  if (p.layer === undefined || p.layer === 'color') return state === undefined ? `Paint${at}` : state > 0 ? `Paint${at} filament ${state}` : where ? `Clear paint, ${where}` : 'Clear paint'
  const what = p.layer === 'seam' ? 'Seam' : p.layer === 'support' ? (state === 2 ? 'Support blocker' : 'Support') : 'Fuzzy skin'
  if (!where) return state === 0 ? `Clear ${what.toLowerCase()}` : what
  return state === 0 ? `Clear ${what.toLowerCase()}, ${where}` : `${what}, ${where}`
}

/** The one number a step is mostly about, for editing it in place in the list. Null when it has none. */
export function mainNumber(p: StepParams): { label: string; value: number; unit: string; min?: number; max?: number } | null {
  switch (p.op) {
    case 'face.push':
      return { label: 'Distance', value: p.distanceMm, unit: 'mm' }
    case 'shape.extrude':
      return { label: p.spec.operation === 'cut' ? 'Depth' : 'Distance', value: p.spec.distanceMm, unit: 'mm', min: 0 }
    case 'sketch.revolve':
      return { label: 'Angle', value: p.angleDeg ?? 360, unit: '°', min: 0, max: 360 }
    case 'hollow':
      return { label: 'Wall', value: p.wallMm, unit: 'mm', min: 0 }
    case 'simplify':
      return { label: 'Keep', value: Math.round(p.targetRatio * 100), unit: '%', min: 1, max: 100 }
    case 'edge.fillet':
      return { label: 'Radius', value: p.radiusMm, unit: 'mm', min: 0 }
    case 'edge.chamfer':
      return { label: 'Distance', value: p.distanceMm, unit: 'mm', min: 0 }
    case 'hole.apply':
      return { label: 'Diameter', value: p.spec.diameterMm, unit: 'mm', min: 0 }
    case 'thread.apply':
      return { label: 'Length', value: p.spec.lengthMm ?? p.thread.lengthMm, unit: 'mm', min: 0 }
    case 'shell':
      return { label: 'Wall', value: p.wallMm, unit: 'mm', min: 0 }
    case 'plane.cut':
      return { label: 'Position', value: Math.round(dot(p.plane.point, unit(p.plane.normal)) * 1000) / 1000, unit: 'mm' }
    case 'paint':
      // A one-sided height band is about its height.
      if (p.target?.kind === 'height' && p.target.below !== undefined) return { label: 'Below', value: p.target.below, unit: 'mm' }
      if (p.target?.kind === 'height' && p.target.above !== undefined) return { label: 'Above', value: p.target.above, unit: 'mm' }
      return null
    case 'pattern':
      return p.spec.kind === 'mirror' ? null : { label: 'Copies', value: p.spec.count, unit: '', min: 2 }
    case 'subtract': {
      const s = p.solids.length === 1 ? p.solids[0]! : null
      if (s?.type === 'cylinder') return { label: 'Diameter', value: s.diameterMm, unit: 'mm', min: 0 }
      if (s?.type === 'box') return { label: 'Width', value: Math.round((s.max[0] - s.min[0]) * 1000) / 1000, unit: 'mm', min: 0 }
      return null
    }
    default:
      return null
  }
}

/** The params with the main number set; a sentence when the number does not fit. */
export function withNumber(p: StepParams, v: number): StepParams | string {
  if (!Number.isFinite(v)) return 'Type a number.'
  switch (p.op) {
    case 'face.push':
      return v === 0 || Math.abs(v) > 10000 ? 'The distance is not 0 and at most 10000 mm.' : { ...p, distanceMm: v }
    case 'shape.extrude':
      return v > 0 ? { ...p, spec: { ...p.spec, distanceMm: v } } : 'The distance must be more than 0 mm.'
    case 'sketch.revolve':
      return v > 0 && v <= 360 ? { ...p, angleDeg: v } : 'The angle is more than 0 and at most 360 degrees.'
    case 'hollow':
      return v > 0 ? { ...p, wallMm: v } : 'The wall must be more than 0 mm.'
    case 'simplify':
      return v >= 1 && v <= 100 ? { ...p, targetRatio: v / 100 } : 'Keep 1 to 100 % of the triangles.'
    case 'edge.fillet':
      return v > 0 ? { ...p, radiusMm: v } : 'The radius must be more than 0 mm.'
    case 'edge.chamfer':
      return v > 0 ? { ...p, distanceMm: v, ...(p.distance2Mm !== undefined ? { distance2Mm: p.distance2Mm } : {}) } : 'The distance must be more than 0 mm.'
    case 'hole.apply':
      return v > 0 ? { ...p, spec: { ...p.spec, diameterMm: v }, label: `Hole ${n2(v)} mm` } : 'The diameter must be more than 0 mm.'
    case 'thread.apply':
      return v > 0 ? { ...p, spec: { ...p.spec, lengthMm: v } } : 'The length must be more than 0 mm.'
    case 'shell':
      return v > 0 ? { ...p, wallMm: v } : 'The wall must be more than 0 mm.'
    case 'plane.cut': {
      // The plane moves along its normal to the new position; its direction stays.
      const n = unit(p.plane.normal)
      const d = v - dot(p.plane.point, n)
      return { ...p, plane: { point: [p.plane.point[0] + n[0] * d, p.plane.point[1] + n[1] * d, p.plane.point[2] + n[2] * d], normal: p.plane.normal } }
    }
    case 'paint':
      if (p.target?.kind === 'height' && p.target.below !== undefined) return { ...p, target: { ...p.target, below: v } }
      if (p.target?.kind === 'height' && p.target.above !== undefined) return { ...p, target: { ...p.target, above: v } }
      return 'This step has no number to change.'
    case 'pattern': {
      if (p.spec.kind === 'mirror') return 'This step has no number to change.'
      if (!Number.isInteger(v) || v < 2) return 'A pattern has at least 2 copies.'
      const n = v * (p.spec.kind === 'linear' ? (p.spec.count2 ?? 1) : 1)
      return n > MAX_STEP_COPIES ? `A pattern of steps has at most ${MAX_STEP_COPIES} copies; this one would have ${n}.` : { ...p, spec: { ...p.spec, count: v } }
    }
    case 'subtract': {
      const s = p.solids.length === 1 ? p.solids[0]! : null
      if (!(v > 0) || !s) return 'The size must be more than 0 mm.'
      if (s.type === 'cylinder') return { ...p, solids: [{ ...s, diameterMm: v }], label: `Hole ${n2(v)} mm` }
      // A box keeps its center and depth; width and length both take the new size, as the tool makes it.
      const c: Vec2 = [(s.min[0] + s.max[0]) / 2, (s.min[1] + s.max[1]) / 2]
      return { ...p, solids: [{ ...s, min: [c[0] - v / 2, c[1] - v / 2, s.min[2]], max: [c[0] + v / 2, c[1] + v / 2, s.max[2]] }] }
    }
    default:
      return 'This step has no number to change.'
  }
}

/** The filament slot a new body step names for the part it makes (extrude, revolve, loft or sweep), or undefined. */
export function newSlot(p: StepParams): number | undefined {
  const slot = 'slot' in p ? p.slot : undefined
  return typeof slot === 'number' && Number.isInteger(slot) && slot >= 1 ? slot : undefined
}
