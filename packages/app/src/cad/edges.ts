// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// What the fillet and chamfer tool does to the plate, with no React: picked edges as a set, the
// step's params, and the op landing in one store update as a step of the object's history.
import type { MeshHandle, MeshPart } from '@slicerx/contracts'
import type { Vec3 } from '../geom/cad'
import { fromGeom, toGeom } from '../geom/client'
import { get, markStale } from '../state/store'
import { commitMade, goneError, placedNow } from './commit'
import { edgeOp, type EdgePick, type EdgeRef } from './edge-api'
import type { StepParams } from '@slicerx/cad-history'
import { reserveStepId, withStep } from './history/record'
import { applyHistory } from './history/ops'

type Loader = { loadParts(name: string, parts: MeshPart[]): Promise<MeshHandle> }

export type Kind = 'fillet' | 'chamfer'

const sub = (a: Vec3, b: Vec3): Vec3 => [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
const dot = (a: Vec3, b: Vec3) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2]

/** The circle of a round edge: its center, its plane's normal, the radius and the direction to its corner. */
function circleOf(e: Pick<EdgeRef, 'a' | 'face' | 'center'>): { c: Vec3; n: Vec3; r: number; u: Vec3 } | null {
  if (!e.center) return null
  const c = e.center
  const nl = Math.hypot(e.face[0], e.face[1], e.face[2]) || 1
  const n: Vec3 = [e.face[0] / nl, e.face[1] / nl, e.face[2] / nl]
  const d = sub(e.a, c)
  const h = dot(d, n)
  const rv: Vec3 = [d[0] - n[0] * h, d[1] - n[1] * h, d[2] - n[2] * h]
  const r = Math.hypot(rv[0], rv[1], rv[2])
  return r > 0 ? { c, n, r, u: [rv[0] / r, rv[1] / r, rv[2] / r] } : null
}

/** An edge as line segments to draw: a straight edge is one, a round edge its circle in 64. */
export function edgeLines(e: Pick<EdgeRef, 'a' | 'b' | 'face' | 'center'>): { from: Vec3; to: Vec3 }[] {
  const k = circleOf(e)
  if (!k) return [{ from: e.a, to: e.b }]
  const v: Vec3 = [k.n[1] * k.u[2] - k.n[2] * k.u[1], k.n[2] * k.u[0] - k.n[0] * k.u[2], k.n[0] * k.u[1] - k.n[1] * k.u[0]]
  const at = (i: number): Vec3 => {
    if (i % 64 === 0) return e.a
    const t = (2 * Math.PI * i) / 64
    const [cs, sn] = [Math.cos(t) * k.r, Math.sin(t) * k.r]
    return [k.c[0] + k.u[0] * cs + v[0] * sn, k.c[1] + k.u[1] * cs + v[1] * sn, k.c[2] + k.u[2] * cs + v[2] * sn]
  }
  return Array.from({ length: 64 }, (_, i) => ({ from: at(i), to: at(i + 1) }))
}

/** A bending edge's points (EdgePick.path) as line segments to draw. */
export function pathLines(path: readonly Vec3[]): { from: Vec3; to: Vec3 }[] {
  return path.slice(1).map((to, i) => ({ from: path[i]!, to }))
}

/** How far a point is from an edge, in mm: from the segment, or from the circle of a round edge. */
export function edgeDistance(p: Vec3, e: Pick<EdgeRef, 'a' | 'b'> & Partial<Pick<EdgeRef, 'face' | 'center'>>): number {
  const k = e.face && e.center ? circleOf({ a: e.a, face: e.face, center: e.center }) : null
  if (k) {
    const d = sub(p, k.c)
    const h = dot(d, k.n)
    const radial = Math.hypot(d[0] - k.n[0] * h, d[1] - k.n[1] * h, d[2] - k.n[2] * h)
    return Math.hypot(radial - k.r, h)
  }
  const ab = sub(e.b, e.a)
  const l2 = dot(ab, ab)
  const t = l2 > 0 ? Math.min(1, Math.max(0, dot(sub(p, e.a), ab) / l2)) : 0
  const q: Vec3 = [e.a[0] + ab[0] * t, e.a[1] + ab[1] * t, e.a[2] + ab[2] * t]
  return Math.hypot(p[0] - q[0], p[1] - q[1], p[2] - q[2])
}

/** The same edge, either way round, within 0.001 mm. */
export function sameEdge(x: Pick<EdgeRef, 'a' | 'b'>, y: Pick<EdgeRef, 'a' | 'b'>): boolean {
  const near = (p: Vec3, q: Vec3) => Math.hypot(p[0] - q[0], p[1] - q[1], p[2] - q[2]) < 1e-3
  return (near(x.a, y.a) && near(x.b, y.b)) || (near(x.a, y.b) && near(x.b, y.a))
}

