// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// For tests that open a step's tool from the history and read what Apply saves: a stand-in engine whose solids are all
// one box, so a step's numbers are read from the history and never from a mesh, and the tool panel on the open step.
import type { MeshHandle, MeshPart } from '@slicerx/contracts'
import type { History, Step } from '@slicerx/cad-history'
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { createElement } from 'react'
import { CadPanel } from '../src/cad/cad-panel'
import { beginEdit } from '../src/cad/history/ops'
import type { SolverSketch } from '../src/cad/sketch-constraints'
import type { GeomProvider } from '../src/geom/client'
import { HostContext } from '../src/host'
import { boxMesh } from '../src/plate/mesh-ops'
import { get, set, type CadTool, type PlateEntry } from '../src/state/store'

// jsdom has no layout; the tool panel scrolls itself into view when it opens.
Element.prototype.scrollIntoView = () => {}

const handle = (id: string): MeshHandle => ({ id, hash: id, name: id, triangles: 12, bboxMm: [1, 1, 1], openEdges: 0, parts: [] })
export const slicer = { loadParts: async (name: string, _parts: MeshPart[]) => handle(name) }
export const HOST = { kind: 'web', slicer, capabilities: { secureStorage: false } } as never

/** Where an object stands: moved by x and y, mm. */
export const at = (x: number, y: number): number[] => [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, x, y, 0, 1]

export const entryWith = (history: History, transform: number[]): PlateEntry => ({ id: 'a', name: 'Block', handle: handle('a'), parts: [boxMesh(30, 20, 10)], colors: ['#bd93f9'], transform, history })

/** The solver's answer for a sketch that already meets its constraints: every point stays where it is. */
export const solvedAsDrawn = (s: SolverSketch) => ({ status: 'ok', points: s.points, radii: s.entities.map((e) => (e.type === 'circle' ? e.radius : null)), dof: 1, freePoints: s.points.map(() => true), freeRadii: s.entities.map(() => true), conflicting: [], redundant: [] })

export const boxEngine: GeomProvider = {
  async call<T>(op: string, request: unknown): Promise<T> {
    if (op === 'shape.profile') return { polygons: [] } as T
    if (op === 'sketch.snaps') return { points: [], edges: [] } as T
    if (op === 'sketch.check') return { ok: true, polygons: [], areaMm2: 1, loops: [], issues: [] } as T
    if (op === 'sketch.solve') return solvedAsDrawn(request as SolverSketch) as T
    const box = boxMesh(30, 20, 10)
    return { mesh: { positions: Array.from(box.positions), indices: Array.from(box.indices) }, report: { touches: true, watertight: true, volumeChangeMm3: 100 } } as T
  },
}

/** Opens step `index` of the object from the history, with its tool. */
export async function openStep(entry: PlateEntry, index: number): Promise<void> {
  set({ plate: [entry], selection: entry.id, selectedIds: [entry.id] })
  await act(() => beginEdit(slicer, entry.id, index))
  render(createElement(HostContext.Provider, { value: HOST }, createElement(CadPanel, { tool: get().objectTool as CadTool })))
}

/** Presses the tool's button once it is on, and gives the step as saved. */
export async function applyStep(verb: string, index: number): Promise<Step> {
  const button = await screen.findByRole('button', { name: verb })
  await waitFor(() => { if ((button as HTMLButtonElement).disabled || button.getAttribute('aria-disabled') === 'true') throw new Error(`${verb} is off`) })
  fireEvent.click(button)
  await waitFor(() => { if (get().historyEdit) throw new Error('the step is still open') })
  return get().plate.find((p) => p.id === 'a')!.history!.steps[index]!
}
