// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The kept warnings of the plate: the same as warnings worked out afresh after every kind of change, and no mesh is
// read again while nothing they come from changed.
import type { MeshHandle } from '@slicerx/contracts'
import { act, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { setProfileLayer } from '../src/adapters/config'
import { attentionKey, useRightAttention } from '../src/lib/right-attention'
import { setAvoidAreas } from '../src/plate/arrange'
import { commitTransforms } from '../src/plate/edit'
import { installPrintMargins } from '../src/plate/footprint'
import { history } from '../src/plate/history'
import { boxMesh } from '../src/plate/mesh-ops'
import { objectWarnings, plateWarnings } from '../src/plate/object-list'
import { switchPlate } from '../src/plate/plates'
import { compose } from '../src/plate/transform'
import { get, set, type AppState, type PlateEntry } from '../src/state/store'

const at = (x: number, y: number, turn = 0, scale = 1) => compose({ position: [x, y, 0], rotation: [0, 0, turn], scale: [scale, scale, scale] })
function entry(id: string, x: number, y: number, slot = 1): PlateEntry {
  const handle = { id, hash: id, name: id, triangles: 12, bboxMm: [20, 20, 20], openEdges: 0, parts: [{ name: 'Body', slot, triangles: 12 }] } as unknown as MeshHandle
  return { id, name: id, handle, parts: [boxMesh(20, 20, 20)], colors: ['#bd93f9'], transform: at(x, y) }
}
const square = { widthMm: 200, depthMm: 200, heightMm: 200 }
const texts = (id: string) => plateWarnings(get()).get(id)?.map((w) => w.text)
/** Worked out on copies of the entries, which nothing is kept for. */
const fresh = (s: AppState) => s.plate.map((e) => [e.id, objectWarnings({ ...e }, s)])
const same = () => expect([...plateWarnings(get())]).toEqual(fresh(get()))
/** Counts the reads of an entry's meshes from here on. */
function countReads(e: PlateEntry): { n: number } {
  const seen = { n: 0 }
  for (const p of e.parts) {
    const { positions } = p
    Object.defineProperty(p, 'positions', { get: () => (seen.n++, positions) })
  }
  return seen
}

beforeEach(() => {
  installPrintMargins(get)
  setAvoidAreas([])
  setProfileLayer(null, [])
  set({
    bed: square,
    plate: [entry('a', 100, 100), entry('b', 14, 100)],
    plates: [{ id: 'p1', name: 'Plate 1', objects: [], settings: {} }, { id: 'p2', name: 'Plate 2', objects: [entry('c', 0, 0)], settings: {} }],
    activePlate: 'p1',
    selection: null,
    selectedIds: [],
    printerSlots: [],
    mixes: [],
    slice: { status: 'idle' },
    overrides: { brim_type: 'no_brim', skirt_loops: 0, enable_support: false },
  } as Partial<AppState>)
  history().clear()
})
afterEach(() => {
  setAvoidAreas([])
  setProfileLayer(null, [])
})

describe('the plate warnings', () => {
  it('read no mesh on a layer change, a selection or another write that is not about them', () => {
    const reads = countReads(get().plate[0]!)
    const { unmount } = renderHook(() => useRightAttention(false, null))
    expect(reads.n).toBeGreaterThan(0)
    const first = plateWarnings(get())
    reads.n = 0
    for (let i = 1; i <= 20; i++) act(() => set({ layerHi: i }))
    act(() => set({ selection: 'a', selectedIds: ['a'] }))
    expect(reads.n).toBe(0)
    expect(plateWarnings(get())).toBe(first)
    // another object moves: this one's mesh is not read again
    act(() => commitTransforms({ b: at(50, 50) }))
    expect(plateWarnings(get())).not.toBe(first)
    unmount()
  })

  it('follow a move, undo and redo, another plate and a new project', () => {
    expect(texts('a')).toEqual([])
    commitTransforms({ a: at(195, 100) })
    expect(texts('a')).toEqual(['Off the bed'])
    history().undo()
    expect(texts('a')).toEqual([])
    history().redo()
    expect(texts('a')).toEqual(['Off the bed'])
    switchPlate('p2')
    expect([...plateWarnings(get()).keys()]).toEqual(['c'])
    expect(texts('c')).toEqual(['Off the bed'])
    switchPlate('p1')
    expect(texts('a')).toEqual(['Off the bed'])
    // a project whose object has the same id
    set({ plate: [entry('a', 100, 100)], plates: [{ id: 'p1', name: 'Plate 1', objects: [], settings: {} }], activePlate: 'p1' } as Partial<AppState>)
    expect([...plateWarnings(get())]).toEqual([['a', []]])
  })

  it('follow the bed, its excluded areas, the filaments, the settings and the printer', () => {
    set({ bed: { ...square, widthMm: 105 } })
    expect(texts('a')).toEqual(['Off the bed'])
    set({ bed: { ...square, round: true } })
    same()
    commitTransforms({ a: at(30, 30) })
    expect(texts('a')).toEqual(['Off the bed'])
    // the same circle with another middle
    set({ bed: { widthMm: 100, depthMm: 100, heightMm: 200, round: true } })
    expect(texts('a')).toEqual([])
    set({ bed: square })
    setAvoidAreas([{ x: 0, y: 0, w: 25, h: 25 }])
    expect(texts('a')).toEqual(['Brim or skirt reaches past the bed edge'])
    setAvoidAreas([])
    expect(texts('a')).toEqual([])
    expect(texts('b')).toEqual([])
    set({ overrides: { ...get().overrides, brim_type: 'outer_only', brim_width: 12 } })
    expect(texts('b')).toEqual(['Brim or skirt reaches past the bed edge'])
    set({ plate: [entry('a', 100, 100, 3)], printerSlots: [{ id: 'A1' }, { id: 'A2' }] } as Partial<AppState>)
    expect(texts('a')).toEqual(['Filament 3 is not on the printer'])
    set({ printerSlots: [{ id: 'A1' }, { id: 'A2' }, { id: 'A3' }] } as Partial<AppState>)
    expect(texts('a')).toEqual([])
  })

  it('keep the array of an object whose warnings stay the same', () => {
    commitTransforms({ a: at(195, 100) })
    const a = plateWarnings(get()).get('a')
    const b = plateWarnings(get()).get('b')
    commitTransforms({ a: at(196, 100) })
    expect(plateWarnings(get()).get('a')).toBe(a)
    expect(plateWarnings(get()).get('b')).toBe(b)
  })

  it('are the ones worked out afresh over many random edits', () => {
    let seed = 7
    const rnd = () => (seed = (seed * 48271) % 2147483647) / 2147483647
    const pick = <T,>(of: readonly T[]): T => of[Math.floor(rnd() * of.length)]!
    const place = () => at(rnd() * 220 - 10, rnd() * 220 - 10, rnd() * 360, 0.5 + rnd() * 2)
    const seen = new Set<string>()
    set({ plate: Array.from({ length: 6 }, (_, i) => entry(`o${i}`, 100, 100, 1 + (i % 4))) })
    for (let i = 0; i < 300; i++) {
      pick([
        () => commitTransforms({ [`o${Math.floor(rnd() * 6)}`]: place() }),
        () => commitTransforms({ [`o${Math.floor(rnd() * 6)}`]: place() }),
        () => set({ bed: { ...square, widthMm: pick([150, 200]), ...(rnd() < 0.5 ? { round: true } : {}) } }),
        () => set({ overrides: { brim_type: pick(['no_brim', 'outer_only', 'auto_brim']), brim_width: pick([3, 12]), skirt_loops: pick([0, 2]), enable_support: rnd() < 0.5 } }),
        () => set({ printerSlots: Array.from({ length: Math.floor(rnd() * 5) }, (_, k) => ({ id: `A${k + 1}` })) } as Partial<AppState>),
        () => set({ mixes: rnd() < 0.5 ? [] : [{ id: 4, name: 'Mix', components: [1, 2], ratio: [1, 1] }] } as unknown as Partial<AppState>),
        () => set({ tower: { auto: rnd() < 0.5, x: rnd() * 150, y: rnd() * 150 } }),
        () => set({ easy: { ...get().easy, strength: Math.round(rnd() * 100) } }),
        () => setAvoidAreas(rnd() < 0.5 ? [] : [{ x: 0, y: 0, w: rnd() * 60, h: rnd() * 60 }]),
        () => history().undo(),
      ])()
      same()
      for (const w of plateWarnings(get()).values()) for (const x of w) seen.add(x.kind)
      expect(attentionKey(get(), [], null, plateWarnings(get()))).toBe(attentionKey(get(), [], null))
    }
    expect([...seen].sort()).toEqual(['filament', 'off-bed'])
  })
})
