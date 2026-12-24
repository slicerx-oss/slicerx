// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The shrinkage and hole tests are measured against the size they were drawn at, so their plates print without the
// compensation the last result set. With it the print comes out right, and reading that back wipes the good value.
import { beforeEach, expect, it } from 'vitest'
import { applyCalibrationResult } from '../src/calibration/actions'
import { calibTest, type CalibId } from '../src/calibration/tests'
import { plateSliceConfig } from '../src/state/slice-plate'
import { get, set } from '../src/state/store'

const sliced = (plate: string) => plateSliceConfig(get(), get().plates.find((p) => p.id === plate)) as Record<string, unknown>
const show = (test: CalibId, params: Record<string, number>) =>
  set({ calibration: { test: { test, slot: 1, values: [], params, ranges: [], instructions: [] } } })

beforeEach(() => {
  set({
    plate: [],
    plates: [{ id: 'part', name: 'Part', objects: [], settings: {} }, { id: 'test', name: 'Test', objects: [], settings: {} }],
    activePlate: 'test',
    slotSetup: { 1: { type: 'ABS', brand: 'Generic', color: '#ffffff' } },
    overrides: {},
    userPresets: [],
    calibration: {},
  })
})

it('prints the shrinkage test at its drawn size, so a second reading gives the same shrinkage', async () => {
  show('shrinkage', { armMm: 100 })
  const { toValue } = calibTest('shrinkage').measure!
  applyCalibrationResult('shrinkage', toValue(99.2, { armMm: 100 }))
  await expect.poll(() => get().userPresets.length).toBe(1)
  expect(sliced('part')['filament_shrink']).toEqual([99.2])
  // The engine scales a plate by 100 over this, then the plastic shrinks to 99.2 percent of that again.
  const [percent] = sliced('test')['filament_shrink'] as number[]
  const arm = (100 * 100 / percent!) * 0.992
  expect(toValue(arm, { armMm: 100 })).toBeCloseTo(99.2, 6)
})

it('prints the hole test with its holes as drawn', () => {
  show('tolerance', { nominalMm: 8 })
  set({ overrides: { xy_hole_compensation: 0.1 } })
  expect(sliced('part')['xy_hole_compensation']).toBe(0.1)
  expect(sliced('test')['xy_hole_compensation']).toBe(0)
})
