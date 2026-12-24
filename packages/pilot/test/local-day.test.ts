// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// "Today" is the day on the person's own calendar, so "tomorrow" and "by Monday" are theirs and not UTC's.
import { DEFAULT_POLICY, type ApprovalHost, type LlmTransport, type PilotEvent, type PrinterHost } from '@slicerx/contracts'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { z } from 'zod'
import { createEvalEnv, createEvalSlicer, evalKb } from '../evals/harness'
import { createEstimate } from '../skills/estimate/index'
import { nowMs, parseDue } from '../skills/fleet_common/index'
import { createSchedule } from '../skills/schedule/index'
import { createShared } from '../src/shared'
import { createPilot, createScriptedClient, DEFAULT_CONFIG, defineTool, parseIntent, type ToolContext } from '../src/index'

const zone = process.env['TZ']
beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date'] })
})
afterEach(() => {
  vi.useRealTimers()
  if (zone === undefined) delete process.env['TZ']
  else process.env['TZ'] = zone
})

/** The day a run gives its tools, and the text its first model request carries. */
async function runAt(at: number): Promise<{ today: string; request: string }> {
  const seen: string[] = []
  const tool = defineTool<Record<string, never>>({
    name: 'a',
    version: '1',
    description: 'Test tool a',
    source: 'skill',
    permission: 'read',
    input: z.object({}),
    async run(_, ctx) {
      seen.push(ctx.today)
      return { summary: 'a done' }
    },
  })
  const client = createScriptedClient([{ calls: [{ name: 'a', args: {} }] }, { text: 'Done.' }], { chunk: false })
  const printers = { list: async () => [], plugins: async () => [] } as unknown as PrinterHost
  const pilot = createPilot({ host: { printers, approvals: {} as ApprovalHost, llm: {} as LlmTransport }, config: DEFAULT_CONFIG, policy: DEFAULT_POLICY, client, builtins: false, tools: [tool] as never[], now: () => at })
  const events: PilotEvent[] = []
  for await (const e of pilot.run('s', 'go')) events.push(e)
  return { today: seen[0] ?? '', request: JSON.stringify(client.requests[0]) }
}

describe("the person's day", () => {
  it('is still Sunday in Los Angeles when it is Monday in UTC', async () => {
    process.env['TZ'] = 'America/Los_Angeles'
    // Sunday, December 27, 2026, 5 pm
    const at = Date.UTC(2026, 11, 28, 1, 0)
    const { today, request } = await runAt(at)
    expect(today).toBe('2026-12-27')
    expect(request).toContain('Today is 2026-12-27.')
    expect(parseIntent('Print 12 PETG brackets by Monday', evalKb(), today).deadline).toMatchObject({ date: '2026-12-28', days: 1 })
  })

  it('is already Friday in Melbourne when it is Thursday in UTC', async () => {
    process.env['TZ'] = 'Australia/Melbourne'
    // Friday, December 25, 2026, 9 am
    const { today } = await runAt(Date.UTC(2026, 11, 24, 22, 0))
    expect(today).toBe('2026-12-25')
    expect(parseIntent('a bracket by tomorrow', evalKb(), today).deadline).toMatchObject({ date: '2026-12-26', days: 1 })
  })

  it('ends at midnight where the person is, so a job due today is not late in the evening', () => {
    process.env['TZ'] = 'America/Los_Angeles'
    const at = Date.UTC(2026, 11, 28, 1, 0)
    vi.setSystemTime(at)
    expect(nowMs({ today: '2026-12-27' } as ToolContext)).toBe(at)
    expect(parseDue('2026-12-27')).toBe(Date.UTC(2026, 11, 28, 7, 59, 59))
  })

  it('shows the due date as given and counts an estimate from now', async () => {
    process.env['TZ'] = 'America/Los_Angeles'
    vi.setSystemTime(Date.UTC(2026, 11, 28, 1, 0))
    const env = createEvalEnv({ client: createScriptedClient([]), machine: { printer: 'bambu_p1s', material: 'pla', nozzle: 0.4 }, objects: [{ id: 'hook', name: 'Cable hook', bboxMm: [40, 25, 20] }] })
    const shared = createShared()
    const ctx = { host: { printers: env.sim, slicer: createEvalSlicer(() => env.project) }, sessionId: 's', callId: 'c', signal: new AbortController().signal, context: {}, today: '2026-12-27', kb: env.kb, project: env.project, progress: () => {} } as ToolContext
    const plan = await createSchedule(shared).run({ jobs: [{ objectId: 'hook', copies: 1, material: 'PLA', dueDate: '2026-12-28', minutesPerCopy: 60 }] }, ctx)
    expect(plan.summary).toContain('all jobs on time')
    const table = plan.display?.find((d) => d.kind === 'table' && d.head.includes('due')) as { head: string[]; rows: unknown[][] }
    expect(table.rows[0]?.[table.head.indexOf('due')]).toBe('2026-12-28')

    // 5 pm: two hours still end today, eight do not
    const estimate = async (timeS: number) => {
      shared.slices.set(1, { plate: 1, result: { stats: { timeS, filamentG: [10], cost: 1 } } } as never)
      return (await createEstimate(shared).run({ deadline: '2026-12-27' }, ctx)).output
    }
    expect(await estimate(2 * 3600)).toMatchObject({ onTime: true, finishesAt: '2026-12-28T03:00:00.000Z' })
    expect(await estimate(8 * 3600)).toMatchObject({ onTime: false })
  })
})
