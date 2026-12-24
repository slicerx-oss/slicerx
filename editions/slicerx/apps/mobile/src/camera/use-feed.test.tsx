// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import { act, renderHook } from '@testing-library/react-native'
import type { CameraFeeds, FeedFrame } from './feed'
import { STALE_AFTER_MS, useFeedFrom } from './use-feed'

jest.mock('../data/provider', () => ({ usePocketHost: () => ({}) }))

function fakeFeeds() {
  let send: (f: FeedFrame) => void = () => undefined
  let end: () => void = () => undefined
  const feeds: CameraFeeds = {
    open: async (_id, { quality }) => ({
      mode: 'live',
      quality,
      onFrame: (cb) => {
        send = cb
        return () => undefined
      },
      onStats: () => () => undefined,
      onEnded: (cb) => {
        end = cb
        return () => undefined
      },
      setQuality: async () => undefined,
      close: () => undefined,
    }),
  }
  return { feeds, send: (f: FeedFrame) => send(f), end: () => end() }
}

beforeEach(() => jest.useFakeTimers())
afterEach(() => jest.useRealTimers())

async function open(f: ReturnType<typeof fakeFeeds>) {
  const hook = await renderHook(() => useFeedFrom(f.feeds, 'bay-1', true, 'low'))
  await act(async () => undefined)
  return hook
}

it('a camera that sends no more pictures turns stale', async () => {
  const f = fakeFeeds()
  const { result } = await open(f)
  await act(async () => f.send({ uri: 'data:image/jpeg;base64,QQ==', at: 1 }))
  expect(result.current.stale).toBe(false)
  await act(async () => jest.advanceTimersByTime(STALE_AFTER_MS.low + 2000))
  expect(result.current.stale).toBe(true)
})

it('a video track is one frame for the whole stream, stale only once the stream ends', async () => {
  const f = fakeFeeds()
  const { result } = await open(f)
  await act(async () => f.send({ uri: '', rtcStream: 'stream-1', at: 1 }))
  await act(async () => jest.advanceTimersByTime(STALE_AFTER_MS.low + 2000))
  expect(result.current.frame?.rtcStream).toBe('stream-1')
  expect(result.current.stale).toBe(false)
  await act(async () => f.end())
  expect(result.current.stale).toBe(true)
})
