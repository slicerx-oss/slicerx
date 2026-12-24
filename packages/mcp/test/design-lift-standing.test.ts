// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A feature joined to a plate lifts the parts it would sink and no other: a cup standing elsewhere on the plate, beside
// the new feature or under a bridge over it, stays where it is.
import { describe, expect, it } from 'vitest'
import { connect, data, text } from './helpers'
import { useGeomEngine } from './geom-engine'

type V3 = [number, number, number]
interface Summary {
  design: string
  parts: { name: string; minMm: V3; sizeMm: V3; volumeMm3: number }[]
  steps: { state: string; message?: string }[]
}

const geom = useGeomEngine('design-lift-standing')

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

describe('a join on a plate with a cup standing on it', () => {
  const plate = async () => {
    const t = await start('Desk organizer')
    await t.ok('slicerx_geom_extrude', { design: t.d, shape: { type: 'rectangle', widthMm: 100, heightMm: 100 }, distance_mm: 5, name: 'Plate' })
    await t.ok('slicerx_geom_extrude', { design: t.d, shape: { type: 'rectangle', widthMm: 20, heightMm: 20 }, frame: up(5), placement: { center: [-30, -30] }, distance_mm: 30, operation: 'new', name: 'Cup' })
    return t
  }

  it('leaves the cup standing when a post goes on another corner, or flush against its side', async () => {
    for (const center of [[40, 40], [-15, -30]]) {
      const { ok, d } = await plate()
      const post = await ok('slicerx_geom_extrude', { design: d, part: 0, shape: { type: 'rectangle', widthMm: 10, heightMm: 10 }, frame: up(5), placement: { center }, distance_mm: 50, operation: 'join' })
      expect(post.summary).not.toContain('Lifted')
      expect(r1(post.output.parts[1]!.minMm[2])).toBe(5)
    }
  })

  it('leaves the cup standing under a bridge that spans over it', async () => {
    const { ok, d } = await plate()
    const loops = [{ points: [[-45, 5], [-42, 5], [-42, 40], [-18, 40], [-18, 5], [-15, 5], [-15, 45], [-45, 45]] }]
    const bridge = await ok('slicerx_geom_extrude', { design: d, part: 0, shape: { type: 'sketch', loops }, frame: { origin: [0, -25, 0], normal: [0, -1, 0], u: [1, 0, 0], v: [0, 0, 1] }, distance_mm: 10, operation: 'join' })
    expect(bridge.summary).not.toContain('Lifted')
    expect(r1(bridge.output.parts[1]!.minMm[2])).toBe(5)
  })

  it('lifts the cup onto a level that runs under only a part of it, by the height of that level', async () => {
    const { ok, d } = await plate()
    await ok('slicerx_geom_extrude', { design: d, part: 0, shape: { type: 'rectangle', widthMm: 10, heightMm: 10 }, frame: up(5), placement: { center: [40, 40] }, distance_mm: 2, operation: 'join' })
    const level = await ok('slicerx_geom_extrude', { design: d, part: 0, shape: { type: 'rectangle', widthMm: 20, heightMm: 5 }, frame: up(5), placement: { center: [-30, -38] }, distance_mm: 6, operation: 'join' })
    expect(level.summary).toContain('Lifted Cup 6 mm onto the new top of Plate')
    expect(r1(level.output.parts[1]!.minMm[2])).toBe(11)
  })
})
