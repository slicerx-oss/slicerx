// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import { act, render } from '@testing-library/react-native'
import AccountRoute from '../../app/(tabs)/account'
import { get, set } from '../state/store'
import type { AccountScreenProps } from './account-screen'

const mockRequest = jest.fn<Promise<'granted' | 'denied'>, []>()
const mockScreen: { props: AccountScreenProps | null } = { props: null }
jest.mock('../notify/notifier', () => ({ requestNotifyPermission: () => mockRequest() }))
jest.mock('../pair', () => ({ usePairedHosts: () => [] }))
jest.mock('../data/provider', () => ({ usePocketHost: () => ({ account: { mode: 'offline', signInMethods: () => [] } }) }))
jest.mock('../data/queries', () => ({ useSession: () => ({ data: null }) }))
jest.mock('../data/account', () => ({ useAccountData: () => ({}) }))
jest.mock('expo-router', () => ({ router: { push: jest.fn() } }))
jest.mock('./account-screen', () => ({
  AccountScreen: (p: never) => {
    mockScreen.props = p
    return null
  },
}))

const ON = { printDone: true, printFailed: true, attention: true, approvals: true }
beforeEach(() => mockRequest.mockReset())

/** Changes one switch, then answers the system dialog. The provider registers the phone again on each new `notify` value. */
async function change(answer: 'granted' | 'denied', push: ReturnType<typeof get>['push']) {
  set({ notify: ON, push })
  let settle: (p: 'granted' | 'denied') => void = () => undefined
  mockRequest.mockReturnValue(new Promise((r) => (settle = r)))
  await render(<AccountRoute />)
  await act(async () => mockScreen.props?.onNotificationsChange({ ...ON, printDone: false }))
  const changed = get().notify
  await act(async () => settle(answer))
  expect(get().notify).toEqual({ ...ON, printDone: false })
  return get().notify !== changed
}

const blocked = { kind: 'unsupported', reason: 'Notifications are off for this app' } as const

it('registers the phone again once the person allows notifications', async () => {
  expect(await change('granted', blocked)).toBe(true)
})

it('does nothing more when they are refused, or were allowed before', async () => {
  expect(await change('denied', blocked)).toBe(false)
  expect(await change('granted', { kind: 'on', hostName: 'Studio Mac' })).toBe(false)
})
