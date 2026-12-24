// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The tools count days on this computer's calendar, so "tomorrow" is the person's and not UTC's.
import { afterEach, describe, expect, it } from 'vitest'
import { connect } from './helpers'

const zone = process.env['TZ']
afterEach(() => {
  if (zone === undefined) delete process.env['TZ']
  else process.env['TZ'] = zone
})

describe("the server's day", () => {
  it('is the local one', async () => {
    process.env['TZ'] = 'America/Los_Angeles'
    // Sunday, December 27, 2026, 5 pm in Los Angeles, Monday in UTC
    const h = await connect({ now: () => Date.UTC(2026, 11, 28, 1, 0) })
    expect(h.ctx.gate.context(undefined, new AbortController().signal).today).toBe('2026-12-27')
  })
})
