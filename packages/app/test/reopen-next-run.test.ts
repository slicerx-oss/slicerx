// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The desktop shell knows a file by an id that counts from 1 in every run, and a kept project is stored with its
// file's id. Opened in a later run, its Save must not write over the file that has the id by then.
import { describe, expect, it, vi } from 'vitest'
import type { FileRef, Host, MeshHandle } from '@slicerx/contracts'

const handle = (id: string): MeshHandle => ({ id, hash: id, name: id, triangles: 12, bboxMm: [20, 20, 20], openEdges: 0, parts: [] })

/** One run of the app: its modules loaded anew, and a shell that has handed out id 1 for `path`. */
async function launch(path: string, disk: Map<string, string>) {
  vi.resetModules()
  const [actions, autosave, unsaved, state, store, threemf, mesh, transform] = await Promise.all([
    import('../src/export/actions'),
    import('../src/project/autosave'),
    import('../src/project/unsaved'),
    import('../src/state/actions'),
    import('../src/state/store'),
    import('../src/export/threemf'),
    import('../src/plate/mesh-ops'),
    import('../src/plate/transform'),
  ])
  const entry = (id: string) => ({ id, name: id, handle: handle(id), parts: [{ ...mesh.boxMesh(20, 20, 20), name: id }], colors: ['#bd93f9'], transform: transform.compose({ position: [128, 60, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }) })
  const design = (name: string) =>
    threemf.writeProject({ plates: [{ id: 'p1', name: 'Plate 1', objects: [entry(name)], settings: { sequence: 'by-layer' } }], bed: { widthMm: 256, depthMm: 256 }, settings: {} }).slice().buffer as ArrayBuffer
  const ids = new Map([['1', path]])
  const save = vi.fn(async (name: string) => ({ id: '2', name, size: 1, path: `/home/maker/new/${name}` }))
  const host = {
    kind: 'desktop',
    capabilities: { threads: 1 },
    slicer: { loadParts: async (name: string) => handle(name) },
    files: {
      read: async (ref: FileRef) => design(ref.name.replace(/\.sx3mf$/, '')),
      save,
      saveTo: async (ref: FileRef) => {
        const at = ids.get(ref.id)!
        disk.set(at, 'written over')
        return { ...ref, path: at, name: at.split('/').pop()! }
      },
    },
  } as unknown as Host
  store.set({ plate: [], plates: [{ id: 'p1', name: 'Plate 1', objects: [], settings: {} }], activePlate: 'p1', projectFile: null })
  unsaved.startDirtyTracking()
  unsaved.markClean()
  const open = () => state.addFileRefs(host, [{ id: '1', name: path.split('/').pop()!, size: 1, path }], { fresh: true })
  return { actions, autosave, state, store, entry, design, save, host, open }
}

describe('a kept project opened in a later run', () => {
  it('asks where to save and leaves the file that has its old id alone', async () => {
    const disk = new Map([['/home/maker/bracket.sx3mf', 'bracket'], ['/home/maker/gear.sx3mf', 'gear']])
    const first = await launch('/home/maker/bracket.sx3mf', disk)
    const stored = first.autosave.memorySnapshots()
    first.autosave.setSnapshotStore(stored)
    await first.open()
    first.store.set((s) => ({ plate: [...s.plate, first.entry('clip')] }))
    await first.state.openModelBytes(first.host, 'tower.sx3mf', first.design('tower'), undefined, { fresh: true })

    const next = await launch('/home/maker/gear.sx3mf', disk)
    next.autosave.setSnapshotStore(stored)
    await next.open()
    const kept = (await next.autosave.listRecent()).find((r) => r.name === 'bracket.sx3mf')
    await next.autosave.openSnapshot(next.host, kept!)
    expect(next.store.get().plate.map((p) => p.name)).toEqual(['bracket', 'clip'])
    expect(await next.actions.saveProject(next.host)).toBe(true)
    expect(disk.get('/home/maker/gear.sx3mf')).toBe('gear')
    expect(next.save).toHaveBeenCalledTimes(1)
  })
})
