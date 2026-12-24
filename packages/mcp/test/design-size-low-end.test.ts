// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// design.edit_step size makes a rectangle longer from its low end, as it does a drawn outline: the edge at the low end
// stays, on the bed and on a frame turned the other way.
import { describe, expect, it } from 'vitest'
import { connect, data, text } from './helpers'
import { useGeomEngine } from './geom-engine'

type V3 = [number, number, number]
interface Summary {
  design: string
  parts: { name: string; minMm: V3; sizeMm: V3; volumeMm3: number }[]
  steps: { state: string; message?: string }[]
}

const geom = useGeomEngine('design-size-low-end')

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

describe('design.edit_step size on a rectangular extrude', () => {
  it('keeps the low edge of a shelf in x and in y', async () => {
    const { ok, d } = await start('Shelf')
    await ok('slicerx_geom_extrude', { design: d, shape: { type: 'rectangle', widthMm: 40, heightMm: 20 }, placement: { center: [20, 10] }, distance_mm: 5, name: 'Shelf' })
    const x = await ok('slicerx_design_edit_step', { design: d, step: 1, size: { axis: 'x', mm: 60 } })
    expect(x.summary).toContain('40 mm to 60 mm along x')
    expect(x.output.parts[0]!.minMm.map(r1)).toEqual([0, 0, 0])
    expect(x.output.parts[0]!.sizeMm.map(r1)).toEqual([60, 20, 5])
    const y = await ok('slicerx_design_edit_step', { design: d, step: 1, size: { axis: 'y', mm: 12 } })
    expect(y.output.parts[0]!.minMm.map(r1)).toEqual([0, 0, 0])
    expect(y.output.parts[0]!.sizeMm.map(r1)).toEqual([60, 12, 5])
  })

  it('keeps the low edge when the frame runs against the axis, and with no placement given', async () => {
    const { ok, d } = await start('Panel')
    await ok('slicerx_geom_extrude', { design: d, shape: { type: 'rectangle', widthMm: 40, heightMm: 20 }, frame: { origin: [0, 0, 10], normal: [0, 1, 0], u: [-1, 0, 0] }, distance_mm: 5, name: 'Panel' })
    const x = await ok('slicerx_design_edit_step', { design: d, step: 1, size: { axis: 'x', mm: 60 } })
    expect(x.output.parts[0]!.minMm.map(r1)).toEqual([-20, 0, 0])
    expect(x.output.parts[0]!.sizeMm.map(r1)).toEqual([60, 5, 20])
    const z = await ok('slicerx_design_edit_step', { design: d, step: 1, size: { axis: 'z', mm: 30 } })
    expect(z.output.parts[0]!.minMm.map(r1)).toEqual([-20, 0, 0])
    expect(z.output.parts[0]!.sizeMm.map(r1)).toEqual([60, 5, 30])
  })
})
