// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// What a project's objects keep when a client changes the project: their filament, plate, settings, lock and place.
import { describe, expect, it } from 'vitest'
import type { SettingValue } from '@slicerx/contracts'
import type { ProjectObject } from '@slicerx/pilot'
import { plateMargins } from '@slicerx/settings/arrange-room'
import { DataStore, resolveDataPaths } from '../src/data'
import { readStlPositions } from '../src/mesh'
import { ProfileCatalog } from '../src/profiles'
import { McpProject } from '../src/project'
import { createStubSlicer } from '../src/slicer'
import { createNodeSlicerHost } from '../src/slicerhost'
import { boxStl } from './helpers'

const store = new DataStore(resolveDataPaths())

/** An empty P1S project without the geometry engine, so arrange packs boxes, and how to add a box to it. */
function project() {
  const host = createNodeSlicerHost(createStubSlicer(), '/tmp/slicerx-mcp-test-project-objects')
  const p = new McpProject({ name: 'Objects', profiles: [], printer: 'bambu_p1s' }, store, new ProfileCatalog(store), host)
  const add = async (positions: Float32Array, name = 'box'): Promise<string> => {
    const handle = await host.loadParts(name, [part(positions, name)])
    return p.addMesh(handle.id, name, handle.bboxMm, handle.triangles, 1).id
  }
  return { p, add, box: (x: number, y: number, z = 10) => add(readStlPositions(boxStl(x, y, z))) }
}

const part = (positions: Float32Array, name = 'box') => ({ name, slot: 1, positions, indices: Uint32Array.from({ length: positions.length / 3 }, (_, i) => i) })

type Shown = { id: string; plates: number[]; filament?: number; locked: boolean; printable: boolean; settings: Record<string, SettingValue> }
const shown = (p: McpProject): Shown[] => (p.describe() as { objects: Shown[] }).objects

type Box = { x0: number; y0: number; x1: number; y1: number }
const boxes = (p: McpProject, plate: number): Box[] => p.placements(plate).map((q) => ({ x0: q.centerMm[0] - q.sizeMm[0] / 2, y0: q.centerMm[1] - q.sizeMm[1] / 2, x1: q.centerMm[0] + q.sizeMm[0] / 2, y1: q.centerMm[1] + q.sizeMm[1] / 2 }))
const overlaps = (a: Box, b: Box): boolean => a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1

describe('replacing an object', () => {
  const swap = (id: string, x: number): ProjectObject => ({ id, name: id, bboxMm: [x, 20, 10], mesh: async () => [part(readStlPositions(boxStl(x, 20, 10)))] })

  it('keeps its filament, lock, print state, plate and copies when its mesh is swapped in place', async () => {
    const { p, box } = project()
    await box(30, 20)
    const id = await box(20, 20)
    p.addFilament({ type: 'PETG' })
    p.addPlate()
    p.moveToPlate(id, 2)
    p.setObjectFilament(id, 2)
    p.setPrintable(id, false)
    p.setLocked(id, true)
    const plates = p.plates()
    await p.replaceObjects([id], [swap(id, 24)])
    // The functions that swap a mesh give the plates back after it (replaceGeometry).
    p.setPlates(plates)
    expect(shown(p).find((o) => o.id === id)).toMatchObject({ filament: 2, printable: false, locked: true, plates: [2] })
    expect(p.plates()).toEqual(plates)
  })

  it('leaves the objects of the plate where they are when a locked one is swapped', async () => {
    const { p, box } = project()
    const id = await box(20, 20)
    await box(30, 20)
    p.setLocked(id, true)
    const before = p.placements(1).map((q) => [q.objectId, q.centerMm])
    const plates = p.plates()
    await p.replaceObjects([id], [swap(id, 20)])
    p.setPlates(plates)
    expect(p.placements(1).map((q) => [q.objectId, q.centerMm])).toEqual(before)
  })

  it('puts the pieces of a cut on its plate, with its settings, filament and print state', async () => {
    const { p, box } = project()
    await box(30, 20)
    const id = await box(20, 20)
    p.addFilament({ type: 'PETG' })
    p.addPlate()
    p.moveToPlate(id, 2)
    p.setObjectFilament(id, 2)
    p.setObjectSettings(id, { wall_loops: 5 })
    p.setPrintable(id, false)
    await p.replaceObjects([id], [swap('left', 10), swap('right', 10)])
    for (const piece of ['left', 'right']) expect(shown(p).find((o) => o.id === piece)).toMatchObject({ filament: 2, plates: [2], settings: { wall_loops: 5 }, printable: false })
    expect(p.plates().map((x) => x.items.map((i) => i.objectId))).toEqual([['obj-1'], ['left', 'right']])
  })
})

