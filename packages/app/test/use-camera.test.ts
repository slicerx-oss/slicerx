// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Going from one printer's camera to another: what the first one says after the view moved on is not the second one's.
import { act, cleanup, renderHook } from '@testing-library/react'
import { createElement, type ReactNode } from 'react'
import { afterEach, describe, expect, it } from 'vitest'
import type { Host } from '@slicerx/contracts'
import type { CameraSession } from '../src/camera/stream'
import { useCamera } from '../src/camera/use-camera'
import { HostContext } from '../src/host'

/** Cameras whose opening the test settles by printer id. */
function cameras() {
  const opening = new Map<string, { resolve: (s: CameraSession) => void; reject: (e: Error) => void }>()
  const open = ({ id }: { id: string }, { signal }: { signal: AbortSignal }) =>
    new Promise<CameraSession>((resolve, reject) => {
      opening.set(id, { resolve, reject })
      // As the bridge's camera does: an open that is canceled rejects.
      signal.addEventListener('abort', () => reject(new Error('Camera canceled')))
    })
  const host = { printers: { streams: { open } } } as unknown as Host
  const wrapper = ({ children }: { children: ReactNode }) => createElement(HostContext.Provider, { value: host }, children)
  return { opening, wrapper }
}

const session = { media: null, mode: 'live', route: 'lan', supported: ['medium'], quality: 'medium', close: () => undefined } as unknown as CameraSession
const A = { id: 'a', name: 'A' }
const B = { id: 'b', name: 'B' }

describe('a camera view', () => {
  afterEach(() => cleanup())

  it('shows the next printer without the canceled camera of the one before', async () => {
    const { opening, wrapper } = cameras()
    const view = renderHook(({ printer }) => useCamera(printer), { wrapper, initialProps: { printer: A } })
    await act(async () => view.rerender({ printer: B }))
    expect(view.result.current.error).toBe('')
    await act(async () => opening.get('b')!.resolve(session))
    expect(view.result.current).toMatchObject({ error: '', session })
  })

  it('still says why its own camera did not start', async () => {
    const { opening, wrapper } = cameras()
    const view = renderHook(() => useCamera(A), { wrapper })
    await act(async () => opening.get('a')!.reject(new Error('The camera did not answer')))
    expect(view.result.current.error).toBe('The camera did not answer')
  })
})
