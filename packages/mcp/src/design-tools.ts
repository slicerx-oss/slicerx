// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The design tools and what they read back, on any design host (cad-history host.ts): the MCP server's designs
// (design.ts) or the app's plate. No Node imports, so the app runs the same definitions; files come through
// DesignFiles, which only the server has.
import { bakeMesh, keyOfTriangle, lastGroup, mainNumber, makesBody, MAX_PART_SLOT, nearestTriangle, partNameProblem, plainPartName, replayOn, SEED_FACE_MM, stepName, timelineOf, timelineSummary, withNumber, type Design as HostDesign, type DesignHost, type History, type HistoryMesh, type Mat4, type SketchLoop, type Step } from '@slicerx/cad-history'
import { defineTool, type PilotTool, type ToolOutput } from '@slicerx/pilot'
import { z } from 'zod'
import { productName } from '@slicerx/contracts'
import { bodyFacts } from './body-facts'
import { assumptionsInput, changeBroke, changeEdit, colorBands, createPlanRegistry, designCheck, failedBefore, FAILED_BEFORE_SAY, FIX_ROUNDS, fixRoundIsOpen, fixRoundOpen, NOTES_SAY, hasHookLip, isNamingMiss, nameKey, nozzleOr, openFacesProblem, type PartPlan, partPlanSchema, type PlanEntry, plannedFloor, plannedHoleMm, PlanOwnedError, type PlanRegistry, printsTogether, stalePlanNote, supersededPlanNote } from './design-check'
import type { TextureOpen, TextureSummary } from './design'
import { ToolInputError } from './errors'
import { MAX_FILAMENTS } from './filaments'
import { designStamp, runFitLimits, type FitProfile } from './fit-facts'
import { AMEND_REASON_MAX, amendAdded, amendChanges, amendDropProblem, amendedSizes, amendOns, amendOnsText, amendProblem, amendReason, amendShapeProblem, amendProblemsText, changeText, FIX_ROUND_ADDS } from './plan-amend'
import { jointProblem, LID_ON_HINGE, LID_STATEMENT, planFloors, underFloors, underLine, type PlanFloors, type UnderFloor } from './plan-floors'
import { realMemoryNote, realSizeProblem, type RealEntry } from './plan-detail'
import { meshStats } from './mesh'
import { movedStep, sizedStep } from './step-reshape'
import { carriedSteps, leanRow, tiltedStep, tiltInput, tiltProblem, type Leaning } from './step-tilt'
import { FORMS_MAX, madeOn, partForms, shapedWith } from './part-form'
import { bodyOf, sectionEdited, SHAPE_WORDS, stationRows } from './section-edit'
import { withThinNote } from './section-width'
import { onPlate, seatShift, seatWords, standingOn, supportArea, surfaceAt } from './section-follow'
import { maker } from './sunk'
import { keepOpenLimits, plansMoving } from './seat'

type V3 = [number, number, number]

/** A design on this server: the host's design (cad-history host.ts), plus the STL files it writes. */
export interface Design extends HostDesign {
  /** The STL of the parts after the last change, in the output folder. */
  stl?: string
  /** How many STL files this design has written, for their names. */
  written?: number
}

export const designArg = z.string().min(1).describe('A design id from slicerx_design_new or slicerx_design_open')
/** The planned feature a modeling step builds, recorded on the step so design.check ties the step to the plan. */
export const featureArg = z.string().max(60).optional().describe('The plan feature this step builds, by its name in the plan')
/** `opts` with the planned feature a modeling tool was given, for the host's add; a blank one is none. */
export const withFeature = <T extends object>(feature: string | undefined, opts?: T): (T & { feature?: string }) | undefined => (feature?.trim() ? { ...(opts ?? ({} as T)), feature: feature.trim() } : opts)

/** The plans a modeling tool reads to name a new part after the print-in-place piece it builds. */
export type PiecePlans = Pick<PlanRegistry, 'tiedTo' | 'get'>

/**
 * The name a new part of design `d` takes when it builds a print-in-place piece: a plan tied to the design whose
 * printInPlace names a piece exactly as `feature` (the plan feature the step builds) gives the part that piece's name,
 * so design.check finds the piece under the plan's name. Undefined keeps the name given: no feature, no tied plan
 * naming it (or tied plans naming it two ways), a name given that is already one of that plan's pieces, or another
 * part of the design that has the piece's name already.
 */
export function pieceNameFor(plans: PiecePlans | undefined, d: HostDesign, feature: string | undefined, given: string | undefined): string | undefined {
  const key = (s: string): string => s.trim().toLowerCase()
  const f = feature?.trim()
  if (!plans || !f) return undefined
  const found = new Map<string, string>()
  for (const id of plans.tiedTo(d.id)) {
    const e = plans.get(id)
    const pieces = e && !e.stale && !e.superseded ? e.plan.printInPlace : undefined
    if (!Array.isArray(pieces)) continue
    if (given !== undefined && pieces.some((p) => key(p) === key(given))) return undefined
    for (const p of pieces) if (key(p) === key(f)) found.set(key(p), p.trim())
  }
  if (found.size !== 1) return undefined
  const piece = [...found.values()][0]!
  if (d.parts.some((p) => key(p.name) === key(piece))) return undefined
  return piece
}

/** What a tool's summary adds when it named a new part after its plan's piece. */
export const pieceNameNote = (piece: string, given: string | undefined): string => `. The new part is named ${piece}, as the plan names that print-in-place piece${given !== undefined ? `, in place of ${given}` : ''}`

/** The files the design tools read and write. The app has none: its designs open and save with the project. */
export interface DesignFiles {
  /** The parts of a model (an STL path, URL or sample: name) to start a design from. */
  model(from: string, name: string): Promise<HistoryMesh[]>
  /**
   * The objects of a 3MF to open as designs, with their history when they have one, painted from its textures when
   * asked, and the reader's notes on what it skipped or read another way.
   */
  open(path: string, texture?: TextureOpen): Promise<{ designs: { name: string; transform: Mat4; history?: History; base: HistoryMesh[]; skipped: string[]; texture?: TextureSummary }[]; notes: string[] }>
  /** Writes the design as a 3MF project; `fileName` without folders, the design's name when absent. */
  save(d: Design, fileName: string | undefined): Promise<{ path: string; bytes: number }>
}

/** The part and triangle under a point on a face (world), facing `normal` when given. */
export function faceAt(d: HostDesign, at: V3, normal?: V3, parts: readonly HistoryMesh[] = d.parts): { part: number; triangle: number; normal: V3; key: number | undefined } {
  let best: { part: number; triangle: number; normal: V3; score: number } | null = null
  parts.forEach((p, part) => {
    const w = bakeMesh(p, d.transform)
    for (let t = 0; t + 2 < w.indices.length; t += 3) {
      const tri = corners(w, t)
      const n = triNormal(tri)
      if (!n) continue
      if (distance(at, tri) > NEAR_MM) continue
      const score = normal ? dot(n, unit(normal) ?? n) : 1
      if (!best || score > best.score) best = { part, triangle: t / 3, normal: n, score }
    }
  })
  const hit = best as { part: number; triangle: number; normal: V3; score: number } | null
  if (!hit) throw new ToolInputError(`at: no face of the design within ${NEAR_MM} mm of (${at.join(', ')}); slicerx_geom_faces with the design lists a point on every flat face`)
  // The normal only says which face at a shared point is meant; a curved wall's facets lean a few degrees off it.
  if (normal && hit.score < Math.cos((30 * Math.PI) / 180)) throw new ToolInputError('normal: no face at that point faces that way; give the outward normal of the face you mean')
  const key = keyOfTriangle(parts[hit.part]!, hit.triangle)
  return { part: hit.part, triangle: hit.triangle, normal: hit.normal, key: key || undefined }
}

/** The parts as they were right after `step` (an index from 1, an id or a step's name); the latest parts without one. */
export async function partsAt(host: DesignHost, d: HostDesign, step?: number | string): Promise<HistoryMesh[]> {
  if (step === undefined) return d.parts
  const k = stepIndex(d, step)
  if (k === d.history.steps.length - 1) return d.parts
  const r = await replayOn(host, { ...d.history, steps: d.history.steps.slice(0, k + 1) })
  if (d.history.exact) {
    const broken = r.status.find(s => s.state === 'broken' || s.state === 'skipped')
    if (broken || r.exactFellBack?.length) throw new ToolInputError(`Exact history could not be inspected: ${broken?.message ?? 'a step requires the mesh path'}.`)
  }
  return r.parts
}

/** The part whose surface holds a point (world), or the first part when none is near. */
export function partAt(d: HostDesign, at: V3): number {
  for (const [i, p] of d.parts.entries()) {
    const w = bakeMesh(p, d.transform)
    for (let t = 0; t + 2 < w.indices.length; t += 3) if (distance(at, corners(w, t)) <= NEAR_MM) return i
  }
  return 0
}

/** Part `part` of `parts`, refused in the words every design tool uses when the design has no such part. */
export function partOf(parts: readonly HistoryMesh[], part: number): HistoryMesh {
  const p = parts[part]
  if (!p) throw new ToolInputError(`part: the design has ${parts.length} part${parts.length === 1 ? '' : 's'}`)
  return p
}

/** A part as an engine mesh item, with the object's transform. */
export function item(d: HostDesign, part: number, parts: readonly HistoryMesh[] = d.parts): { mesh: { positions: number[]; indices: number[]; faces?: unknown }; transform: Mat4 } {
  const p = partOf(parts, part)
  return { mesh: { positions: Array.from(p.positions), indices: Array.from(p.indices), ...(p.faces ? { faces: { ...p.faces, ids: Array.from(p.faces.ids) } } : {}) }, transform: d.transform }
}

/** STL coordinates are float32, so a point typed from a reply can be off by a few micrometers. */
const NEAR_MM = 0.02

