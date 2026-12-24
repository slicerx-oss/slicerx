// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Object tools on sx-geom: repair, simplify, hollow, cut, auto orient, subtract a shape, and text.
// Each replaces the selected object in one store update, so undo takes it back in one step.
// Tools that depend on where the object sits (cut height, orientation, a hole from the top) work
// on the object with its transform baked in, then stand the result back on the bed.
import type { MeshHandle, MeshPart } from '@slicerx/contracts'
import { fromGeom, geom, toGeom, type GeomMesh } from '../geom/client'
import { get, markStale, set, toast, type PlateEntry } from '../state/store'
import { commitMade, goneError, placedNow } from '../cad/commit'
import { selectedEntry } from './select'
import { bake } from './mesh-ops'
import { repairHeadline, showRepairReport, sumRepair, type RepairCounts, type RepairEntry } from './repair-report'
import { bounds, compose, dropToBed, identity, multiply, type Box, type Mat4, type Vec3 } from './transform'
import { modelPlace } from './edit'
import { partChoices, sharedSettings, volumesOfPiece } from './carry'

type Loader = { loadParts(name: string, parts: MeshPart[]): Promise<MeshHandle> }

let seq = 0
const newId = () => `obj_${Date.now().toString(36)}g${(++seq).toString(36)}`

function need(): PlateEntry {
  const e = selectedEntry()
  if (!e) throw new Error('Select an object first.')
  return e
}

/** Parts in bed coordinates. */
function worldParts(e: PlateEntry): MeshPart[] {
  return e.parts.map((p) => bake(p, e.transform))
}

/** Parts from bed coordinates back to an object: centered in X and Y, standing on the bed. `into` takes bed coordinates to the object's. */
function standUp(parts: MeshPart[]): { parts: MeshPart[]; transform: Mat4; into: Mat4 } {
  const b = bounds(parts, identity())
  if (!b) return { parts, transform: identity(), into: identity() }
  const c: Vec3 = [(b.min[0] + b.max[0]) / 2, (b.min[1] + b.max[1]) / 2, 0]
  const into = compose({ position: [-c[0], -c[1], 0], rotation: [0, 0, 0], scale: [1, 1, 1] })
  const local = parts.map((p) => bake(p, into))
  const t = compose({ position: c, rotation: [0, 0, 0], scale: [1, 1, 1] })
  return { parts: local, transform: dropToBed(local, t), into }
}

type StepParams = import('@slicerx/cad-history').StepParams

/**
 * Puts new parts on the object in one store update. With `step`, the edit is a step of the object's
 * CAD history (docs/cad-history.md): `start` tools begin one, the others add to one that exists.
 * Paint is per triangle, so a part whose triangles the tool rebuilt (`rebuilt`, part indices; all by default) loses
 * its paint; Undo brings it back with the old mesh. Resolves to true when paint was dropped.
 */
/** `t` moved on the plate as the object went from `from` to `to` in X and Y. */
function movedOver(t: Mat4, from: Mat4, to: Mat4): Mat4 {
  const m = [...t]
  m[12] = (m[12] ?? 0) + (to[12] ?? 0) - (from[12] ?? 0)
  m[13] = (m[13] ?? 0) + (to[13] ?? 0) - (from[13] ?? 0)
  return m
}

async function replace(host: Loader, e: PlateEntry, parts: MeshPart[], transform: Mat4 = e.transform, step?: { params: StepParams; start: boolean }, rebuilt?: readonly number[]): Promise<boolean> {
  const handle = await host.loadParts(e.name, parts)
  let history = e.history
  if (step && (history || step.start)) history = (await import('../cad/history/record')).withStep(e, -1, step.params)
  // Onto the object as it is now. Placement is the job's only when it baked a new one into the mesh.
  const baked = transform !== e.transform
  let dropped = false
  const made = (latest: PlateEntry) => {
    const kept = Object.entries(latest.paint ?? {}).filter(([part]) => (rebuilt ? !rebuilt.includes(Number(part)) : false))
    dropped = kept.length < Object.keys(latest.paint ?? {}).length
    // a placement the job baked was worked out where the object stood when it started: a move made meanwhile (a design
    // host making room) goes onto it, so it stands where that move put it, in step with the landing moves (placedNow)
    const moved = baked ? movedOver(transform, e.transform, latest.transform) : transform
    return { handle, parts, ...(kept.length ? { paint: Object.fromEntries(kept) } : {}), ...(baked ? { transform: moved } : {}), ...(history ? { history: placedNow(history, latest) } : {}) }
  }
  if (!commitMade(e.id, made)) throw goneError(e.id)
  markStale()
  return dropped
}

