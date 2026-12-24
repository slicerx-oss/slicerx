// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The phone's connections to its computers, against a stand-in for the pairing client.
import type { ApprovalView, HostConnection } from '@slicerx/pair'
import { AppState } from 'react-native'
import type { PocketHost } from '../host'
import { pairService, type ComputerApproval } from './service'

const mockConnect = jest.fn<Promise<HostConnection>, [string]>()
const mockConnectRelay = jest.fn()
let mockPaired = ['pc-1']
const mockClient: { opts: { openRelay(url: string): Promise<unknown> } | null } = { opts: null }
jest.mock('@slicerx/pair', () => ({
  ensureIdentity: async () => ({}),
  relayTokenSource: () => async () => null,
  createPairedPrinterHost: () => ({ ownsSettled: async () => false }),
  connectRelay: (o: unknown) => mockConnectRelay(o),
  createPairClient: (o: never) => {
    mockClient.opts = o
    return {
      hosts: async () => mockPaired.map((pairingId) => ({ pairingId, hostId: `h-${pairingId}`, name: 'Studio Mac', platform: 'desktop', createdAt: 1, rights: { request: true, approve: true, introduce: false } })),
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

function fakeConn(approvals: ApprovalView[] = [], via: 'lan' | 'relay' = 'lan') {
  const closes = new Set<() => void>()
  const conn = {
    via,
    info: { identity: { name: 'Studio Mac' }, slicing: [], rights: { request: true, approve: true, introduce: false } },
    onClose: (cb: () => void) => closes.add(cb),
    on: () => () => undefined,
    approvals: jest.fn(async () => approvals),
    approve: jest.fn(async () => undefined),
    deny: jest.fn(async () => undefined),
  }
  return { conn: conn as unknown as HostConnection & typeof conn, drop: () => closes.forEach((cb) => cb()) }
}

const view = (id: string, action = 'printer.start') => ({ request: { id, actions: [{ action }] }, source: 'pilot' }) as unknown as ApprovalView
const settle = () => jest.advanceTimersByTimeAsync(0)

let appState: ((s: string) => void) | undefined
beforeEach(() => {
  jest.useFakeTimers()
  mockPaired = ['pc-1']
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

it('connects again by itself after the connection drops', async () => {
  const first = fakeConn()
  mockConnect.mockResolvedValueOnce(first.conn).mockResolvedValue(fakeConn().conn)
  const svc = await pairService(pocket())
  await settle()
  expect(svc.hosts()[0]?.online).toBe(true)
  first.drop()
  expect(svc.hosts()[0]?.online).toBe(false)
  await jest.advanceTimersByTimeAsync(2000)
  expect(mockConnect).toHaveBeenCalledTimes(2)
  expect(svc.hosts()[0]?.online).toBe(true)
  // Connected, it leaves the computer alone.
  await jest.advanceTimersByTimeAsync(600_000)
  expect(mockConnect).toHaveBeenCalledTimes(2)
})

it('connects again soon after a drop, also while another computer has been off for long', async () => {
  mockPaired = ['pc-1', 'pc-off']
  const first = fakeConn()
  let up = first
  mockConnect.mockImplementation(async (id) => {
    if (id === 'pc-off') throw new Error('The host is not reachable')
    return up.conn
  })
  const svc = await pairService(pocket())
  await jest.advanceTimersByTimeAsync(600_000)
  const online = () => svc.hosts().find((h) => h.host.pairingId === 'pc-1')?.online
  expect(online()).toBe(true)
  up = fakeConn()
  first.drop()
  expect(online()).toBe(false)
  await jest.advanceTimersByTimeAsync(2000)
  expect(online()).toBe(true)
})

it('keeps trying a computer that is not up yet, less often each time, and at once when the app returns to the screen', async () => {
  mockConnect.mockRejectedValue(new Error('The host is not reachable'))
  const svc = await pairService(pocket())
  await jest.advanceTimersByTimeAsync(600_000)
  const tries = mockConnect.mock.calls.length
  expect(tries).toBeGreaterThan(8)
  expect(tries).toBeLessThan(20)
  mockConnect.mockResolvedValue(fakeConn().conn)
  appState?.('active')
  await settle()
  expect(svc.hosts()[0]?.online).toBe(true)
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

it('shows a request raised before the phone connected, once', async () => {
  const first = fakeConn([view('r-1')])
  const second = fakeConn([view('r-1'), view('r-2')])
  mockConnect.mockResolvedValueOnce(first.conn).mockResolvedValue(second.conn)
  const svc = await pairService(pocket())
  const got: ComputerApproval[] = []
  svc.onApproval((a) => got.push(a))
  await settle()
  expect(got.map((a) => a.view.request.id)).toEqual(['r-1'])
  first.drop()
  await svc.refresh()
  await settle()
  expect(got.map((a) => a.view.request.id)).toEqual(['r-1', 'r-2'])
  // The first card is still on screen: its answer goes over the connection the phone has now.
  await got[0]?.decide('approve')
  expect(second.conn.approve).toHaveBeenCalledTimes(1)
  expect(first.conn.approve).not.toHaveBeenCalled()
})

it('a card that came at home does not approve a start over the relay, but still denies it and still stops a print', async () => {
  const home = fakeConn([view('start'), view('stop', 'printer.cancel')])
  const away = fakeConn([], 'relay')
  mockConnect.mockResolvedValueOnce(home.conn).mockResolvedValue(away.conn)
  const svc = await pairService(pocket())
  const got: ComputerApproval[] = []
  svc.onApproval((a) => got.push(a))
  await settle()
  home.drop()
  await expect(got[0]?.decide('approve')).rejects.toThrow('Approve this at home')
  expect(away.conn.approve).not.toHaveBeenCalled()
  await got[0]?.decide('deny')
  expect(away.conn.deny).toHaveBeenCalledTimes(1)
  await got[1]?.decide('approve')
  expect(away.conn.approve).toHaveBeenCalledTimes(1)
})
