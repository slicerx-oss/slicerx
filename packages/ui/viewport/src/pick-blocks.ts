// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Picking on big meshes: a ray tests the boxes of runs of triangles first, then only the triangles of the boxes it
// meets. The hits are three.js's own, in its order.
import { Box3, Matrix4, Mesh, Ray, Vector3, type BufferGeometry, type Intersection, type Raycaster } from 'three'

/** Triangles per box: neighbors in the file are mostly neighbors on the model. */
const BLOCK = 256
/** Below this three.js tests every triangle fast enough. */
const MIN_TRIANGLES = 20_000

/** Per geometry: min x, y, z and max x, y, z of each block. A part's geometry never changes in place, it is replaced. */
const kept = new WeakMap<BufferGeometry, Float32Array>()

function blockBoxes(g: BufferGeometry): Float32Array {
  let boxes = kept.get(g)
  if (boxes) return boxes
  const index = g.index!.array
  const p = g.getAttribute('position').array
  const n = Math.ceil(index.length / 3 / BLOCK)
  boxes = new Float32Array(n * 6)
  for (let b = 0; b < n; b++) {
    let x0 = Infinity, y0 = Infinity, z0 = Infinity, x1 = -Infinity, y1 = -Infinity, z1 = -Infinity
    const end = Math.min(index.length, (b + 1) * BLOCK * 3)
    for (let i = b * BLOCK * 3; i < end; i++) {
      const v = index[i]! * 3
      const x = p[v]!, y = p[v + 1]!, z = p[v + 2]!
      if (x < x0) x0 = x
      if (x > x1) x1 = x
      if (y < y0) y0 = y
      if (y > y1) y1 = y
      if (z < z0) z0 = z
      if (z > z1) z1 = z
    }
    boxes.set([x0, y0, z0, x1, y1, z1], b * 6)
  }
  kept.set(g, boxes)
  return boxes
}

const ray = new Ray()
const inverse = new Matrix4()
const box = new Box3()
const size = new Vector3()

/** Mesh.raycast with the same hits: by blocks for a big mesh with an index, one material and no draw range of its own. */
export function blockRaycast(this: Mesh, raycaster: Raycaster, intersects: Intersection[]): void {
  const g = this.geometry
  const { start, count } = g.drawRange
  if (!g.index || g.index.count < MIN_TRIANGLES * 3 || start > 0 || count < g.index.count || Array.isArray(this.material)) return Mesh.prototype.raycast.call(this, raycaster, intersects)
  const boxes = blockBoxes(g)
  if (g.boundingBox === null) g.computeBoundingBox()
  // room for rounding in the local ray, and for a flat block
  const pad = g.boundingBox!.getSize(size).length() * 1e-4
  ray.copy(raycaster.ray).applyMatrix4(inverse.copy(this.matrixWorld).invert())
  try {
    // blocks next to each other go to three.js as one range
    let from = -1
    for (let b = 0; b * 6 <= boxes.length; b++) {
      const k = b * 6
      box.min.set(boxes[k]! - pad, boxes[k + 1]! - pad, boxes[k + 2]! - pad)
      box.max.set(boxes[k + 3]! + pad, boxes[k + 4]! + pad, boxes[k + 5]! + pad)
      const met = k < boxes.length && ray.intersectsBox(box)
      if (met && from < 0) from = b
      if (met || from < 0) continue
      g.setDrawRange(from * BLOCK * 3, (b - from) * BLOCK * 3)
      Mesh.prototype.raycast.call(this, raycaster, intersects)
      from = -1
    }
  } finally {
    g.setDrawRange(start, count)
  }
}
