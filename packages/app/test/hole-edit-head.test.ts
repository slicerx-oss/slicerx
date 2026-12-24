// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A screw or insert hole's step opened from the history again: a new diameter keeps the counterbore, the countersink
// and the depth the step gave the hole, and drops only a head the hole has outgrown.
import { clearReplayCache, type StepParams } from '@slicerx/cad-history'
import { cleanup, fireEvent, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, expect, it } from 'vitest'
import { cancelEdit } from '../src/cad/history/ops'
import { setGeomProvider } from '../src/geom/client'
import { boxMesh } from '../src/plate/mesh-ops'
import { set } from '../src/state/store'
import { applyStep, at, boxEngine, entryWith, openStep } from './tool-edit'

type HoleStep = Extract<StepParams, { op: 'hole.apply' }>

beforeEach(() => {
  clearReplayCache()
  setGeomProvider(boxEngine)
})
afterEach(() => {
  cancelEdit()
  cleanup()
  setGeomProvider(null)
  set({ plate: [], selection: null, selectedIds: [], historyEdit: null, objectTool: null })
})

/** Opens a hole step with `spec`, types a diameter when given, and gives the spec Apply saves. */
async function resized(spec: HoleStep['spec'], diameter?: string, through = true): Promise<HoleStep['spec']> {
  const params: HoleStep = { op: 'hole.apply', hole: { entry: [100, 100, 10], axis: [0, 0, 1], diameterMm: 3, depthMm: 8, through }, spec, label: 'M3 clearance' }
  await openStep(entryWith({ version: 1, base: [boxMesh(30, 20, 10)], steps: [{ id: 's1', part: 0, transform: at(100, 100), params }] }, at(100, 100)), 0)
  const field = await waitFor(() => document.getElementById('hole-diameter') ?? Promise.reject(new Error('no diameter yet')))
  if (diameter !== undefined) fireEvent.change(field, { target: { value: diameter } })
  return ((await applyStep('Make hole', 0)).params as HoleStep).spec
}

const bored = { diameterMm: 3.4, counterbore: { diameterMm: 6.5, depthMm: 3.4 } }

it('keeps the whole spec when nothing is changed', async () => {
  expect(await resized(bored)).toEqual(bored)
})

it('keeps the counterbore of a hole made wider', async () => {
  expect(await resized(bored, '3.6')).toEqual({ ...bored, diameterMm: 3.6 })
})

it('keeps the countersink', async () => {
  const sunk = { diameterMm: 3.4, countersink: { diameterMm: 7.12, angleDeg: 90 } }
  expect(await resized(sunk, '3.6')).toEqual({ ...sunk, diameterMm: 3.6 })
})

it('keeps the depth of an insert hole', async () => {
  expect(await resized({ diameterMm: 4, depthMm: 6.7 }, '4.2', false)).toEqual({ diameterMm: 4.2, depthMm: 6.7 })
})

it('drops a counterbore no wider than the hole', async () => {
  expect(await resized(bored, '7')).toEqual({ diameterMm: 7 })
})
