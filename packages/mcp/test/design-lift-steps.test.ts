// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A part lifted onto a raised top goes up whole: the cuts and joins made on it, and a tool body cut from it, move
// with the step that made it.
import { describe, expect, it } from 'vitest'
import { connect, data, text } from './helpers'
import { useGeomEngine } from './geom-engine'

type V3 = [number, number, number]
interface Summary {
  design: string
  parts: { name: string; minMm: V3; sizeMm: V3; volumeMm3: number }[]
  steps: { state: string; message?: string }[]
}

const geom = useGeomEngine('design-lift-steps')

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

const CHIMNEY = { center: [15, 8] }
async function house() {
  const t = await start('House')
  await t.ok('slicerx_geom_extrude', { design: t.d, shape: { type: 'rectangle', widthMm: 60, heightMm: 40 }, distance_mm: 30, name: 'Walls' })
  await t.ok('slicerx_geom_extrude', { design: t.d, shape: { type: 'rectangle', widthMm: 12, heightMm: 12 }, frame: up(30), placement: CHIMNEY, distance_mm: 20, operation: 'new', name: 'Chimney' })
  const story = () => t.ok('slicerx_geom_extrude', { design: t.d, part: 0, shape: { type: 'rectangle', widthMm: 50, heightMm: 30 }, frame: up(30), distance_mm: 6, operation: 'join', name: 'Upper story' })
  return { ...t, story }
}

describe('a chimney with its own steps, lifted onto a new upper story', () => {
  it('keeps its flue open at the top and its floor under it', async () => {
    const { ok, d, story } = await house()
    const cut = await ok('slicerx_geom_extrude', { design: d, part: 1, shape: { type: 'rectangle', widthMm: 8, heightMm: 8 }, frame: up(50), placement: CHIMNEY, distance_mm: 17, operation: 'cut' })
    expect(cut.output.parts[1]!.volumeMm3).toBeCloseTo(12 * 12 * 20 - 8 * 8 * 17, 1)
    const out = await story()
    expect(out.summary).toContain('Lifted Chimney 6 mm onto the new top of Walls')
    expect(out.output.parts[1]!.minMm[2]).toBeCloseTo(36, 3)
    expect(out.output.parts[1]!.sizeMm[2]).toBeCloseTo(20, 3)
    expect(out.output.parts[1]!.volumeMm3).toBeCloseTo(cut.output.parts[1]!.volumeMm3, 1)
  })

  it('takes along the block that was cut from it and the knob on its top', async () => {
    const { ok, d, story } = await house()
    // a notch 4 mm deep in the chimney's top, cut with a block of its own, and a knob joined beside it
    await ok('slicerx_geom_extrude', { design: d, shape: { type: 'rectangle', widthMm: 4, heightMm: 20 }, frame: up(46), placement: CHIMNEY, distance_mm: 8, operation: 'new', name: 'Notch' })
    await ok('slicerx_geom_boolean', { design: d, op: 'subtract', part: 1, with_parts: [2] })
    const knob = await ok('slicerx_geom_extrude', { design: d, part: 1, shape: { type: 'rectangle', widthMm: 2, heightMm: 2 }, frame: up(50), placement: { center: [19, 8] }, distance_mm: 3, operation: 'join' })
    expect(knob.output.parts[1]!.volumeMm3).toBeCloseTo(12 * 12 * 20 - 4 * 12 * 4 + 2 * 2 * 3, 1)
    const out = await story()
    expect(out.output.parts[1]!.sizeMm.map(r1)).toEqual([12, 12, 23])
    expect(out.output.parts[1]!.volumeMm3).toBeCloseTo(knob.output.parts[1]!.volumeMm3, 1)
  })
})

describe('a cab with a pocket in its roof, on a body made lower by a section edit', () => {
  it('comes down whole, its pocket as deep as before', async () => {
    const { ok, d } = await start('Pod')
    const across = (x: number, w: number) => ({ frame: { origin: [x, 0, 0], normal: [1, 0, 0], u: [0, 1, 0], v: [0, 0, 1] }, loops: [{ points: [[-w, 0], [w, 0], [w, 10], [-w, 10]] }] })
    await ok('slicerx_geom_loft', { design: d, profiles: [across(0, 10), across(40, 12), across(80, 10)], name: 'Body' })
    await ok('slicerx_geom_extrude', { design: d, shape: { type: 'rectangle', widthMm: 20, heightMm: 10 }, frame: up(10), placement: { center: [40, 0] }, distance_mm: 6, operation: 'new', name: 'Cab' })
    const cut = await ok('slicerx_geom_extrude', { design: d, part: 1, shape: { type: 'rectangle', widthMm: 10, heightMm: 4 }, frame: up(16), placement: { center: [40, 0] }, distance_mm: 4, operation: 'cut' })
    const lower = await ok('slicerx_design_edit_step', { design: d, step: 1, section: { station: 'all', scale: { height: 0.7 } } })
    expect(lower.summary).toContain('Cab down 3 mm')
    expect(cut.output.parts[1]!.volumeMm3).toBeCloseTo(20 * 10 * 6 - 10 * 4 * 4, 1)
    expect(lower.output.parts[1]!.volumeMm3).toBeCloseTo(cut.output.parts[1]!.volumeMm3, 1)
  })
})
