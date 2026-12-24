// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Reopen on "Your previous plate is saved." brings the plate back as it was: still the project's file, so Save writes
// there without asking, and with its unsaved changes still unsaved. A plate that never had a file still saves as a new
// one.
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import type { FileRef, Host, MeshHandle } from '@slicerx/contracts'
import { saveProject } from '../src/export/actions'
import { writeProject } from '../src/export/threemf'
import { boxMesh } from '../src/plate/mesh-ops'
import { compose } from '../src/plate/transform'
import { AUTOSAVE_ID, KEPT_NOTE, keepProject, listRecent, memorySnapshots, openSnapshot, setSnapshotStore } from '../src/project/autosave'
import { isDirty, markClean, startDirtyTracking } from '../src/project/unsaved'
import { recoverAfterViewCrash } from '../src/project/view-crash'
import { addFileRefs, openModelBytes } from '../src/state/actions'
import { get, set, type PlateEntry } from '../src/state/store'

const handle = (id: string): MeshHandle => ({ id, hash: id, name: id, triangles: 12, bboxMm: [20, 20, 20], openEdges: 0, parts: [] })
const entry = (id: string, x = 60): PlateEntry => ({ id, name: id, handle: handle(id), parts: [{ ...boxMesh(20, 20, 20), name: id }], colors: ['#bd93f9'], transform: compose({ position: [x, 60, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }) })
const design = (name: string) =>
  writeProject({ plates: [{ id: 'p1', name: 'Plate 1', objects: [entry(name, 128)], settings: { sequence: 'by-layer' } }], bed: { widthMm: 256, depthMm: 256 }, settings: {} }).slice().buffer as ArrayBuffer

const BRACKET: FileRef = { id: 'bracket', name: 'bracket.sx3mf', size: 1, path: '/home/maker/bracket.sx3mf' }

const saveTo = vi.fn(async (ref: FileRef, data: ArrayBuffer | Blob) => ({ ...ref, size: data instanceof Blob ? data.size : data.byteLength }))
const save = vi.fn(async (name: string) => ({ id: 'new', name, size: 1, path: `/home/maker/${name}` }))
const host = {
  kind: 'desktop',
  capabilities: { threads: 1 },
  slicer: { loadParts: async (name: string) => handle(name) },
  files: { read: async (ref: FileRef) => design(ref.name.replace(/\.sx3mf$/, '')), save, saveTo },
} as unknown as Host

const names = () => get().plate.map((p) => p.name)

/** Opens bracket.sx3mf from its path, as Open or a launch file does. */
async function openBracket(): Promise<void> {
  await addFileRefs(host, [BRACKET], { fresh: true })
  expect(names()).toEqual(['bracket'])
  expect(get().projectFile).toEqual(BRACKET)
  expect(isDirty()).toBe(false)
}

/** Another design opened over the plate, then Reopen on the note it leaves. */
async function replaceAndReopen(back: string[]): Promise<void> {
  await openModelBytes(host, 'tower.sx3mf', design('tower'), undefined, { fresh: true })
  expect(names()).toEqual(['tower'])
  expect(get().projectFile).toBeNull()
  // The kept note sits under the printer card, with the open's own note.
  const note = get().openNote
  expect(note?.text).toBe(KEPT_NOTE)
  expect(note?.action?.label).toBe('Reopen')
  note!.action!.run()
  await vi.waitFor(() => expect(names()).toEqual(back))
  await vi.waitFor(() => expect(get().plateLoading).toBe(false))
}

// The keep writes the project with the exporter, loaded on demand; load it before the opens below.
beforeAll(async () => void (await import('../src/export/actions')))

beforeEach(() => {
  setSnapshotStore(memorySnapshots())
  set({ plate: [], plates: [{ id: 'p1', name: 'Plate 1', objects: [], settings: {} }], activePlate: 'p1', selection: null, selectedIds: [], unsavedPrompt: null, projectOpenAsk: null, projectFile: null, toast: null, openNote: null, overrides: {} })
  startDirtyTracking()
  markClean()
  saveTo.mockClear()
  save.mockClear()
})

describe('Reopen after a plate was replaced', () => {
  it('a project opened from a file comes back as that file, unsaved, and Save writes there without asking', async () => {
    await openBracket()
    // An edit: the project has changes that were never saved.
    set((s) => ({ plate: [...s.plate, entry('clip', 60)] }))
    expect(isDirty()).toBe(true)
    await replaceAndReopen(['bracket', 'clip'])
    expect(get().projectFile).toEqual(BRACKET)
    expect(get().projectFile?.path).toBe('/home/maker/bracket.sx3mf')
    expect(get().projectFile?.name).toBe('bracket.sx3mf')
    // The edit is still unsaved: nothing wrote it to bracket.sx3mf yet.
    expect(isDirty()).toBe(true)
    expect(await saveProject(host)).toBe(true)
    expect(save).not.toHaveBeenCalled()
    expect(saveTo).toHaveBeenCalledTimes(1)
    expect(saveTo.mock.calls[0]?.[0]).toMatchObject({ path: '/home/maker/bracket.sx3mf', name: 'bracket.sx3mf' })
    expect(isDirty()).toBe(false)
  })

  it('a project kept with no unsaved changes comes back as that file and clean', async () => {
    await openBracket()
    // An open over a clean plate keeps nothing (it is in its file already); kept by hand, it comes back as it was.
    const snap = await keepProject()
    expect(snap).not.toBeNull()
    await openModelBytes(host, 'tower.sx3mf', design('tower'), undefined, { fresh: true })
    expect(get().projectFile).toBeNull()
    await openSnapshot(host, snap!)
    expect(names()).toEqual(['bracket'])
    expect(get().projectFile).toEqual(BRACKET)
    expect(isDirty()).toBe(false)
    expect(await saveProject(host)).toBe(true)
    expect(save).not.toHaveBeenCalled()
    expect(saveTo.mock.calls[0]?.[0]).toMatchObject({ path: '/home/maker/bracket.sx3mf' })
  })

  it('a plate that never had a file comes back unsaved and still asks for a name on Save', async () => {
    set({ plate: [entry('a'), entry('b', 100)] })
    expect(isDirty()).toBe(true)
    await replaceAndReopen(['a', 'b'])
    expect(get().projectFile).toBeNull()
    expect(isDirty()).toBe(true)
    expect(await saveProject(host)).toBe(true)
    expect(saveTo).not.toHaveBeenCalled()
    expect(save).toHaveBeenCalledTimes(1)
  })

  it('says the project was opened again, not added, and a first open still says Added', async () => {
    await openBracket()
    expect(get().openNote?.text).toBe('Added bracket.sx3mf')
    set((s) => ({ plate: [...s.plate, entry('clip', 60)] }))
    await replaceAndReopen(['bracket', 'clip'])
    await vi.waitFor(() => expect(get().openNote?.text).toBe('Opened bracket.sx3mf again'))
    expect(get().openNote?.text).not.toMatch(/^Added /)
    // A model added onto the plate as it is keeps its note.
    await openModelBytes(host, 'tower.sx3mf', design('tower'))
    expect(get().openNote?.text).toBe('Added tower.sx3mf')
  })

  it('a recent project stored before Reopen kept the file opens as before: no file, clean', async () => {
    await openBracket()
    set((s) => ({ plate: [...s.plate, entry('clip', 60)] }))
    await openModelBytes(host, 'tower.sx3mf', design('tower'), undefined, { fresh: true })
    const [kept] = await listRecent()
    expect(kept?.name).toBe('bracket.sx3mf')
    const { file: _file, dirty: _dirty, ...older } = kept as typeof kept & { file?: unknown; dirty?: unknown }
    markClean()
    await openSnapshot(host, older)
    expect(names()).toEqual(['bracket', 'clip'])
    expect(get().projectFile).toBeNull()
    expect(isDirty()).toBe(false)
  })

  it('unsaved work stays in Recent projects when the file opened over it has the same name', async () => {
    await openBracket()
    set((s) => ({ plate: [...s.plate, entry('clip', 60)] }))
    await addFileRefs(host, [{ ...BRACKET, id: 'other', path: '/home/maker/other/bracket.sx3mf' }], { fresh: true })
    expect(names()).toEqual(['bracket'])
    // The opened file is listed too, once its own copy is written.
    await vi.waitFor(async () => expect((await listRecent()).some((r) => !r.dirty)).toBe(true))
    const kept = (await listRecent()).filter((r) => r.dirty)
    expect(kept.map((r) => [r.name, r.objects])).toEqual([['bracket.sx3mf', 2]])
    await openSnapshot(host, kept[0]!)
    expect(names()).toEqual(['bracket', 'clip'])
  })

  it('two unsaved designs named after the same first object are both kept', async () => {
    set({ plate: [entry('a')] })
    await openModelBytes(host, 'tower.sx3mf', design('tower'), undefined, { fresh: true })
    set({ plate: [entry('a'), entry('b', 100)] })
    await openModelBytes(host, 'tower.sx3mf', design('tower'), undefined, { fresh: true })
    expect((await listRecent()).map((r) => [r.name, r.objects]).sort()).toEqual([['a.sx3mf', 1], ['a.sx3mf', 2]])
  })

  it('work reopened and kept again stays one entry, and saving it takes that entry away', async () => {
    set({ plate: [entry('a')] })
    await openModelBytes(host, 'tower.sx3mf', design('tower'), undefined, { fresh: true })
    for (let i = 0; i < 2; i++) {
      await openSnapshot(host, (await listRecent()).find((r) => r.dirty)!)
      set((s) => ({ plate: [...s.plate, entry(`more${i}`, 100)] }))
      await openModelBytes(host, 'tower.sx3mf', design('tower'), undefined, { fresh: true })
    }
    expect((await listRecent()).map((r) => [r.name, r.objects])).toEqual([['a.sx3mf', 3]])
    await openSnapshot(host, (await listRecent())[0]!)
    expect(await saveProject(host, { as: true })).toBe(true)
    await vi.waitFor(async () => expect((await listRecent()).map((r) => r.dirty ?? false)).toEqual([false]))
  })

  it('an older version opened again from Recent projects does not replace the work edited since', async () => {
    set({ plate: [entry('a')] })
    await openModelBytes(host, 'tower.sx3mf', design('tower'), undefined, { fresh: true })
    const older = (await listRecent()).find((r) => r.dirty)!
    await openSnapshot(host, older)
    set((s) => ({ plate: [...s.plate, entry('b', 100)] }))
    // The same row again: the edited work is kept in it, and the older version is on the plates.
    await openSnapshot(host, older)
    expect(names()).toEqual(['a'])
    await openModelBytes(host, 'tower.sx3mf', design('tower'), undefined, { fresh: true })
    expect((await listRecent()).map((r) => r.objects).sort()).toEqual([1, 2])
  })

  it('work restored after the view crashed stays in Recent projects when another file is opened', async () => {
    const data = new Uint8Array(design('a'))
    await recoverAfterViewCrash(host, { unsaved: true, at: 2 }, { id: AUTOSAVE_ID, name: 'a.sx3mf', savedAt: 1, objects: 1, data, v: 2 })
    expect(isDirty()).toBe(true)
    await openModelBytes(host, 'tower.sx3mf', design('tower'), undefined, { fresh: true })
    expect((await listRecent()).map((r) => [r.name, r.dirty])).toEqual([['a.sx3mf', true]])
  })
})
