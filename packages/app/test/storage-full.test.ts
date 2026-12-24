// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Storage that fills up while a write commits aborts the transaction: IndexedDB then sends only "abort", with no
// "error" before it. The write has to fail there, or whatever waits for it waits forever.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { Host } from '@slicerx/contracts'
import { indexedDbStore, type UserPreset } from '../src/presets/store'
import { indexedDbSnapshots, keepBeforeOpen, setSnapshotStore } from '../src/project/autosave'
import { answerUnsaved, markClean, startDirtyTracking } from '../src/project/unsaved'
import { get, set, type PlateEntry } from '../src/state/store'

vi.mock('../src/export/actions', () => ({ sx3mfBytes: async () => new Uint8Array([1]) }))

const full = Object.assign(new Error('The quota has been exceeded.'), { name: 'QuotaExceededError' })

/** An IndexedDB whose requests succeed and whose commits run out of room. */
const fullDisk = {
  open: () => {
    const request = () => {
      const r: { result?: unknown; onsuccess?: () => void } = {}
      queueMicrotask(() => r.onsuccess?.())
      return r
    }
    const db = {
      close: () => undefined,
      transaction: () => {
        const tx: { error: Error | null; onabort?: () => void; objectStore: () => unknown } = { error: null, objectStore: () => ({ put: request, delete: request, get: request, getAll: request }) }
        setTimeout(() => {
          tx.error = full
          tx.onabort?.()
        }, 0)
        return tx
      },
    }
    const req: { result: unknown; onsuccess?: () => void } = { result: db }
    queueMicrotask(() => req.onsuccess?.())
    return req
  },
}

const settled = (p: Promise<unknown>) => Promise.race([p.then(() => 'stored', (e: Error) => e.name), new Promise((r) => setTimeout(() => r('still waiting'), 300))])

describe('a write that runs out of storage as it commits', () => {
  beforeEach(() => vi.stubGlobal('indexedDB', fullDisk))
  afterEach(() => {
    vi.unstubAllGlobals()
    setSnapshotStore(null)
  })

  it('fails for a project and for a preset', async () => {
    const snap = { id: 'recent:a.sx3mf', name: 'a.sx3mf', savedAt: 1, objects: 1, data: new Uint8Array([1]) }
    expect(await settled(indexedDbSnapshots().put(snap))).toBe('QuotaExceededError')
    expect(await settled(indexedDbSnapshots().removeIf('autosave', () => true))).toBe('QuotaExceededError')
    expect(await settled(indexedDbStore().put({ id: 'p' } as UserPreset))).toBe('QuotaExceededError')
  })

  it('makes an open over unsaved work ask to save or discard it', async () => {
    setSnapshotStore(indexedDbSnapshots())
    startDirtyTracking()
    const part = { id: 'a', name: 'a', handle: { id: 'a', name: 'a', parts: [] }, parts: [], colors: [], transform: [] } as unknown as PlateEntry
    set({ plate: [part], unsavedPrompt: null })
    const open = keepBeforeOpen({} as Host, 'open another design')
    await vi.waitFor(() => expect(get().unsavedPrompt).toEqual({ what: 'open another design' }))
    await answerUnsaved(false)
    expect(await open).toBe(false)
    markClean()
  })
})
