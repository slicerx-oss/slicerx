// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A loop or chain reference from geom.edge_pick rounds the part it was picked on, also when another part has a face the
// same way within reach.
import { describe, expect, it } from 'vitest'
import { connect, data, text } from './helpers'
import { useGeomEngine } from './geom-engine'

type V3 = [number, number, number]
interface Summary {
  design: string
  parts: { name: string; minMm: V3; sizeMm: V3; volumeMm3: number }[]
  steps: { state: string; message?: string }[]
}

const geom = useGeomEngine('design-edge-part')

async function start(name: string) {
  const h = await connect({ geomEngine: (op, request) => geom.engine(op, request) })
  const ok = async (tool: string, args: Record<string, unknown>) => {
    const r = await h.call(tool, args)
    expect(r.isError, `${tool}: ${text(r)}`).toBeFalsy()
    return data<{ summary: string; output: Summary }>(r)
  }
  const d = (await ok('slicerx_design_new', { name })).output.design
  return { h, ok, d }
}
const r1 = (n: number) => Math.round(n * 10) / 10
const up = (z: number) => ({ origin: [0, 0, z], normal: [0, 0, 1] })

describe('an edge reference in a design of two blocks side by side', () => {
  it('rounds and bevels the block it was picked on, not the first one', async () => {
    const { ok, d } = await start('Box and lid')
    for (const [x, name] of [[0, 'Box'], [30, 'Lid']] as const) await ok('slicerx_geom_extrude', { design: d, shape: { type: 'rectangle', widthMm: 20, heightMm: 20 }, placement: { center: [x, 0] }, distance_mm: 10, operation: 'new', name })
    const volumes = (o: { output: Summary }) => o.output.parts.map((q) => q.volumeMm3)
    const pick = async (z: number, normal: V3) => (await ok('slicerx_geom_edge_pick', { design: d, face: { at: [21, 0, z], normal } })).output as unknown as { part: number; loopRef: unknown; chainRef: unknown }
    const top = await pick(10, [0, 0, 1])
    expect(top.part).toBe(1)
    const rounded = await ok('slicerx_geom_fillet', { design: d, edges: [top.loopRef], radius_mm: 2 })
    const [box, lid] = volumes(rounded)
    expect(box).toBeCloseTo(4000, 1)
    expect(lid).toBeLessThan(3990)
    const bottom = await pick(0, [0, 0, -1])
    const beveled = await ok('slicerx_geom_chamfer', { design: d, edges: [bottom.chainRef], distance_mm: 1 })
    const after = volumes(beveled)
    expect(after[0]).toBeCloseTo(4000, 1)
    expect(after[1]).toBeLessThan(lid! - 5)
  })
})
