// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// How much the Vault's front page asks the store for: one session subscription however many cards show, and each row
// read once. The real store client runs against a stand-in for the project's REST API that counts requests.
import { act, cleanup, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { createElement, StrictMode } from 'react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { Host, StoreClient } from '@slicerx/contracts'
import { createStore } from '@slicerx/store'
import { HostContext } from '../src/host'
import { DEFAULT_FILTER, setLibraryFilter } from '../src/features/store/filter'
import { Library } from '../src/features/store/library'
import { resetSheets } from '../src/features/store/sheets'

afterEach(() => {
  cleanup()
  resetSheets()
  setLibraryFilter({ ...DEFAULT_FILTER })
})

const uuid = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`
const ME = uuid(1)
const at = '2026-10-01T00:00:00Z'
const creator = { id: uuid(2), owner_id: ME, handle: 'marrow', display_name: 'Marrow', tagline: null, bio: null, location: null, logo_url: null, status: 'active', trusted: false, created_at: at }
const listings = Array.from({ length: 12 }, (_, i) => ({ id: uuid(100 + i), creator_id: creator.id, slug: `design-${i}`, title: `Design ${i}`, description: null, license: 'cc-by', status: 'approved', tags: [], cover_url: null, review_note: null, reviewed_by: null, reviewed_at: null, published_at: at, created_at: at }))
const scored = listings.map((l, i) => ({ listing_id: l.id, score: 12 - i }))
const RELATIONS: Record<string, Record<string, unknown>[]> = {
  profiles: [{ id: ME, handle: 'marrow', display_name: 'Marrow', avatar_url: null, role: 'member', banned_at: null, ban_reason: null }],
  creators: [creator],
  listings,
  library_listings: listings,
  'rpc/trending_listings': scored,
  'rpc/recommended_listings': scored,
}

const encode = (o: object) => btoa(JSON.stringify(o)).replace(/=+$/, '')

/** The Vault's front page over a counting REST stand-in. With `sessionFails` the account cannot be read. */
function open(o: { signedIn: boolean; sessionFails?: boolean; strict?: boolean }) {
  const asked: string[] = []
  const reply = (body: unknown) => new Response(JSON.stringify(body), { headers: { 'content-type': 'application/json' } })
  const fetch = vi.fn(async (input: RequestInfo | URL) => {
    const url = new URL(input instanceof Request ? input.url : String(input))
    const relation = url.pathname.replace('/rest/v1/', '')
    asked.push(relation)
    return reply(RELATIONS[relation] ?? [])
  })
  const expires = Math.floor(Date.now() / 1000) + 3600
  const user = { id: ME, email: 'marrow@example.org', aud: 'authenticated', role: 'authenticated', app_metadata: {}, user_metadata: {}, created_at: at }
  const session = { access_token: `${encode({ alg: 'HS256', typ: 'JWT' })}.${encode({ sub: ME, exp: expires })}.c2ln`, refresh_token: 'r', token_type: 'bearer', expires_in: 3600, expires_at: expires, user }
  const kept = new Map<string, string>(o.signedIn ? [['sx-auth', JSON.stringify(session)]] : [])
  const storage = { getItem: async (k: string) => kept.get(k) ?? null, setItem: async (k: string, v: string) => void kept.set(k, v), removeItem: async (k: string) => void kept.delete(k) }
  const base = createStore({ url: 'https://vault.example.org', anonKey: 'anon', fetch, auth: { redirectUrl: () => 'https://vault.example.org/auth/callback', storage } })
  let live = 0
  const onSessionChange = vi.fn((cb: Parameters<StoreClient['onSessionChange']>[0]) => {
    live++
    const off = base.onSessionChange(cb)
    return () => {
      live--
      off()
    }
  })
  const down = { session: async () => Promise.reject(new Error('down')), onSessionChange: () => () => undefined }
  const store: StoreClient = { ...base, onSessionChange, ...(o.sessionFails ? down : {}) }
  const host = { kind: 'desktop', capabilities: { secureStorage: false }, store } as unknown as Host
  const page = createElement(QueryClientProvider, { client: new QueryClient() }, createElement(HostContext.Provider, { value: host }, createElement(Library)))
  const view = render(o.strict ? createElement(StrictMode, null, page) : page)
  const of = (...relations: string[]) => asked.filter((r) => relations.includes(r)).length
  return { asked, of, view, store, onSessionChange, live: () => live }
}

/** Waits until the page has asked for nothing for a while. */
async function quiet(asked: string[]): Promise<void> {
  let seen = -1
  while (seen !== asked.length) {
    seen = asked.length
    await act(async () => new Promise((r) => setTimeout(r, 150)))
  }
}

const cards = () => screen.queryAllByTestId('vault-card').map((c) => c.getAttribute('data-listing'))
const comeBack = () => act(async () => void document.dispatchEvent(new Event('visibilitychange', { bubbles: true })))

describe('what the Vault asks for', () => {
  it('has one session subscription, and lets go of it with the page', async () => {
    const v = open({ signedIn: true })
    await waitFor(() => expect(cards().length).toBeGreaterThan(40))
    await quiet(v.asked)
    const opened = v.asked.length
    await comeBack()
    await quiet(v.asked)
    expect(v.onSessionChange).toHaveBeenCalledTimes(1)
    expect(v.asked.length - opened).toBeLessThanOrEqual(4)
    expect(v.live()).toBe(1)
    v.view.unmount()
    expect(v.live()).toBe(0)
    const left = v.asked.length
    await comeBack()
    await quiet(v.asked)
    expect(v.asked.length).toBe(left)
  })

  it('keeps one live subscription through a strict mode remount', async () => {
    const v = open({ signedIn: true, strict: true })
    await waitFor(() => expect(cards().length).toBeGreaterThan(40))
    expect(v.live()).toBe(1)
    v.view.unmount()
    expect(v.live()).toBe(0)
  })

  it('reads each row once for a signed-in person, and shows the same designs in the same order', async () => {
    const v = open({ signedIn: true })
    await waitFor(() => expect(cards().length).toBeGreaterThan(40))
    await quiet(v.asked)
    // Popular and Recent.
    expect(v.of('library_listings')).toBe(2)
    expect(v.of('rpc/trending_listings')).toBe(1)
    expect(v.of('rpc/recommended_listings')).toBe(1)
    const popular = (await v.store.listListings({ sort: 'popular', limit: 12 })).items
    const recent = (await v.store.listListings({ sort: 'new', limit: 12 })).items
    const trending = await v.store.trending({ days: 7, limit: 12 })
    const liked = await v.store.recommended({ limit: 12 })
    const featured = trending[0]!.listing.id
    const want = [popular, recent, trending, liked].flatMap((r) => r.map((c) => c.listing.id).filter((id) => id !== featured))
    expect(cards()).toEqual(want)
  })

  it('reads the grid once for a signed-in person', async () => {
    setLibraryFilter({ view: 'grid' })
    const v = open({ signedIn: true })
    await waitFor(() => expect(cards()).toHaveLength(12))
    await quiet(v.asked)
    expect(v.of('library_listings')).toBe(1)
  })

  it('reads each row once for a visitor, without asking for an account', async () => {
    const v = open({ signedIn: false })
    await waitFor(() => expect(cards()).toHaveLength(33))
    await quiet(v.asked)
    expect(v.of('library_listings')).toBe(2)
    expect(v.of('rpc/trending_listings')).toBe(1)
    expect(v.of('profiles')).toBe(0)
  })

  it('shows the rows without waiting for the retries of an account that cannot be read', async () => {
    const v = open({ signedIn: true, sessionFails: true })
    // The first retry alone waits a second.
    await waitFor(() => expect(cards().length).toBeGreaterThanOrEqual(33), { timeout: 900 })
    expect(v.of('library_listings')).toBe(2)
  })
})
