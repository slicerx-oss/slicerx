// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A step that raises a body (a level or story added on top) under other parts that stood on it leaves them sunk inside
// it: the uprights of a model sank into the levels a follow-up stacked under them. The step's answer names each such part,
// how deep it now sits, and the step that made it, so the model lifts it there (design.edit_step move) and its copies
// follow.
import { bakeMesh, type Design, type HistoryMesh } from '@slicerx/cad-history'
import { makers } from './part-form'

type Box = { lo: [number, number, number]; hi: [number, number, number] }

/** Each part's box on the plate, at the design's transform. */
export const partBoxes = (d: Design): Box[] => boxesOf(platedParts(d))

/** The box of each mesh. */
function boxesOf(meshes: readonly HistoryMesh[]): Box[] {
  return meshes.map((m) => {
    const lo: [number, number, number] = [Infinity, Infinity, Infinity]
    const hi: [number, number, number] = [-Infinity, -Infinity, -Infinity]
    for (let i = 0; i + 2 < m.positions.length; i += 3)
      for (let a = 0; a < 3; a++) {
        const v = m.positions[i + a]!
        if (v < lo[a]!) lo[a] = v
        if (v > hi[a]!) hi[a] = v
      }
    return { lo, hi }
  })
}

const r1 = (n: number): number => Math.round(n * 10) / 10

/** The step that made part `k`, followed through the history as replay numbers the parts (part-form.ts makers), as its number from 1, or 0 when none is found. */
export function maker(d: Design, k: number): number {
  const m = makers(d)[k]
  return m ? d.history.steps.indexOf(m) + 1 : 0
}

/** A part a step left sunk inside the body it stood on: its index, how deep, and the step that made it (from 0, or -1). */
export interface Sunk {
  part: number
  depthMm: number
  step: number
}

type Face = { z: number; up: boolean }
/** The faces of a mesh straight over and under (x, y), low to high: how high each is, and whether it looks up. */
type FacesAt = (x: number, y: number) => Face[]

/** FacesAt for a mesh, read within the footprint of box `b`: the triangles are sorted into its grid once, so a large mesh is not walked again for every point. */
function facesOver(m: Pick<HistoryMesh, 'positions' | 'indices'>, b: Box): FacesAt {
  const p = m.positions
  const ix = m.indices
  const cell = (a: 0 | 1, v: number): number => Math.max(0, Math.min(GRID - 1, Math.floor(((v - b.lo[a]) * GRID) / (b.hi[a] - b.lo[a] || 1))))
  const cells: number[][] = Array.from({ length: GRID * GRID }, () => [])
  for (let t = 0; t + 2 < ix.length; t += 3) {
    const i = ix[t]! * 3
    const j = ix[t + 1]! * 3
    const k = ix[t + 2]! * 3
    const x0 = Math.min(p[i]!, p[j]!, p[k]!)
    const x1 = Math.max(p[i]!, p[j]!, p[k]!)
    const y0 = Math.min(p[i + 1]!, p[j + 1]!, p[k + 1]!)
    const y1 = Math.max(p[i + 1]!, p[j + 1]!, p[k + 1]!)
    if (x1 < b.lo[0] || x0 > b.hi[0] || y1 < b.lo[1] || y0 > b.hi[1]) continue
    for (let c = cell(0, x0); c <= cell(0, x1); c++) for (let r = cell(1, y0); r <= cell(1, y1); r++) cells[c * GRID + r]!.push(t)
  }
  return (x, y) => {
    const out: Face[] = []
    for (const t of cells[cell(0, x) * GRID + cell(1, y)]!) {
      const [a, b, c] = [ix[t]! * 3, ix[t + 1]! * 3, ix[t + 2]! * 3]
      const [ax, ay, bx, by, cx, cy] = [p[a]!, p[a + 1]!, p[b]!, p[b + 1]!, p[c]!, p[c + 1]!]
      const area = (bx - ax) * (cy - ay) - (by - ay) * (cx - ax)
      if (Math.abs(area) < 1e-12) continue
      const u = ((by - cy) * (x - cx) + (cx - bx) * (y - cy)) / area
      const v = ((cy - ay) * (x - cx) + (ax - cx) * (y - cy)) / area
      if (u < -1e-9 || v < -1e-9 || u + v > 1 + 1e-9) continue
      const cz = p[c + 2]!
      // from one corner on, so a level face reads its exact height and a lift onto it is exact
      out.push({ z: cz + u * (p[a + 2]! - cz) + v * (p[b + 2]! - cz), up: area > 0 })
    }
    return out.sort((q, r) => q.z - r.z)
  }
}

