// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Filaments swapped on a plate (Filament > Swap colors) print the same after the project is saved and opened again: the
// file has no place for a plate's swap, so each part is written on the filament it prints in.
import { beforeEach, describe, expect, it } from 'vitest'
import type { Host, MeshHandle } from '@slicerx/contracts'
import { sx3mfBytes } from '../src/export/actions'
import { slotOverridesFor, swapPlateSlots } from '../src/filament/slots'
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

/** The filament each part of every plate goes to the engine with. */
const printed = () => allPlates().map((p) => p.objects.map((o) => Object.fromEntries(o.handle.parts.map((part) => [part.name, slotOverridesFor(p, o)?.[part.name] ?? part.slot]))))

async function saveAndReopen(): Promise<void> {
  const bytes = await sx3mfBytes(allPlates())
  clearProject()
  await openModelBytes(host, 'test.sx3mf', bytes.slice().buffer as ArrayBuffer, undefined, { fresh: true })
}

beforeEach(() => {
  clearProject()
  set({ slotSetup: {}, printerSlots: [] })
})

describe('a plate with swapped filaments, saved and opened again', () => {
  it('prints each part in the filament it had when it was saved', async () => {
    set({ plate: [twoParts('one')], plates: [plate('plate-1', 'Plate 1', []), plate('plate-2', 'Plate 2', [twoParts('two')])], activePlate: 'plate-1' })
    swapPlateSlots('plate-1', 1, 2)
    // only the plate that was swapped
    const before = [[{ A: 2, B: 1 }], [{ A: 1, B: 2 }]]
    expect(printed()).toEqual(before)
    await saveAndReopen()
    expect(printed()).toEqual(before)
  })

  it('keeps a part set to another filament by hand on the one the swap gives it', async () => {
    set({ plate: [{ ...twoParts('one'), slotOverrides: { A: 2 } }], plates: [plate('plate-1', 'Plate 1', [])], activePlate: 'plate-1' })
    swapPlateSlots('plate-1', 1, 2)
    expect(printed()).toEqual([[{ A: 1, B: 1 }]])
    await saveAndReopen()
    expect(printed()).toEqual([[{ A: 1, B: 1 }]])
  })
})