/** The line a tool's message gets when it cleared paint. */
const paintNote = (dropped: boolean): string => (dropped ? ' Its paint was cleared, since the triangles changed. Undo brings it back.' : '')

const nonEmpty = (m: GeomMesh | undefined): m is GeomMesh => Boolean(m && m.indices.length >= 3)

export async function repairSelected(host: Loader): Promise<string> {
  // The faces this makes get the keys of the history step it records.
  void (await import('../cad/history/record')).reserveStepId()
  const e = need()
  const entries: RepairEntry[] = []
  const parts: MeshPart[] = []
  for (const p of e.parts) {
    const r = await geom().call<{ mesh: GeomMesh; report: RepairCounts }>('repair', { mesh: toGeom(p), options: {} })
    parts.push(fromGeom(r.mesh, p.name, p.slot))
    entries.push({ label: p.name || e.name, report: r.report })
  }
  const dropped = await replace(host, e, parts, e.transform, { params: { op: 'repair' }, start: false })
  const total = sumRepair(entries.map((x) => x.report))
  const msg = repairHeadline(total) + paintNote(dropped)
  const open = (total.holesLeftOpen ?? 0) > 0
  toast(msg, open ? 'warn' : 'ok', { label: 'Details', run: () => showRepairReport({ title: `Repair report for ${e.name}`, entries }) })
  return msg
}

export async function simplifySelected(host: Loader, targetRatio: number): Promise<string> {
  // The faces this makes get the keys of the history step it records.
  void (await import('../cad/history/record')).reserveStepId()
  const e = need()
  let before = 0, after = 0
  const parts: MeshPart[] = []
  for (const p of e.parts) {
    const r = await geom().call<{ mesh: GeomMesh; report: { trianglesBefore: number; trianglesAfter: number } }>('simplify', { mesh: toGeom(p), options: { targetRatio } })
    parts.push(fromGeom(r.mesh, p.name, p.slot))
    before += r.report.trianglesBefore
    after += r.report.trianglesAfter
  }
  const dropped = await replace(host, e, parts, e.transform, { params: { op: 'simplify', targetRatio }, start: false })
  const msg = `Simplified from ${before.toLocaleString('en-US')} to ${after.toLocaleString('en-US')} triangles.${paintNote(dropped)}`
  toast(msg, 'ok')
  return msg
}

export async function hollowSelected(host: Loader, wallMm: number): Promise<string> {
  // The faces this makes get the keys of the history step it records.
  void (await import('../cad/history/record')).reserveStepId()
  const e = need()
  let saved = 0
  const parts: MeshPart[] = []
  for (const p of e.parts) {
    const r = await geom().call<{ mesh: GeomMesh; report: { materialSavedPercent: number } }>('hollow', { mesh: toGeom(p), options: { wallMm } })
    parts.push(fromGeom(r.mesh, p.name, p.slot))
    saved = Math.max(saved, r.report.materialSavedPercent)
  }
  if (!(saved > 0)) throw new Error(`A ${wallMm} mm wall is too thick to hollow this object, so nothing changed. Try a thinner wall.`)
  const dropped = await replace(host, e, parts, e.transform, { params: { op: 'hollow', wallMm }, start: true })
  const msg = `Hollowed with ${wallMm} mm walls, about ${Math.round(saved)} % less material. Add a drain hole for resin.${paintNote(dropped)}`
  toast(msg, 'ok')
  return msg
}

export interface CutSpec {
  axis: 'x' | 'y' | 'z'
  /** Plane position in bed coordinates, mm. */
  atMm: number
  /** Any plane in bed coordinates (the cut tool's gizmo); used instead of `axis` and `atMm` when given. */
  plane?: { point: Vec3; normal: Vec3 }
  keep: 'both' | 'above' | 'below'
  /** Connectors; `positions` (bed coordinates, mm, on the plane) place pins and dowels, otherwise they go in automatically (`count` of them when given). */
  connector?: { kind: 'pin' | 'dowel' | 'dovetail'; diameterMm: number; depthMm: number; toleranceMm: number; count?: number; positions?: Vec3[] }
}

/**
 * Cuts the selected object with a plane. The pieces become objects standing on the bed, side by side, each with the
 * object's settings, its parts' filaments and settings, and the volumes that reach it.
 */