describe('splitting an object to objects', () => {
  it('prints each piece with the filament the object prints with', async () => {
    const { p, add } = project()
    const a = readStlPositions(boxStl(20, 10, 10))
    const id = await add(Float32Array.from([...a, ...a.map((v, i) => (i % 3 === 0 ? v + 30 : v))]))
    p.addFilament({ type: 'PETG' })
    p.setObjectFilament(id, 2)
    const ids = await p.splitObjects(id)
    expect(ids).toHaveLength(2)
    expect(shown(p).map((o) => o.filament)).toEqual([2, 2])
  })
})

describe('removing a plate', () => {
  it('keeps the arranged layout of the plates after it', async () => {
    const { p, box } = project()
    const first = await box(20, 20)
    const small = await box(20, 30)
    const large = await box(90, 60)
    const long = await box(30, 120)
    const last = await box(20, 20)
    p.addPlate()
    p.addPlate()
    for (const id of [small, large, long]) p.moveToPlate(id, 2)
    p.moveToPlate(last, 3)
    const rows = p.placements(2)
    await p.arrangePlates([2], 6)
    const arranged = p.placements(2)
    expect(arranged).not.toEqual(rows)
    p.removePlate(1, 3)
    expect(p.placements(1)).toEqual(arranged)
    expect(p.plates().map((x) => x.items.map((i) => i.objectId))).toEqual([[small, large, long], [last, first]])
  })
})

describe('duplicating an object a client placed', () => {
  it('sets the copy clear of it', async () => {
    const { p, box } = project()
    const id = await box(20, 20)
    p.center(id)
    const { ids, moved } = await p.duplicate(id, 2)
    expect(ids).toHaveLength(2)
    expect(moved).toEqual([])
    const [a, b, c] = boxes(p, 1)
    expect([overlaps(a!, b!), overlaps(a!, c!), overlaps(b!, c!)], JSON.stringify([a, b, c])).toEqual([false, false, false])
    // The original stays where it was put.
    expect(p.placements(1)[0]?.centerMm).toEqual([128, 128])
  })
})

describe('arranging objects that print in different filaments', () => {
  it("keeps the prime tower's place free", async () => {
    const { p, box } = project()
    await box(60, 60)
    const id = await box(60, 60)
    p.addFilament({ type: 'PLA', color: '#ff0000' })
    p.setOverrides({ enable_prime_tower: true, prime_tower_auto_position: false, wipe_tower_x: 100, wipe_tower_y: 100 })
    const tower = (): Box => {
      const r = plateMargins(p.config(1), 2, { origin: [0, 0], size: { widthMm: 256, depthMm: 256 } }).keepOut[0]!
      return { x0: r.x, y0: r.y, x1: r.x + r.w, y1: r.y + r.h }
    }
    // In one filament the plate has no tower, so its place is free to print on.
    expect((await p.fillBed(id)).added).toBeGreaterThan(0)
    expect(boxes(p, 1).some((b) => overlaps(b, tower()))).toBe(true)
    p.setPlates([{ index: 1, items: [{ objectId: 'obj-1', copies: 1 }, { objectId: id, copies: 6 }] }])
    p.setObjectFilament(id, 2)
    await p.arrangePlates([1], 6)
    expect(boxes(p, 1).filter((b) => overlaps(b, tower()))).toEqual([])
  })
})
