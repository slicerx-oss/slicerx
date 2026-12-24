// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import type { Creator, Listing } from '@slicerx/contracts'
import { toModelDetail } from './catalog'

// The provider loads the router, which jest does not parse; these times need neither.
jest.mock('./provider', () => ({ usePocketHost: jest.fn() }))

it.each([
  [7190, '2 h 0 min'],
  [3590, '1 h 0 min'],
  [7500, '2 h 5 min'],
  [2040, '34 min'],
])('a print of %i seconds reads as %s', (timeS, shown) => {
  const listing = { tags: [], currentVersion: { sizeBytes: 1000, printProfiles: { X1C: { timeS } } } } as unknown as Listing
  expect(toModelDetail(listing, {} as Creator, []).profiles).toEqual([{ printer: 'X1C', detail: shown }])
})
