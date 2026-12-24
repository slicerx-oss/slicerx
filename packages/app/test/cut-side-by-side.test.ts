// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Cut with Keep both: the two halves stand side by side on the bed, not one on top of the other at the same spot.
import { afterEach, expect, it } from 'vitest'
import type { MeshHandle, MeshPart } from '@slicerx/contracts'
import { IDENTITY } from '@slicerx/cad-history'
import { setGeomProvider } from '../src/geom/client'
import { effectiveSlot } from '../src/filament/slots'
import { cutSelected } from '../src/plate/geom-ops'
import { boxMesh } from '../src/plate/mesh-ops'
import { objectOverrides } from '../src/plate/object-settings'
import { requestVolumes } from '../src/plate/volumes'
import { bounds } from '../src/plate/transform'
import { get, set, type PlateEntry } from '../src/state/store'

const handle: MeshHandle = { id: 'h', name: 'cube', hash: 'h', triangles: 12, bboxMm: [20, 20, 20], openEdges: 0, parts: [] }
const host = { loadParts: async () => handle }

// a closed box as the engine returns it, in bed coordinates
function box(min: number[], max: number[]) {
  const [x0, y0, z0] = min as [number, number, number]
  const [x1, y1, z1] = max as [number, number, number]
  const positions = [x0, y0, z0, x1, y0, z0, x1, y1, z0, x0, y1, z0, x0, y0, z1, x1, y0, z1, x1, y1, z1, x0, y1, z1]
  const indices = [0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7, 0, 1, 5, 0, 5, 4, 1, 2, 6, 1, 6, 5, 2, 3, 7, 2, 7, 6, 3, 0, 4, 3, 4, 7]
  return { positions, indices }
}

const part = (): MeshPart => {
  const b = box([0, 0, 0], [20, 20, 20])
  return { name: 'cube', slot: 1, positions: new Float32Array(b.positions), indices: new Uint32Array(b.indices) }
}

const at = (x: number, y: number) => {
  const t = [...IDENTITY]
  t[12] = x
  t[13] = y
  return t
}

afterEach(() => setGeomProvider(null))

it('stands the halves of a cut side by side, clear of each other and of the other objects', async () => {
  setGeomProvider({ call: async <T>() => ({ below: box([100, 100, 0], [120, 120, 8]), above: box([100, 100, 8], [120, 120, 20]) }) as T })
  const cube: PlateEntry = { id: 'cube', name: 'Cube', parts: [part()], handle, colors: ['#ffffff'], transform: at(100, 100) }
  // something already stands just right of the cube
  const other: PlateEntry = { id: 'other', name: 'Other', parts: [part()], handle, colors: ['#ffffff'], transform: at(125, 100) }
  set({ plate: [cube, other], selection: cube.id, selectedIds: [cube.id] })
  expect(await cutSelected(host, { axis: 'z', atMm: 8, keep: 'both' })).toBe(2)
  const boxes = get().plate.map((e) => ({ id: e.name, b: bounds(e.parts, e.transform)! }))
  const lower = boxes.find((x) => x.id === 'Cube lower')!.b
  const upper = boxes.find((x) => x.id === 'Cube upper')!.b
  const rest = boxes.find((x) => x.id === 'Other')!.b
  // the lower half stays where the cube was, both stand on the bed
  expect(lower.min[0]).toBeCloseTo(100)
  expect(lower.min[2]).toBeCloseTo(0)
  expect(upper.min[2]).toBeCloseTo(0)
  const apart = (a: typeof lower, b: typeof lower) => a.max[0] <= b.min[0] || b.max[0] <= a.min[0] || a.max[1] <= b.min[1] || b.max[1] <= a.min[1]
  expect(apart(lower, upper)).toBe(true)
  expect(apart(upper, rest)).toBe(true)
  // beside it, on the same row
  expect((upper.min[1] + upper.max[1]) / 2).toBeCloseTo((lower.min[1] + lower.max[1]) / 2)
})

