// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A hole or thread step opened from the history again: the tool works on the hole or rod where it is now that the
// object may have moved.
import { clearReplayCache, type History, type StepParams } from '@slicerx/cad-history'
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

const withStep = (params: StepParams): History => ({ version: 1, base: [boxMesh(30, 20, 10)], steps: [{ id: 's1', part: 0, transform: at(100, 100), params }] })
const hole = (spec: HoleStep['spec'], through = true): HoleStep => ({ op: 'hole.apply', hole: { entry: [100, 100, 10], axis: [0, 0, 1], diameterMm: 3, depthMm: 10, through }, spec, label: 'M3 clearance' })
/** Types in a field of the panel, which loads its tool on first use. */
const type = async (id: string, value: string) => fireEvent.change(await waitFor(() => document.getElementById(id) ?? Promise.reject(new Error(`no ${id} yet`))), { target: { value } })

it('resizes the same hole after the object moved', async () => {
  await openStep(entryWith(withStep(hole({ diameterMm: 3.4 })), at(140, 100)), 0)
  await type('hole-diameter', '4')
  const saved = await applyStep('Make hole', 0)
  expect(saved.transform).toEqual(at(140, 100))
  expect(saved.params).toMatchObject({ hole: { entry: [140, 100, 10], axis: [0, 0, 1] }, spec: { diameterMm: 4 } })
})

it('cuts a new length on the same rod after the object was turned and moved', async () => {
  // a quarter turn about Z, then to (140, 100)
  const turned = [0, 1, 0, 0, -1, 0, 0, 0, 0, 0, 1, 0, 140, 100, 0, 1]
  await openStep(entryWith(withStep({ op: 'thread.apply', thread: { start: [110, 100, 5], axis: [1, 0, 0], diameterMm: 8, lengthMm: 20, internal: false, openEnd: false }, spec: { size: 'M8', lengthMm: 10, clearanceMm: 0.2 }, label: 'M8 thread' }), turned), 0)
  await type('thread-length', '12')
  const saved = await applyStep('Cut thread', 0)
  expect(saved.params).toMatchObject({ thread: { start: [140, 110, 5], axis: [0, 1, 0] }, spec: { size: 'M8', lengthMm: 12 } })
})
