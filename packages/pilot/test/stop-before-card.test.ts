// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Stop pressed while a step is still getting its card, question or sheet ready: the run ends at once, and nothing is left
// waiting for an answer nobody can give.
import { DEFAULT_POLICY, type ApprovalHost, type LlmTransport, type PilotEvent, type PrinterHost } from '@slicerx/contracts'
import { describe, expect, it, vi } from 'vitest'
import { z } from 'zod'
import { createPilot, createScriptedClient, DEFAULT_CONFIG, defineTool, type ToolContext } from '../src/index'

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

/** A step with a wait the test ends: `prepare` runs before its card (`approval`) or inside it (`run`). */
function setup(where: 'approval' | 'register' | 'run', then: (ctx: ToolContext) => Promise<unknown> = async () => undefined) {
  let release: () => void = () => {}
  const calls: string[] = []
  const wait = (at: typeof where) => (at === where ? new Promise<void>((r) => ((release = r), calls.push('waiting'))) : Promise.resolve())
  const tool = defineTool<Record<string, never>>({
    name: 'test.send',
    version: '1',
    description: 'A step that takes a while to get ready',
    source: 'skill',
    permission: where === 'run' ? 'read' : 'start',
    input: z.object({}),
    async approval() {
      await wait('approval')
      return { title: 'Send it?', lines: [], actions: [] }
    },
    async run(_i, ctx) {
      await wait('run')
      await then(ctx)
      calls.push('ran')
      return { summary: 'Sent' }
    },
  })
  const approvals = {
    register: async () => {
      calls.push('register')
      await wait('register')
    },
    deny: async () => void calls.push('deny'),
  } as unknown as ApprovalHost
  const pilot = createPilot({
    host: { printers: { list: async () => [], plugins: async () => [] } as unknown as PrinterHost, approvals, llm: {} as LlmTransport },
    config: DEFAULT_CONFIG,
    policy: DEFAULT_POLICY,
    client: createScriptedClient([{ calls: [{ name: 'test.send', args: {} }] }, { text: 'never' }], { chunk: false }),
    builtins: false,
    tools: [tool] as never[],
  })
  return { pilot, calls, release: () => release() }
}

async function stopWhileWaiting(t: ReturnType<typeof setup>) {
  const stop = new AbortController()
  const run = start(t.pilot.run('s', 'send it', { signal: stop.signal }))
  await until(() => t.calls.includes('waiting'))
  stop.abort()
  t.release()
  await until(() => types(run.events, 'done').length === 1)
  await run.ended
  expect(types(run.events, 'done')).toMatchObject([{ stopReason: 'canceled' }])
  expect(t.pilot.waiting!()).toBe(false)
  expect(t.calls).not.toContain('ran')
  return run.events
}

describe('Stop before the card is out', () => {
  it('ends the run while the card is being made, with no card and nothing registered', async () => {
    const t = setup('approval')
    expect(types(await stopWhileWaiting(t), 'approval_request')).toEqual([])
    expect(t.calls).toEqual(['waiting'])
  })

  it('turns the request down when Stop comes while it is registered', async () => {
    const t = setup('register')
    expect(types(await stopWhileWaiting(t), 'approval_request')).toEqual([])
    expect(t.calls).toEqual(['register', 'waiting', 'deny'])
  })

  it('asks no question and shows no sheet after Stop', async () => {
    const ask = setup('run', (ctx) => ctx.ask!({ title: 'Which one?', question: 'Which one?', choices: [{ id: 'a', label: 'A' }] }))
    expect(types(await stopWhileWaiting(ask), 'ask')).toEqual([])
    const sheet = setup('run', (ctx) => ctx.sheet!({ title: 'Sizes', dims: [], fits: true } as never))
    expect(types(await stopWhileWaiting(sheet), 'sheet')).toEqual([])
  })
})
