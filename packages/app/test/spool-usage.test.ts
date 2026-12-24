// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import type { Host } from '@slicerx/contracts'
import { forgetPending, jobKey, PENDING_MAX_AGE_MS, pendingUses, rememberUse, takePending, usesFor, watchFinishedPrints } from '../src/inventory/usage'
import type { Spool } from '../src/inventory/spools'
import { askApproval, buildApproval, loadSendActions, recordSpoolUse } from '../src/state/actions'
import { get, set } from '../src/state/store'

const spool = (id: number): Spool => ({ id, material: 'PLA', vendor: 'Acme', name: `Red ${id}`, color: '#f00', remainingG: 500, initialG: 1000 })
const store = new Map<string, string>()

beforeEach(() => {
  store.clear()
  vi.stubGlobal('localStorage', { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => void store.set(k, v), removeItem: (k: string) => void store.delete(k) })
})

describe('spool use from a finished print', () => {
  it('adds up per linked spool and skips unlinked slots', () => {
    const uses = usesFor([12.34, 5, 0], [spool(1), spool(2)], { 1: 1 }, [undefined, 2, undefined])
    expect(uses).toEqual([{ spoolId: 1, label: 'Acme Red 1', grams: 12.3 }, { spoolId: 2, label: 'Acme Red 2', grams: 5 }])
    expect(usesFor([0], [spool(1)], { 1: 1 })).toEqual([])
  })

  it('matches the printer job name however the extension is spelled', () => {
    expect(jobKey('Harbor lantern.gcode.3mf')).toBe('harbor lantern')
    rememberUse({ printerId: 'bay', jobName: 'Harbor lantern.gcode', uses: [{ spoolId: 1, label: 'x', grams: 3 }] })
    expect(takePending('bay', 'harbor lantern')?.uses[0]?.grams).toBe(3)
    expect(pendingUses()).toEqual([])
  })

  it('keeps nothing without linked spools, one plate per printer, and drops old ones', () => {
    rememberUse({ printerId: 'bay', jobName: 'a.gcode', uses: [] })
    expect(pendingUses()).toEqual([])
    rememberUse({ printerId: 'bay', jobName: 'a.gcode', uses: [{ spoolId: 1, label: 'x', grams: 1 }] }, 0)
    rememberUse({ printerId: 'bay', jobName: 'b.gcode', uses: [{ spoolId: 1, label: 'x', grams: 2 }] }, 10)
    expect(pendingUses().map((p) => p.jobName)).toEqual(['b.gcode'])
    expect(takePending('bay', 'b.gcode', 10 + PENDING_MAX_AGE_MS + 1)).toBeNull()
  })

  it('records on finished, forgets on failed or canceled, and ignores other printers', () => {
    let cb: ((a: { printerId: string; kind: string; jobName?: string }) => void) | null = null
    const host = { printers: { onAlert: (f: typeof cb) => ((cb = f), () => undefined) } } as unknown as Host
    const record = vi.fn(async () => undefined)
    watchFinishedPrints(host, record)
    rememberUse({ printerId: 'bay', jobName: 'a.gcode', uses: [{ spoolId: 1, label: 'x', grams: 4 }] })
    cb!({ printerId: 'other', kind: 'finished', jobName: 'a.gcode' })
    expect(record).not.toHaveBeenCalled()
    cb!({ printerId: 'bay', kind: 'finished', jobName: 'other job' })
    expect(record).not.toHaveBeenCalled()
    cb!({ printerId: 'bay', kind: 'finished', jobName: 'a' })
    expect(record).toHaveBeenCalledWith(host, [{ spoolId: 1, label: 'x', grams: 4 }])
    expect(pendingUses()).toEqual([])
    rememberUse({ printerId: 'bay', jobName: 'c.gcode', uses: [{ spoolId: 1, label: 'x', grams: 4 }] })
    cb!({ printerId: 'bay', kind: 'canceled', jobName: 'c.gcode' })
    expect(pendingUses()).toEqual([])
    forgetPending('bay')
    expect(watchFinishedPrints({} as Host, record)()).toBeUndefined()
  })
})

describe('the cards of finished prints', () => {
  /** A connected host whose approvals always go through, the alerts it sends and what was subtracted. */
  function connected() {
    let alert: (a: { printerId: string; kind: string; jobName?: string }) => void = () => undefined
    const subtracted: unknown[] = []
    const approvals = { register: vi.fn(async () => undefined), grant: async (id: string) => ({ requestId: id, token: 't', expiresAt: '' }), deny: async () => undefined }
    const callTool = async (_plugin: string, tool: string, input: unknown) => (tool === 'record_usage' ? void subtracted.push(input) : [])
    const host = { printers: { onAlert: (f: typeof alert) => ((alert = f), () => undefined), callTool }, approvals } as unknown as Host
    watchFinishedPrints(host, recordSpoolUse)
    rememberUse({ printerId: 'bay', jobName: 'a.gcode', uses: [{ spoolId: 1, label: 'Acme Red 1', grams: 4 }] })
    rememberUse({ printerId: 'attic', jobName: 'b.gcode', uses: [{ spoolId: 2, label: 'Acme Red 2', grams: 7 }] })
    return { host, approvals, subtracted, finish: (printerId: string) => alert({ printerId, kind: 'finished' }) }
  }
  const lines = () => get().approval?.requests[0]?.lines
  const settle = () => new Promise((r) => setTimeout(r, 50))

  // the cards' module loads on first use, which takes a cold worker longer than the waits below
  beforeAll(async () => void (await loadSendActions()))
  beforeEach(() => set({ approval: null }))

  it('two prints that finish while nobody looks get a card each, one after the other', async () => {
    const { subtracted, finish } = connected()
    finish('bay')
    await vi.waitFor(() => expect(lines()).toEqual(['Acme Red 1: 4.0 g']))
    finish('attic')
    await settle()
    expect(lines()).toEqual(['Acme Red 1: 4.0 g'])
    await get().approval!.approve()
    // the dialog closes in between, so a double click on the first card never approves the second
    expect(get().approval).toBeNull()
    await vi.waitFor(() => expect(lines()).toEqual(['Acme Red 2: 7.0 g']), { timeout: 5000 })
    await get().approval!.approve()
    await vi.waitFor(() => expect(subtracted).toEqual([{ id: 1, grams: 4 }, { id: 2, grams: 7 }]))
    expect(get().approval).toBeNull()
  })

  it('a start card stays until it is answered, and the card that waited has its whole time', async () => {
    const { host, approvals, finish } = connected()
    const request = await buildApproval({ tool: 'printer.start', permission: 'start', title: 'Start a plate?', lines: ['Bay 1'], actions: [] })
    const start = askApproval(host.approvals!, request)
    finish('bay')
    await settle()
    expect(get().approval?.requests[0]?.title).toBe('Start a plate?')
    vi.useFakeTimers({ toFake: ['Date'], now: Date.now() + 10 * 60_000 })
    try {
      await get().approval!.approve()
      expect(await start).toMatchObject({ requestId: request.id })
      await vi.waitFor(() => expect(lines()).toEqual(['Acme Red 1: 4.0 g']), { timeout: 5000 })
      await get().approval!.approve()
      const last = (approvals.register.mock.calls as unknown as [{ expiresAt: string }][]).at(-1)![0]
      expect(Date.parse(last.expiresAt)).toBeGreaterThan(Date.now())
    } finally {
      vi.useRealTimers()
    }
  })
})
