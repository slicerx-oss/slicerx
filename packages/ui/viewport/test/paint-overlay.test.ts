// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The paint overlay is built in one pass into arrays of their final size. It must draw exactly what the earlier build
// drew: the painted leaf pieces in leavesOf order, their state's color, and the face normals computeVertexNormals gives.
import { BufferAttribute, BufferGeometry, Color, Group, Mesh, MeshStandardMaterial, Vector3 } from 'three'
import { describe, expect, it } from 'vitest'
import { decodeTree, encodeTree, forEachPaintedLeaf, forEachPaintedLeafOfText, lazyPaintTexts, leavesOf, paintedLeafCount, paintTextLeafCount, readPaintTexts, trianglePoints, type PaintNode, type Tri } from '../src/paint'
import { Painter } from '../src/painter'
import { CONTROL_PRESETS } from '../src/controls'
import { buildObject, type ObjectEntry } from '../src/model'

// Two triangles, the second tilted, so normals differ.
const positions = new Float32Array([0, 0, 0, 10, 0, 0, 0, 10, 0, 10, 0, 0, 10, 10, 3, 0, 10, 0])
const indices = new Uint32Array([0, 1, 2, 1, 4, 5])
const leaf = (state: number): PaintNode => ({ state })
const trees: PaintNode[] = [
  { splits: 3, special: 0, kids: [leaf(1), leaf(0), { splits: 1, special: 2, kids: [leaf(2), leaf(3)] }, leaf(2)] },
  { splits: 2, special: 1, kids: [leaf(0), leaf(1), leaf(4)] },
]

function entry(): { e: ObjectEntry; mesh: Mesh } {
  const mesh = new Mesh(new BufferGeometry())
  mesh.userData.source = { positions, indices }
  const group = new Group()
  group.add(mesh)
  return { e: { id: 'o', name: 'o', group, parts: [{ mesh } as unknown as ObjectEntry['parts'][number]] }, mesh }
}

/** The overlay as the earlier build made it. */
function reference(colors: readonly string[]): { pos: number[]; col: number[]; nor: Float32Array } {
  const pos: number[] = []
  const col: number[] = []
  trees.forEach((node, t) => {
    for (const l of leavesOf(trianglePoints(positions, indices, t), node)) {
      if (l.state === 0) continue
      const c = new Color(colors[l.state - 1])
      for (const v of l.v) pos.push(...v), col.push(c.r, c.g, c.b)
    }
  })
  const g = new BufferGeometry()
  g.setAttribute('position', new BufferAttribute(new Float32Array(pos), 3))
  g.computeVertexNormals()
  return { pos, col, nor: g.getAttribute('normal').array as Float32Array }
}

describe('paint overlay', () => {
  it('draws the same pieces, colors and normals as before, in arrays of their final size', () => {
    const { e, mesh } = entry()
    const painter = new Painter((id) => (id === 'o' ? e : undefined), new Group(), () => {}, () => {}, () => CONTROL_PRESETS['orcaslicer'].gizmo.paint)
    const colors = ['#ff0000', '#00ff00', '#0000ff', '#ffff00']
    painter.setColors(colors)
    painter.setData('o', 0, 'color', Object.fromEntries(trees.map((n, t) => [t, encodeTree(n)!])))
    painter.sync()
    const overlay = mesh.children[0] as Mesh
    const g = overlay.geometry
    const ref = reference(colors)
    const n = trees.reduce((s, t) => s + paintedLeafCount(t), 0)
    expect(n).toBe(6)
    expect((g.getAttribute('position').array as Float32Array).length).toBe(9 * n)
    expect(Array.from(g.getAttribute('position').array)).toEqual(Array.from(new Float32Array(ref.pos)))
    expect(Array.from(g.getAttribute('color').array)).toEqual(Array.from(new Float32Array(ref.col)))
    const nor = g.getAttribute('normal').array as Float32Array
    expect(nor.length).toBe(ref.nor.length)
    expect(Array.from(nor)).toEqual(Array.from(ref.nor))
  })

  it('draws nothing for a part whose pieces are all unpainted', () => {
    const { e, mesh } = entry()
    const painter = new Painter(() => e, new Group(), () => {}, () => {}, () => CONTROL_PRESETS['orcaslicer'].gizmo.paint)
    painter.setData('o', 0, 'color', { 0: encodeTree({ splits: 1, special: 0, kids: [leaf(0), leaf(0)] })! })
    painter.sync()
    expect(mesh.children).toHaveLength(0)
  })

  it('after an edit the overlay is still what the earlier build drew for the same paint', () => {
    const { e, mesh } = entry()
    const painter = new Painter(() => e, new Group(), () => {}, () => {}, () => CONTROL_PRESETS['orcaslicer'].gizmo.paint)
    const colors = ['#ff0000', '#00ff00', '#0000ff', '#ffff00']
    painter.setColors(colors)
    painter.setData('o', 0, 'color', { 0: encodeTree(trees[0]!)! })
    // A tool's edit turns triangle 1 into a tree; triangle 0 stays as its text.
    painter.applyEdits('o', 0, 'color', [{ triangle: 1, text: encodeTree(trees[1]!) }])
    painter.sync()
    const g = (mesh.children[0] as Mesh).geometry
    const ref = reference(colors)
    expect(Array.from(g.getAttribute('position').array).sort()).toEqual(Array.from(new Float32Array(ref.pos)).sort())
    expect((g.getAttribute('color').array as Float32Array).length).toBe(ref.col.length)
  })
})

