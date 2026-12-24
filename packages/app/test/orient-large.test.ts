// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Auto orient sends the whole object to the engine, however many vertices it has.
import { afterEach, expect, it } from 'vitest'
import { setGeomProvider, type GeomMesh } from '../src/geom/client'
import { orientSelected } from '../src/plate/geom-ops'
import { boxMesh } from '../src/plate/mesh-ops'
import { get, set } from '../src/state/store'

const T = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 100, 100, 0, 1]

afterEach(() => setGeomProvider(null))

it('orients a model of 100,000 vertices', async () => {
  let sent: GeomMesh | null = null
  setGeomProvider({
    call: async <R,>(_op: string, request: unknown): Promise<R> => {
      sent = (request as { mesh: GeomMesh }).mesh
      return { ranked: [{ matrix: [[1, 0, 0], [0, 0, -1], [0, 1, 0]], supportVolumeMm3: 0, heightMm: 10 }] } as R
    },
  })
  const box = boxMesh(20, 30, 10)
  const positions = new Float32Array(300_000)
  positions.set(box.positions)
  set({ plate: [{ id: 'o', name: 'o', handle: { id: 'o' }, parts: [{ ...box, positions }, boxMesh(5, 5, 5)], colors: [], transform: T } as never], selection: 'o', selectedIds: ['o'] })
  await orientSelected()
  expect(sent!.positions).toHaveLength(300_024)
  // the second part's triangles point at its own vertices
  expect(sent!.indices.slice(36, 39)).toEqual([100_000, 100_002, 100_001])
  expect(get().plate[0]!.transform).not.toEqual(T)
})
