// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A client rounds a curved edge of a design that stays exact, on the real engine with the exact kernel: the rim where
// a lofted body meets its flat top. The edge pick finds it from the face table and marks it curved, the fillet runs on
// the kernel (brep.fillet, never the mesh fillet), and a radius that does not fit refuses the step in the kernel's
// words. Skips, saying why, on an engine without the kernel.
import { afterEach, expect, it, vi } from 'vitest'
import { clearReplayCache } from '@slicerx/cad-history'
import { geomEngine } from '../src/geom'
import { connect, data, noKernel, text } from './helpers'

const bin = process.env['SLICERX_SX_GEOM_BIN']
const why = noKernel(bin)
const exact = why === null
const skipped = why ? ` (skipped: ${why})` : ''
afterEach(() => { vi.unstubAllEnvs(); clearReplayCache() })

const level = (z: number, w: number, h: number) => ({ frame: { origin: [0, 0, z], normal: [0, 0, 1], u: [1, 0, 0] }, loops: [{ type: 'ellipse', center: [0, 0], widthMm: w, heightMm: h, angleDeg: 0 }] })

it.skipIf(!exact)(`rounds the rim of a lofted body on the kernel, and refuses a radius that does not fit in words${skipped}`, async () => {
  vi.stubEnv('SX_BREP_DEV', '1')
  const calls: string[] = []
  const native = geomEngine(bin!, 20000)
  const h = await connect({ geomEngine: async (op, request) => { calls.push(op); return native(op, request) } })
  const ok = async (name: string, args: Record<string, unknown>) => {
    const result = await h.call(name, args)
    expect(result.isError, text(result)).toBeFalsy()
    return data<{ output: Record<string, unknown> }>(result).output
  }
  const d = (await ok('slicerx_design_new', { exact: true })).design as string
  const lofted = await ok('slicerx_geom_loft', { design: d, smooth: true, profiles: [level(0, 30, 20), level(15, 24, 16), level(30, 28, 18)] })
  expect(lofted['exact']).toBe(true)
  const before = lofted['volumeMm3'] as number
  // a point on the flat top next to its rim, where the top meets the loft's curved side
  const pick = await ok('slicerx_geom_edge_pick', { design: d, face: { at: [13.5, 0, 30], normal: [0, 0, 1] } })
  expect(pick['supported']).toBe(true)
  expect(pick['convex']).toBe(true)
  expect(pick['edge']).toMatchObject({ curved: true })
  expect(pick['maxRadiusMm']).toBe(0)
  expect(pick).not.toHaveProperty('path')
  // a round wider than the top refuses the whole step, and nothing runs on the mesh; asked first, since once the rim
  // is rounded the picked edge is gone
  const big = await h.call('slicerx_geom_fillet', { design: d, edges: [pick['edge']], radius_mm: 12 })
  expect(big.isError).toBe(true)
  expect(text(big)).toContain('radiusMm: 12 mm does not fit along these edges; try a smaller radius')
  const round = await ok('slicerx_geom_fillet', { design: d, edges: [pick['edge']], radius_mm: 2 })
  expect(calls).toContain('brep.fillet')
  expect(calls).not.toContain('edge.fillet')
  expect(round['exact']).toBe(true)
  expect(round['volumeMm3'] as number).toBeLessThan(before)
}, 60000)
