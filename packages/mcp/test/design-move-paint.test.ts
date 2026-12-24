// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Moving a step moves the paint on what it made: a feature joined on a painted body leaves the body's own paint where it
// is and takes the paint on itself along.
import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import { readZip } from '../src/zip'
import { connect, data, text } from './helpers'
import { useGeomEngine } from './geom-engine'

type V3 = [number, number, number]
interface Summary {
  design: string
  parts: { name: string; minMm: V3; sizeMm: V3; volumeMm3: number }[]
  steps: { state: string; message?: string }[]
}

const geom = useGeomEngine('design-move-paint')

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

async function tower() {
  const t = await start('Tower')
  await t.ok('slicerx_geom_extrude', { design: t.d, shape: { type: 'rectangle', widthMm: 30, heightMm: 30 }, distance_mm: 60, name: 'Tower' })
  const paint = async (target: Record<string, unknown>) => {
    const pv = await t.ok('slicerx_paint_preview', { design: t.d, layer: 'color', state: 2, target, part: 0 })
    await t.ok('slicerx_paint_apply', { preview: (pv.output as unknown as { preview: string }).preview })
  }
  // the paint targets as the design's saved history holds them
  const targets = async () => {
    const z = readZip(readFileSync((await t.ok('slicerx_design_save', { design: t.d })).output['path' as never] as string))
    const file = JSON.parse(z.text('Metadata/slicerx_history.json')!) as { items: { params?: { op: string; target?: unknown } }[] }
    return file.items.flatMap((i) => (i.params?.op === 'paint' ? [i.params.target] : []))
  }
  return { ...t, paint, targets }
}

describe('design.edit_step move on a painted part', () => {
  it('leaves the band and the filled face of a tower where they are when a knob on it moves', async () => {
    const { ok, d, paint, targets } = await tower()
    await ok('slicerx_geom_extrude', { design: d, part: 0, shape: { type: 'rectangle', widthMm: 6, heightMm: 6 }, frame: { origin: [15, 0, 40], normal: [1, 0, 0] }, distance_mm: 5, operation: 'join' })
    await paint({ kind: 'height', from: 10, to: 14 })
    await paint({ kind: 'seed', point: [-15, 0, 30] })
    const was = await targets()
    const moved = await ok('slicerx_design_edit_step', { design: d, step: 2, move: [0, 0, 10] })
    expect(moved.summary).not.toContain('the paint on it follows')
    expect(await targets()).toEqual(was)
    expect(moved.output.steps.every((s) => s.state === 'done')).toBe(true)
  })

  it('takes along a band and a filled face that are on the joined feature alone', async () => {
    const { ok, d, paint, targets } = await tower()
    await ok('slicerx_geom_extrude', { design: d, part: 0, shape: { type: 'rectangle', widthMm: 10, heightMm: 10 }, frame: up(60), distance_mm: 12, operation: 'join' })
    await paint({ kind: 'height', from: 64, to: 68 })
    await paint({ kind: 'seed', point: [0, 0, 72] })
    const moved = await ok('slicerx_design_edit_step', { design: d, step: 2, move: [3, 0, -2] })
    expect(moved.summary).toContain('the paint on it follows')
    expect(await targets()).toMatchObject([{ kind: 'height', from: 62, to: 66 }, { kind: 'seed', point: [3, 0, 70] }])
  })

  it('still takes the paint along after the painted body was split into pieces', async () => {
    const { ok, d, paint, targets } = await tower()
    await ok('slicerx_geom_split', { design: d, part: 0, build_volume_mm: [20, 100, 100] })
    await paint({ kind: 'height', from: 4, to: 8 })
    const moved = await ok('slicerx_design_edit_step', { design: d, step: 1, move: [0, 0, 5] })
    expect(moved.summary).toContain('the paint on it follows')
    expect(await targets()).toMatchObject([{ kind: 'height', from: 9, to: 13 }])
  })
})
