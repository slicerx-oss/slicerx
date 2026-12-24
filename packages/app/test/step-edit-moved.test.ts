// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A step opened from the history after its body was moved: the tool works on where the body stands now, so a step
// saved with nothing changed gives the body it had, in the same place on it.
import { BED_FRAME, clearReplayCache, type SketchItem, type SketchLoop, type Step } from '@slicerx/cad-history'
import { cleanup } from '@testing-library/react'
import { afterEach, beforeEach, expect, it } from 'vitest'
import { cancelEdit } from '../src/cad/history/ops'
import { setGeomProvider } from '../src/geom/client'
import { set } from '../src/state/store'
import { applyStep, at, boxEngine, entryWith, openStep } from './tool-edit'

beforeEach(() => {
  clearReplayCache()
  setGeomProvider(boxEngine)
})
afterEach(() => {
  cancelEdit()
  cleanup()
  setGeomProvider(null)
  set({ plate: [], selection: null, selectedIds: [], historyEdit: null, objectTool: null, timeline: { bodies: [], items: [], marker: 0 } })
})

const square: SketchLoop = { start: [90, 90], segments: [{ type: 'line', to: [110, 90] }, { type: 'line', to: [110, 110] }, { type: 'line', to: [90, 110] }, { type: 'line', to: [90, 90] }] }

it('a sketch made on the bed keeps its plane, on the step and on the finished sketch', async () => {
  const k: SketchItem = { kind: 'sketch', id: 'k1', name: 'Sketch 1', loops: [square] }
  const step: Step = { id: 's1', part: 0, transform: at(100, 100), sketch: 'k1', params: { op: 'shape.extrude', shape: { type: 'sketch', loops: [square] }, placement: {}, spec: { distanceMm: 5, operation: 'new' } } }
  set({ timeline: { bodies: [], items: [k], marker: 1 } })
  await openStep(entryWith({ version: 1, base: [], steps: [step] }, at(150, 100)), 0)
  const saved = await applyStep('Extrude', 0)
  expect(saved.transform).toEqual(step.transform)
  expect(saved.params).not.toHaveProperty('frame')
})

it('a shape made on the bed without a plane moves with its body', async () => {
  const step: Step = { id: 's1', part: 0, transform: at(100, 100), params: { op: 'shape.extrude', shape: { type: 'rectangle', widthMm: 30, heightMm: 20 }, placement: { center: [100, 100] }, spec: { distanceMm: 5, operation: 'new' } } }
  await openStep(entryWith({ version: 1, base: [], steps: [step] }, at(150, 100)), 0)
  const saved = await applyStep('Add body', 0)
  expect(saved.transform).toEqual(at(150, 100))
  expect(saved.params).toMatchObject({ frame: { ...BED_FRAME, origin: [50, 0, 0] }, placement: { center: [100, 100] } })
})
