// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import { afterEach, expect, it, vi } from 'vitest'
import { clearReplayCache } from '@slicerx/cad-history'
import { connect, data, noKernel, noSx, sxBin, text } from './helpers'

const bin = process.env['SLICERX_SX_GEOM_BIN']
// on an sx-geom with the exact kernel; one built without it refuses every brep operation, and the test skips saying why
const why = noKernel(bin) ?? (noSx() ? 'no sx to serve the design tools' : null)
const skipped = why ? ` (skipped: ${why})` : ''
afterEach(() => { vi.unstubAllEnvs(); clearReplayCache() })

type V3 = [number, number, number]
const level = (z: number) => ({ origin: [0, 0, z] as V3, normal: [0, 0, 1] as V3, u: [1, 0, 0] as V3, v: [0, 1, 0] as V3 })

it.skipIf(why !== null)(`refuses a boss drawn to a lofted end's outline with the rule's words, and takes one 0.02 mm larger exact${skipped}`, async () => {
  vi.stubEnv('SX_BREP_DEV', '1')
  // served: the MCP server runs sx-geom, as a client of the design tools sees it
  const h = await connect({ engine: 'sx', sxBin, sxGeomBin: bin })
  const out = async (name: string, args: Record<string, unknown>) => {
    const r = await h.call(name, args)
    expect(r.isError, text(r)).toBeFalsy()
    return data<{ output: Record<string, unknown> }>(r).output
  }
  const boss = async (diameterMm: number) => {
    const design = String((await out('slicerx_design_new', { name: 'Loft rim', exact: true }))['design'])
    await out('slicerx_geom_loft', {
      design,
      profiles: [{ frame: level(0), loops: [{ type: 'circle', center: [0, 0], diameterMm: 20 }] }, { frame: level(10), loops: [{ type: 'ellipse', center: [0, 0], widthMm: 26, heightMm: 18, angleDeg: 0 }] }],
      operation: 'new',
      name: 'Body',
    })
    // stacked on the loft's bottom end, out of the body
    const join = { design, part: 0, shape: { type: 'circle', diameterMm }, frame: { origin: [0, 0, 0], normal: [0, 0, -1] }, placement: { center: [0, 0] }, distance_mm: 3, operation: 'join' }
    return { design, result: await h.call('slicerx_geom_extrude', join) }
  }

  const flush = await boss(20)
  expect(flush.result.isError).toBe(true)
  expect(text(flush.result)).toContain("This lines up exactly with the edge of a lofted end, which the exact solid can't do yet. Draw it a little larger or smaller across than the end.")
  const steps = data<{ output: { steps: unknown[] } }>(await h.call('slicerx_design_steps', { design: flush.design })).output.steps
  expect(steps).toHaveLength(1)

  const larger = await boss(20.02)
  expect(larger.result.isError, text(larger.result)).toBeFalsy()
  expect(data<{ output: { exact?: boolean } }>(larger.result).output.exact).toBe(true)
}, 60_000)
