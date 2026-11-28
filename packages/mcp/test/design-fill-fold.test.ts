// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A client joins the two parts of a design started from a lofted spout tip and a handle beside it. Filling the tip's
// flat face again (the engine's tidy) folded it into the spout's sides, so the union was refused as unsafe at mesh
// storage precision; it builds now, one closed part, with the volume of both.
import { copyFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'
import { connect, data, text } from './helpers'
import { useGeomEngine } from './geom-engine'

const geom = useGeomEngine('design-fill-fold-replies')
const engine = (op: string, request: unknown): Promise<unknown> => geom.engine(op, request)

type Out = { design: string; steps: number; volumeMm3: number; parts: { index: number; volumeMm3: number }[] }

describe('a union whose tidy would fold a lofted tip', () => {
  it('joins the handle to the spout in one part with the volume of both', async () => {
    const h = await connect({ geomEngine: engine })
    copyFileSync(join(__dirname, '..', '..', 'geom', 'tests', 'fixtures', 'lofted-tip-spout.stl'), join(h.dir, 'spout.stl'))
    const ok = async (name: string, args: Record<string, unknown>): Promise<Out> => {
      const r = await h.call(name, args)
      expect(r.isError, `${name}: ${text(r)}`).toBeFalsy()
      return data<{ output: Out }>(r).output
    }
    const d = (await ok('slicerx_design_new', { name: 'Can', from: join(h.dir, 'spout.stl') })).design
    // the handle as its own part, beside the spout
    const handle = [[30, 10], [44, 12], [53, 20], [57, 34], [57, 52], [53, 68], [46, 79], [36, 85], [30, 86], [30, 76], [37, 74], [43, 66], [46, 52], [46, 34], [43, 25], [37, 22], [30, 20]]
    const two = await ok('slicerx_geom_extrude', { design: d, operation: 'new', frame: { origin: [0, 0, 0], normal: [0, 1, 0], u: [-1, 0, 0] }, shape: { type: 'sketch', loops: [{ points: handle }] }, extent: 'symmetric', distance_mm: 4 })
    expect(two.parts).toHaveLength(2)
    const joined = await ok('slicerx_geom_boolean', { op: 'union', design: d, part: 0, with_parts: [1] })
    expect(joined.steps).toBe(2)
    expect(joined.parts).toHaveLength(1)
    // the two never touch, so the union keeps all of both
    expect(joined.volumeMm3).toBeCloseTo(two.volumeMm3, 2)
    const read = data<{ output: { steps: { state: string }[] } }>(await h.call('slicerx_design_steps', { design: d })).output
    expect(read.steps.map((s) => s.state)).toEqual(['done', 'done'])
  }, 60_000)
})
