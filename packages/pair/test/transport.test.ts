// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import { describe, expect, it } from 'vitest'
import { connectRelay, relayPipe, type SocketLike } from '../src/transport'

/** A socket that opens at once and that the test closes by hand. */
function fakeSocket() {
  const listeners = new Map<string, ((ev: { data: unknown }) => void)[]>()
  const fire = (type: string) => {
    for (const cb of listeners.get(type) ?? []) cb({ data: undefined })
  }
  let state = 1
  const socket: SocketLike = {
    get readyState() {
      return state
    },
    send: () => {},
    close: () => {},
    addEventListener: ((type: string, cb: (ev: { data: unknown }) => void) => {
      listeners.set(type, [...(listeners.get(type) ?? []), cb])
    }) as SocketLike['addEventListener'],
  }
  queueMicrotask(() => fire('open'))
  return {
    socket,
    drop: () => {
      state = 3
      fire('close')
    },
  }
}

describe('relay connections', () => {
  it('closes its pipes when the socket drops', async () => {
    const s = fakeSocket()
    const relay = await connectRelay({ url: 'wss://relay.example.test/v1', socket: () => s.socket })
    const pipe = relayPipe(relay, 'mine', 'peer')
    const done = relayPipe(relay, 'mine-2', 'peer')
    const closed: string[] = []
    pipe.onClose(() => closed.push('pipe'))
    done.onClose(() => closed.push('done'))
    done.close()
    expect(closed).toEqual(['done'])
    s.drop()
    expect(closed).toEqual(['done', 'pipe'])
  })
})
