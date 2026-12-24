// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import { AppState, type AppStateStatus } from 'react-native'
import type { PocketHost } from '../host'
import { pairService, type PairService } from './service'

const mockHost = { pairingId: 'p1', hostId: 'h1', name: 'Studio Mac', createdAt: 1, rights: { request: true, approve: true } }
const mockClient = { hosts: () => Promise.resolve([mockHost]), onHostsChanged: jest.fn(), setAccount: jest.fn(), connect: jest.fn() }
// The real package pulls in ESM-only crypto that jest does not load.
jest.mock('@slicerx/pair', () => ({ ensureIdentity: () => Promise.resolve({}), createPairClient: () => mockClient }))
jest.mock('./storage', () => ({ secureIdentityStore: {}, securePairingStore: () => ({}) }))

/** Connections the client handed out, each with the way its socket drops. */
const drops: (() => void)[] = []
const open = () => {
  const cbs: (() => void)[] = []
  drops.push(() => cbs.forEach((cb) => cb()))
  return Promise.resolve({ info: { identity: { name: 'Studio Mac' }, rights: mockHost.rights, slicing: ['host'] }, on: jest.fn(), approvals: () => Promise.resolve([]), onClose: (cb: () => void) => cbs.push(cb) })
}
const pocket = () =>
  ({
    edition: { backend: { relay: null, supabase: null }, features: { phonePairing: true } },
    account: { session: () => Promise.resolve(null), onSessionChange: jest.fn() },
  }) as unknown as PocketHost

let appState: (s: AppStateStatus) => void = () => undefined
let svc: PairService
const online = () => svc.hosts().map((h) => h.online)

beforeEach(async () => {
  jest.useFakeTimers()
  drops.length = 0
  mockClient.connect.mockReset().mockImplementation(open)
  jest.spyOn(AppState, 'addEventListener').mockImplementation((_type, cb) => {
    appState = cb as typeof appState
    return { remove: jest.fn() }
  })
  svc = await pairService(pocket())
  await jest.advanceTimersByTimeAsync(0)
})
afterEach(() => {
  jest.useRealTimers()
  jest.restoreAllMocks()
})

it('connects again by itself after the connection dropped', async () => {
  expect(online()).toEqual([true])
  drops[0]?.()
  expect(online()).toEqual([false])
  await jest.advanceTimersByTimeAsync(5000)
  expect(online()).toEqual([true])
  expect(mockClient.connect).toHaveBeenCalledTimes(2)
})

it('tries an unreachable computer once, and again when the app comes back to the front', async () => {
  mockClient.connect.mockImplementation(() => Promise.reject(new Error('not reachable')))
  drops[0]?.()
  await jest.advanceTimersByTimeAsync(60_000)
  expect(online()).toEqual([false])
  expect(mockClient.connect).toHaveBeenCalledTimes(2)
  mockClient.connect.mockImplementation(open)
  appState('background')
  await jest.advanceTimersByTimeAsync(0)
  expect(online()).toEqual([false])
  appState('active')
  await jest.advanceTimersByTimeAsync(0)
  expect(online()).toEqual([true])
})
