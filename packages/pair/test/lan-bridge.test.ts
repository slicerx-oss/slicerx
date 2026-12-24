// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import { describe, expect, it } from 'vitest'
import { serveLanThroughBridge, type LanBridge } from '../src/lan-bridge'
import type { Pipe } from '../src/transport'
import { fakeLan, pairByLink, world } from './helpers'

/** A bridge whose listener cannot start until `free` is called, and the phones that reach it. */
function fakeBridge() {
  const frameCbs = new Set<(conn: string, frame: string) => void>()
  const closedCbs = new Set<(conn: string) => void>()
  const conns = new Map<string, Pipe>()
  let taken = true
  const bridge: LanBridge = {
    async listen(enabled) {
      if (enabled && taken) throw new Error('cannot listen on port 47616')
      return { listening: enabled, port: 47616, addresses: ['192.168.1.20'] }
    },
    send: async (conn, frame) => conns.get(conn)?.send(frame),
    close: async (conn) => conns.get(conn)?.close(),
    onFrame: (cb) => (frameCbs.add(cb), () => frameCbs.delete(cb)),
    onClosed: (cb) => (closedCbs.add(cb), () => closedCbs.delete(cb)),
  }
  const lan = fakeLan((pipe) => {
    const conn = `c${conns.size + 1}`
    conns.set(conn, pipe)
    pipe.onFrame((f) => {
      for (const cb of [...frameCbs]) cb(conn, f)
    })
    pipe.onClose(() => {
      for (const cb of [...closedCbs]) cb(conn)
    })
  })
  return { bridge, lan, frameCbs, closedCbs, free: () => (taken = false) }
}

describe('phones through a LAN bridge', () => {
  it('pairs after a first start that failed', async () => {
    const w = await world()
    const b = fakeBridge()
    await expect(serveLanThroughBridge(w.host, b.bridge)).rejects.toThrow('cannot listen on port 47616')
    const left = b.frameCbs.size + b.closedCbs.size
    b.free()
    const lan = await serveLanThroughBridge(w.host, b.bridge)
    const { phoneResult, hostResult } = await pairByLink(w, w.phone('Pocket', { socket: b.lan }))
    expect(phoneResult).toMatchObject({ ok: true })
    expect(hostResult).toMatchObject({ ok: true })
    expect(left).toBe(0)
    await lan.stop()
  })
})