/** Picks with one more edge (Shift adds, a plain click replaces); a picked edge clicked again with Shift comes off. */
export function addEdge(edges: readonly EdgeRef[], e: EdgeRef, shift: boolean): EdgeRef[] {
  if (!shift) return [e]
  return edges.some((x) => sameEdge(x, e)) ? edges.filter((x) => !sameEdge(x, e)) : [...edges, e]
}

/** The largest round and bevel a picked edge was offered with: its own when it was picked alone, the loop's when it came
 * with Whole loop, since the ops hold the edges of a loop to what they take together. */
export interface EdgeFit {
  edge: EdgeRef
  radiusMm: number
  distanceMm: number
}

/** The fits of the edges a pick added: the picked edge alone, or every supported edge of its loop at the loop's limit. */
export function fitsOf(p: EdgePick, whole: boolean): EdgeFit[] {
  // a bending edge has no size known before the exact solid tries it
  if (p.edge.curved) return []
  if (!whole) return [{ edge: p.edge, radiusMm: p.maxRadiusMm, distanceMm: Math.min(...p.maxDistanceMm) }]
  const distanceMm = Math.min(...p.loopMaxDistanceMm)
  return p.loop.filter((l) => l.supported).map((l) => ({ edge: l.edge, radiusMm: p.loopMaxRadiusMm, distanceMm }))
}

/** Fits with newer ones in front of older ones for the same edge. */
export function withFits(fits: readonly EdgeFit[], more: readonly EdgeFit[]): EdgeFit[] {
  return [...fits.filter((f) => !more.some((m) => sameEdge(m.edge, f.edge))), ...more]
}

/** The most a kind takes on every edge of the set, or null when no picked edge has a fit (the tool opened on a step). */
export function setLimit(kind: Kind, edges: readonly EdgeRef[], fits: readonly EdgeFit[]): number | null {
  const held = edges.map((e) => fits.find((f) => sameEdge(f.edge, e))).filter((f): f is EdgeFit => !!f)
  if (!held.length) return null
  return Math.min(...held.map((f) => (kind === 'fillet' ? f.radiusMm : f.distanceMm)))
}

/** The engine's edge op name and size fields for a kind and typed sizes. */
export function edgeParams(kind: Kind, edges: EdgeRef[], size: number, size2: number | null): StepParams {
  return kind === 'fillet' ? { op: 'edge.fillet', edges, radiusMm: size } : { op: 'edge.chamfer', edges, distanceMm: size, ...(size2 !== null ? { distance2Mm: size2 } : {}) }
}

/** Runs the op on the part and lands it in one store update, recorded as a history step. One sentence on what happened. */
export async function applyEdges(host: Loader, objectId: string, partIndex: number, params: StepParams): Promise<{ message: string; warn: boolean }> {
  if (params.op !== 'edge.fillet' && params.op !== 'edge.chamfer') throw new Error('Not an edge step.')
  const e = get().plate.find((p) => p.id === objectId)
  const part = e?.parts[partIndex]
  if (!e || !part) throw goneError(objectId)
  const profile = params.op === 'edge.fillet' ? { kind: 'fillet' as const, radiusMm: params.radiusMm } : { kind: 'chamfer' as const, distanceMm: params.distanceMm, ...(params.distance2Mm !== undefined ? { distance2Mm: params.distance2Mm } : {}) }
  reserveStepId()
  const n = params.edges.length
  const said = `${params.op === 'edge.fillet' ? 'Rounded' : 'Beveled'} ${n} ${n === 1 ? 'edge' : 'edges'} of ${e.name}.`
  // an exact part takes the step through its history, so the kernel rounds it
  if (e.history?.exact) {
    const next = withStep(e, partIndex, params, undefined, true)
    await applyHistory(host, e.id, next, next.steps.at(-1)!.id)
    return { message: said, warn: false }
  }
  const r = await edgeOp({ mesh: { mesh: toGeom(part), transform: e.transform }, edges: params.edges, profile })
  const parts = e.parts.map((p, i) => (i === partIndex ? fromGeom(r.mesh, p.name, p.slot) : p))
  const handle = await host.loadParts(e.name, parts)
  const history = withStep(e, partIndex, params)
  if (!commitMade(e.id, (latest) => ({ handle, parts, history: placedNow(history, latest) }))) throw goneError(e.id)
  markStale()
  return { message: said, warn: !r.watertight }
}
