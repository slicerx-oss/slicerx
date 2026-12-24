// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The custom elements on a page that moves them around and changes their attributes.
import type { Viewport as Handle } from '@slicerx/viewport'
import { act } from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineSlicerXElements } from '../src/elements'

vi.mock('@slicerx/viewport', async (actual) => ({
  ...(await actual<typeof import('@slicerx/viewport')>()),
  createViewport: () => new Proxy({} as Handle, { get: (_, key: string) => (key === 'on' ? () => () => {} : () => undefined) }),
}))

beforeEach(() => {
  ;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true
  defineSlicerXElements()
})
afterEach(async () => {
  await act(async () => document.body.replaceChildren())
  vi.unstubAllGlobals()
})

describe('moving an element', () => {
  for (const [tag, piece] of [
    ['sx-viewport', '.sxe-viewport'],
    ['sx-settings-panel', '.sxe-settings'],
    ['sx-agreement', '.sxe-agreement'],
  ] as const) {
    it(`draws <${tag}> again in its new place, and after it was taken out and put back`, async () => {
      const el = document.createElement(tag)
      const [a, b] = [document.createElement('div'), document.createElement('div')]
      document.body.append(a, b)
      await act(async () => a.append(el))
      expect(el.shadowRoot?.querySelectorAll(piece)).toHaveLength(1)
      // connectedCallback itself: jsdom reports what it throws to the window, where a test does not see it
      const thrown: unknown[] = []
      const onError = (e: ErrorEvent) => void (thrown.push(e.error), e.preventDefault())
      window.addEventListener('error', onError)
      await act(async () => b.append(el))
      expect(thrown).toEqual([])
      expect(el.shadowRoot?.querySelectorAll(piece)).toHaveLength(1)
      await act(async () => el.remove())
      await act(async () => a.append(el))
      window.removeEventListener('error', onError)
      expect(thrown).toEqual([])
      expect(el.shadowRoot?.querySelectorAll(piece)).toHaveLength(1)
      expect(el.shadowRoot?.querySelectorAll('style')).toHaveLength(1)
    })
  }
})
