// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The custom elements on a page that moves them around and changes their attributes.
import type { Viewport as Handle, ViewportPlate } from '@slicerx/viewport'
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

const settle = () => act(async () => new Promise((r) => setTimeout(r, 0)))

/** A binary STL of one triangle. */
function stl(): ArrayBuffer {
  const v = new DataView(new ArrayBuffer(134))
  v.setUint32(80, 1, true)
  ;[0, 0, 0, 10, 0, 0, 0, 10, 0].forEach((n, i) => v.setFloat32(96 + i * 4, n, true))
  return v.buffer as ArrayBuffer
}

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

describe('the src of <sx-viewport>', () => {
  type El = HTMLElement & { plate: ViewportPlate | null }

  it('ends on the last one set, when an earlier one loads later', async () => {
    const answers = new Map<string, (r: Response) => void>()
    vi.stubGlobal('fetch', (url: string) => new Promise<Response>((r) => answers.set(url.split('/').pop()!, r)))
    const el = document.createElement('sx-viewport') as El
    await act(async () => document.body.append(el))
    el.setAttribute('src', '/big.stl')
    el.setAttribute('src', '/small.stl')
    answers.get('small.stl')!(new Response(stl()))
    await settle()
    expect(el.plate?.objects[0]?.name).toMatch(/small/)
    answers.get('big.stl')!(new Response(stl()))
    await settle()
    expect(el.plate?.objects[0]?.name).toMatch(/small/)
  })

  it('loads again when the same one is set after a failure', async () => {
    const fetch = vi.fn(async () => new Response(stl())).mockRejectedValueOnce(new TypeError('Failed to fetch'))
    vi.stubGlobal('fetch', fetch)
    const el = document.createElement('sx-viewport') as El
    const errors: unknown[] = []
    el.addEventListener('error', (e) => errors.push((e as CustomEvent).detail))
    await act(async () => document.body.append(el))
    el.setAttribute('src', '/part.stl')
    await settle()
    expect(errors).toEqual(['Failed to fetch'])
    el.setAttribute('src', '/part.stl')
    await settle()
    expect(fetch).toHaveBeenCalledTimes(2)
    expect(el.plate?.objects[0]?.name).toMatch(/part/)
  })
})

describe('the edition-src of an element', () => {
  it('loads again when the same one is set after a failure', async () => {
    const fetch = vi.fn(async () => new Response('{}')).mockResolvedValueOnce(new Response('nope', { status: 503 }))
    vi.stubGlobal('fetch', fetch)
    const el = document.createElement('sx-settings-panel')
    await act(async () => document.body.append(el))
    el.setAttribute('edition-src', '/retry/edition.json')
    await settle()
    el.setAttribute('edition-src', '/retry/edition.json')
    await settle()
    expect(fetch).toHaveBeenCalledTimes(2)
  })

  it('drops the edition in use when the attribute is removed after a later one failed', async () => {
    const edition = { brand: { theme: {} } }
    vi.stubGlobal('fetch', async (url: string) => (url.endsWith('/good.json') ? new Response(JSON.stringify(edition)) : new Response('nope', { status: 503 })))
    const el = document.createElement('sx-settings-panel') as HTMLElement & { edition: unknown }
    await act(async () => document.body.append(el))
    el.setAttribute('edition-src', '/drop/good.json')
    await settle()
    expect(el.edition).toEqual(edition)
    el.setAttribute('edition-src', '/drop/bad.json')
    await settle()
    await act(async () => el.removeAttribute('edition-src'))
    expect(el.edition).toBeNull()
  })
})