/** The top of what the mesh is solid with at height `z` over (x, y), or null where it is open there. */
function topFrom(at: FacesAt, x: number, y: number, z: number): number | null {
  const next = at(x, y).find((f) => f.z > z)
  return next?.up ? next.z : null
}

/** Points across a part's footprint: a grid over its box, its middle, and the faces it stands on (thin legs miss the grid). */
function footprint(m: Pick<HistoryMesh, 'positions' | 'indices'>, b: Box): [number, number][] {
  const out: [number, number][] = [[(b.lo[0] + b.hi[0]) / 2, (b.lo[1] + b.hi[1]) / 2]]
  for (let i = 0; i < GRID; i++) for (let j = 0; j < GRID; j++) out.push([b.lo[0] + ((i + 0.5) * (b.hi[0] - b.lo[0])) / GRID, b.lo[1] + ((j + 0.5) * (b.hi[1] - b.lo[1])) / GRID])
  const feet: [number, number][] = []
  for (let t = 0; t + 2 < m.indices.length; t += 3) {
    const c = [0, 1, 2].map((k) => m.indices[t + k]! * 3)
    if (c.every((k) => m.positions[k + 2]! < b.lo[2] + CLEAR_MM)) feet.push([0, 1].map((a) => c.reduce((s, k) => s + m.positions[k + a]!, 0) / 3) as [number, number])
  }
  const every = Math.ceil(feet.length / (GRID * GRID))
  return [...out, ...feet.filter((_, k) => k % every === 0)]
}

/** Samples a side of a part's footprint is read at. */
const GRID = 12
/** A height this close to a face is on it, mm. */
const CLEAR_MM = 0.05
/** How far a part may be sunk into the top it stands on and still stand on it, mm. */
const SEATED_MM = 0.3

/** The parts on the plate, at the design's transform, for sunkParts to read after a step. */
export const platedParts = (d: Design): HistoryMesh[] => d.parts.map((p) => bakeMesh(p, d.transform))

/**
 * Parts that stood over a top of part `on` before a step and now sit inside it. `before` is platedParts from before the
 * step. A part counts when, somewhere across its foot, the body's top was at or below the foot and the body is now
 * solid there: material added beside the part, or over it with room between, leaves it standing.
 */
export function sunkParts(d: Design, on: number, before: readonly HistoryMesh[]): Sunk[] {
  const was = before[on]
  const body = d.parts[on] && bakeMesh(d.parts[on], d.transform)
  if (!was || !body) return []
  const old = boxesOf(before)
  const top = boxesOf([body])[0]!.hi[2]
  const out: Sunk[] = []
  for (const [k, b] of partBoxes(d).entries()) {
    if (k === on) continue
    if (!old[k] || Math.abs(old[k].lo[2] - b.lo[2]) > 1e-3) continue
    const foot = b.lo[2]
    if (top <= foot + CLEAR_MM || b.lo[0] >= old[on]!.hi[0] || b.hi[0] <= old[on]!.lo[0] || b.lo[1] >= old[on]!.hi[1] || b.hi[1] <= old[on]!.lo[1]) continue
    const part = before[k]!
    const [ofPart, ofOld, ofBody] = [facesOver(part, b), facesOver(was, b), facesOver(body, b)]
    let depth = 0
    for (const [x, y] of footprint(part, b)) {
      if (topFrom(ofPart, x, y, foot + CLEAR_MM) === null) continue
      const under = ofOld(x, y).findLast((f) => f.z <= foot + SEATED_MM)
      if (!under?.up) continue
      depth = Math.max(depth, (topFrom(ofBody, x, y, Math.max(foot, under.z) + CLEAR_MM) ?? foot) - foot)
    }
    if (depth > CLEAR_MM) out.push({ part: k, depthMm: depth, step: maker(d, k) - 1 })
  }
  return out
}

/** The parts left sunk that no step can lift (no step made them), in words for the model, or ''. */
export function sunkNote(d: Design, on: number, sunk: readonly Sunk[]): string {
  return sunk
    .filter((s) => s.step < 0)
    .map((s) => `${d.parts[s.part]!.name} stood on ${d.parts[on]!.name} and is now ${r1(s.depthMm)} mm inside it; no step made it, so move it up ${r1(s.depthMm)} mm another way`)
    .join('. ')
}

export { r1 as roundTenth }
