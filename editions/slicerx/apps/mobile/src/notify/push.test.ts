// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import { syncPush, type PushRegistrar } from './push'

jest.mock('expo-constants', () => ({ __esModule: true, default: { expoConfig: { extra: { eas: { projectId: 'project-1' } } } } }))
jest.mock('expo-notifications', () => ({
  setNotificationHandler: jest.fn(),
  getPermissionsAsync: async () => ({ granted: true, canAskAgain: true }),
  getExpoPushTokenAsync: async () => ({ data: 'ExponentPushToken[x]' }),
}))

const ON = { printDone: true, printFailed: true, attention: true, approvals: true }
const OFF = { printDone: false, printFailed: false, attention: false, approvals: false }

const registrar = () => ({ register: jest.fn(async () => undefined), unregister: jest.fn(async () => undefined) }) satisfies PushRegistrar

it('alerts turned off while the computer is out of reach: its registration goes at the next connection', async () => {
  const away = await syncPush(null, null, OFF, null)
  expect(away.state).toEqual({ kind: 'off' })
  const hub = registrar()
  const back = await syncPush(hub, 'Studio Mac', OFF, away.last)
  expect(hub.unregister).toHaveBeenCalledWith('ExponentPushToken[x]')
  expect(back).toEqual({ state: { kind: 'off' }, last: null })
})

it('a removal that did not reach the computer goes out on its next connection', async () => {
  const first = registrar()
  const on = await syncPush(first, 'Studio Mac', ON, null)
  first.unregister.mockRejectedValueOnce(new Error('The connection closed'))
  const missed = await syncPush(first, 'Studio Mac', OFF, on.last)
  expect(missed.state).toEqual({ kind: 'off' })
  const second = registrar()
  await syncPush(second, 'Studio Mac', OFF, missed.last)
  expect(second.unregister).toHaveBeenCalledWith('ExponentPushToken[x]')
})
