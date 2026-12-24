// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import type { PocketHost } from '../host'
import { pairService } from './service'

type OpenRelay = (url: string) => Promise<unknown>
const mockClient = { hosts: () => Promise.resolve([]), onHostsChanged: jest.fn(), setAccount: jest.fn() }
let mockOpenRelay: OpenRelay | undefined
// The real package pulls in ESM-only crypto that jest does not load; the relay here is only its socket.
jest.mock('@slicerx/pair', () => ({
  ensureIdentity: () => Promise.resolve({}),
  createPairClient: (o: { openRelay?: OpenRelay }) => {
    mockOpenRelay = o.openRelay
    return mockClient
  },
  connectRelay: (o: { url: string; socket: (u: string) => unknown }) => Promise.resolve({ ws: o.socket(o.url) }),
}))
jest.mock('./storage', () => ({ secureIdentityStore: {}, securePairingStore: () => ({}) }))

class FakeSocket {
  static opened: FakeSocket[] = []
  private closers: (() => void)[] = []
  constructor(readonly url: string) {
    FakeSocket.opened.push(this)
  }
  addEventListener(type: string, cb: () => void) {
    if (type === 'close') this.closers.push(cb)
  }
  drop() {
    for (const cb of this.closers) cb()
  }
}

const realSocket = global.WebSocket
beforeEach(() => {
  FakeSocket.opened = []
  global.WebSocket = FakeSocket as unknown as typeof WebSocket
})
afterEach(() => {
  global.WebSocket = realSocket
})

const pocket = () =>
  ({
    edition: { backend: { relay: 'https://relay.example.test/v1', supabase: null }, features: { phonePairing: true } },
    account: { session: () => Promise.resolve(null), onSessionChange: jest.fn() },
  }) as unknown as PocketHost

it('opens the relay again after its socket closed, and shares it until then', async () => {
  await pairService(pocket())
  const open = mockOpenRelay as OpenRelay
  const url = 'wss://relay.example.test/v1'
  const first = await open(url)
  expect(await open(url)).toBe(first)
  FakeSocket.opened[0]?.drop()
  const second = await open(url)
  expect(second).not.toBe(first)
  expect(FakeSocket.opened).toHaveLength(2)
  // A late close of the old socket leaves the new one in place.
  FakeSocket.opened[0]?.drop()
  expect(await open(url)).toBe(second)
})
