// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// One paint stroke over two objects: each object's marks are reported when it ends, with what the button or the erase
// key said at its start.
import { BufferGeometry, Group, Mesh, Vector3 } from 'three'
import { describe, expect, it } from 'vitest'
import { decodeTree, encodeTree, leavesOf, type Tri } from '../src/paint'
import { Painter, type PaintHit } from '../src/painter'
import { CONTROL_PRESETS } from '../src/controls'
import type { ObjectEntry } from '../src/model'
import type { PaintStroke } from '../src/types'

const tri: Tri = [[0, 0, 0], [10, 0, 0], [0, 10, 0]]

function entry(id: string): ObjectEntry {
  const mesh = new Mesh(new BufferGeometry())
  mesh.userData.source = { positions: new Float32Array(tri.flat()), indices: new Uint32Array([0, 1, 2]) }
  const group = new Group()
  group.add(mesh)
  return { id, name: id, group, parts: [{ mesh } as unknown as ObjectEntry['parts'][number]] }
}

function setup() {
  const a = entry('a')
  const b = entry('b')
  const strokes: PaintStroke[] = []
  const painter = new Painter((id) => (id === 'a' ? a : id === 'b' ? b : undefined), new Group(), () => {}, (s) => strokes.push(s), () => CONTROL_PRESETS['orcaslicer'].gizmo.paint)
  painter.update({ layer: 'support', state: 1 })
  return { a, b, painter, strokes }
}
const hit = (e: ObjectEntry, x = 2, y = 2): PaintHit => ({ entry: e, part: 0, point: new Vector3(x, y, 0), dir: new Vector3(0, 0, -1), face: 0 })
/** The states in a painted triangle's text, lowest first. */
const states = (text: string | null) => [...new Set(leavesOf(tri, decodeTree(text!)!).map((l) => l.state))].sort()

describe('a stroke that crosses from one object to another', () => {
  it('reports the marks of both, in the state its button gave', () => {
    const { a, b, painter, strokes } = setup()
    // the right button: a blocker, while the panel says enforcer
    painter.begin(a, 0, { state: 2, button: 'right' })
    painter.apply(hit(a))
    painter.apply(hit(b))
    painter.apply(hit(a, 5, 2))
    painter.end()
    expect(strokes.map((s) => s.objectId)).toEqual(['a', 'b'])
    for (const s of strokes) {
      expect(s.edits.map((e) => [e.triangle, e.before, states(e.after)])).toEqual([[0, null, [0, 2]]])
      // what is reported is all that is drawn
      expect(painter.getData(s.objectId, 0, 'support')).toEqual({ 0: s.edits[0]!.after })
    }
  })

  it('goes on erasing on the second object', () => {
    const { a, b, painter, strokes } = setup()
    const full = encodeTree({ state: 1 })!
    for (const id of ['a', 'b']) painter.setData(id, 0, 'support', { 0: full })
    painter.begin(a, 0, { erase: true })
    painter.apply(hit(a))
    painter.apply(hit(b))
    painter.end()
    expect(strokes.map((s) => [s.objectId, s.edits[0]!.before, states(s.edits[0]!.after)])).toEqual([['a', full, [0, 1]], ['b', full, [0, 1]]])
  })
})
