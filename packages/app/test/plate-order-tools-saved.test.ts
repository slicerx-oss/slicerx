// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A plate's filament order, and the tools picked by hand on a printer whose hotends are its tools (the H3C), come back
// when a saved project is opened again. Another slicer's project keeps opening with neither order.
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import type { Host, MeshHandle } from '@slicerx/contracts'
import { setProfileLayer } from '../src/adapters/config'
import { sx3mfBytes } from '../src/export/actions'
import { boxMesh } from '../src/plate/mesh-ops'
import { allPlates } from '../src/plate/plates'
import { compose } from '../src/plate/transform'
import { clearProject } from '../src/project/new'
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

const TYPES = ['Standard', 'Standard', 'Standard', 'Standard', 'Standard', 'Standard', 'Standard', 'TPU285', 'Standard']
const H3C = { printer_model: 'Bambu Lab H3C', nozzle_diameter: [0.4], extruder_max_nozzle_count: [9], default_nozzle_volume_type: TYPES, ams_nozzle_idx: [0], single_extruder_multi_material: true, filament_diameter: [1.75, 1.75] }

async function saveAndReopen(name = 'test.sx3mf'): Promise<void> {
  const bytes = await sx3mfBytes(allPlates())
  clearProject()
  await openModelBytes(host, name, bytes.slice().buffer as ArrayBuffer, undefined, { fresh: true })
}

beforeEach(() => {
  clearProject()
  set({ slotSetup: {}, printerSlots: [], plate: [twoParts('one')] })
})
afterEach(() => setProfileLayer(null, []))

describe('a saved project opened again', () => {
  const twoPlates = () =>
    set({ plates: [{ ...plate('plate-1', 'Plate 1', []), settings: { filamentOrder: [2, 1] } }, plate('plate-2', 'Plate 2', [twoParts('two')]), { ...plate('plate-3', 'Plate 3', [twoParts('three')]), settings: { filamentOrder: [2, 1] } }], activePlate: 'plate-1' })

  it("has each plate's filament order", async () => {
    twoPlates()
    await saveAndReopen()
    expect(get().plates.map((p) => p.settings.filamentOrder)).toEqual([[2, 1], undefined, [2, 1]])
  })

  it("does not take the first layer order of another slicer's project for the whole print", async () => {
    twoPlates()
    await saveAndReopen('test.3mf')
    expect(get().plates.map((p) => p.settings.filamentOrder)).toEqual([undefined, undefined, undefined])
  })

  it('has the tools picked by hand, and none when the slicer picks', async () => {
    setProfileLayer(H3C, [])
    set({ plates: [{ ...plate('plate-1', 'Plate 1', []), settings: { hotendMap: [4, 2] } }], activePlate: 'plate-1' })
    await saveAndReopen()
    expect(get().plates[0]!.settings.hotendMap).toEqual([4, 2])
    set((s) => ({ plates: s.plates.map((p) => ({ ...p, settings: {} })) }))
    await saveAndReopen()
    expect(get().plates[0]!.settings.hotendMap).toBeUndefined()
  })

  it("does not put one plate's tools on another", async () => {
    // the file has one map of tools, the shown plate's, and does not say whose it is
    setProfileLayer(H3C, [])
    set({ plate: [twoParts('two')], plates: [plate('plate-1', 'Plate 1', [twoParts('one')]), { ...plate('plate-2', 'Plate 2', []), settings: { hotendMap: [4, 2] } }], activePlate: 'plate-2' })
    await saveAndReopen()
    expect(get().plates.map((p) => p.settings.hotendMap)).toEqual([undefined, undefined])
  })
})
