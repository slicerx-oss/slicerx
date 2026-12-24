// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The shape tool has no field for some of what a design tool can put in a shape step: how far it goes each way, its
// draft, a polygon's fit, a text's alignment and spacing, the new part's filament. Changing the distance keeps them.
import { clearReplayCache, type Step, type StepParams } from '@slicerx/cad-history'
import { cleanup, fireEvent } from '@testing-library/react'
import { afterEach, beforeEach, expect, it } from 'vitest'
import { cancelEdit } from '../src/cad/history/ops'
import { setGeomProvider } from '../src/geom/client'
import { set } from '../src/state/store'
import { applyStep, at, boxEngine, entryWith, openStep } from './tool-edit'

type Extrude = Extract<StepParams, { op: 'shape.extrude' }>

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

const cases: [string, Extrude['shape'], Partial<Extrude['spec']>, number?][] = [
  ['the extent, draft and filament', { type: 'rectangle', widthMm: 20, heightMm: 10 }, { extent: 'symmetric', taperDeg: 10 }, 2],
  ['two sides and the direction', { type: 'circle', diameterMm: 10 }, { extent: 'twoSides', distance2Mm: 3, flip: true }],
  ['an inscribed polygon', { type: 'polygon', sides: 6, diameterMm: 10, fit: 'inscribed' }, {}],
  ['a polygon with no fit named, which is inscribed', { type: 'polygon', sides: 6, diameterMm: 10 }, {}],
  ['the alignment and spacing of a text', { type: 'text', text: 'Lid', sizeMm: 8, align: 'left', letterSpacingMm: 1 }, {}],
]

for (const [name, shape, more, slot] of cases)
  it(`keeps ${name}`, async () => {
    const spec = { distanceMm: 5, operation: 'new' as const, ...more }
    const step: Step = { id: 's1', part: 0, transform: at(100, 100), params: { op: 'shape.extrude', shape, placement: { center: [100, 100] }, spec, ...(slot ? { slot } : {}) } }
    await openStep(entryWith({ version: 1, base: [], steps: [step] }, at(100, 100)), 0)
    fireEvent.change(document.getElementById('cad-dist')!, { target: { value: '6' } })
    const p = (await applyStep('Add body', 0)).params as Extrude
    expect(p.spec).toEqual({ ...spec, distanceMm: 6 })
    expect(p.shape).toEqual(shape)
    expect(p.slot).toBe(slot)
  })
