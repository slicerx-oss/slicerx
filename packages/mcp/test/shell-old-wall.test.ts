// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A half hull extruded new and shelled 1.5 mm, open at its top: the shell's wall followed the hull within a 0.5 mm
// voxel until the shell read the planes the hull was made with, and is exact now. Designs saved before that, with a
// step after the shell, open again as they were saved: a step made on a face of the voxel wall keeps that wall, and
// one made on a face the exact wall has too builds on the exact wall. A design saved since keeps its exact wall.
// fixtures/shell-old-wall holds the files slicerx_design_save wrote, before-*.3mf on the build before the change.
import { copyFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'
import { connect, data, text } from './helpers'
import { useGeomEngine } from './geom-engine'

const geom = useGeomEngine('shell-old-wall')
const engine = (op: string, request: unknown): Promise<unknown> => geom.engine(op, request)

interface Opened {
  steps: { op: string; state: string; message?: string }[]
  volumeMm3: number
}

/** The saved design opened as an MCP client opens it, twice, with its steps and volume each time. */
async function open(file: string): Promise<[Opened, Opened]> {
  const h = await connect({ geomEngine: engine })
  const at = join(h.dir, file)
  copyFileSync(join(__dirname, 'fixtures', 'shell-old-wall', file), at)
  const once = async (): Promise<Opened> => {
    const r = await h.call('slicerx_design_open', { path: at })
    expect(r.isError, text(r)).toBeFalsy()
    const design = data<{ output: { designs: { design: string }[] } }>(r).output.designs[0]!.design
    const out = data<{ output: Opened }>(await h.call('slicerx_design_steps', { design })).output
    return { steps: out.steps.map((s) => ({ op: s.op, state: s.state, ...(s.message ? { message: s.message } : {}) })), volumeMm3: out.volumeMm3 }
  }
  return [await once(), await once()]
}

// The volumes the build before the change saved them with, mm3: the voxel shell, and each design after its last step.
const VOXEL_SHELL = 1939.877
const EXACT_SHELL = 1975.018
// the hole and the cut on the exact wall
const HOLE = 1956.223
const CUT = 1086.268

describe('a design saved with steps after a shell of a faceted new body', () => {
  it('keeps the voxel wall a push of one of its inner faces was made on', async () => {
    const [a, b] = await open('before-push_pull.3mf')
    expect(a.steps.map((s) => s.state)).toEqual(['done', 'done', 'done'])
    expect(a.volumeMm3).toBeCloseTo(2011.519, 2)
    expect(b).toEqual(a)
  })

  it('keeps the voxel wall a paint seed on its outer wall was made on', async () => {
    const [a, b] = await open('before-paint.3mf')
    expect(a.steps.map((s) => s.state)).toEqual(['done', 'done', 'done'])
    expect(a.volumeMm3).toBeCloseTo(VOXEL_SHELL, 2)
    expect(b).toEqual(a)
  })

  // the outer faces keep the keys the hull's faces had on either wall, so these edges are the ones that were picked
  for (const [file, saved] of [['before-fillet_outer.3mf', 1938.117], ['before-fillet_wall.3mf', 1939.233]] as const) {
    it(`rounds the same outer edge on the exact wall (${file})`, async () => {
      const [a, b] = await open(file)
      expect(a.steps.map((s) => s.state)).toEqual(['done', 'done', 'done'])
      expect(a.volumeMm3 - EXACT_SHELL).toBeCloseTo(saved - VOXEL_SHELL, 2)
      expect(b).toEqual(a)
    })
  }

  // a hole and a cut are found by their place, not a face's key: they go on the exact wall
  for (const [file, volume] of [['before-hole.3mf', HOLE], ['before-cut.3mf', CUT]] as const) {
    it(`builds on the exact wall (${file})`, async () => {
      const [a, b] = await open(file)
      expect(a.steps.map((s) => s.state)).toEqual(['done', 'done', 'done'])
      expect(a.volumeMm3).toBeCloseTo(volume, 2)
      expect(b).toEqual(a)
    })
  }

  // the shell is kept from the design opened first, which has no step on its wall, and is held to the same rule
  it('keeps the voxel wall when a design with the same start was opened just before', async () => {
    const [hole] = await open('before-hole.3mf')
    expect(hole.volumeMm3).toBeCloseTo(HOLE, 2)
    const [push] = await open('before-push_pull.3mf')
    expect(push.volumeMm3).toBeCloseTo(2011.519, 2)
    const [paint] = await open('before-paint.3mf')
    expect(paint.volumeMm3).toBeCloseTo(VOXEL_SHELL, 2)
  })

  it('keeps the exact wall of a design saved since, with a push of one of its inner faces', async () => {
    const [a, b] = await open('after-push_pull.3mf')
    expect(a.steps.map((s) => s.state)).toEqual(['done', 'done', 'done'])
    expect(a.volumeMm3).toBeCloseTo(2061.25, 2)
    expect(b).toEqual(a)
  })
})