it('keeps the filament, the settings and the volumes of the object it cuts', async () => {
  setGeomProvider({ call: async <T>() => ({ below: box([100, 100, 0], [120, 120, 8]), above: box([100, 100, 8], [120, 120, 20]), extras: [box([0, 0, 0], [4, 4, 10])] }) as T })
  const local = (z: number) => {
    const t = at(10, 10)
    t[14] = z
    return t
  }
  const cube: PlateEntry = {
    id: 'cube', name: 'Cube', parts: [part()], handle, colors: ['#ffffff'], transform: at(100, 100),
    slotOverrides: { cube: 2 },
    partSettings: { cube: { sparse_infill_density: '40%' } },
    // one across the cut, one in the upper half only
    volumes: [
      { id: 'v1', name: 'Negative volume 1', role: 'negative', handle, part: boxMesh(4, 4, 4), local: local(6) },
      { id: 'v2', name: 'Modifier 1', role: 'modifier', handle, part: boxMesh(4, 4, 4), local: local(14), settings: { wall_loops: 5 } },
    ],
  }
  set({ plate: [cube], selection: cube.id, selectedIds: [cube.id], objectSettings: { cube: { wall_loops: 6 } } })
  expect(await cutSelected(host, { axis: 'z', atMm: 8, keep: 'both', connector: { kind: 'dowel', diameterMm: 4, depthMm: 5, toleranceMm: 0.1 } })).toBe(3)
  const s = get()
  const [lower, upper, pin] = s.plate
  for (const e of s.plate) {
    expect(e.parts.map((p) => effectiveSlot(e, p))).toEqual([2])
    expect(objectOverrides(s, e)).toEqual({ wall_loops: 6 })
    expect(e.partSettings).toEqual({ [e.parts[0]!.name]: { sparse_infill_density: '40%' } })
  }
  expect(lower!.volumes!.map((v) => v.name)).toEqual(['Negative volume 1'])
  expect(upper!.volumes!.map((v) => v.name)).toEqual(['Negative volume 1', 'Modifier 1'])
  expect(upper!.volumes![1]!.settings).toEqual({ wall_loops: 5 })
  expect(pin!.volumes).toBeUndefined()
  // each volume sits in its half where it sat in the object: the negative one 6 mm up, across the cut at 8 mm
  const seat = (e: PlateEntry, i: number) => {
    const v = bounds([e.volumes![i]!.part], requestVolumes(e)[i]!.transform!)!
    const b = bounds(e.parts, e.transform)!
    return [v.min[0] - b.min[0], v.min[1] - b.min[1], v.min[2] - b.min[2]].map((n) => Math.round(n * 1000) / 1000)
  }
  expect(seat(lower!, 0)).toEqual([8, 8, 6])
  expect(seat(upper!, 0)).toEqual([8, 8, -2])
  expect(seat(upper!, 1)).toEqual([8, 8, 6])
})

it('gives the halves of a cut copy the settings the copy shares with its source', async () => {
  setGeomProvider({ call: async <T>() => ({ below: box([150, 100, 0], [170, 120, 8]), above: box([150, 100, 8], [170, 120, 20]) }) as T })
  const cube: PlateEntry = { id: 'cube', name: 'Cube', parts: [part()], handle, colors: ['#ffffff'], transform: at(50, 100), partSettings: { cube: { top_shell_layers: 7 } } }
  const copy: PlateEntry = { id: 'copy', name: 'Cube', parts: cube.parts, handle, colors: ['#ffffff'], transform: at(150, 100), instanceOf: 'cube' }
  set({ plate: [cube, copy], selection: copy.id, selectedIds: [copy.id], objectSettings: { cube: { wall_loops: 6 } } })
  expect(await cutSelected(host, { axis: 'z', atMm: 8, keep: 'both' })).toBe(2)
  const s = get()
  for (const e of s.plate.slice(1)) {
    expect(objectOverrides(s, e)).toEqual({ wall_loops: 6 })
    expect(e.partSettings).toEqual({ cube: { top_shell_layers: 7 } })
  }
})
