// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The calibration dialog keeps no state while it is closed, so a printed test's result has to be saved for the filament
// its plate was made with, not for the one the reopened dialog starts on.
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { createElement } from 'react'
import { afterEach, beforeEach, expect, it } from 'vitest'
import { CalibrationDialog } from '../src/calibration/dialog'
import { tuneContext, tuneKey } from '../src/calibration/tuned'
import { resolveSlots } from '../src/filament/slots'
import { HostContext } from '../src/host'
import { get, set, type CalibrationRun } from '../src/state/store'

const run = (o: Partial<CalibrationRun>): CalibrationRun => ({ test: 'temp-tower', slot: 2, values: [260, 250, 240], params: {}, ranges: [], instructions: [], ...o })

beforeEach(() => {
  // jsdom has no dialog element
  const proto = HTMLDialogElement.prototype as HTMLDialogElement & { showModal: () => void }
  proto.showModal = function (this: HTMLDialogElement) {
    this.open = true
  }
  set({
    plate: [],
    plates: [{ id: 'plate-1', name: 'Plate 1', objects: [], settings: { sequence: 'by-layer' } }],
    activePlate: 'plate-1',
    slotSetup: { 1: { type: 'PLA', brand: 'Generic', color: '#ffffff' }, 2: { type: 'PETG', brand: 'Generic', color: '#000000' } },
    userPresets: [],
    overrides: {},
    calibrationOpen: true,
    calibrationSlot: null,
  })
})
afterEach(cleanup)

const reopen = () => render(createElement(HostContext.Provider, { value: { kind: 'web', capabilities: {} } as never }, createElement(CalibrationDialog)))
const keyOf = (index: number) => {
  const { printerId, nozzleMm } = tuneContext(get())
  return tuneKey(resolveSlots(get()).find((r) => r.index === index), printerId, nozzleMm)
}

it('saves a picked step for the filament the plate was made with', async () => {
  set({ calibration: { 'plate-1': run({}) } })
  reopen()
  fireEvent.change(screen.getByLabelText(/Best temperature/), { target: { value: '240' } })
  fireEvent.click(screen.getByRole('button', { name: 'Save to filament' }))
  await waitFor(() => expect(get().userPresets).toHaveLength(1))
  expect(get().userPresets[0]!.values).toEqual({ nozzle_temperature: [240] })
  expect(get().userPresets[0]!.tuned?.key).toBe(keyOf(2))
})

it('saves a measured length for the filament the plate was made with', async () => {
  set({ calibration: { 'plate-1': run({ test: 'shrinkage', values: [], params: { armMm: 100 } }) } })
  reopen()
  fireEvent.change(screen.getByLabelText(/Measured arm length/), { target: { value: '99.2' } })
  fireEvent.click(screen.getByRole('button', { name: 'Save to filament' }))
  await waitFor(() => expect(get().userPresets).toHaveLength(1))
  expect(get().userPresets[0]!.tuned?.key).toBe(keyOf(2))
})
