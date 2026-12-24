// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The retraction tower steps retraction_length by height. A filament's own retraction length wins over that in the
// engine, so a spool that has one must print the test without it.
import { beforeEach, expect, it } from 'vitest'
import { tuneContext, tuneKey } from '../src/calibration/tuned'
import { resolveSlots } from '../src/filament/slots'
import { plateSliceConfig } from '../src/state/slice-plate'
import { get, set } from '../src/state/store'

const sliced = (plate: string) => plateSliceConfig(get(), get().plates.find((p) => p.id === plate)) as Record<string, unknown>

beforeEach(() => {
  set({
    plate: [],
    plates: [{ id: 'part', name: 'Part', objects: [], settings: {} }, { id: 'test', name: 'Test', objects: [], settings: {} }],
    activePlate: 'test',
    slotSetup: { 1: { type: 'PLA', brand: 'Generic', color: '#ffffff' } },
    overrides: {},
    userPresets: [],
    calibration: { test: { test: 'retraction', slot: 1, values: [0, 0.2], params: {}, ranges: [{ zFromMm: 0, zToMm: 5, settings: { retraction_length: 0 } }, { zFromMm: 5, zToMm: 10, settings: { retraction_length: 0.2 } }], instructions: [] } },
  })
})

it('leaves out the retraction length tuned for the spool, on the test plate only', () => {
  const { printerId, nozzleMm } = tuneContext(get())
  const key = tuneKey(resolveSlots(get())[0], printerId, nozzleMm)
  set({ userPresets: [{ id: 'u1', kind: 'filament', name: 'Mine', values: { filament_retraction_length: [0.8] }, tuned: { key, filament: 'PLA', printerId, nozzleMm, results: {} }, createdAt: 0, updatedAt: 0 }] })
  expect(sliced('part')['filament_retraction_length']).toEqual([0.8])
  expect(sliced('test')['filament_retraction_length']).toEqual(['nil'])
})

it("leaves out the filament profile's own retraction length for every filament", () => {
  set({ overrides: { filament_retraction_length: [0.4, 0.6] } })
  expect(sliced('part')['filament_retraction_length']).toEqual([0.4, 0.6])
  expect(sliced('test')['filament_retraction_length']).toEqual(['nil', 'nil'])
})
