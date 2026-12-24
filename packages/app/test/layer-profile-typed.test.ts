// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A value typed in the layer height editor belongs to the point it was typed for, also when the next press is on the
// graph instead of Enter: the press moves the pick before the field loses the focus.
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { createElement } from 'react'
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it } from 'vitest'
import type { MeshHandle } from '@slicerx/contracts'
import { boxMesh } from '../src/plate/mesh-ops'
import { activeMeta } from '../src/plate/plates'
import { compose } from '../src/plate/transform'
import { get, set, type PlateEntry } from '../src/state/store'
import { LayerProfileEditor } from '../src/workspaces/prepare/layer-profile-editor'

const handle: MeshHandle = { id: 'a', hash: 'a', name: 'a', triangles: 12, bboxMm: [10, 10, 20], openEdges: 0, parts: [] }
const box: PlateEntry = { id: 'a', name: 'a', handle, parts: [{ ...boxMesh(10, 10, 20), name: 'Body', slot: 1 }], colors: ['#fff'], transform: compose({ position: [50, 60, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }) }
// jsdom has no showModal
HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) {
  this.open = true
}

// nor SVG geometry: a graph drawn at its own size in the corner of the page
Object.assign(SVGElement.prototype, { getScreenCTM: () => ({ a: 1, inverse: () => null }) })
class Point {
  constructor(readonly x: number, readonly y: number) {}
  matrixTransform = () => this
}
const domPoint = globalThis.DOMPoint
beforeAll(() => void (globalThis.DOMPoint = Point as unknown as typeof DOMPoint))
afterAll(() => void (globalThis.DOMPoint = domPoint))

const field = (id: string) => screen.getByTestId<HTMLInputElement>(id)
const saved = () => activeMeta(get())?.settings.layerProfile

beforeEach(() => set((s) => ({ plate: [box], plates: s.plates.map((p) => ({ ...p, settings: { layerProfile: [[0, 0.2], [10, 0.2], [20, 0.2]] as [number, number][] } })) })))
afterEach(() => {
  cleanup()
  set((s) => ({ plate: [], plates: s.plates.map((p) => ({ ...p, settings: {} })) }))
})

/** Types in a field, then presses a point or the empty graph as a mouse does: the press first, then the focus leaves the field. */
async function typeThenPress(id: string, value: string, point: number | 'empty'): Promise<void> {
  render(createElement(LayerProfileEditor, { onClose: () => undefined }))
  const points = await screen.findAllByTestId('lp-point')
  expect(points).toHaveLength(3)
  field(id).focus()
  fireEvent.change(field(id), { target: { value } })
  if (point === 'empty') fireEvent.pointerDown(screen.getByTestId('lp-area'), { clientX: 200, clientY: 100 })
  else fireEvent.pointerDown(points[point]!)
  fireEvent.blur(field(id))
  fireEvent.pointerUp(screen.getByTestId('lp-graph'))
}

describe('a typed value and a press on the graph', () => {
  it('sets the point it was typed for, and shows the pressed one', async () => {
    await typeThenPress('lp-h', '0.12', 2)
    expect(field('lp-z').value).toBe('20')
    expect(field('lp-h').value).toBe('0.2')
    fireEvent.click(screen.getByTestId('lp-apply'))
    expect(saved()).toEqual([[0, 0.12], [10, 0.2], [20, 0.2]])
  })

  it('keeps the value on its point when the press adds a point', async () => {
    await typeThenPress('lp-h', '0.12', 'empty')
    expect(field('lp-h').value).not.toBe('0.12')
    fireEvent.click(screen.getByTestId('lp-apply'))
    expect(saved()).toHaveLength(4)
    expect(saved()![0]).toEqual([0, 0.12])
    expect(saved()!.filter(([, h]) => h === 0.12)).toHaveLength(1)
  })

  it('picks the pressed point also when the typed height moves the points past each other', async () => {
    await typeThenPress('lp-z', '15', 1)
    expect(field('lp-z').value).toBe('10')
    fireEvent.click(screen.getByTestId('lp-apply'))
    expect(saved()).toEqual([[10, 0.2], [15, 0.2], [20, 0.2]])
  })

  it('leaves the points alone when what was typed is no number', async () => {
    await typeThenPress('lp-h', 'x', 2)
    expect(field('lp-h').value).toBe('0.2')
    expect(field('lp-z').value).toBe('20')
  })
})
