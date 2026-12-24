// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import type { PocketHost } from '../host'
import { reachComputers } from './index'

const mockSvc = { hosts: jest.fn(), refresh: jest.fn() }
jest.mock('@slicerx/pair', () => ({ PairError: class PairError extends Error {} }))
jest.mock('expo-camera', () => ({ useCameraPermissions: () => [null, jest.fn()] }))
jest.mock('../data/provider', () => ({ usePocketHost: () => ({}) }))
jest.mock('./service', () => ({ pairService: async () => mockSvc }))

/** Whether a pull to refresh is still waiting while one computer does not answer. */
async function waits(online: boolean[]): Promise<boolean> {
  mockSvc.hosts.mockReturnValue(online.map((o) => ({ online: o })))
  mockSvc.refresh.mockReturnValue(new Promise(() => undefined))
  let done = false
  void reachComputers({} as PocketHost).then(() => (done = true))
  await new Promise((r) => setTimeout(r, 0))
  expect(mockSvc.refresh).toHaveBeenCalled()
  return !done
}

it('waits for a computer only while none is connected', async () => {
  expect(await waits([false])).toBe(true)
  expect(await waits([true, false])).toBe(false)
})
