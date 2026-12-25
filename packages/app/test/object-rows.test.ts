// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The rows of the Objects card: an edit draws only the rows it changes, and the list then reads the same as one drawn
// from scratch.
import type { Host, MeshHandle } from '@slicerx/contracts'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { createElement } from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { setProfileLayer } from '../src/adapters/config'
import { HostContext } from '../src/host'
import { setAvoidAreas } from '../src/plate/arrange'
import { commitTransforms, selectObject } from '../src/plate/edit'
import { keepFits, setFit } from '../src/plate/fit-state'
import { installPrintMargins } from '../src/plate/footprint'
import { history } from '../src/plate/history'
import { boxMesh } from '../src/plate/mesh-ops'
import { moveObject, renameObject, setPartSlot, toggleLock, togglePrintable } from '../src/plate/object-list'
import { switchPlate } from '../src/plate/plates'
import { compose } from '../src/plate/transform'
import { get, set, type AppState, type PlateEntry } from '../src/state/store'
import { PrepareObjects } from '../src/workspaces/prepare/objects-card'

const drawn = vi.hoisted(() => ({ rows: 0, slots: 0 }))
vi.mock('../src/lib/short-name', async (load) => {
  const real = await load<typeof import('../src/lib/short-name')>()
  return { ...real, MiddleName: (p: Parameters<typeof real.MiddleName>[0]) => (drawn.rows++, real.MiddleName(p)) }
})
vi.mock('../src/filament/slots', async (load) => {
  const real = await load<typeof import('../src/filament/slots')>()
  return { ...real, resolveSlots: (...a: Parameters<typeof real.resolveSlots>) => (drawn.slots++, real.resolveSlots(...a)) }
})

const at = (x: number, y: number) => compose({ position: [x, y, 0], rotation: [0, 0, 0], scale: [1, 1, 1] })
function entry(id: string, x: number, y: number): PlateEntry {
  const parts = [{ ...boxMesh(8, 8, 8), name: `${id} body`, slot: 1 }, { ...boxMesh(4, 4, 8), name: `${id} lid`, slot: 2 }]
  const handle = { id, hash: id, name: id, triangles: 24, bboxMm: [8, 8, 8], openEdges: 0, parts: parts.map((p) => ({ name: p.name, slot: p.slot, triangles: 12 })) } as unknown as MeshHandle
  return { id, name: id, handle, parts, colors: ['#bd93f9', '#22cc66'], transform: at(x, y) }
}
const N = 20
const host = {} as Host
const card = () => createElement(HostContext.Provider, { value: host }, createElement(PrepareObjects))
const list = (root: ParentNode) => root.querySelector('[data-testid="objects-list"]')!
const row = (id: string) => document.querySelector<HTMLElement>(`[data-object-id="${id}"]`)!
/** What `edit` draws: rows, and slot lists worked out. */
function cost(edit: () => void): { rows: number; slots: number } {
  drawn.rows = drawn.slots = 0
  act(edit)
  return { ...drawn }
}
/** The list on screen against one drawn from scratch. */
function sameAsFresh(root: ParentNode, what: string): void {
  const other = render(card())
  // as nodes: an attribute that came later sits last in the text of a list that was edited
  expect(list(root).isEqualNode(list(other.container)), what).toBe(true)
  other.unmount()
}

beforeEach(() => {
  installPrintMargins(get)
  setAvoidAreas([])
  setProfileLayer(null, [])
  set({
    bed: { widthMm: 250, depthMm: 250, heightMm: 250 },
    plate: Array.from({ length: N }, (_, i) => entry(`o${i}`, 20 + (i % 10) * 20, 20 + Math.floor(i / 10) * 20)),
    plates: [{ id: 'p1', name: 'Plate 1', objects: [], settings: {} }, { id: 'p2', name: 'Plate 2', objects: [entry('other', 0, 0)], settings: {} }],
    activePlate: 'p1',
    selection: null,
    selectedIds: [],
    printerSlots: [],
    slotSetup: {},
    mixes: [],
    objectSettings: {},
    slice: { status: 'idle' },
    overrides: { brim_type: 'no_brim', skirt_loops: 0, enable_support: false },
  } as Partial<AppState>)
  history().clear()
})
afterEach(() => {
  cleanup()
  keepFits([])
})