const sub = (a: V3, b: V3): V3 => [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
const dot = (a: V3, b: V3): number => a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
const cross = (a: V3, b: V3): V3 => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
const unit = (a: V3): V3 | undefined => {
  const l = Math.hypot(a[0], a[1], a[2])
  return l > 1e-12 ? [a[0] / l, a[1] / l, a[2] / l] : undefined
}

function corners(m: Pick<HistoryMesh, 'positions' | 'indices'>, t: number): [V3, V3, V3] {
  const at = (k: number): V3 => {
    const i = (m.indices[t + k] ?? 0) * 3
    return [m.positions[i] ?? 0, m.positions[i + 1] ?? 0, m.positions[i + 2] ?? 0]
  }
  return [at(0), at(1), at(2)]
}

const triNormal = ([a, b, c]: [V3, V3, V3]): V3 | undefined => unit(cross(sub(b, a), sub(c, a)))

/** Distance from a point to a triangle (closest point on the triangle, Ericson 5.1.5). */
function distance(q: V3, [a, b, c]: [V3, V3, V3]): number {
  const ab = sub(b, a)
  const ac = sub(c, a)
  const ap = sub(q, a)
  const d1 = dot(ab, ap)
  const d2 = dot(ac, ap)
  const len = (v: V3): number => Math.hypot(v[0], v[1], v[2])
  const at = (o: V3, d: V3, s: number): V3 => [o[0] + d[0] * s, o[1] + d[1] * s, o[2] + d[2] * s]
  if (d1 <= 0 && d2 <= 0) return len(ap)
  const bp = sub(q, b)
  const d3 = dot(ab, bp)
  const d4 = dot(ac, bp)
  if (d3 >= 0 && d4 <= d3) return len(bp)
  const vc = d1 * d4 - d3 * d2
  if (vc <= 0 && d1 >= 0 && d3 <= 0) return len(sub(q, at(a, ab, d1 / (d1 - d3))))
  const cp = sub(q, c)
  const d5 = dot(ab, cp)
  const d6 = dot(ac, cp)
  if (d6 >= 0 && d5 <= d6) return len(cp)
  const vb = d5 * d2 - d1 * d6
  if (vb <= 0 && d2 >= 0 && d6 <= 0) return len(sub(q, at(a, ac, d2 / (d2 - d6))))
  const va = d3 * d6 - d5 * d4
  if (va <= 0 && d4 - d3 >= 0 && d5 - d6 >= 0) return len(sub(q, at(b, sub(c, b), (d4 - d3) / (d4 - d3 + (d5 - d6)))))
  const den = 1 / (va + vb + vc)
  return len(sub(q, [a[0] + ab[0] * vb * den + ac[0] * vc * den, a[1] + ab[1] * vb * den + ac[1] * vc * den, a[2] + ab[2] * vb * den + ac[2] * vc * den]))
}

/** Indexed parts as one triangle soup. */
export function soup(parts: readonly Pick<HistoryMesh, 'positions' | 'indices'>[]): Float32Array {
  const n = parts.reduce((s, p) => s + p.indices.length, 0)
  const out = new Float32Array(n * 3)
  let o = 0
  for (const p of parts)
    for (let k = 0; k < p.indices.length; k++) {
      const i = (p.indices[k] ?? 0) * 3
      out[o++] = p.positions[i] ?? 0
      out[o++] = p.positions[i + 1] ?? 0
      out[o++] = p.positions[i + 2] ?? 0
    }
  return out
}

export const slug = (s: string): string => s.replace(/[^\w.-]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 60) || 'design'
const r3 = (v: number): number => Math.round(v * 1000) / 1000

/** A part's span along world axis `a` (0 x, 1 y, 2 z), or null for no part. */
function partSpan(d: Design, part: number, a: number): [number, number] | null {
  const p = d.parts[part]
  if (!p) return null
  const m = bakeMesh(p, d.transform)
  let lo = Infinity
  let hi = -Infinity
  for (let n = a; n < m.positions.length; n += 3) {
    lo = Math.min(lo, m.positions[n]!)
    hi = Math.max(hi, m.positions[n]!)
  }
  return hi > lo ? [lo, hi] : null
}

type PaintParams = Extract<Step['params'], { op: 'paint' }>

/** A paint step's target moved by `world` mm, as what it painted moved. */
export function movedPaint(p: PaintParams, world: [number, number, number], transform: Mat4): PaintParams {
  void transform
  const t = p.target
  if (t.kind === 'height') {
    const out: typeof t = { kind: 'height' }
    for (const k of ['below', 'above', 'from', 'to'] as const) if (t[k] !== undefined) out[k] = t[k]! + world[2]
    return { ...p, target: out }
  }
  if (t.kind === 'seed') return { ...p, target: { ...t, point: [t.point[0] + world[0], t.point[1] + world[1], t.point[2] + world[2]] } }
  if (t.kind === 'direction' && t.pick && typeof t.pick === 'object') return { ...p, target: { ...t, pick: { nearest: [t.pick.nearest[0] + world[0], t.pick.nearest[1] + world[1], t.pick.nearest[2] + world[2]] } } }
  return p
}

/**
 * Whether a paint step's target, by height or by the face under its point, misses the part as it was before a step
 * added to it or cut it (`bare`): what it paints is then on what that step made.
 */
function paintMisses(p: PaintParams, bare: HistoryMesh, transform: Mat4): boolean {
  const t = p.target
  if (t.kind === 'height') {
    const [from, to] = [Math.max(t.from ?? -Infinity, t.above ?? -Infinity), Math.min(t.to ?? Infinity, t.below ?? Infinity)]
    const w = bakeMesh(bare, transform)
    for (let k = 0; k + 2 < w.indices.length; k += 3) {
      const z = [0, 1, 2].map((c) => w.positions[w.indices[k + c]! * 3 + 2]!)
      if (Math.max(...z) > from + 1e-6 && Math.min(...z) < to - 1e-6) return false
    }
    return true
  }
  const at = t.kind === 'seed' ? t.point : t.kind === 'direction' && t.pick && typeof t.pick === 'object' ? t.pick.nearest : null
  return !!at && (nearestTriangle(bare, transform, at)?.distance ?? Infinity) > SEED_FACE_MM
}

/**
 * The design's steps with whole parts raised, each named by the step that made it (from 0) and how far up, mm: the cuts,
 * joins, rounds and paint laid on a part go with it.
 */
export function raisedSteps(d: HostDesign, raised: readonly { step: number; mm: number }[]): Step[] {
  const parts = raised.map((r) => ({ mm: r.mm, steps: shapedWith(d, r.step) }))
  return d.history.steps.map((x, j) => {
    const r = parts.find((p) => p.steps.has(j))
    if (!r) return x
    const params = x.params.op === 'paint' ? movedPaint(x.params, [0, 0, r.mm], d.transform) : movedStep(x, [0, 0, r.mm], d.transform)
    return typeof params === 'string' ? x : { ...x, params }
  })
}

/** A paint step's target stretched along axis `a` as the part's span there went from `was` to `now`, from its low end. */
function stretchedPaint(p: PaintParams, a: number, was: [number, number], now: [number, number]): PaintParams {
  const k = (now[1] - now[0]) / (was[1] - was[0])
  const at = (v: number): number => now[0] + (v - was[0]) * k
  const t = p.target
  if (t.kind === 'height' && a === 2) {
    const out: typeof t = { kind: 'height' }
    for (const key of ['below', 'above', 'from', 'to'] as const) if (t[key] !== undefined) out[key] = at(t[key]!)
    return { ...p, target: out }
  }
  if (t.kind === 'seed') {
    const point = [...t.point] as [number, number, number]
    point[a] = at(point[a]!)
    return { ...p, target: { ...t, point } }
  }
  return p
}

/** The reader's notes as the app's open note says them: a whole sentence as it is, the rest after "Not everything in the file was read:". */
function notesLine(notes: readonly string[]): string {
  const whole = notes.filter((n) => /^[A-Z].*[.!?]$/s.test(n))
  const rest = notes.filter((n) => !whole.includes(n)).map((n) => n.replace(/[.;\s]+$/, ''))
  return [...(rest.length ? [`Not everything in the file was read: ${rest.join('; ')}.`] : []), ...whole].join(' ')
}

/** What a client reads back after every change: the parts with their sizes and volumes, and the last step. */
export function designSummary(d: Design): Record<string, unknown> {
  // exact: a design that must stay exact, or one whose replay made every part an exact solid (a lofted body on an
  // engine that makes them, meshParts); the mesh parts are named only beside an exact one
  const strict = d.history.exact === true
  const meshed = d.meshParts ?? (strict ? [] : d.parts.map((_, i) => i))
  const exact = strict || (d.parts.length > 0 && meshed.length === 0)
  const named = strict || meshed.length < d.parts.length ? meshed : []
  const parts = d.parts.map((p, i) => {
    const s = meshStats(soup([bakeMesh(p, d.transform)]))
    const paint = p.paint
    const painted = paint ? Object.fromEntries(Object.entries(paint).map(([k, v]) => [k, Object.keys(v ?? {}).length])) : undefined
    return { index: i, name: p.name, slot: p.slot, triangles: s.triangles, minMm: s.minMm, sizeMm: s.bboxMm, volumeMm3: r3(s.volumeMm3), ...(painted ? { paintedTriangles: painted } : {}), ...(named.includes(i) ? { mesh: true } : {}) }
  })
  const all = d.parts.length ? meshStats(soup(d.parts.map((p) => bakeMesh(p, d.transform)))) : null
  const forms = partForms(d)
  const last = d.history.steps.length ? stepRow(d, d.history.steps.length - 1) : null
  return {
    design: d.id,
    name: d.name,
    exact,
    steps: d.history.steps.length,
    ...(last ? { lastStep: last } : {}),
    ...(all ? { minMm: all.minMm, sizeMm: all.bboxMm } : {}),
    volumeMm3: r3(parts.reduce((s, p) => s + p.volumeMm3, 0)),
    parts,
    // how each part was made and how it looks, so a plain block reads as one (part-form.ts)
    ...(forms.length ? { forms, ...(d.parts.length > FORMS_MAX ? { formsMore: `and ${d.parts.length - FORMS_MAX} more parts` } : {}) } : {}),
    ...(d.stl ? { stlPath: d.stl } : {}),
    ...(d.history.ended ? { ended: d.history.ended } : {}),
    ...(d.placed ? { placedMm: d.placed } : {}),
    ...(d.landed ? { landed: landedNote(d.landed, d.name) } : {}),
  }
}

/** What a client hears when the first body landed on the bed, or an edit moved the part, or either could not. */
export function landedNote(l: NonNullable<Design['landed']>, name = 'The part'): string {
  if ('offBed' in l) {
    if (!l.edit) return 'The part does not fit on the bed anywhere, so it stays where it was built, off the bed.'
    if (l.parked) return `${name} is off the bed, so it stays where it is. Move it onto the bed to print it.`
    if (l.locked) return `${name} does not fit on the bed where it stands, and it is locked, so it stays. Unlock it or undo the step.`
    return `${name} does not fit on the bed. Make it smaller or undo the step.`
  }
  // a part under the bed was lifted onto it: only that, or as well as moving over
  const onlyLifted = !!l.dzMm && !l.dxMm && !l.dyMm
  const lift = l.dzMm ? ` and was lifted ${l.dzMm} mm` : ''
  if (l.edit) {
    const went = onlyLifted ? `${name} was under the bed, so it was lifted ${l.dzMm} mm onto it` : `${name} did not fit on the bed where it stood, so it moved by (${l.dxMm}, ${l.dyMm}) mm${lift}`
    return `${went} as a whole; its coordinates stay the design's own.`
  }
  const room = l.room?.length ? ` ${l.room.map((r) => `${r.name} moved by (${r.dxMm}, ${r.dyMm}) mm`).join(', ')} to make room; each keeps its own coordinates.` : ''
  const went = onlyLifted ? `The part was under the bed, so it was lifted ${l.dzMm} mm onto it` : `The part was off the bed, so it moved to the plate by (${l.dxMm}, ${l.dyMm}) mm${lift}`
  return `${went} as a whole. Its coordinates stay the design's own: keep giving points in the frame it was built in.${room}`
}

/**
 * What a modeling tool returns for a design: the step it added, where the part landed, and the last step's note in its
 * own words (such as why an exact step was made on the mesh), with the design as it is now.
 */
export function stepOut(d: Design, verb: string): { summary: string; output: Record<string, unknown> } {
  const s = d.history.steps[d.history.steps.length - 1]
  const note = d.status[d.status.length - 1]?.note
  const said = `${verb}: step ${d.history.steps.length}${s ? `, ${stepName(s)}` : ''}${d.landed ? `. ${landedNote(d.landed, d.name)}` : ''}`
  // the landing sentence ends with its own period
  return { summary: note ? `${said.replace(/\.$/, '')}. ${note.replace(/\.$/, '')}` : said, output: designSummary(d) }
}

function stepRow(d: Design, i: number): Record<string, unknown> {
  const s = d.history.steps[i]!
  const st = d.status[i]
  const n = mainNumber(s.params)
  return {
    index: i + 1,
    id: s.id,
    name: stepName(s),
    op: s.params.op,
    part: s.part,
    ...(n ? { value: { label: n.label, value: n.value, unit: n.unit } } : {}),
    ...(s.feature ? { feature: s.feature } : {}),
    // the planned changes (a tilt, a move) an edit of the step carried out, which build no step of their own
    ...(s.edits?.length ? { edits: s.edits } : {}),
    // steps one call made share a group, and undo and redo take them as one
    ...(s.group ? { group: s.group } : {}),
    state: s.suppressed ? 'suppressed' : (st?.state ?? 'done'),
    ...(st?.message ? { message: st.message } : {}),
    ...(st?.note ? { note: st.note } : {}),
    ...loftStations(s),
    ...leanRow(s),
    ...(st?.skipped?.length ? { skipped: st.skipped } : {}),
    // separate copies: the part they copied and each one's move from it
    ...(s.params.op === 'parts.add' && s.params.copyOf ? { copyOf: s.params.copyOf } : {}),
  }
}

/** A loft step's stations front to back (number, place, width, height), for a section edit to name; {} for any other step. */
function loftStations(s: Step): Record<string, unknown> {
  if (s.params.op !== 'sketch.loft') return {}
  const b = bodyOf(s)
  return typeof b === 'string' ? {} : { stations: stationRows(b), run: b.axisWord }
}

/** The step a client names: its 1-based index, its id, or its name ("Fillet 1.5 mm", the last one by that name). */
export function stepIndex(d: HostDesign, step: number | string): number {
  // a step number sent as text ("2") is that step, unless a step has that id or name
  if (typeof step === 'string' && /^\d+$/.test(step.trim()) && !d.history.steps.some((s) => s.id === step || stepName(s) === step)) step = Number(step.trim())
  const named = (s: Step): boolean => typeof step === 'string' && stepName(s).toLowerCase() === step.trim().toLowerCase()
  const byName = d.history.steps.map((s, i) => (named(s) ? i : -1)).filter((i) => i >= 0).pop() ?? -1
  const i = typeof step === 'number' ? step - 1 : d.history.steps.some((s) => s.id === step) ? d.history.steps.findIndex((s) => s.id === step) : byName
  if (i < 0 || i >= d.history.steps.length) throw new ToolInputError(`step: the design has ${d.history.steps.length} step${d.history.steps.length === 1 ? '' : 's'}; give an index from 1 or a step id from slicerx_design_steps`)
  return i
}

/** The largest main number a step takes when edited, as its tool takes it (the rest stop at 10000). */
const EDIT_MAX: Partial<Record<string, number>> = { 'edge.fillet': 1000, 'edge.chamfer': 1000, hollow: 50, shell: 50 }

export async function replayChange(host: DesignHost, design: Design, history: History, redo = design.redo): Promise<void> {
  const candidate = { ...design, history, redo: [...redo] }
  await host.replay(candidate)
  if (!candidate.stl) delete design.stl
  Object.assign(design, candidate)
}

/** What design.check reads besides the design: the plans, and the nozzle the part prints with. */
export interface DesignToolOptions {
  /** The plans design.check finds by planId; default a registry of this toolset's own. */
  plans?: PlanRegistry | undefined
  /** The nozzle diameter in mm, for the thinnest wall; 0.4 when absent or not a positive finite number. */
  nozzleMm?: (() => number | undefined) | undefined
  /** The layer height and material the part prints with, for the gaps of a print-in-place plan; half the nozzle and PLA when absent. */
  fitProfile?: (() => FitProfile) | undefined
  /**
   * True on the side that owns the card plans (the mimir tab): design.check given a design ties an untied card plan
   * to it. Elsewhere (an MCP client over the app link) a design given for a card plan is checked but never tied.
   */
  cardSide?: boolean | undefined
  /** The project's filament colors as #rrggbb, slot 1 first, so design.check can read a painted color band's color. */
  filamentColors?: (() => readonly string[]) | undefined
  /** A size lookup's first source page by its lookupId (the mimir tab's design.lookup_sizes), for design.check's reply. */
  lookupSource?: ((id: string) => { page?: { title: string; url: string } } | undefined) | undefined
  /**
   * Whether design.new makes an exact design when it is not given `exact`; read only there. Off when absent, so a
   * design is a mesh one unless asked. `exact` given either way wins.
   */
  exactByDefault?: boolean | undefined
}

/** Two names for one part: the same words, whatever the case or the spaces around them. */
const sameName = (a: string, b: string): boolean => a.trim().toLowerCase() === b.trim().toLowerCase()

const sectionLine = z.object({
  which: z.string().min(1).max(30).describe('top (roofline, spine) or bottom (belly, underside)'),
  front: z.number().min(-500).max(500).optional().describe('mm the line rises at the front, eased to nothing at the middle'),
  back: z.number().min(-500).max(500).optional(),
  frontBy: z.number().min(-2).max(2).optional().describe('the rise as a share of the body height'),
  backBy: z.number().min(-2).max(2).optional(),
})
const sectionInput = z.object({
  station: z.union([z.number().int().min(1), z.string().min(1).max(30)]).optional().describe('Which station: a number from 1 at the front, or front (nose, tip), back (tail, base), middle, widest, shoulder or all'),
  front: z.enum(['high', 'low']).optional().describe('Which end of the run is the front, when the steps list has it the wrong way round'),
  width: z.number().positive().max(10_000).optional().describe('The station this wide, mm, about its middle'),
  height: z.number().positive().max(10_000).optional().describe('The station this tall, mm, from its bottom'),
  scale: z.union([z.number().positive().max(20), z.object({ width: z.number().positive().max(20).optional(), height: z.number().positive().max(20).optional() })]).optional().describe('The station scaled, both ways or one'),
  at: z.number().min(-10_000).max(10_000).optional().describe('The station moved to this place along the run, mm'),
  out: z.number().min(-10_000).max(10_000).optional().describe('The station moved this far out from the middle of the run (negative: in), mm'),
  outBy: z.number().min(-1).max(1).optional().describe('out as a share of the body length'),
  add: z.number().min(-10_000).max(10_000).optional().describe('A station added at this place along the run, blended from the two around it'),
  remove: z.union([z.number().int().min(1), z.string().min(1).max(30)]).optional().describe('A station taken out'),
  curve: z.number().positive().max(5).optional().describe('More curve along the body (above 1) or less: the stations away from the widest drawn in or let out'),
  line: sectionLine.optional(),
  end: z.object({ which: z.string().min(1).max(30).describe('front or back'), lean: z.number().min(-60).max(75).optional().describe('degrees the end leans out from upright (rake)'), leanBy: z.number().min(-90).max(90).optional().describe('degrees more than it leans now'), overhang: z.number().min(-500).max(500).optional().describe('mm its top reaches past its foot') }).optional(),
  flatten: z.number().min(0).max(1).optional().describe('A flatter bottom: the lower half of every station pressed toward its bottom, 0 to 1'),
})

/**
 * After a section edit of loft step `k` (made as `edited`): replays with it, re-seats on the new top the steps joined
 * on the body and the parts standing on it, and says what moved, what now hangs past an edge or sits into the body,
 * and what now needs supports.
 */
async function sectionFollow(host: DesignHost, d: HostDesign, k: number, edited: Step): Promise<{ said: string[]; moved: string[]; warnings: string[] }> {
  const s = d.history.steps[k]!
  const body = s.part
  const said: string[] = []
  const moved: string[] = []
  const warnings: string[] = []
  const bodyName = d.parts[body]?.name ?? 'the body'
  const wholeBefore = onPlate(d.parts[body]!, d.transform)
  const others = d.parts.flatMap((m, j) => (j === body ? [] : [{ part: j, mesh: onPlate(m, d.transform) }]))
  const standing = standingOn(wholeBefore, others)
  const supportsBefore = supportArea(wholeBefore)
  let steps = d.history.steps.map((x, j) => (j === k ? edited : x))
  // steps joined on the body after the loft that stood on its top (an upper block, a cab) follow the top up or down
  const joins = d.history.steps.map((x, j) => ({ x, j })).filter(({ x, j }) => j > k && x.part === body && !x.suppressed && x.params.op === 'shape.extrude' && x.params.spec.operation === 'join' && x.params.frame && x.params.frame.normal[2] > 0.99)
  if (joins.length) {
    const loftAt = async (hist: Step[]) => {
      const r = await replayOn(host, { ...d.history, steps: hist.slice(0, k + 1) })
      return r.parts[body] ? onPlate(r.parts[body]!, d.transform) : null
    }
    const before = await loftAt(d.history.steps)
    const after = await loftAt(steps)
    for (const { x, j } of joins) {
      if (!before || !after || x.params.op !== 'shape.extrude' || !x.params.frame) continue
      const f = x.params.frame
      const c = x.params.placement?.center ?? [0, 0]
      const at = [f.origin[0] + f.u[0] * c[0] + f.v[0] * c[1], f.origin[1] + f.u[1] * c[0] + f.v[1] * c[1], f.origin[2]]
      const top = surfaceAt(before, at[0]!, at[1]!)
      if (top === null || Math.abs(top - at[2]!) > 1.5) continue
      const now = surfaceAt(after, at[0]!, at[1]!)
      if (now === null) {
        warnings.push(`step ${j + 1}, ${stepName(x)}, stood on ${bodyName} where the body no longer reaches; it stays where it was, so edit or remove it`)
        continue
      }
      if (Math.abs(now - top) < 0.05) continue
      const m = movedStep(x, [0, 0, now - top], d.transform)
      if (typeof m === 'string') continue
      steps = steps.map((y, i) => (i === j ? { ...y, params: m } : y))
      moved.push(`step ${j + 1}, ${stepName(x)}, ${now > top ? 'up' : 'down'} ${r3(Math.abs(now - top))} mm`)
    }
  }
  await replayChange(host, d, { ...d.history, steps })
  // parts that stood on it, re-seated at the steps that made them, with every step on them
  let wholeAfter = onPlate(d.parts[body]!, d.transform)
  const shifts: { st: (typeof standing)[number]; dz: number; step: number }[] = []
  for (const st of standing) {
    const dz = seatShift(st, wholeAfter)
    const name = d.parts[st.part]?.name ?? `part ${st.part + 1}`
    if (dz === null) {
      warnings.push(`${name} stood on ${bodyName}, which no longer reaches under its middle: it now hangs off the body; move it with its step or edit the station under it`)
      continue
    }
    const step = maker(d, st.part) - 1
    if (Math.abs(dz) < 0.05) {
      shifts.push({ st, dz: 0, step })
      continue
    }
    if (step < 0) {
      warnings.push(`${name} stood on ${bodyName} and is now ${r3(Math.abs(dz))} mm ${dz > 0 ? 'inside it' : 'above it'}; no step made it, so move it ${dz > 0 ? 'up' : 'down'} another way`)
      continue
    }
    shifts.push({ st, dz, step })
  }
  const moving = shifts.filter((x) => x.dz !== 0)
  if (moving.length) {
    await replayChange(host, d, { ...d.history, steps: raisedSteps(d, moving.map((m) => ({ step: m.step, mm: m.dz }))) })
    wholeAfter = onPlate(d.parts[body]!, d.transform)
    for (const m of moving) moved.push(`${d.parts[m.st.part]?.name ?? 'a part'} ${m.dz > 0 ? 'up' : 'down'} ${r3(Math.abs(m.dz))} mm`)
  }
  for (const { st } of shifts) {
    const mesh = d.parts[st.part]
    if (!mesh) continue
    const plate = onPlate(mesh, d.transform)
    let foot = Infinity
    for (let i = 2; i < plate.positions.length; i += 3) foot = Math.min(foot, plate.positions[i]!)
    const w = seatWords(mesh.name, bodyName, st, wholeAfter, foot)
    if (w) warnings.push(w)
  }
  if (moved.length) said.push(`re-seated on the new top of ${bodyName}: ${moved.join(', ')}`)
  const supportsAfter = supportArea(wholeAfter)
  if (supportsAfter - supportsBefore > Math.max(10, supportsBefore * 0.1)) {
    warnings.push(`${bodyName} now needs supports: about ${Math.round(supportsAfter - supportsBefore)} mm² more of it faces down steeper than 45 degrees${supportsBefore < 10 ? ', where it printed without supports before' : ''}. Kept as asked; lean it less (under 45 degrees) to print it without them`)
  }
  said.push(...warnings)
  return { said, moved, warnings }
}

/** The design tools on a host; `files` reads the models design.new starts from and the 3MF files design.open and design.save use. */
export function designTools(designs: DesignHost, files: DesignFiles, opts: DesignToolOptions = {}): PilotTool<never>[] {
  const plural = (n: number, w: string): string => `${n} ${w}${n === 1 ? '' : 's'}`
  const plans = opts.plans ?? createPlanRegistry()

  const create = defineTool({
    name: 'design.new',
    version: '1.5.0',
    source: 'command',
    permission: 'slice',
    description:
      `Start a design: a part you build step by step with the modeling tools (slicerx_geom_extrude, slicerx_geom_revolve, slicerx_geom_loft, slicerx_geom_sweep, slicerx_geom_push_pull, slicerx_geom_fillet, slicerx_geom_chamfer, slicerx_geom_hole, slicerx_geom_build, slicerx_geom_subtract, slicerx_geom_hollow, slicerx_geom_emboss, slicerx_geom_repair), each given this design id. Every step lands in the design's editable history, the same one ${productName()} keeps for a person, so slicerx_design_save writes a 3MF that opens with every step editable. Start empty (the first step makes a body) or from an STL. Units are mm, Z up, the bed at Z = 0. A name of an open design whose part already passed slicerx_design_check against its plan is refused, naming that design: change that design rather than building the part again, or give a second part another name.`,
    localDescription:
      'Start a design (name): a part the geom tools build step by step from its design id, each step editable in its history. Start empty (the first step makes a body) or from an STL (from). Units mm, Z up, bed at Z = 0. More: kb.search "modeling tools".',
    input: z.object({
      name: z.string().min(1).max(120).default('Design'),
      exact: z.boolean().optional().describe('Require native exact features, where turned on. Unsupported operations refuse instead of using mesh geometry.'),
      from: z.string().min(1).optional().describe('Start from this model: an STL path, URL or sample: name. Absent: an empty design'),
    }),
    async run(i) {
      // a part that was built and passed its check against its plan is changed in its design, not built again
      const done = designs.list().find((d) => sameName(d.name, i.name) && plans.tiedTo(d.id).some((id) => plans.get(id)?.passed))
      if (done)
        throw new ToolInputError(
          `${done.name} is already built and passed its check against its plan, in the open design ${done.name}${opts.cardSide ? '' : ` (${done.id})`}. Change that design rather than building the part again; if the person asked for a second one, give it another name.`,
        )
      const base = i.from ? await files.model(i.from, i.name) : []
      const d = await designs.create(i.name, base, undefined, undefined, { exact: i.exact ?? opts.exactByDefault === true })
      // how detailed an exact part may grow, where its body goes between calls as text
      const limits = d.history.exact ? await designs.solidLimits?.() : undefined
      return { summary: `Started ${d.name} (${d.id})${base.length ? ' from the model' : ''}${d.landed ? `. ${landedNote(d.landed, d.name)}` : ''}`, output: { ...designSummary(d), ...(limits ? { solidLimits: limits } : {}) } }
    },
  })

  const open = defineTool({
    name: 'design.open',
    version: '1.4.0',
    source: 'command',
    permission: 'read',
    description:
      `Open the objects of any 3MF project (${productName()}, Bambu Studio, Orca) as designs, one per object. An object with a ${productName()} CAD history opens with its steps replayed; any other starts from its printed parts, with their filament slots and paint, and no steps yet. Modifiers and other volumes are left out and named. \`notes\` says what the file reader skipped or read another way, such as paint in a newer format, as the app's open note does.`,
    input: z.object({
      path: z.string().min(1).describe('Path of the .3mf file'),
      texture: z
        .object({
          filaments: z.array(z.string().regex(/^#[0-9a-fA-F]{6}$/)).min(1).max(MAX_FILAMENTS).describe('Filament colors as #rrggbb, slot 1 first'),
          mode: z.enum(['nearest', 'palette']).default('nearest').describe('nearest: each texture color to the nearest filament; palette: as many colors as filaments, picked from the texture'),
        })
        .optional()
        .describe("Paint the parts from the 3MF's textures (texture2d groups) as color paint: each bit of surface gets a filament, and the one with the most area becomes the part's own"),
    }),
    async run(i) {
      const { designs: found, notes } = await files.open(i.path, i.texture)
      if (!found.length) throw new ToolInputError(`${i.path} has no printed parts to open`)
      const opened = []
      for (const f of found) opened.push({ ...designSummary(await designs.create(f.name, f.history?.base ?? f.base, f.history, f.transform)), fromHistory: f.history !== undefined, ...(f.skipped.length ? { leftOut: f.skipped } : {}), ...(f.texture ? { texture: f.texture } : {}) })
      return { summary: `Opened ${plural(opened.length, 'design')}${notes.length ? `. ${notesLine(notes)}` : ''}`, output: { designs: opened, ...(notes.length ? { notes } : {}) } }
    },
  })

  const list = defineTool({
    name: 'design.list',
    version: '1.3.0',
    source: 'command',
    permission: 'read',
    description: 'The designs open on this server, with their parts, sizes and step counts.',
    input: z.object({}),
    async run() {
      const all = designs.list()
      return { summary: plural(all.length, 'design'), output: { designs: all.map(designSummary) } }
    },
  })

  const STEPS_TEXT = 'The steps of a design in order: each one\'s index, id, name ("Pull 5 mm", "Fillet 0.5 mm"), the plan feature it builds when it was given one, its main number, and whether it went through, broke (with the reason) or is suppressed.'
  const steps = defineTool({
    name: 'design.steps',
    version: '1.9.0',
    source: 'command',
    permission: 'read',
    // a local model gets the steps without the loft stations' words, which only the cloud follow-up guidance uses
    description: `${STEPS_TEXT} A loft step lists its stations front to back, and the answer then carries shapeWords: what people say about a lofted body's shape and the section edit that answers each.`,
    localDescription: STEPS_TEXT,
    input: z.object({ design: designArg }),
    async run(i) {
      const d = designs.get(i.design)
      const rows = d.history.steps.map((_, k) => stepRow(d, k))
      const broken = rows.filter((r) => r['state'] === 'broken').length
      const lofted = rows.some((r) => r['stations'])
      return { summary: `${plural(rows.length, 'step')}${broken ? `, ${broken} broken` : ''}`, output: { ...designSummary(d), steps: rows, ...(lofted ? { shapeWords: SHAPE_WORDS } : {}) } }
    },
  })

  const editInput = z.object({
      design: designArg,
      step: z.union([z.number().int().min(1), z.string().min(1)]).describe('Index from 1, or a step id'),
      value: z.number().min(-10_000).max(10_000).optional().describe('The new main number'),
      suppressed: z.boolean().optional(),
      label: z.string().max(120).optional().describe('A name for the step; empty for the one made from its numbers'),
      feature: z.string().max(60).optional().describe('The plan feature the step builds; empty for none'),
      size: z.object({ axis: z.enum(['x', 'y', 'z']), mm: z.number().positive().max(10_000) }).optional().describe("What the step made set this long along one axis, from its low end: an extrude's height or outline, a revolve along or across its axis, a loft along its run or across its sections. Copies a pattern made of it follow"),
      move: z.tuple([z.number(), z.number(), z.number()]).optional().describe('Shift what the step made by [x, y, z] mm, such as [0, 0, 6] to lift a part standing on a top raised 6 mm. Copies a pattern made of it follow'),
      tilt: tiltInput.optional().describe("Lean what an extrude, a revolve, a sweep, a loft or an added part made (a post, a pole, a column) about its foot, in place: the step keeps its sizes, the steps built on it (a cap, a top) lean with it, a pattern made of it leans with it, and a later size or move of the step keeps the lean. Refused, naming the step, when the lean would run it into another step's shape, lift it off what it stands on, or leave behind a cut, a band of paint or a rounded edge on its top"),
      section: sectionInput.optional().describe("Reshape a loft (a car body, fuselage, bottle, vase) by its stations, as slicerx_design_steps lists them front to back; its shapeWords give the edit for what the person said. Parts standing on the body are re-seated on its new top, and the answer says what moved, what now hangs past an edge, and what now needs supports"),
    })
  // a local model edits steps without the section edit, the tilt and the follow-up's size and move, which stay with the cloud ones
  const editLocalInput = editInput.omit({ section: true, size: true, move: true, tilt: true })

  /**
   * The step with the planned changes this edit carries out on its edits: each feature of a plan tied to the design
   * whose kind is this change (a tilt or a move: changeEdit) and that no step has built yet, by a tag or an earlier
   * edit. Such a feature changes features already built, so it has no step of its own (design.check).
   */
  function withPlannedEdits(d: Design, s: Step, change: 'tilt' | 'move' | null): Step {
    if (!change) return s
    const built = (name: string): boolean => d.history.steps.some((x) => !x.suppressed && [x.feature ?? '', ...(x.edits ?? [])].some((t) => t.trim() && nameKey(t) === nameKey(name)))
    const names = plans
      .tiedTo(d.id)
      .flatMap((id) => plans.get(id)?.plan.features ?? [])
      .filter((f) => changeEdit(f.kind) === change && !built(f.name))
      .map((f) => f.name)
    const fresh = [...new Set(names)].filter((f) => !(s.edits ?? []).some((e) => nameKey(e) === nameKey(f)))
    return fresh.length ? { ...s, edits: [...(s.edits ?? []), ...fresh] } : s
  }

  const edit = defineTool({
    name: 'design.edit_step',
    version: '1.11.5',
    source: 'command',
    permission: 'slice',
    description:
      `Edit one step of a design and replay the steps after it, as editing a step in ${productName()}'s history does: set its main number (the distance, depth, angle, radius, wall or diameter slicerx_design_steps shows as value), suppress it or turn it back on, rename it, or set the plan feature it builds. Setting a number clears that step's expression binding; renaming or suppressing it keeps the binding. Steps after it that no longer work are reported broken with the reason; edit them, or edit this one back.`,
    input: editInput,
    localInput: editLocalInput,
    async run(i) {
      const d = designs.get(i.design)
      const k = stepIndex(d, i.step)
      const s = d.history.steps[k]!
      let next: Step = s
      const said: string[] = []
      if (i.size) {
        const r = sizedStep(s, i.size.axis, i.size.mm)
        if (typeof r === 'string') throw new ToolInputError(r)
        const { bind: _bind, ...unbound } = next
        next = { ...unbound, params: r.params }
        said.push(`${r3(r.was)} mm to ${r3(i.size.mm)} mm along ${i.size.axis}`)
      }
      // the steps built on a leaning step lean with it, in the same replay
      let carried: Leaning[] = []
      if (i.tilt) {
        if (i.section) throw new ToolInputError('tilt: lean a step in an edit of its own, not with a section edit')
        const r = tiltedStep(next, i.tilt)
        if (typeof r === 'string') throw new ToolInputError(r)
        const c = await carriedSteps(designs, d, k, r.step)
        if (typeof c === 'string') throw new ToolInputError(c)
        const why = await tiltProblem(designs, d, [{ k, was: next, now: r.step }, ...c])
        if (why) throw new ToolInputError(why)
        next = r.step
        carried = c
        said.push(r.said)
        if (c.length) said.push(`${c.length === 1 ? 'step' : 'steps'} ${c.map((x) => x.k + 1).join(', ')} built on it ${c.length === 1 ? 'leans' : 'lean'} with it`)
      }
      if (i.section) {
        if (s.params.op !== 'sketch.loft') throw new ToolInputError('section: only a loft is edited by its sections; change this step by size, move or value')
        // on the step as this edit has changed it so far, so a size given with it is kept
        const r = sectionEdited(next, i.section)
        if (typeof r === 'string') throw new ToolInputError(r)
        const { bind: _bind, ...unbound } = next
        next = { ...unbound, params: r.params }
        said.push(...r.said)
      }
      if (i.move) {
        const r = movedStep(next, i.move as [number, number, number], d.transform)
        if (typeof r === 'string') throw new ToolInputError(`move: ${r}`)
        next = { ...next, params: r }
        said.push(`moved by [${i.move.map(r3).join(', ')}] mm`)
      }
      if (i.value !== undefined) {
        const most = EDIT_MAX[s.params.op]
        if (most !== undefined && Math.abs(i.value) > most) throw new ToolInputError(`value: at most ${most} for this step, as its tool takes`)
        // on the step as this edit has changed it so far, so a move, size or tilt given with it is kept
        const p = withNumber(next.params, i.value)
        if (typeof p === 'string') throw new ToolInputError(`value: ${p}`)
        const { bind: _bind, ...unbound } = next
        next = { ...unbound, params: p }
      }
      if (i.suppressed !== undefined) {
        const { suppressed: _s, ...rest } = next
        next = i.suppressed ? { ...rest, suppressed: true } : rest
      }
      if (i.label !== undefined) {
        const { label: _l, ...rest } = next
        next = i.label.trim() ? { ...rest, label: i.label.trim() } : rest
      }
      if (i.feature !== undefined) {
        const { feature: _f, ...rest } = next
        next = i.feature.trim() ? { ...rest, feature: i.feature.trim() } : rest
      }
      next = withPlannedEdits(d, next, i.tilt && next.tilt ? 'tilt' : i.move?.some((v) => v !== 0) ? 'move' : null)
      const { broken: _b, ...clean } = next
      // the part's span along the axis a size or move works on, before the change, for the paint on it to follow
      const axisOf = i.size ? ({ x: 0, y: 1, z: 2 } as const)[i.size.axis] : 2
      const spanBefore = i.size ? partSpan(d, s.part, axisOf) : null
      // paint laid on the part after this step that goes with it: all of it when this step made the part, and only what
      // is on this step's own shape when it added to a part that stays (a knob on a painted tower)
      const painted = new Set<number>()
      if (i.move || i.size) {
        const on = madeOn(d)
        // after a split no step can be told to have made a part, so its number stands in
        const own = (j: number): boolean => (on.has(j) ? on.get(j) === s : makesBody(s.params) && d.history.steps[j]!.part === s.part)
        const laid = d.history.steps.flatMap((x, j) => (j > k && x.params.op === 'paint' && !x.suppressed && (own(j) || x.part === s.part) ? [{ j, p: x.params }] : []))
        const joined = !makesBody(s.params) && laid.some(({ j }) => !own(j))
        const bare = joined ? (await replayOn(designs, { ...d.history, steps: d.history.steps.slice(0, k) })).parts[s.part] : undefined
        for (const { j, p } of laid) if (own(j) || (bare && paintMisses(p, bare, d.transform))) painted.add(j)
      }
      if (i.section) {
        const follow = await sectionFollow(designs, d, k, clean)
        const rows = d.history.steps.map((_, j) => stepRow(d, j))
        const broken = rows.filter((r) => r['state'] === 'broken')
        const words = [...said, ...follow.said]
        const out = { ok: broken.length === 0, summary: `Edited step ${k + 1}, ${stepName(clean)}: ${words.join('; ')}${broken.length ? `; step ${String(broken[0]!['index'])} broke: ${String(broken[0]!['message'] ?? '')}` : ''}`, output: { ...designSummary(d), steps: rows, ...(follow.moved.length ? { moved: follow.moved } : {}), ...(follow.warnings.length ? { warnings: follow.warnings } : {}) } }
        // the reshaped sections under two nozzle lines are named, as geom.loft names them; the edit is kept either way
        const p = clean.params as { profiles?: { loops: SketchLoop[] }[]; operation?: string; thicken?: unknown }
        return p.operation === 'cut' || p.thicken || !p.profiles ? out : withThinNote(out, p.profiles, nozzleOr(opts.nozzleMm?.()))
      }
      await replayChange(designs, d, { ...d.history, steps: d.history.steps.map((x, j) => (j === k ? clean : (carried.find((c) => c.k === j)?.now ?? x))) })
      // the paint follows what it painted: a move shifts it, a size stretches it
      if (painted.size) {
        const spanAfter = i.size ? partSpan(d, s.part, axisOf) : null
        const follow = (x: Step): Step => {
          if (x.params.op !== 'paint') return x
          if (i.move) return { ...x, params: movedPaint(x.params, i.move as [number, number, number], d.transform) }
          return spanBefore && spanAfter ? { ...x, params: stretchedPaint(x.params, axisOf, spanBefore, spanAfter) } : x
        }
        const steps = d.history.steps.map((x, j) => (painted.has(j) ? follow(x) : x))
        await replayChange(designs, d, { ...d.history, steps })
        said.push('the paint on it follows')
      }
      const rows = d.history.steps.map((_, j) => stepRow(d, j))
      const broken = rows.filter((r) => r['state'] === 'broken')
      return { ok: broken.length === 0, summary: `Edited step ${k + 1}, ${stepName(clean)}${said.length ? `: ${said.join(', ')}` : ''}${broken.length ? `; step ${String(broken[0]!['index'])} broke: ${String(broken[0]!['message'] ?? '')}` : ''}`, output: { ...designSummary(d), steps: rows } }
    },
  })

  const undo = defineTool({
    name: 'design.undo',
    version: '1.3.0',
    source: 'command',
    permission: 'slice',
    description: 'Remove the last step of a design and replay it, back to how it was before that step.',
    input: z.object({ design: designArg }),
    async run(i) {
      const d = designs.get(i.design)
      const off = lastGroup(d.history.steps)
      if (!off.length) throw new ToolInputError('The design has no steps to undo.')
      // Every host replays, even to no steps: the app's takes the body off the plate then. Redo takes the steps back
      // from the end of its list, so they go on it last first.
      await replayChange(designs, d, { ...d.history, steps: d.history.steps.slice(0, -off.length) }, [...d.redo, ...[...off].reverse()])
      return { summary: `Removed ${off.map((s) => stepName(s)).join(' and ')}`, output: designSummary(d) }
    },
  })

  const redo = defineTool({
    name: 'design.redo',
    version: '1.3.0',
    source: 'command',
    permission: 'slice',
    description: 'Put back the step slicerx_design_undo last removed. A new step clears what can be redone.',
    input: z.object({ design: designArg }),
    async run(i) {
      const d = designs.get(i.design)
      // the end of the redo list holds the undone group last step first, so it goes back on in reverse
      const back = lastGroup(d.redo)
      if (!back.length) throw new ToolInputError('Nothing to redo.')
      const put = [...back].reverse()
      await replayChange(designs, d, { ...d.history, steps: [...d.history.steps, ...put] }, d.redo.slice(0, -back.length))
      return { summary: `Put back ${put.map((s) => stepName(s)).join(' and ')}`, output: designSummary(d) }
    },
  })

  const partFilament = defineTool({
    name: 'design.part_filament',
    version: '1.1.0',
    source: 'command',
    permission: 'slice',
    description: 'Set which filament an existing part prints with, as a step that replays, saves and undoes. part from 0; slot from 1.',
    input: z.object({
      design: designArg,
      part: z.number().int().min(0).describe('The part, from 0'),
      slot: z.number().int().describe('The filament slot, from 1'),
      feature: featureArg,
    }),
    async run(i) {
      const d = designs.get(i.design)
      if (i.slot < 1 || i.slot > MAX_PART_SLOT) throw new ToolInputError(`slot: give a filament slot from 1 to ${MAX_PART_SLOT}`)
      const part = partOf(d.parts, i.part)
      await designs.add(d, i.part, { op: 'parts.slot', slot: i.slot, name: part.name }, undefined, withFeature(i.feature))
      return { summary: `Set ${part.name} to filament ${i.slot}: step ${d.history.steps.length}`, output: designSummary(d) }
    },
  })

  const renamePart = defineTool({
    name: 'design.rename_part',
    version: '1.1.0',
    source: 'command',
    permission: 'slice',
    description: 'Rename an existing part, as a step that replays, saves and undoes. part from 0; a name no other part has.',
    input: z.object({
      design: designArg,
      part: z.number().int().min(0).describe('The part, from 0'),
      name: z.string().describe('Its new name'),
    }),
    async run(i) {
      const d = designs.get(i.design)
      const part = partOf(d.parts, i.part)
      const name = plainPartName(i.name)
      const problem = partNameProblem(name, d.parts.map((p) => p.name), i.part)
      if (problem) throw new ToolInputError(`name: ${problem}`)
      if (name === part.name) throw new ToolInputError(`name: part ${i.part} is already called ${name}`)
      await designs.add(d, i.part, { op: 'parts.name', name, was: part.name })
      return { summary: `Renamed ${part.name} to ${name}: step ${d.history.steps.length}`, output: designSummary(d) }
    },
  })

  const timeline = defineTool({
    name: 'design.timeline',
    version: '1.0.0',
    source: 'command',
    permission: 'read',
    description: `The design timeline: every sketch and feature across the designs in the order made, the way ${productName()}'s Model timeline shows them, with the marker (how many items are live; the end when nothing is rolled back). Each feature names its design (body) and, for an extrude or revolve of a sketch, the sketch's id.`,
    input: z.object({}),
    async run() {
      // in the app the project's own timeline answers (the app link); here it is the designs' steps by when made
      const t = timelineOf(designs.list().map((d) => ({ id: d.id, history: d.history })))
      const out = timelineSummary(t)
      return { summary: `${plural(out.items.length, 'item')}, at the end`, output: { ...out, rolledBack: false } }
    },
  })

  const roll = defineTool({
    name: 'design.roll',
    version: '1.0.0',
    source: 'command',
    permission: 'slice',
    description: `Move the timeline marker, rolling the whole design back to how it was after that many items (0 is before everything; leave marker out for the end), as dragging the marker in ${productName()} does. Bodies made after the marker leave the plate, and slicing uses what shows. Works on the project open in ${productName()}, through the app link.`,
    input: z.object({ marker: z.number().int().min(0).max(100_000).optional().describe('How many timeline items stay live; leave out for the end') }),
    async run() {
      throw new ToolInputError(`Rolling the design back works on the project open in ${productName()}: turn on the app link there, then try again.`)
    },
  })

  const save = defineTool({
    name: 'design.save',
    version: '1.2.1',
    source: 'command',
    permission: 'slice',
    description: `Save a design as a 3MF project in the output folder: the parts with their filament slots, and the CAD history, so the file opens in ${productName()} with every step editable (other slicers open the parts). Also writes the parts as one STL.`,
    input: z.object({ design: designArg, file_name: z.string().min(1).max(120).optional().describe('File name without folders; default the design name') }),
    async run(i) {
      const d = designs.get(i.design)
      if (i.file_name && /[\\/]/.test(i.file_name)) throw new ToolInputError('file_name: a name only, without folders; the file goes to the output folder')
      const { path, bytes } = await files.save(d, i.file_name)
      return { summary: `Saved ${d.name}, ${plural(d.history.steps.length, 'step')}, to ${path}`, output: { path, bytes, ...designSummary(d) } }
    },
  })

  /**
   * Whether `next` can be a rebuild of the plan's part: the design it is tied to is still open, and `next` is open,
   * was not open when the plan's last check failed, and is tied to no plan. By the designs open then, not by their
   * order in the list, which deleting, undoing or redoing a design changes.
   */
  const rebuilt = (entry: PlanEntry, next: string): boolean => {
    const ids = designs.list().map((d) => d.id)
    if (!entry.design || !ids.includes(entry.design) || !ids.includes(next) || !entry.openAtFail) return false
    return !entry.openAtFail.includes(next) && plans.tiedTo(next).length === 0
  }

  /**
   * The design a plan was built in, and how it was chosen: the one it is tied to (or given now, which ties it), else
   * the one design named as the part, else the only design open. With several open and none tied or named, or two
   * named as the part, it refuses and asks which, rather than check the wrong part. A design given now ties a client
   * plan, or an untied card plan on the card's own side; a card plan is not tied again to another design, and a
   * client's given design for an untied card plan is checked without tying it. The one exception is a replacement: on
   * the card's own side, a card plan whose last check failed and still has its fix round follows the design given now,
   * since a part rebuilt as a new design to fix it is still the plan's part. Only a design started after that check
   * failed, while the tied design is still open, and tied to no other plan qualifies, once per failed check, so a mistaken or injected id never
   * moves a plan onto another part. Its failed checks carry over, so a replacement never buys a second fix round.
   */
  const builtFrom = (entry: PlanEntry, given: string | undefined): { design: HostDesign; how: 'tied to the plan' | 'given' | 'matched by name' | 'latest' } => {
    if (given) {
      // a card plan already tied keeps its design: any other one given, even one that names no open design, is refused,
      // except on the card's side a design started to fix the plan's failed check, which the plan moves to
      if (entry.origin === 'card' && entry.design) {
        let id: string | undefined
        try {
          id = designs.get(given).id
        } catch {
          id = undefined
        }
        const replaces = opts.cardSide && id !== undefined && id !== entry.design && entry.replaceable && rebuilt(entry, id)
        if (replaces) {
          const design = designs.get(id!)
          plans.replace(entry.plan.planId, design.id)
          return { design, how: 'tied to the plan' }
        }
        if (id !== entry.design && opts.cardSide && !designs.list().some((d) => d.id === entry.design))
          throw new ToolInputError(`design: the plan for ${entry.plan.part} was made in the mimir tab for a design that is no longer open. It is not moved to another design; make a new plan for the part and check it against that.`)
        // the card's own side shows the refusal in the mimir card's step row, so it names no plan or design id there
        if (id !== entry.design)
          throw new ToolInputError(
            opts.cardSide
              ? `design: the plan for ${entry.plan.part} was made in the mimir tab and is already tied to its own design. It is not tied again; check it without design, or check another plan.`
              : `design: plan ${entry.plan.planId} (${entry.plan.part}) was made in the mimir tab and is already tied to design ${entry.design}. It is not tied again; check it without design, or check another plan.`,
          )
        return { design: designs.get(entry.design), how: 'tied to the plan' }
      }
      // a design given by its name is the design it names, so it is compared and tied by its id
      const design = designs.get(given)
      if (entry.origin === 'card' && !opts.cardSide) return { design, how: 'given' }
      plans.tie(entry.plan.planId, design.id)
      return { design, how: 'tied to the plan' }
    }
    if (entry.design) return { design: designs.get(entry.design), how: 'tied to the plan' }
    const all = designs.list()
    const named = all.filter((d) => d.name.trim().toLowerCase() === entry.plan.part.trim().toLowerCase())
    if (named.length === 1) return { design: named[0]!, how: 'matched by name' }
    // on the card's own side the refusal is the mimir card's step row, so it names the part and the designs, no ids
    const card = opts.cardSide === true
    const plan = card ? `the plan for ${entry.plan.part}` : `plan ${entry.plan.planId} (${entry.plan.part})`
    const listed = (ds: readonly HostDesign[]): string => ds.map((d) => (card ? d.name : `${d.name} (${d.id})`)).join(', ')
    if (named.length > 1) throw new ToolInputError(`design: ${plan} is not tied to a design and ${named.length} open designs are named ${entry.plan.part}. Which design is it? ${listed(named)}. Check again with design set to its id.`)
    if (all.length === 0) throw new ToolInputError(`No design to check: build ${entry.plan.part} first, then check it against ${card ? 'its plan' : `plan ${entry.plan.planId}`}.`)
    if (all.length > 1) throw new ToolInputError(`design: ${plan} is not tied to a design and no open design is named ${entry.plan.part}. Which design is it? Open: ${listed(all)}. Check again with design set to its id.`)
    return { design: all[0]!, how: 'latest' }
  }

  /**
   * Whether geom.fit_check ran on the design as it is now, over the planned pieces: each piece's own part when every
   * piece names one, else every part (pieces that are bodies of one part, or named another way).
   */
  const fitLooked = (d: HostDesign, pieces: readonly string[]): boolean => {
    const run = plans.fitCheckOf(d.id)
    if (!run || run.stamp !== designStamp(d)) return false
    if (run.parts === 'all') return true
    const named = d.parts.flatMap((p, k) => (pieces.some((n) => sameName(n, p.name)) ? [k] : []))
    const want = named.length === pieces.length ? named : d.parts.map((_, k) => k)
    return want.every((k) => (run.parts as readonly number[]).includes(k))
  }

  const check = defineTool({
    name: 'design.check',
    version: '1.30.0',
    source: 'command',
    permission: 'read',
    description:
      "Check a built part against its plan, after its last feature: the overall size (within 0.2 mm or 1 percent, whichever is larger, axis by axis with z as the print height; parts laid out side by side are held to the largest; a display or fine plan passes within 1 mm or 5 percent, with a warning past the tighter one and no plan change needed), each named hole's diameter (within 0.1 mm) and, when the plan lists its holes, no holes it lacks, a step or more tagged with each planned feature (a broken or skipped step builds none) (by step names when no step is tagged), that the body is closed (watertight: corners at the same point count as one, as the slicer reads it, and an open body's item says what keeps it open), for a display or fine plan, that no curved body built by a loft is one outline stretched one way (sections that only grow or shrink in width while their top and bottom stay put), that its thinnest wall is at least twice the nozzle away from sharp edges and points (a thinner reading within two nozzle widths of a sharp outward edge or a point, the taper of a rim or a nose, passes with a warning that says where; a passed item can carry a warning, and the summary lists them) and, when the plan has a hook with a lip, that the hook's tip rises at least 3 mm above its lowest point toward its end and, when the plan sets a floor (a floor or bottom thickness in a plan with a wall, or a cut or shell down into the part at least half as deep as it is tall but less; a cut with its own height, such as window slits in a side, sets none), that the part is closed at the bottom: no opening through its lowest face but holes up to the plan's widest, each opening named by where it runs. A plan with printInPlace also gets pieces (each named piece a separate body) and gaps (between moving pieces, by nozzle, layer and material; gap sizes in the plan too), and is checked only after slicerx_geom_fit_check has run on the design as it is now, over the planned pieces; until then the check is refused and uses no check. A plan the person made in the mimir tab whose sizes they changed on a sheet after approving it is refused until a new plan is answered, and still refused after that answer, approved or declined. Inch plans are compared in mm. It checks the design tied to the plan, else the one named as the plan's part, else the only one open; with several open, or two named as the part, it asks which (give design). Returns which design it checked and how it chose it, pass, and every item with what the plan wants and what the body has; fix the failed items once and check again. After a change the person asked for, a check that fails only on items that failed before the change lists them in failedBefore; the change did not cause them. A plan gets one fix round: when its second check fails too, the result adds stop, a plain instruction to stop building and tell the person exactly what is off, and every later check of that plan returns that same result (with repeated) without measuring the part again. A new plan, with a new planId, starts over. A plan changed with amends is checked at its new sizes, and the result gives its revision; the change keeps the plan's fix round.",
    localDescription:
      'After a planned part\'s last feature, check it against its plan (planId): size, holes, a step or more tagged with each planned feature, closed body, thinnest wall, and a closed floor when the plan sets one. A plan with printInPlace also gets pieces and gaps (gap sizes in the plan too), only after geom.fit_check has run on the design as it is now. Fix failed items once and check again; on stop, stop building and tell the person what is off. Give design when asked. More: kb.search "design check".',
    input: z.object({
      planId: z.string().min(1).describe('The planId of the plan the part was built from'),
      design: z.string().min(1).optional().describe('The design id the part was built in, when the plan is not tied to one; it ties the plan to it, except a plan the person made in the mimir tab, which only the tab ties'),
    }),
    async run(i, ctx) {
      const entry = plans.get(i.planId)
      if (!entry) throw new ToolInputError(`planId: there is no plan ${i.planId}; make the plan first, then build the part and check it`)
      // sizes changed after the plan was approved: it no longer says what the part should be, and once a newer plan was
      // answered it never will
      if (entry.superseded) throw new ToolInputError(supersededPlanNote(entry.plan.part))
      if (entry.stale) throw new ToolInputError(stalePlanNote(entry.plan.part, opts.cardSide === true))
      // a part changed since its fix round was used (a later request built on it): the check runs again, and a failure
      // is fixed or undone like any change after the build, never the old stop
      if (entry.closed && entry.design) {
        const now = designs.list().find((x) => x.id === entry.design)
        const at = (entry.closed.output as { stepsAtClose?: number }).stepsAtClose
        if (now && (at === undefined || now.history.steps.length !== at)) plans.reopenAfterBuild(entry.plan.planId)
      }
      // the fix round is used: the same answer again, with no new geometry work
      if (entry.closed) return { summary: `Plan ${entry.plan.planId} has had its fix round, so the part was not checked again. Its last check: ${entry.closed.summary}`, output: { ...entry.closed.output, repeated: true } }
      const { design: d, how } = builtFrom(entry, i.design)
      // a print-in-place part is checked once its gaps were looked at, on the part as it is now
      if (entry.plan.printInPlace && entry.plan.printInPlace.length >= 2 && !fitLooked(d, entry.plan.printInPlace))
        throw new ToolInputError(
          // the card's side shows it in the mimir card's step row, in plain words with no tool name or id
          opts.cardSide
            ? `Nothing was checked. ${entry.plan.part} prints in place, so its gaps are looked at first: run the fit check on the design ${d.name} as it is now, with every planned piece, fix any gap it flags, then check again.`
            : `Nothing was checked. ${entry.plan.part} prints in place, so its gaps are looked at first: run geom.fit_check on design ${d.id} as it is now, with every planned piece, fix any gap it flags, then check again.`,
        )
      const nozzleMm = nozzleOr(opts.nozzleMm?.())
      // a plan the person approved on the card whose pieces print together without printInPlace naming them: only its
      // planned gaps are held to the rule, as it names no pieces to measure
      const together = entry.origin === 'card' && printsTogether(entry.plan)
      // the run's machine material, nozzle and layer height under the host's own, as design.plan holds the plan to
      const limits = entry.plan.printInPlace || together ? runFitLimits(ctx?.context, { ...opts.fitProfile?.(), nozzleMm: opts.nozzleMm?.() }) : undefined
      // a part that holds something (its plan sets a floor) has its floor read; the plan's own holes may open through it
      const floor = plannedFloor(entry.plan) ? { plannedHoleMm: plannedHoleMm(entry.plan) } : undefined
      // a plan with a color band has the part's paint read, to meet the band by paint as well as by a step
      const bands = colorBands(entry.plan)
      // parts a hair apart are read on a plan whose pieces neither move nor print together; those keep their gaps
      const loose = plansMoving(entry.plan) || together ? undefined : keepOpenLimits(nozzleMm, opts.fitProfile?.().layerHeightMm)
      const body = await bodyFacts(designs, d, entry.plan.printInPlace ? limits : undefined, { hook: hasHookLip(entry.plan), nozzleMm, ...(loose ? { loose } : {}), ...(floor ? { floor } : {}), ...(entry.plan.holes?.some((h) => h.recess) ? { recesses: true } : {}), ...(bands.length ? { bands: { colors: bands.flatMap((b) => (b.color ? [b.color] : [])), filaments: opts.filamentColors?.() } } : {}) })
      const result = designCheck(entry.plan, body, nozzleMm, limits, together)
      const failed = result.items.filter((x) => !x.pass)
      const which = `${d.name} (${d.id}, ${how})`
      // a passed item can still warn (a wall thin only at a sharp edge, a wall not measured): the summary says so
      const warned = result.items.filter((x) => x.pass && x.warning)
      const warnings = warned.length ? `. Warning: ${warned.map((x) => `${x.name}: ${x.warning}`).join('; ')}` : ''
      const checked = (result.pass ? `${which} matches plan ${entry.plan.planId}: all ${result.items.length} checks pass` : `${which}: ${failed.length} of ${result.items.length} checks against plan ${entry.plan.planId} failed: ${failed.map((x) => `${x.name} (want ${x.want}, got ${x.got})`).join('; ')}`) + warnings
      // an amended plan says which revision it checked, so the build reads the sizes it was held to
      const summary = entry.revision ? `${checked} (plan revision ${entry.revision})` : checked
      const output = { planId: entry.plan.planId, ...(entry.revision ? { revision: entry.revision } : {}), design: d.id, designName: d.name, chosen: how, nozzleMm, ...result, body }
      const open = designs.list().map((x) => x.id)
      // a miss only on how a part of several pieces is named is not the part's fault: once per plan it keeps the fix round
      if (failed.length === 1 && isNamingMiss(failed[0]!) && plans.waiveNaming(entry.plan.planId, open)) return { summary: `${summary}. This miss does not use the fix round.`, output }
      // a follow-up's check that fails only on items failing before the change: read before checked keeps this one
      const carried = (entry.passedOnce || entry.followUp) && failedBefore(entry, failed.map((x) => x.name))
      const failedChecks = plans.checked(entry.plan.planId, result.pass, open, failed.map((x) => x.name))
      if (result.pass) {
        // a display model's finished reply gives its size and offers another, rather than asking about size up front
        const detail = (entry.plan as { detail?: string }).detail
        if (detail === 'display' || detail === 'fine') {
          const b = body.size
          const long = Math.round(Math.max(b.x, b.y))
          const printer = ctx?.context?.machine?.printer
          // a note on its looks (a small part that hardly shows) is said too, or the reply would skip it
          const notes = result.notes?.length ? `. ${NOTES_SAY(result.suggest ?? result.notes)}` : ''
          const real = realSaid((entry.plan as { real?: readonly RealEntry[] }).real, opts.lookupSource)
          return { summary: `${summary}. In the reply, one sentence: what you built, its size (${long} mm long, ${Math.round(Math.min(b.x, b.y))} mm wide and ${Math.round(b.z)} mm tall, fits ${printer ? `the ${printer}` : 'the bed'}) and that its check passed${real}; the card under it shows its parts and sources. Then offer a resize as a follow-up: half size, or a length the person types${notes}`, output }
        }
        return { summary, output }
      }
      // a follow-up's change that leaves only items failing as they were before it broke nothing: the result names
      // them in failedBefore and is never told to fix or undo the change, nor counted toward the undo
      if (carried) return { summary: `${summary}. ${FAILED_BEFORE_SAY}`, output: { ...output, failedBefore: failed.map((x) => x.name) } }
      // a part that passed before and fails now was broken by a later change (a follow-up's slits cut too deep): it is
      // fixed or undone in the same turn, and never ends the building or holds up the person's next request
      if (entry.passedOnce || entry.followUp) {
        const broke = changeBroke(entry.plan.planId, entry.failsSincePass ?? 1)
        return { summary: `${summary}. ${broke}`, output: { ...output, brokenByChange: true } }
      }
      // the first miss: the fix round is open, said in the result itself, since a bare list of failed items read as the
      // end of the build and the reply stopped there instead of fixing them
      if (failedChecks <= FIX_ROUNDS) return { summary: `${summary}. ${fixRoundOpen(entry.plan.planId)}`, output }
      // the second miss: one fix round was the limit, so mimir stops here and says what is off
      const stop = `The fix round is used: stop building, and tell the person exactly what is off (each failed item, what the plan wants and what the part has) and ask how to go on. Checking plan ${entry.plan.planId} again returns this same result.`
      const last = { summary: `${summary}. ${stop}`, output: { ...output, stop, stepsAtClose: d.history.steps.length } }
      plans.close(entry.plan.planId, last)
      return last
    },
  })

  // How an integrator hands design.check a plan: kept in the same registry it reads, as a client plan, with no card to
  // approve. It never replaces or pushes out a plan the person made on the mimir tab's card (design.plan there), and
  // the tab leaves this tool out.
  const plan = defineTool({
    name: 'design.put_plan',
    version: '1.12.0',
    source: 'command',
    permission: 'read',
    description:
      'Add your own part plan for slicerx_design_check to check a built part against, before or after building it. It only adds plans you make here: it cannot change or replace a plan the person made in the mimir tab (that planId is refused), and nothing on the plate or printer changes. The plan is the part as planned: planId, part (its name), units (mm or in), features (each with a name, an optional kind, its sizes and, in kinds, count or angle for each size that is a count or an angle; a size with none is read by its name), and optionally the overall size (x, y and z, z as the print height) and the holes by name and diameter (count for a row of several holes of that diameter, default 1), with assumptions and questions (empty lists for none), and, when pieces of the part print assembled and move (hinges, chains, gears, jointed, articulated or flexi segments), those pieces by name in printInPlace, and, when a piece is meant to be open (the top of a cup, holder or vase), its open faces in openFaces: the piece (the part name, or a piece printInPlace names) and its faces as it prints (top, bottom, front, back, left or right, each once, never all six). Your plan with a planId you already used replaces it; your last 50 plans are kept. design ties the plan to the design the part is built in; without it, slicerx_design_check picks the design named as the part, or the only one open. Returns the planId to check with, and underFloors: each size under the smallest this printer makes (a gap on each side between pieces, held to the side by side gap unless the pieces print in place, with pin and bore when it runs around a pin; a wall or pin under two nozzle lines; a hole under the nozzle), with the floor and why, and unstated when a plan with a hinge or a pin piece does not say whether it prints assembled on its hinge (printInPlace) or laid apart (an assumption), or says both. The plan is kept as given; put it again with the floor to build to it. Once its part is built, a size the build cannot keep is changed with amends (its planId) and reason (why, required): sizes, and what a planned feature stands on (on), only once per fix round and never after the stop result; the plan keeps its design and fix round, and the result gives its revision and each change.',
    input: z.object({
      plan: partPlanSchema.omit({ detail: true, curved: true, flat: true, proportions: true, repeats: true, colors: true, tiers: true, ends: true, leftOut: true }).extend({ assumptions: assumptionsInput, scale: partPlanSchema.shape.scale.describe(CLIENT_SCALE), real: partPlanSchema.shape.real.describe(CLIENT_REAL) }).describe('The part plan: planId, part, units, features, optional overall, holes, printInPlace and openFaces, assumptions and questions'),
      design: z.string().min(1).optional().describe('The design id the part is built in, to tie the plan to it'),
      amends: z.string().trim().min(1).max(64).optional().describe("To change your built plan's sizes: its planId, the same as plan.planId; once per fix round"),
      reason: z.string().max(AMEND_REASON_MAX).optional().describe('With amends: why the build changes the plan'),
    }),
    async run(i, ctx) {
      if (plans.get(i.plan.planId)?.origin === 'card') throw new ToolInputError(new PlanOwnedError(i.plan.planId).message)
      const fit = () => planFloors(runFitLimits(ctx?.context, { ...opts.fitProfile?.(), nozzleMm: opts.nozzleMm?.() }))
      if (i.amends !== undefined) return amendPlan(i.plan, i.amends, i.reason, i.design, fit)
      if (i.reason !== undefined) throw new ToolInputError('reason: give a reason only with amends, to change a plan of yours')
      const faces = openFacesProblem(i.plan)
      if (faces) throw new ToolInputError(faces)
      // a model of a real thing is held to its real sizes at scale; a size with no page or words is from memory, and the
      // plan says so in its assumptions
      const real = realSizeProblem(i.plan, CLIENT_SOURCES)
      if (real) throw new ToolInputError(real)
      const memory = realMemoryNote(i.plan, CLIENT_SOURCES)
      const p = memory && !i.plan.assumptions.includes(memory) ? { ...i.plan, assumptions: [...i.plan.assumptions, memory] } : i.plan
      // a tie names a design that exists (get refuses one that does not)
      const tied = i.design ? designs.get(i.design) : undefined
      plans.put(p, tied?.id, 'client')
      const holes = (p.holes ?? []).reduce((n, h) => n + (h.count ?? 1), 0)
      const open = (p.openFaces ?? []).map((o) => `${o.piece} open at the ${o.faces.join(' and ')}`)
      const shape = [plural(p.features.length, 'feature'), ...(holes ? [plural(holes, 'hole')] : []), ...(p.overall ? [`${p.overall.x} x ${p.overall.y} x ${p.overall.z} ${p.units} overall`] : []), ...open].join(', ')
      // sizes under the printer's floors are named, not changed: the client's plan is its own
      const under = underFloors(p, fit())
      const floors = underText(under, p.units)
      // a hinge or pin plan that does not say how it prints is kept, with what it leaves the build to guess
      const unstated = jointProblem(p)
      const say = unstated === LID_ON_HINGE ? ` The plan lays apart pieces it prints in place: ${unstated}.` : unstated ? ` The plan has a hinge or pin but does not say ${unstated === LID_STATEMENT ? '' : 'one way '}how it prints: ${unstated}.` : ''
      return {
        summary: `Kept plan ${p.planId} for ${p.part} (${shape})${tied ? `, tied to ${tied.name} (${tied.id})` : ''}.${floors}${say} Build it, then check it with design.check and planId ${p.planId}.`,
        output: {
          planId: p.planId,
          part: p.part,
          ...(tied ? { design: tied.id } : {}),
          features: p.features.length,
          holes,
          ...(unstated ? { unstated } : {}),
          ...(p.openFaces ? { openFaces: p.openFaces } : {}),
          ...(p.real?.length ? { scale: p.scale, real: p.real } : {}),
          underFloors: under.map(underOut),
        },
      }
    },
  })

  // A client reads a kept plan back: its own, or one the person made on the mimir tab's card, as design.check holds it.
  const getPlan = defineTool({
    name: 'design.get_plan',
    version: '1.1.0',
    source: 'command',
    permission: 'read',
    description: 'Read a kept part plan by its planId, as slicerx_design_check holds the part to it: its features and sizes, its real sizes with where each came from, what a mimir tab plan leaves out of the real thing, the design it is tied to, and its revision.',
    input: z.object({ planId: z.string().trim().min(1).max(64).describe('The planId of a plan kept by slicerx_design_put_plan or made on the mimir tab') }),
    async run(i) {
      const entry = plans.get(i.planId)
      if (!entry) throw new ToolInputError(`planId: no plan ${i.planId} is kept`)
      return {
        summary: `Plan ${i.planId} for ${entry.plan.part}: ${plural(entry.plan.features.length, 'feature')}${entry.plan.real?.length ? `, ${plural(entry.plan.real.length, 'real size')}` : ''}${entry.design ? `, tied to ${entry.design}` : ''}`,
        output: { plan: entry.plan, origin: entry.origin, ...(entry.design ? { design: entry.design } : {}), ...(entry.revision ? { revision: entry.revision } : {}) },
      }
    },
  })

  /**
   * design.put_plan with amends: a client's built plan takes new sizes under its planId (plan-amend.ts), with its design
   * tie and fix round as they were, and its revision goes up by one. Sizes under the printer's floors are named, as a
   * new client plan's are, and kept as given.
   */
  function amendPlan(given: PartPlan, planId: string, reason: string | undefined, design: string | undefined, fit: () => PlanFloors): ToolOutput {
    const why = amendReason(reason)
    if ('problem' in why) throw new ToolInputError(why.problem)
    if (given.planId !== planId) throw new ToolInputError(`amends: give the plan with the planId it amends; plan.planId is ${given.planId}, amends is ${planId}`)
    const entry = plans.get(planId)
    const problem = amendProblem(planId, entry, 'client')
    if (problem) throw new ToolInputError(problem)
    if (design !== undefined && design !== entry!.design) throw new ToolInputError(`design: an amend keeps the plan's design, ${entry!.design}`)
    // every way the amend is off, in one refusal
    const shape = amendShapeProblem(entry!.plan, given)
    const changes = shape ? [] : amendChanges(entry!.plan, given)
    // the fix round fixes what the check failed, here as on the card's plan: a feature added in it is one more to build
    const added = !shape && fixRoundIsOpen(entry!) ? amendAdded(entry!.plan, given) : []
    const off = [shape, !shape && !changes.length && !amendOns(entry!.plan, given).length ? `amends: no size differs from plan ${planId}` : null, added.length ? FIX_ROUND_ADDS(added) : null, amendDropProblem(entry!.plan, given)].filter((p): p is string => p !== null)
    if (off.length) throw new ToolInputError(amendProblemsText(off))
    const p = amendedSizes(entry!.plan, given)
    const said = [...amendOnsText(entry!.plan, given), ...changes.map((c) => changeText(c, p.units))]
    plans.put(p, entry!.design, 'client')
    const revision = plans.amended(planId, why.why)
    const under = underFloors(p, fit())
    return {
      summary: `Changed plan ${planId} for ${p.part} (revision ${revision})${said.length ? `: ${said.join(', ')}` : ''}.${underText(under, p.units)} Build to it as changed, then check it with design.check and planId ${planId}.`,
      output: { planId, part: p.part, design: entry!.design!, revision, changes, underFloors: under.map(underOut) },
    }
  }

  return [create, open, list, steps, edit, undo, redo, partFilament, renamePart, timeline, roll, save, check, plan, getPlan] as PilotTool<never>[]
}

/** A client plan's real sizes come from the pages and words it gives, or from memory; no lookup runs over MCP. */
const CLIENT_SOURCES = { canLookUp: false, client: true, lookup: () => undefined, lookups: () => [] } as const
/** The client's scale, in its words. */
const CLIENT_SCALE = 'For a model of a real thing: N of the scale 1:N its real sizes are held to, such as 25'
/** The client's real sizes, in its words. The owner approves this wording. */
const CLIENT_REAL =
  'For a model of a real thing: its real sizes in mm at full size, each tied to the feature size it sets, with the page it came from as source or the person\'s words that give it as stated (a size with neither is kept as from memory, and the plan says so in its assumptions), such as {"feature": "Deck", "size": "length", "mm": 280000, "source": {"title": "Bridge facts", "url": "https://example.org/bridge"}}. Each is held to scale within about a third'

/**
 * Where a display plan's real sizes came from, as design.check's reply says it: the sizes taken from memory by name (a
 * lookup that ran no search counts as from memory). A page a lookup read is on the part card, so it is not said. Empty
 * when the plan has no real sizes, gives them from the person's words only, or looked them up.
 */
export function realSaid(real: readonly RealEntry[] | undefined, source?: (id: string) => { page?: { title: string } } | undefined): string {
  const list = real ?? []
  // a lookupId whose lookup ran no search is from memory too
  const memory = list.filter((r) => r.stated === undefined && r.source === undefined && (r.lookup === undefined || (source !== undefined && !source(r.lookup)))).map((r) => `${r.feature} ${r.size}`)
  if (memory.length) return `, saying ${memory.length > 1 ? `${memory.slice(0, -1).join(', ')} and ${memory.at(-1)!}` : memory[0]!} ${memory.length === 1 ? 'is' : 'are'} from memory, not looked up`
  // where the real sizes were looked up is on the part card's Details, so the reply leaves it out
  return ''
}

/** Sizes under the printer's floors in the result's words, for a plan kept as the client gave it. */
function underText(under: UnderFloor[], units: 'mm' | 'in'): string {
  return under.length ? ` ${under.map((u) => underLine(u, units)).join('; ')}. Put the plan again with ${under.length === 1 ? 'that size' : 'those sizes'} raised for a part that prints.` : ''
}

/** A size under its floor as design.put_plan returns it. */
function underOut(u: UnderFloor) {
  return { feature: u.feature, size: u.feature === null ? `${u.hole} ${u.size}` : u.size, planned: u.planned, floor: u.floor, why: u.why, ...(u.bore !== undefined ? { pin: u.pin!, bore: u.bore } : {}) }
}
