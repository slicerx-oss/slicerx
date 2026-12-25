// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// An STL's corners joined into points: the same points and triangles as looking each corner up by its text gives.
import { describe, expect, it } from 'vitest'
import { stlMesh } from '../src/design'
import { readStlPositions, writeBinaryStl } from '../src/mesh'

/** Corners looked up by their numbers written out. */
function byText(buf: Buffer): { positions: number[]; indices: number[] } {
  const pos = readStlPositions(buf)
  const at = new Map<string, number>()
  const positions: number[] = []
  const indices: number[] = []
  for (let i = 0; i + 2 < pos.length; i += 3) {
    const k = `${pos[i]},${pos[i + 1]},${pos[i + 2]}`
    let v = at.get(k)
    if (v === undefined) {
      at.set(k, (v = positions.length / 3))
      positions.push(pos[i]!, pos[i + 1]!, pos[i + 2]!)
    }
    indices.push(v)
  }
  return { positions, indices }
}

function same(buf: Buffer): number {
  const now = stlMesh(buf, 'part')
  const want = byText(buf)
  expect(now.indices).toEqual(want.indices)
  expect(now.positions).toHaveLength(want.positions.length)
  // Object.is, so minus 0 and NaN count
  expect(Array.from(now.positions).findIndex((v, i) => !Object.is(v, want.positions[i]))).toBe(-1)
  return now.positions.length / 3
}

/** A ball of `n` by `2n` patches, corners computed twice where patches meet, as an exporter writes them. */
function ball(n: number): Float32Array {
  const out: number[] = []
  const at = (i: number, j: number) => [20 * Math.sin((Math.PI * i) / n) * Math.cos((Math.PI * j) / n), 20 * Math.sin((Math.PI * i) / n) * Math.sin((Math.PI * j) / n), 20 * Math.cos((Math.PI * i) / n)]
  for (let i = 0; i < n; i++) for (let j = 0; j < 2 * n; j++) out.push(...at(i, j), ...at(i + 1, j), ...at(i + 1, j + 1), ...at(i, j), ...at(i + 1, j + 1), ...at(i, j + 1))
  return new Float32Array(out)
}

describe('an STL as an indexed mesh', () => {
  it('joins the corners of a round part', () => {
    const points = same(writeBinaryStl(ball(90)))
    expect(points).toBeGreaterThan(10_000)
    expect(points).toBeLessThan(20_000)
  })

  it('joins none where every corner is its own', () => {
    let s = 3
    const soup = new Float32Array(9 * 4000).map(() => (s = (s * 48271) % 2147483647) / 1e6)
    expect(same(writeBinaryStl(soup))).toBe(12_000)
  })

  it('takes 0 and minus 0 as one place, and NaN and infinity as they come', () => {
    const v = [0, -0, NaN, Infinity, -Infinity, 1, -1, 1e-40, 3e38]
    const corners: number[] = []
    for (const x of v) for (const y of v) for (const z of v) corners.push(x, y, z)
    corners.push(...corners.slice().reverse())
    const buf = writeBinaryStl(new Float32Array(corners))
    // a NaN of another bit pattern
    for (let t = 0; t < 40; t++) if (Number.isNaN(buf.readFloatLE(84 + t * 50 + 12))) buf.writeUInt32LE(0xffc12345, 84 + t * 50 + 12)
    same(buf)
  })

  it('reads a text STL, and refuses one with no triangles', () => {
    const text = `solid part\n${[[0, 0, 0], [10, 0, 0], [0, 10, 0], [0, 10, 0], [10, 0, 0], [10, 10, '-0']].map((p, i) => `${i % 3 ? '' : 'facet normal 0 0 1\nouter loop\n'}vertex ${p.join(' ')}\n${i % 3 === 2 ? 'endloop\nendfacet\n' : ''}`).join('')}endsolid part\n`
    expect(same(Buffer.from(text))).toBe(4)
    expect(() => stlMesh(writeBinaryStl(new Float32Array(0)), 'Lid')).toThrow('Lid: the model has no triangles')
  })
})
