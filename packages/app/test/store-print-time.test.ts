// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import type { Listing } from '@slicerx/contracts'
import { describe, expect, it } from 'vitest'
import { printFacts } from '../src/features/store/creator-sheet'
import { duration } from '../src/features/store/upload'

describe('print times in the Vault', () => {
  it.each([
    [7190, '2 h 0 min'],
    [3590, '1 h 0 min'],
    [7500, '2 h 5 min'],
    [2040, '34 min'],
  ])('%i seconds read as %s', (timeS, shown) => {
    const listing = { currentVersion: { printProfiles: { X1C: { timeS } } } } as unknown as Listing
    expect(duration(timeS)).toBe(shown)
    expect(printFacts(listing).time).toBe(shown)
  })
})
