// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A frame counts as the opened project's first only when it shows that project's objects, not the plate held before it.
import { describe, expect, it } from 'vitest'
import { drawsPlate } from '../src/viewport/drawn'

const plate = [{ id: 'tube' }, { id: 'ring' }]

describe('drawsPlate', () => {
  it('is false while the view still shows the plate before, or only some of the objects', () => {
    expect(drawsPlate(['example'], plate)).toBe(false)
    expect(drawsPlate(['example', 'tube'], plate)).toBe(false)
  })

  it('is true once every object is drawn, with the prime tower beside them', () => {
    expect(drawsPlate(['prime-tower', 'tube', 'ring'], plate)).toBe(true)
  })

  it('takes a view that cannot say what it draws at its word', () => {
    expect(drawsPlate(null, plate)).toBe(true)
  })
})
