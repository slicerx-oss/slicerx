// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import type { FileRef, Host } from '@slicerx/contracts'
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('../src/export/threemf', async (orig) => ({ ...(await orig<object>()), writeProjectCompressed: async () => new Uint8Array([1, 2, 3]) }))

const { saveProject } = await import('../src/export/actions')
const { clearProject } = await import('../src/project/new')
const { windowTitle } = await import('../src/project/title')
const { isDirty, markClean, startDirtyTracking } = await import('../src/project/unsaved')
const { history } = await import('../src/plate/history')
const { get, set } = await import('../src/state/store')

const entry = (id: string) => ({ id, name: id, handle: { id, hash: id, name: id, triangles: 1, bboxMm: [1, 1, 1], openEdges: 0, parts: [] }, parts: [], colors: [], transform: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1] }) as never

function fakeHost() {
  const calls: string[] = []
  const ref = (path: string): FileRef => ({ id: String(calls.length), name: path.split('/').pop() ?? path, size: 3, path })
  const files = {
    save: vi.fn(async () => {
      calls.push('dialog')
      return ref('/p/box.sx3mf')
    }),
    saveTo: vi.fn(async (r: FileRef) => {
      calls.push(`write ${r.path}`)
      return r
    }),
  }
  return { host: { files } as unknown as Host, calls }
}

describe('project file', () => {
  beforeEach(() => {
    startDirtyTracking()
    clearProject()
  })

  it('asks where on the first save, then writes there, and Save as always asks', async () => {
    const { host, calls } = fakeHost()
    set({ plate: [entry('a')] })
    expect(await saveProject(host)).toBe(true)
    expect(get().projectFile?.path).toBe('/p/box.sx3mf')
    expect(isDirty()).toBe(false)
    expect(await saveProject(host)).toBe(true)
    expect(await saveProject(host, { as: true })).toBe(true)
    expect(calls).toEqual(['dialog', 'write /p/box.sx3mf', 'dialog'])
  })

  it('an edit made while the file is written stays unsaved, and so does its autosaved copy', async () => {
    const { AUTOSAVE_ID, findRecovery, listRecent, memorySnapshots, setSnapshotStore } = await import('../src/project/autosave')
    const store = memorySnapshots()
    setSnapshotStore(store)
    const { host } = fakeHost()
    let write = (): void => {}
    const written = new Promise<void>((resolve) => (write = resolve))
    const save = host.files.save
    host.files.save = async (...args) => (await written, save(...args))
    set({ plate: [entry('a')] })
    const saving = saveProject(host)
    set({ plate: [entry('a'), entry('b')] })
    await store.put({ id: AUTOSAVE_ID, name: 'box.sx3mf', savedAt: 1, objects: 2, data: new Uint8Array([4]), v: 1 })
    write()
    expect(await saving).toBe(true)
    expect(isDirty()).toBe(true)
    await vi.waitFor(async () => expect((await listRecent()).map((r) => r.name)).toEqual(['box.sx3mf']))
    expect((await findRecovery())?.objects).toBe(2)
    // Saved again with nothing changed meanwhile, it is clean and the copy goes.
    expect(await saveProject(host)).toBe(true)
    expect(isDirty()).toBe(false)
    await vi.waitFor(async () => expect(await findRecovery()).toBeNull())
  })

  it('a project saved under another file type asks again, since Save writes only over a .sx3mf', async () => {
    const { host, calls } = fakeHost()
    set({ plate: [entry('a')] })
    vi.mocked(host.files.save).mockImplementation(async () => {
      calls.push('dialog')
      return { id: '1', name: 'box.3mf', size: 3, path: '/p/box.3mf' }
    })
    expect(await saveProject(host)).toBe(true)
    // The bar and the window title keep showing the file it was saved to.
    expect(get().projectFile?.name).toBe('box.3mf')
    expect(await saveProject(host)).toBe(true)
    expect(calls).toEqual(['dialog', 'dialog'])
  })

  it('a new project is one empty plate with no file and no undo', () => {
    set({ plate: [entry('a')], projectFile: { id: '1', name: 'x.sx3mf', size: 1, path: '/x.sx3mf' } })
    set({ plates: [...get().plates, { id: 'plate-2', name: 'Plate 2', objects: [entry('b')], settings: { sequence: 'by-layer' } }] })
    clearProject()
    const s = get()
    expect([s.plate.length, s.plates.length, s.activePlate, s.projectFile]).toEqual([0, 1, 'plate-1', null])
    expect(history().canUndo()).toBe(false)
    expect(isDirty()).toBe(false)
    markClean()
  })

  it('titles the window with the file and marks unsaved changes', () => {
    expect(windowTitle(null, false)).toBe('SlicerX')
    expect(windowTitle(null, true)).toBe('*Untitled · SlicerX')
    expect(windowTitle({ name: 'box.sx3mf', path: '/p/box.sx3mf' }, false)).toBe('/p/box.sx3mf · SlicerX')
    expect(windowTitle({ name: 'box.sx3mf', path: '/p/box.sx3mf' }, true)).toBe('*/p/box.sx3mf · SlicerX')
  })
})