export async function cutSelected(host: Loader, spec: CutSpec): Promise<number> {
  const e = need()
  if (e.history?.exact) {
    if (spec.connector || spec.keep === 'both') throw new Error('This exact cut supports keeping above or below without connectors. The design is unchanged.')
    if (e.parts.length !== 1) throw new Error('Select a single-part exact body to cut. The design is unchanged.')
    const { reserveStepId, withStep } = await import('../cad/history/record')
    const { applyHistory } = await import('../cad/history/ops')
    reserveStepId()
    const normal: Vec3 = spec.axis === 'x' ? [1, 0, 0] : spec.axis === 'y' ? [0, 1, 0] : [0, 0, 1]
    const plane = spec.plane ?? { point: normal.map(v => v * spec.atMm) as Vec3, normal }
    const next = withStep(e, 0, { op: 'plane.cut', plane, keep: spec.keep }, undefined, true)
    await applyHistory(host, e.id, next, next.steps.at(-1)!.id)
    return 1
  }
  const below: MeshPart[] = []
  const above: MeshPart[] = []
  const extras: { part: MeshPart; of: string }[] = []
  for (const p of worldParts(e)) {
    const r = await geom().call<{ below?: GeomMesh; above?: GeomMesh; extras?: GeomMesh[] }>('cut', { mesh: toGeom(p), plane: spec.plane ?? { axis: spec.axis, at: spec.atMm }, options: spec.connector ? { connector: spec.connector } : {} })
    if (nonEmpty(r.below)) below.push(fromGeom(r.below, p.name, p.slot))
    if (nonEmpty(r.above)) above.push(fromGeom(r.above, p.name, p.slot))
    for (const x of r.extras ?? []) if (nonEmpty(x)) extras.push({ part: fromGeom(x, 'Connector', p.slot), of: p.name })
  }
  const pieces: { name: string; parts: MeshPart[]; pinOf?: string }[] = []
  if (spec.keep !== 'above' && below.length) pieces.push({ name: `${e.name} lower`, parts: below })
  if (spec.keep !== 'below' && above.length) pieces.push({ name: `${e.name} upper`, parts: above })
  extras.forEach((x, i) => pieces.push({ name: `${e.name} connector ${i + 1}`, parts: [x.part], pinOf: x.of }))
  // A plane on the object's top or bottom face leaves one side whole and the other empty: keeping either is no cut.
  if (pieces.length === 0 || below.length === 0 || above.length === 0) {
    toast('The plane does not cross the object. Pick a height inside it.', 'warn')
    return 0
  }
  const entries: PlateEntry[] = await Promise.all(
    pieces.map(async (piece) => {
      const up = standUp(piece.parts)
      const handle = await host.loadParts(piece.name, up.parts)
      const kept = piece.pinOf === undefined
        ? { ...partChoices(get().plate, e, piece.parts.map((p) => [p.name, p.name])), ...volumesOfPiece(e, up.parts, multiply(up.into, e.transform)) }
        : partChoices(get().plate, e, [[piece.pinOf, 'Connector']])
      return { id: newId(), name: piece.name, handle, parts: up.parts, colors: [...e.colors], transform: up.transform, ...kept, ...(e.source ? { source: e.source } : {}) }
    }),
  )
  const plate = get().plate
  // the pieces stand side by side, each beside the one before and clear of the other objects, not on top of each other
  const boxOf = (x: PlateEntry) => bounds(x.parts, x.transform)
  const taken = plate.filter((p) => p.id !== e.id).map(boxOf).filter((b): b is Box => b !== null)
  for (let i = 1; i < entries.length; i++) {
    const prev = boxOf(entries[i - 1]!)
    const own = boxOf(entries[i]!)
    if (!prev || !own) continue
    taken.push(prev)
    const size: Vec3 = [own.max[0] - own.min[0], own.max[1] - own.min[1], 0]
    const [x, y] = modelPlace(size, [0, 0, 0], prev, taken)
    const move = compose({ position: [x - (own.min[0] + own.max[0]) / 2, y - (own.min[1] + own.max[1]) / 2, 0], rotation: [0, 0, 0], scale: [1, 1, 1] })
    entries[i] = { ...entries[i]!, transform: multiply(move, entries[i]!.transform) }
  }
  const at = plate.findIndex((p) => p.id === e.id)
  // The pieces sit where the object was when the cut started: an object deleted or moved meanwhile keeps its new state.
  if (at < 0 || plate[at]!.transform !== e.transform) {
    toast(at < 0 ? 'The object was removed before the cut finished, so nothing changed.' : 'The object moved before the cut finished, so nothing changed. Cut it again.', 'warn')
    return 0
  }
  set({ plate: [...plate.slice(0, at), ...entries, ...plate.slice(at + 1)], ...sharedSettings(get(), e, entries.map((x) => x.id)), selection: entries[0]?.id ?? null, selectedIds: entries.map((x) => x.id) })
  markStale()
  return entries.length
}

