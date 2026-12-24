// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// geom.subtract reads its cutters and the parts standing on the cut face in one place, the plate's, for a design whose
// object stands away from the origin.
import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { IDENTITY, type HistoryMesh } from '@slicerx/cad-history'
import { describe, expect, it } from 'vitest'
import { design3mf, type Design } from '../src/design'
import { useGeomEngine } from './geom-engine'
import { connect, data, text } from './helpers'

function box(name: string, [x0, y0, z0]: number[], [x1, y1, z1]: number[]): HistoryMesh {
  const positions = [0, 1, 2, 3, 4, 5, 6, 7].flatMap((i) => [i & 1 ? x1! : x0!, i & 2 ? y1! : y0!, i & 4 ? z1! : z0!])
  const indices = [0, 2, 1, 1, 2, 3, 4, 5, 6, 5, 7, 6, 0, 1, 4, 1, 5, 4, 2, 6, 3, 3, 6, 7, 0, 4, 2, 2, 4, 6, 1, 3, 5, 3, 7, 5]
  return { name, slot: 1, positions, indices }
}

const geom = useGeomEngine('subtract-standing')

describe('a cut in a project whose object stands at the middle of the bed', () => {
  it('is refused under a chimney standing there, and goes ahead where nothing stands', async () => {
    const h = await connect({ geomEngine: (op, request) => geom.engine(op, request) })
    const parts = [box('Block', [-20, -20, 0], [20, 20, 20]), box('Chimney', [-5, -5, 20], [5, 5, 35])]
    const transform = [...IDENTITY]
    transform[12] = 24
    transform[13] = 24
    const d: Design = { id: 'd1', name: 'House', history: { version: 1, base: parts, steps: [] }, transform, parts, status: [], madeBy: {}, written: 0, redo: [] }
    const path = join(h.dir, 'house.3mf')
    writeFileSync(path, design3mf(d))
    const opened = await h.call('slicerx_design_open', { path })
    expect(opened.isError, text(opened)).toBeFalsy()
    const design = data<{ output: { designs: { design: string }[] } }>(opened).output.designs[0]!.design
    const cut = (min: number[], max: number[]) => h.call('slicerx_geom_subtract', { design, part: 0, solids: [{ type: 'box', min, max }] })

    const under = await cut([16, 16, 17], [32, 32, 20.5])
    expect(under.isError, text(under)).toBe(true)
    expect(text(under)).toContain('runs under Chimney (x 19 to 29, y 19 to 29, z 20 to 35)')
    // the corner of the block that has the chimney's own coordinates on the object, with nothing on it
    const clear = await cut([4.5, 4.5, 17], [8, 8, 20.5])
    expect(clear.isError, text(clear)).toBeFalsy()
  })
})
