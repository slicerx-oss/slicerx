// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A refused step reads the same whichever host runs the engine. The command line host puts "sx-geom <op>: " before
// the engine's words; a client reads the step's refusal without it, as it does from an engine run once per call.
import { describe, expect, it } from 'vitest'
import { createGeomCli } from '@slicerx/pilot/node'
import { geomEngine } from '../src/geom'
import { built, connect, data, GEOM_BUILD, text } from './helpers'

const bin = process.env['SLICERX_SX_GEOM_BIN']

interface EdgeRef {
  a: number[]
  b: number[]
  face: number[]
}
interface Pick {
  supported: boolean
  loopMaxRadiusMm: number
  loop: { edge: EdgeRef; supported: boolean }[]
}

/** The words a client reads when a round a little larger than the pick offers is refused, on one host. */
async function refusedRound(host: 'cli' | 'percall'): Promise<string> {
  const cli = createGeomCli({ binary: bin! })
  const engine = host === 'cli' ? (op: string, r: unknown) => cli.run(op, r as never) : geomEngine(bin!)
  const h = await connect({ sxGeomBin: bin, geomEngine: engine })
  const ok = async (name: string, args: Record<string, unknown>) => {
    const r = await h.call(name, args)
    expect(r.isError, `${name}: ${text(r)}`).toBeFalsy()
    return r
  }
  const d = data<{ output: { design: string } }>(await ok('slicerx_design_new', { name: 'Rounded box' })).output.design
  await ok('slicerx_geom_extrude', { design: d, shape: { type: 'rectangle', widthMm: 30, heightMm: 20, cornerRadiusMm: 3 }, distance_mm: 6, name: 'Box' })
  const pick = data<{ output: Pick }>(await ok('slicerx_geom_edge_pick', { design: d, face: { at: [0, -9.9, 6], normal: [0, 0, 1] }, list_edges: true })).output
  const loop = pick.loop.filter((l) => l.supported).map((l) => l.edge)
  const over = await h.call('slicerx_geom_fillet', { design: d, edges: loop, radius_mm: pick.loopMaxRadiusMm + 0.05, all_or_nothing: true })
  expect(over.isError).toBe(true)
  await h.client.close()
  return text(over)
}

describe.skipIf(!built(bin, GEOM_BUILD))('a refused step on each engine host', () => {
  it('reads the same on the command line host as on an engine run once per call', async () => {
    const cli = await refusedRound('cli')
    expect(cli).toMatch(/The step did not go through: .*does not fit/)
    expect(cli).not.toMatch(/sx-geom/)
    expect(cli).toBe(await refusedRound('percall'))
  }, 120_000)
})