/** The outline the plane leaves on an object, as closed loops in bed coordinates: the section view of the cut tool. */
export async function sectionLoops(e: PlateEntry, plane: { point: Vec3; normal: Vec3 }, signal?: AbortSignal): Promise<Vec3[][]> {
  type V2 = [number, number]
  const loops: Vec3[][] = []
  for (const p of worldParts(e)) {
    const r = await geom().call<{ frame: { origin: Vec3; u: Vec3; v: Vec3 }; polygons: { outer: V2[]; holes: V2[][] }[] }>('section', { mesh: toGeom(p), plane }, signal)
    const { origin: o, u, v } = r.frame
    const at = ([x, y]: V2): Vec3 => [o[0] + u[0] * x + v[0] * y, o[1] + u[1] * x + v[1] * y, o[2] + u[2] * x + v[2] * y]
    for (const poly of r.polygons) for (const l of [poly.outer, ...poly.holes]) if (l.length > 1) loops.push(l.map(at))
  }
  return loops
}

/** Auto orient: the orientation sx-geom ranks best (least support, most bed contact). */
export async function orientSelected(): Promise<string> {
  const e = need()
  const world = worldParts(e)
  const all: GeomMesh = { positions: [], indices: [] }
  for (const p of world) {
    const off = all.positions.length / 3
    for (const v of p.positions) all.positions.push(v)
    for (const i of p.indices) all.indices.push(i + off)
  }
  const r = await geom().call<{ ranked: { matrix: number[][]; supportVolumeMm3: number; heightMm: number }[] }>('orient.rank', { mesh: all, options: {}, maxCandidates: 12 })
  const best = r.ranked[0]
  if (!best) throw new Error('No orientation found.')
  const m = best.matrix
  const rot = identity()
  for (let row = 0; row < 3; row++) for (let col = 0; col < 3; col++) rot[col * 4 + row] = m[row]?.[col] ?? (row === col ? 1 : 0)
  const b = bounds(e.parts, e.transform)
  const c: Vec3 = b ? [(b.min[0] + b.max[0]) / 2, (b.min[1] + b.max[1]) / 2, (b.min[2] + b.max[2]) / 2] : [0, 0, 0]
  const to = compose({ position: [-c[0], -c[1], -c[2]], rotation: [0, 0, 0], scale: [1, 1, 1] })
  const back = compose({ position: c, rotation: [0, 0, 0], scale: [1, 1, 1] })
  const next = dropToBed(e.parts, multiply(back, multiply(rot, multiply(to, e.transform))))
  set({ plate: get().plate.map((p) => (p.id === e.id ? { ...p, transform: next } : p)) })
  markStale()
  const msg = `Oriented for ${Math.round(best.supportVolumeMm3 / 1000)} cm3 of support, ${best.heightMm.toFixed(1)} mm tall.`
  toast(msg, 'ok')
  return msg
}

export interface HoleSpec {
  shape: 'box' | 'cylinder'
  /** Width or diameter, mm. */
  sizeMm: number
  depthMm: number
  /** Offset of the hole from the top center of the object, mm, in X and Y. */
  offset: [number, number]
}

/** The largest shape the engine cuts, mm. */
const HOLE_MAX_MM = 10_000

/** What is wrong with a subtract's sizes, in a sentence, or null when they can run. */
export function holeProblem(spec: Pick<HoleSpec, 'shape' | 'sizeMm' | 'depthMm'>): string | null {
  const size = spec.shape === 'cylinder' ? 'diameter' : 'width'
  if (!Number.isFinite(spec.sizeMm)) return `Type a number for the ${size}.`
  if (!Number.isFinite(spec.depthMm)) return 'Type a number for the depth.'
  if (spec.sizeMm <= 0) return `The ${size} must be more than 0 mm.`
  if (spec.sizeMm > HOLE_MAX_MM) return `The ${size} is too large. The most is ${HOLE_MAX_MM} mm.`
  if (spec.depthMm <= 0) return 'The depth must be more than 0 mm, or nothing is cut.'
  if (spec.depthMm > HOLE_MAX_MM) return `The depth is too large. The most is ${HOLE_MAX_MM} mm.`
  return null
}