describe('the object rows', () => {
  it('draw only what an edit changes', async () => {
    render(card())
    await act(async () => {})
    expect(cost(() => selectObject('o3', 'set')).rows).toBe(1)
    expect(cost(() => selectObject('o4', 'set')).rows).toBe(2)
    const move = cost(() => commitTransforms({ o4: at(100, 100) }))
    expect(move.rows).toBe(1)
    expect(move.slots).toBeLessThan(N)
    expect(cost(() => set({ layerHi: 5 }))).toEqual({ rows: 0, slots: 0 })
    // a search that shows the same rows with the same parts
    expect(cost(() => fireEvent.change(screen.getByTestId('objects-search'), { target: { value: 'o' } })).rows).toBe(N)
    expect(cost(() => fireEvent.change(screen.getByTestId('objects-search'), { target: { value: 'o ' } })).rows).toBe(0)
  })

  it('read the same as a list drawn from scratch after every kind of edit', async () => {
    const { container } = render(card())
    await act(async () => {})
    const edits: Record<string, () => unknown> = {
      select: () => selectObject('o2', 'set'),
      'select more': () => selectObject('o6', 'toggle'),
      'move off the bed': () => commitTransforms({ o2: at(249, 100) }),
      rename: () => renameObject('o5', 'Bracket'),
      reorder: () => moveObject('o7', 0),
      lock: () => toggleLock(['o1']),
      skip: () => togglePrintable(['o3']),
      'part filament': () => setPartSlot('o4', 'o4 lid', 3),
      'slot color': () => set({ slotSetup: { 1: { type: 'PETG', brand: '', color: '#123456' } } }),
      'own settings': () => set({ objectSettings: { o8: { wall_loops: 4 } } }),
      'printer filaments': () => set({ printerSlots: [{ id: 'A1', material: 'PLA', color: '#ff0000' }] } as Partial<AppState>),
      brim: () => set({ overrides: { ...get().overrides, brim_type: 'outer_only', brim_width: 20 } }),
      bed: () => set({ bed: { widthMm: 150, depthMm: 150, heightMm: 150, round: true } }),
      instance: () => set({ plate: get().plate.map((p) => (p.id === 'o9' ? { ...p, instanceOf: 'o5' } : p)) }),
      'rename its source': () => renameObject('o5', 'Hook'),
      developer: () => set({ settingsMode: 'developer' }),
      remove: () => set({ plate: get().plate.filter((p) => p.id !== 'o6') }),
      undo: () => history().undo(),
      'undo again': () => history().undo(),
      redo: () => history().redo(),
      'another plate': () => switchPlate('p2'),
      'and back': () => switchPlate('p1'),
      'another project': () => set({ plate: [entry('o1', 70, 70)], plates: [{ id: 'p1', name: 'Plate 1', objects: [], settings: {} }], activePlate: 'p1', objectSettings: {}, selection: null, selectedIds: [] } as Partial<AppState>),
    }
    let before = list(container).outerHTML
    for (const [what, edit] of Object.entries(edits)) {
      act(() => void edit())
      expect(list(container).outerHTML, `${what} shows`).not.toBe(before)
      sameAsFresh(container, what)
      before = list(container).outerHTML
    }
  })

  it('warn about a brim past the bed edge as soon as it is set', () => {
    act(() => commitTransforms({ o0: at(5, 125) }))
    render(card())
    expect(row('o0').querySelector('[data-testid="object-warning"]')).toBeNull()
    act(() => set({ overrides: { ...get().overrides, brim_type: 'outer_only', brim_width: 12 } }))
    expect(row('o0').querySelector('[data-testid="object-warning"]')?.getAttribute('aria-label')).toBe('Brim or skirt reaches past the bed edge')
  })

  it('open their menu on a right click and shut it on Escape', () => {
    render(card())
    fireEvent.contextMenu(row('o3').querySelector('.obj-row')!, { clientX: 20, clientY: 20 })
    expect(get().selection).toBe('o3')
    expect(screen.getByTestId('slice-ctx')).toBeTruthy()
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' })
    expect(screen.queryByTestId('slice-ctx')).toBeNull()
  })

  it('show a fit note when the check finds one, and drop it when it is gone', async () => {
    render(card())
    await act(async () => {
      await import('../src/workspaces/prepare/fit-notes')
    })
    expect(document.querySelector('.obj-notes')).toBeNull()
    const gaps = [{ kind: 'horizontal' as const, parts: [0, 1] as [number, number], gapMm: 0.1, limitMm: 0.2, from: [0, 0, 0] as [number, number, number], to: [0, 0, 0.1] as [number, number, number] }]
    act(() => setFit('o3', { gaps, names: ['body', 'lid'], limitMm: 0.2, verticalLimitMm: 0.2, transform: at(0, 0) }))
    expect(row('o3').querySelector('.obj-notes')).not.toBeNull()
    expect(document.querySelectorAll('.obj-notes')).toHaveLength(1)
    act(() => setFit('o3', null))
    expect(document.querySelector('.obj-notes')).toBeNull()
  })
})