/** A random paint tree, some splits deep, with states 0 to 6 (4 and up take the extended code). */
function randomTree(rand: () => number, depth = 0): PaintNode {
  if (depth >= 5 || rand() < 0.45) return { state: Math.floor(rand() * 7) }
  const splits = (1 + Math.floor(rand() * 3)) as 1 | 2 | 3
  return { splits, special: Math.floor(rand() * 3) as 0 | 1 | 2, kids: Array.from({ length: splits + 1 }, () => randomTree(rand, depth + 1)) }
}

describe('paint overlay depth', () => {
  it('stays in front of its own part for every part of an object', () => {
    const parts = Array.from({ length: 6 }, (_, i) => ({ name: `p${i}`, positions, indices, color: '#cccccc' }))
    const obj = buildObject({ id: 'o', name: 'o', parts, transform: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1] }, () => new MeshStandardMaterial({ polygonOffset: true }), new MeshStandardMaterial())
    const painter = new Painter((id) => (id === 'o' ? obj : undefined), new Group(), () => {}, () => {}, () => CONTROL_PRESETS['orcaslicer'].gizmo.paint)
    painter.setColors(['#ff0000'])
    for (let i = 0; i < parts.length; i++) painter.setData('o', i, 'color', { 0: encodeTree({ splits: 1, special: 0, kids: [leaf(1), leaf(1)] })! })
    painter.sync()
    // What three.js sets on a material just before it draws a mesh: a lower value is nearer the camera.
    const drawn = (m: Mesh): { factor: number; units: number } => {
      const mat = m.material as MeshStandardMaterial
      ;(m.onBeforeRender as unknown as (...a: unknown[]) => void)(null, null, null, null, mat)
      return { factor: mat.polygonOffsetFactor, units: mat.polygonOffsetUnits }
    }
    for (let i = 0; i < parts.length; i++) {
      const part = obj.parts[i]!.mesh
      const overlay = part.children.find((c) => c !== obj.parts[i]!.edges) as Mesh
      expect(overlay, `part ${i} has an overlay`).toBeDefined()
      const a = drawn(part), b = drawn(overlay)
      expect(b.units, `part ${i} units`).toBeLessThan(a.units)
      expect(b.factor, `part ${i} factor`).toBeLessThan(a.factor)
    }
  })
})

describe('paint texts read in place', () => {
  let seed = 7
  const rand = () => ((seed = (seed * 1103515245 + 12345) % 2 ** 31) / 2 ** 31)
  const tri: Tri = [[0, 0, 0], [12, 1, 0.5], [3, 9, 2]]

  it('walks the same pieces, corners and states as the decoded tree, for many random texts', () => {
    for (let i = 0; i < 400; i++) {
      const text = encodeTree(randomTree(rand))
      if (!text) continue
      const tree = decodeTree(text)!
      const want: number[] = []
      forEachPaintedLeaf(tri, tree, (v, st) => want.push(...v.flat(), st))
      const got: number[] = []
      const n = forEachPaintedLeafOfText(text, tri.flat(), (cs, at, st) => got.push(...cs.slice(at, at + 9), st))
      expect(got).toEqual(want)
      expect(n).toBe(paintedLeafCount(tree))
      expect(paintTextLeafCount(text)).toBe(paintedLeafCount(tree))
    }
  })

  it('refuses and keeps exactly the texts readPaintTexts does', () => {
    const texts: Record<number, string> = { 0: '', 1: 'G', 2: '  4 ', 3: '0', 4: '1', 5: '0C', 6: 'fz', 7: 'c', 8: '3', 9: encodeTree(trees[0]!)!, 10: '1000', 11: '\t8\n' }
    const lazy = lazyPaintTexts(texts)
    const eager = readPaintTexts(texts)
    expect(lazy.bad).toEqual(eager.bad)
    expect([...lazy.map.texts.keys()].sort()).toEqual([...eager.map.keys()].sort())
  })
})

