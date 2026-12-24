// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A message sent after Stop, while a step that does not listen to Stop is still finishing: the chat's history keeps every
// tool call right before its result, which cloud providers require, so the chat goes on.
import { DEFAULT_POLICY, type ApprovalHost, type LlmTransport, type PilotEvent, type PrinterHost } from '@slicerx/contracts'
import { describe, expect, it, vi } from 'vitest'
import { z } from 'zod'
import { evalKb } from '../evals/harness'
import { createCombinedPlanner, createPilot, createScriptedClient, DEFAULT_CONFIG, defineTool } from '../src/index'
import type { LlmMessage } from '../src/provider/types'

const types = (events: PilotEvent[], type: PilotEvent['type']) => events.filter((e) => e.type === type)
const until = (reached: () => boolean) => vi.waitFor(() => expect(reached()).toBe(true), { timeout: 2_000, interval: 1 })

/** Runs in the background, collecting events; `ended` resolves when the run is over. */
function start(it: AsyncIterable<PilotEvent>) {
  const events: PilotEvent[] = []
  const ended = (async () => {
    for await (const e of it) events.push(e)
  })()
  return { events, ended }
}

const settle = async () => {
  for (let i = 0; i < 20; i++) await new Promise<void>((r) => setImmediate(r))
}

function setup(replies: string[]) {
  let release: () => void = () => {}
  let started = false
  const slow = defineTool<Record<string, never>>({
    name: 'slow',
    version: '1',
    description: 'A step that does not listen to Stop',
    source: 'skill',
    permission: 'read',
    input: z.object({}),
    async run() {
      started = true
      await new Promise<void>((r) => (release = r))
      return { summary: 'Slow is done' }
    },
  })
  const seen: LlmMessage[][] = []
  const client = createScriptedClient([{ calls: [{ name: 'slow', args: {} }] }, ...replies.map((text) => (messages: LlmMessage[]) => (seen.push([...messages]), { text }))], { chunk: false })
  const pilot = createPilot({
    host: { printers: { list: async () => [], plugins: async () => [] } as unknown as PrinterHost, approvals: {} as ApprovalHost, llm: {} as LlmTransport },
    config: DEFAULT_CONFIG,
    policy: DEFAULT_POLICY,
    client,
    planner: createCombinedPlanner(evalKb()),
    builtins: false,
    tools: [slow] as never[],
  })
  return { pilot, seen, started: () => started, release: () => release() }
}

/** The calls whose results do not come right after them. */
const unanswered = (messages: LlmMessage[]) =>
  messages.flatMap((m, i) => (m.role === 'assistant' ? (m.toolCalls ?? []).filter((c, k) => (messages[i + 1 + k] as { callId?: string } | undefined)?.callId !== c.id) : []))

describe('a message sent after Stop', () => {
  it('waits for the step still finishing, so its result stays with its call', async () => {
    const t = setup(['Second.', 'Third.'])
    const stop = new AbortController()
    const a = start(t.pilot.run('s', 'first', { signal: stop.signal }))
    await until(t.started)
    stop.abort()
    const b = start(t.pilot.run('s', 'second'))
    await settle()
    t.release()
    await Promise.all([a.ended, b.ended])
    await start(t.pilot.run('s', 'third')).ended
    expect(t.seen).toHaveLength(2)
    expect(t.seen.map(unanswered)).toEqual([[], []])
    expect(types(a.events, 'done')).toMatchObject([{ stopReason: 'canceled' }])
    expect(types(b.events, 'done')).toMatchObject([{ stopReason: 'end' }])
  })

  it('can be stopped while it waits, and the one after it still waits', async () => {
    const t = setup(['Third.'])
    const stops = [new AbortController(), new AbortController()]
    const a = start(t.pilot.run('s', 'first', { signal: stops[0]!.signal }))
    await until(t.started)
    stops[0]!.abort()
    const b = start(t.pilot.run('s', 'second', { signal: stops[1]!.signal }))
    await settle()
    stops[1]!.abort()
    await until(() => types(b.events, 'done').length === 1)
    expect(types(b.events, 'done')).toMatchObject([{ stopReason: 'canceled' }])
    const c = start(t.pilot.run('s', 'third'))
    await settle()
    expect(t.seen).toEqual([])
    t.release()
    await Promise.all([a.ended, b.ended, c.ended])
    expect(t.seen.map(unanswered)).toEqual([[]])
  })

  it('can be held while it waits, and goes on when let go', async () => {
    const t = setup(['Second.'])
    const stop = new AbortController()
    const a = start(t.pilot.run('s', 'first', { signal: stop.signal }))
    await until(t.started)
    stop.abort()
    const b = start(t.pilot.run('s', 'second'))
    await settle()
    t.pilot.hold!('s', true)
    t.release()
    await a.ended
    await settle()
    expect(t.seen).toEqual([])
    expect(types(b.events, 'held')).toMatchObject([{ on: true }])
    t.pilot.hold!('s', false)
    await b.ended
    expect(t.seen.map(unanswered)).toEqual([[]])
    expect(types(b.events, 'done')).toMatchObject([{ stopReason: 'end' }])
  })

  it('does not start held when the stopped run was held', async () => {
    const t = setup(['Second.'])
    const stop = new AbortController()
    const a = start(t.pilot.run('s', 'first', { signal: stop.signal }))
    await until(t.started)
    t.pilot.hold!('s', true)
    stop.abort()
    const b = start(t.pilot.run('s', 'second'))
    await settle()
    t.release()
    await a.ended
    await until(() => types(b.events, 'done').length === 1)
    expect(types(b.events, 'done')).toMatchObject([{ stopReason: 'end' }])
  })

  it('holds for a machine switch told in the chat too', async () => {
    const t = setup(['Switched.'])
    const stop = new AbortController()
    const a = start(t.pilot.run('s', 'first', { signal: stop.signal }))
    await until(t.started)
    stop.abort()
    const from = { printer: 'bambu_p1s', material: 'pla', nozzle: 0.4 }
    const b = start(t.pilot.switchMachine('s', from, { ...from, material: 'petg' }, { narrate: true }))
    await settle()
    t.release()
    await Promise.all([a.ended, b.ended])
    expect(t.seen.map(unanswered)).toEqual([[]])
  })

  it('leaves another chat alone', async () => {
    const t = setup(['Other.'])
    const stop = new AbortController()
    const a = start(t.pilot.run('s', 'first', { signal: stop.signal }))
    await until(t.started)
    stop.abort()
    await start(t.pilot.run('other', 'hello')).ended
    expect(t.seen).toHaveLength(1)
    t.release()
    await a.ended
  })
})
