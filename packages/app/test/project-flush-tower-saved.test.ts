// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Flush volumes and a prime tower set by hand are saved with the project: opened again, it slices with them, and
// changing only them counts as an unsaved change.
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import type { Host, MeshHandle } from '@slicerx/contracts'
import { setProfileLayer } from '../src/adapters/config'
import { FLUSH_DEFAULTS, loadFlushData } from '../src/filament/flush'
import { slotConfig } from '../src/filament/slot-config'
import { sx3mfBytes } from '../src/export/actions'
import { setFlush, setFlushManual } from '../src/filament/slots'
import { boxMesh } from '../src/plate/mesh-ops'
import { allPlates } from '../src/plate/plates'
import { moveTower } from '../src/plate/tower'
import { compose } from '../src/plate/transform'
import { clearProject } from '../src/project/new'
import { isDirty, markClean, startDirtyTracking } from '../src/project/unsaved'
import { openModelBytes } from '../src/state/actions'
import { get, set, type PlateEntry, type PlateMeta } from '../src/state/store'

const HEX = ['#ffffff', '#000000']
/** The engine's handle, which lists the parts with their filaments. */
const handle = (id: string, parts: readonly { name: string; slot?: number }[]): MeshHandle => ({ id, hash: id, name: id, triangles: 12, bboxMm: [20, 20, 20], openEdges: 0, parts: parts.map((p) => ({ name: p.name, slot: p.slot ?? 1, triangles: 12 })) })
const host = { kind: 'web', capabilities: { threads: 1 }, slicer: { loadParts: async (name: string, parts: { name: string; slot?: number }[]) => handle(name, parts) } } as unknown as Host

/** One object with part A on filament 1 and part B on filament 2. */
function twoParts(id: string): PlateEntry {
  const parts = [{ ...boxMesh(20, 20, 20), name: 'A', slot: 1 }, { ...boxMesh(10, 10, 10), name: 'B', slot: 2 }]
  return { id, name: id, handle: handle(id, parts), parts, colors: [...HEX], transform: compose({ position: [128, 128, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }) }
}

const plate = (id: string, name: string, objects: PlateEntry[]): PlateMeta => ({ id, name, objects, settings: {} })

/** The flush volumes and the tower each plate slices with. */
const sliced = () =>
  get().plates.map((p) => {
    const c = slotConfig(get(), p.id)
    return { matrix: c['flush_volumes_matrix'], multiplier: c['flush_multiplier'], auto: c['prime_tower_auto_position'], x: c['wipe_tower_x'], y: c['wipe_tower_y'] }
  })

const save = async () => (await sx3mfBytes(allPlates())).slice().buffer as ArrayBuffer
const reopen = (bytes: ArrayBuffer) => openModelBytes(host, 'test.sx3mf', bytes, undefined, { fresh: true })

/** The app as it starts: nothing on the plate, and no filament, flush volume or tower set. */
function restart(): void {
  clearProject()
  set({ slotSetup: {}, printerSlots: [], flush: FLUSH_DEFAULTS, tower: { auto: true, x: 0, y: 0 }, towerFromProject: false, projectTowers: {} })
}

beforeEach(async () => {
  await loadFlushData()
  restart()
  set({ slotSetup: Object.fromEntries(HEX.map((color, i) => [i + 1, { type: 'PLA', brand: '', color }])), plate: [twoParts('one')], plates: [plate('plate-1', 'Plate 1', [])], activePlate: 'plate-1' })
})

afterEach(() => setProfileLayer(null, []))

describe('flush volumes and a prime tower set by hand, saved and opened again', () => {
  it('slice as they were set', async () => {
    setFlushManual('1>2', 640)
    setFlush({ multiplier: 1.5 })
    moveTower(40, 180)
    const before = sliced()
    expect(before[0]).toMatchObject({ multiplier: 1.5, auto: false, x: 40, y: 180 })
    expect((before[0]!.matrix as number[])[1]).toBe(640)
    const bytes = await save()
    restart()
    await reopen(bytes)
    expect(sliced()).toEqual(before)
  })

  it('win over values set by hand for the project before', async () => {
    setFlushManual('1>2', 640)
    const before = sliced()
    const bytes = await save()
    setFlushManual('1>2', 80)
    setFlush({ multiplier: 0.5 })
    await reopen(bytes)
    expect(sliced()).toEqual(before)
  })

  it('stay automatic when they were, on another printer too', async () => {
    const printer = (volume: number) => setProfileLayer({ nozzle_volume: [volume], nozzle_diameter: [0.4] }, [])
    printer(100)
    const small = sliced()
    const bytes = await save()
    restart()
    printer(180)
    await reopen(bytes)
    const reopened = sliced()
    expect(reopened[0]!.matrix).not.toEqual(small[0]!.matrix)
    set({ projectFlush: null, flush: FLUSH_DEFAULTS })
    expect(reopened).toEqual(sliced())
    printer(100)
    expect(sliced()).toEqual(small)
  })

  it("keep each plate's own tower spot", async () => {
    set({ plates: [plate('plate-1', 'Plate 1', []), plate('plate-2', 'Plate 2', [twoParts('two')])], tower: { auto: false, x: 30, y: 200 }, towerFromProject: true, projectTowers: { 'plate-1': { x: 30, y: 200 }, 'plate-2': { x: 180, y: 30 } } })
    const before = sliced()
    expect(before.map((p) => p.x)).toEqual([30, 180])
    const bytes = await save()
    restart()
    await reopen(bytes)
    expect(sliced()).toEqual(before)
  })

  it('leave a tower the slicer places to the slicer', async () => {
    const bytes = await save()
    restart()
    await reopen(bytes)
    expect(sliced()[0]).toMatchObject({ auto: true, x: undefined, y: undefined })
  })
})

describe('changing only the flush volumes or the prime tower', () => {
  beforeEach(() => {
    startDirtyTracking()
    markClean()
  })

  it('counts as an unsaved change', () => {
    setFlushManual('1>2', 640)
    expect(isDirty()).toBe(true)
    markClean()
    setFlush({ multiplier: 1.5 })
    expect(isDirty()).toBe(true)
    markClean()
    moveTower(40, 180)
    expect(isDirty()).toBe(true)
    // the default multiplier set by hand wins over the file's, so it is a change too
    setFlush({ multiplier: 1, multiplierSet: false })
    markClean()
    setFlush({ multiplier: 1, multiplierSet: true })
    expect(isDirty()).toBe(true)
  })

  it('the measured flush tables loading does not', async () => {
    const before = get().flush
    set((s) => ({ flush: { ...s.flush } }))
    expect(get().flush).not.toBe(before)
    expect(isDirty()).toBe(false)
  })
})