/** Boolean subtract: cuts a box or cylinder into the selected object from the top. */
export async function subtractFromSelected(host: Loader, spec: HoleSpec): Promise<string> {
  const e = need()
  // Sizes the engine would refuse, or a depth that cuts nothing, stop here with nothing recorded.
  const problem = holeProblem(spec)
  if (problem) throw new Error(problem)
  // The faces this makes get the keys of the history step it records.
  void (await import('../cad/history/record')).reserveStepId()
  const world = worldParts(e)
  const b = bounds(world, identity())
  if (!b) throw new Error('The object has no geometry.')
  const cx = (b.min[0] + b.max[0]) / 2 + spec.offset[0]
  const cy = (b.min[1] + b.max[1]) / 2 + spec.offset[1]
  const top = b.max[2] + 0.5
  const h = spec.depthMm + 0.5
  const solid: import('@slicerx/cad-history').SolidSpec =
    spec.shape === 'cylinder'
      ? { type: 'cylinder', origin: [cx, cy, top - h], axis: [0, 0, 1], diameterMm: spec.sizeMm, heightMm: h }
      : { type: 'box', min: [cx - spec.sizeMm / 2, cy - spec.sizeMm / 2, top - h], max: [cx + spec.sizeMm / 2, cy + spec.sizeMm / 2, top] }
  let removed = 0
  // The engine cuts each part in bed coordinates and answers in the object's own frame, so the history's other steps
  // keep their place (only the drop to the bed moves it). The faces come with the answer, found before its corners
  // were rounded, so the hole and thread tools find a hole this made.
  const local: MeshPart[] = []
  for (const p of e.parts) {
    const r = await geom().call<{ mesh: GeomMesh; removedVolumeMm3: number }>('subtract', { mesh: { mesh: toGeom(p), transform: e.transform }, solids: [solid] })
    local.push(fromGeom(r.mesh, p.name, p.slot))
    removed += r.removedVolumeMm3
  }
  if (removed <= 0) {
    toast('The shape does not reach the object. Move it or make it deeper.', 'warn')
    return 'Nothing removed.'
  }
  const label = spec.shape === 'cylinder' ? `Hole ${spec.sizeMm} mm` : `Box cut ${spec.depthMm} mm`
  const dropped = await replace(host, e, local, dropToBed(local, e.transform), { params: { op: 'subtract', solids: [solid], label }, start: true })
  const msg = `Removed ${(removed / 1000).toFixed(2)} cm3.${paintNote(dropped)}`
  toast(msg, 'ok')
  return msg
}

export interface TextSpec {
  text: string
  sizeMm: number
  depthMm: number
  mode: 'emboss' | 'deboss'
}

/** Raises or sinks text on the object's top surface, centered, reading from the front. */
export async function textOnSelected(host: Loader, spec: TextSpec): Promise<string> {
  const e = need()
  const world = worldParts(e)
  // The part that reaches highest carries the text.
  let best = 0
  let bestTop = -Infinity
  world.forEach((p, i) => {
    const b = bounds([p], identity())
    if (b && b.max[2] > bestTop) {
      bestTop = b.max[2]
      best = i
    }
  })
  const target = world[best]
  const b = target ? bounds([target], identity()) : null
  if (!target || !b) throw new Error('The object has no geometry.')
  const point: Vec3 = [(b.min[0] + b.max[0]) / 2, (b.min[1] + b.max[1]) / 2, b.max[2]]
  const r = await geom().call<{ mesh: GeomMesh }>('emboss', { mesh: toGeom(target), spec: { text: spec.text, point, normal: [0, 0, 1], up: [0, 1, 0], sizeMm: spec.sizeMm, depthMm: spec.depthMm, mode: spec.mode } })
  const parts = world.map((p, i) => (i === best ? fromGeom(r.mesh, p.name, p.slot) : p))
  const up = standUp(parts)
  // Only the part that carries the text gets new triangles; the others keep theirs, and their paint.
  const dropped = await replace(host, e, up.parts, up.transform, undefined, [best])
  const msg = `${spec.mode === 'emboss' ? 'Raised' : 'Sank'} "${spec.text}" ${spec.depthMm} mm on the top.${paintNote(dropped)}`
  toast(msg, 'ok')
  return msg
}