describe('paint data round trip', () => {
  // Texts as a slicer writes them, one with spaces that a decode and encode would rewrite.
  const original: Record<number, string> = { 0: encodeTree(trees[0]!)!, 1: ' 8C ' }
  const painter = () => {
    const { e } = entry()
    return new Painter(() => e, new Group(), () => {}, () => {}, () => CONTROL_PRESETS['orcaslicer'].gizmo.paint)
  }

  it('an untouched part gives back its texts byte for byte', () => {
    const p = painter()
    p.setData('o', 0, 'color', original)
    p.sync()
    expect(p.getData('o', 0, 'color')).toEqual(original)
  })

  it('a part edited and then undone gives back its original texts', () => {
    const p = painter()
    p.setData('o', 0, 'color', { 0: original[0]! })
    // An edit, then the undo: the app hands the triangle's earlier text back.
    p.applyEdits('o', 0, 'color', [{ triangle: 0, text: encodeTree({ state: 2 }) }])
    expect(p.getData('o', 0, 'color')).toEqual({ 0: '8' })
    p.applyEdits('o', 0, 'color', [{ triangle: 0, text: original[0]! }])
    expect(p.getData('o', 0, 'color')).toEqual({ 0: original[0] })
  })
})

describe('paint slot colors', () => {
  it('redraws for new slot colors only, not for the same colors sent again', () => {
    let redraws = 0
    const painter = new Painter(() => undefined, new Group(), () => void redraws++, () => {}, () => CONTROL_PRESETS['orcaslicer'].gizmo.paint)
    painter.setColors(['#ff0000', '#00ff00'])
    painter.setColors(['#ff0000', '#00ff00'])
    expect(redraws).toBe(1)
    painter.setColors(['#0000ff'])
    expect(redraws).toBe(2)
  })
})

describe('paint on a part scaled along one axis', () => {
  // A 24 mm square, facing up at z = 0 or facing the front at y = 0, on a part four times as tall as its mesh.
  const square = (at: (u: number, v: number) => [number, number, number]) => {
    const P = new Float32Array([...at(-12, -12), ...at(12, -12), ...at(12, 12), ...at(-12, 12)])
    const { e, mesh } = entry()
    mesh.userData.source = { positions: P, indices: new Uint32Array([0, 1, 2, 0, 2, 3]) }
    e.group.scale.set(1, 1, 4)
    e.group.updateMatrixWorld(true)
    return { e, mesh, painter: new Painter(() => e, new Group(), () => {}, () => {}, () => CONTROL_PRESETS['orcaslicer'].gizmo.paint) }
  }
  /** How far the paint reaches from the origin along each axis, on the plate. */
  const reach = (painter: Painter, mesh: Mesh): Vector3 => {
    painter.sync()
    const pos = (mesh.children[0] as Mesh).geometry.getAttribute('position')
    const far = new Vector3()
    for (let i = 0; i < pos.count; i++) {
      const p = mesh.localToWorld(new Vector3().fromBufferAttribute(pos, i))
      far.max(new Vector3(Math.abs(p.x), Math.abs(p.y), Math.abs(p.z)))
    }
    return far
  }

  it.each(['sphere', 'circle'] as const)('the %s brush covers the radius its cursor shows', (shape) => {
    const top = square((u, v) => [u, v, 0])
    top.painter.update({ tool: 'brush', shape, radiusMm: 4 })
    top.painter.apply({ entry: top.e, part: 0, point: new Vector3(), dir: new Vector3(0, 0, -1), face: 0 })
    const a = reach(top.painter, top.mesh)
    expect(Math.abs(a.x - 4)).toBeLessThan(0.5)
    expect(Math.abs(a.y - 4)).toBeLessThan(0.5)
    const front = square((u, v) => [u, 0, v])
    front.painter.update({ tool: 'brush', shape, radiusMm: 4 })
    front.painter.apply({ entry: front.e, part: 0, point: new Vector3(), dir: new Vector3(0, 1, 0), face: 0 })
    const b = reach(front.painter, front.mesh)
    expect(Math.abs(b.x - 4)).toBeLessThan(0.5)
    expect(Math.abs(b.z - 4)).toBeLessThan(0.5)
  })

  it('gap fill measures a patch by its size on the plate', () => {
    // The painted corner of triangle 0 is 72 mm2 on the plate, on the face the scale leaves alone.
    const { e, painter } = square((u, v) => [u, v, 0])
    painter.setData('o', 0, 'color', { 0: encodeTree({ splits: 3, special: 0, kids: [leaf(0), leaf(1), leaf(0), leaf(0)] })! })
    painter.update({ gapAreaMm2: 60 })
    painter.performGapFill(e)
    expect(painter.hasPaint('o', 0, 'color')).toBe(true)
    painter.update({ gapAreaMm2: 80 })
    painter.performGapFill(e)
    expect(painter.hasPaint('o', 0, 'color')).toBe(false)
  })
})
