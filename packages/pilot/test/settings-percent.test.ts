// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A percent the model writes for a setting that takes millimeters (or a speed) or a percent stays a percent: "10%" of the
// nozzle is not 10 mm. A setting that is only ever a percent still gets the plain number.
import type { PilotEvent, PilotMachine } from '@slicerx/contracts'
import { describe, expect, it } from 'vitest'
import { createEvalEnv, evalKb } from '../evals/harness'
import { checkChanges, proxyInput } from '../skills/optimize_to_target/proxy'
import { createScriptedClient } from '../src/provider/scripted'

const MACHINE: PilotMachine = { printer: 'bambu_p1s', material: 'pla', nozzle: 0.4 }

async function apply(changes: Record<string, string | number>) {
  const client = createScriptedClient([{ calls: [{ name: 'settings.apply', args: { target: 'project', changes } }] }, { text: 'Done.' }])
  const env = createEvalEnv({ client, machine: MACHINE, objects: [{ id: 'clip', name: 'Clip', bboxMm: [30, 12, 8] }] })
  const events: PilotEvent[] = []
  for await (const e of env.pilot.run('t', 'change it', {})) events.push(e)
  const result = events.find((e) => e.type === 'tool_result')
  const diff = events.find((e) => e.type === 'settings_diff')
  return { overrides: env.project.overrides(), output: result?.output as { rejected: string[] }, rows: diff?.diff.rows ?? [] }
}

describe('percent values in settings.apply', () => {
  it('stay a percent where the setting takes either, and become the number where it is always a percent', async () => {
    const { overrides, output } = await apply({ seam_gap: '10%', small_perimeter_speed: '50%', sparse_infill_acceleration: '50%', line_width: '110%', sparse_infill_density: '25%', layer_height: '0.2' })
    expect(output.rejected).toEqual([])
    expect(overrides).toEqual({ seam_gap: '10%', small_perimeter_speed: '50%', sparse_infill_acceleration: '50%', line_width: '110%', sparse_infill_density: 25, layer_height: 0.2 })
  })

  it('are held to the bounds as a share of the nozzle, and shown without a second unit', async () => {
    const { overrides, output, rows } = await apply({ line_width: '800%', outer_wall_line_width: '105%' })
    expect(output.rejected).toEqual(['line_width is 3.2, outside 0.1 to 2 mm.'])
    expect(overrides).toEqual({ outer_wall_line_width: '105%' })
    expect(rows.map((r) => r.after)).toEqual(['105%'])
  })
})

describe('percent values in the setups mimir slices to compare', () => {
  it('stay a percent too, and the strength proxy reads a width as a share of the nozzle', () => {
    const c = checkChanges(evalKb(), { seam_gap: '10%', inner_wall_line_width: '110%', line_width: '300%', sparse_infill_density: '25%' }, 0.8)
    expect(c.accepted).toEqual({ seam_gap: '10%', inner_wall_line_width: '110%', sparse_infill_density: 25 })
    expect(c.rejected).toEqual(['line_width is 2.4, outside 0.1 to 2 mm.'])
    expect(proxyInput({ nozzle_diameter: [0.4], inner_wall_line_width: '110%' }).lineWidth).toBeCloseTo(0.44)
  })
})
