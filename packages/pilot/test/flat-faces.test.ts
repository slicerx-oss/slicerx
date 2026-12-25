// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Flat faces of a mesh whose flat sides are made of many small triangles, as a hollowed part's are.
import { describe, expect, it } from 'vitest'
import { flatFaces, soupTriangles } from '../skills/geom_common/faces'

/** A box from the origin whose every side is a grid of `n` by `n` squares. */
function gridBox(n: number, size: [number, number, number]): Float32Array {
  const out: number[] = []
  for (let axis = 0; axis < 3; axis++) for (const end of [0, 1]) {
    const [u, v] = end ? [(axis + 1) % 3, (axis + 2) % 3] : [(axis + 2) % 3, (axis + 1) % 3]
    const p = (i: number, j: number) => {
      const c = [0, 0, 0]
      c[axis] = end * size[axis]!
      c[u] = (size[u]! * i) / n
      c[v] = (size[v]! * j) / n
      return c
    }
    for (let i = 0; i < n; i++) for (let j = 0; j < n; j++) out.push(...p(i, j), ...p(i + 1, j), ...p(i + 1, j + 1), ...p(i, j), ...p(i + 1, j + 1), ...p(i, j + 1))
  }
  return new Float32Array(out)
}

describe('flat faces', () => {
  it('are one face per side however many triangles make it, by area, each with its middle', () => {
    const faces = flatFaces(soupTriangles(gridBox(60, [60, 30, 15])))
    expect(faces.map((f) => [f.facing, Math.round(f.areaMm2)])).toEqual([
      ['-z (bottom)', 1800], ['+z (top)', 1800],
      ['-y', 900], ['+y', 900],
      ['-x', 450], ['+x', 450],
    ])
    expect(faces.map((f) => f.center)).toEqual([[30, 15, 0], [30, 15, 15], [30, 0, 7.5], [30, 30, 7.5], [0, 15, 7.5], [60, 15, 7.5]])
  })
})
