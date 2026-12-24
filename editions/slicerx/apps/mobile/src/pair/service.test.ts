// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The phone's connections to its computers, against a stand-in for the pairing client.
import type { ApprovalView, HostConnection } from '@slicerx/pair'
import { AppState } from 'react-native'
import type { PocketHost } from '../host'
import { pairService, type ComputerApproval } from './service'

const mockConnect = jest.fn<Promise<HostConnection>, [string]>()
const mockConnectRelay = jest.fn()
const mockClient: { opts: { openRelay(url: string): Promise<unknown> } | null } = { opts: null }
jest.mock('@slicerx/pair', () => ({
  ensureIdentity: async () => ({}),
  relayTokenSource: () => async () => null,
  createPairedPrinterHost: () => ({ ownsSettled: async () => false }),
  connectRelay: (o: unknown) => mockConnectRelay(o),
  createPairClient: (o: never) => {
    mockClient.opts = o
    return {
      hosts: async () => [{ pairingId: 'pc-1', hostId: 'h-1', name: 'Studio Mac', platform: 'desktop', createdAt: 1, rights: { request: true, approve: true, introduce: false } }],
      connect: (id: string) => mockConnect(id),
      onHostsChanged: () => () => undefined,
      setAccount: () => undefined,
    }
  },
}))
jest.mock('./storage', () => ({ secureIdentityStore: {}, securePairingStore: () => ({}) }))

const pocket = () =>
  ({
    edition: { backend: { relay: 'https://relay.example.test/v1' }, features: { phonePairing: true } },
    account: { session: async () => null, onSessionChange: () => () => undefined },
  }) as unknown as PocketHost

function fakeConn(approvals: ApprovalView[] = []) {
  const closes = new Set<() => void>()
  const conn = {
    via: 'lan',
    info: { identity: { name: 'Studio Mac' }, slicing: [], rights: { request: true, approve: true, introduce: false } },
    onClose: (cb: () => void) => closes.add(cb),
    on: () => () => undefined,
    approvals: jest.fn(async () => approvals),
    approve: jest.fn(async () => undefined),
    deny: jest.fn(async () => undefined),
  }
  return { conn: conn as unknown as HostConnection & typeof conn, drop: () => closes.forEach((cb) => cb()) }
}

const view = (id: string) => ({ request: { id }, source: 'pilot' }) as unknown as ApprovalView
const settle = () => jest.advanceTimersByTimeAsync(0)

let appState: ((s: string) => void) | undefined
beforeEach(() => {
  jest.useFakeTimers()
  mockConnect.mockReset()
  mockConnectRelay.mockReset()
  jest.spyOn(AppState, 'addEventListener').mockImplementation(((_t: string, cb: (s: string) => void) => {
    appState = cb
    return { remove: () => undefined }
  }) as never)
})
afterEach(() => {
  jest.useRealTimers()
  jest.restoreAllMocks()
})

it('opens a new relay connection once the socket of the last one closed', async () => {
  mockConnect.mockRejectedValue(new Error('The host is not reachable'))
  const closes: (() => void)[] = []
  const RealSocket = globalThis.WebSocket
  globalThis.WebSocket = class {
    addEventListener(type: string, cb: () => void) {
      if (type === 'close') closes.push(cb)
    }
  } as never
  try {
    mockConnectRelay.mockImplementation(async (o: { url: string; socket(u: string): unknown }) => ({ ws: o.socket(o.url) }))
    await pairService(pocket())
    const open = () => mockClient.opts!.openRelay('wss://relay.example.test/v1')
    const a = await open()
    expect(await open()).toBe(a)
    closes[0]?.()
    expect(await open()).not.toBe(a)
    // A late word from the old socket leaves the new connection alone.
    closes[0]?.()
    await open()
    expect(mockConnectRelay).toHaveBeenCalledTimes(2)
  } finally {
    globalThis.WebSocket = RealSocket
  }
})
