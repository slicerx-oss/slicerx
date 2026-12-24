// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The Flush volumes dialog on an opened project shows the values the slice uses: the file's own matrix and multiplier,
// and over them what the person types.
import { createElement } from 'react'
import { flushSync } from 'react-dom'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import type { MeshHandle } from '@slicerx/contracts'
import { FlushDialog } from '../src/filament/dialogs'
import { slotConfig } from '../src/filament/slot-config'
import { setFlush, setFlushManual } from '../src/filament/slots'
import { FLUSH_DEFAULTS } from '../src/filament/flush'
import { boxMesh } from '../src/plate/mesh-ops'
import { get, set, type PlateEntry } from '../src/state/store'

const parts = [{ ...boxMesh(20, 20, 20), name: 'A', slot: 1 }, { ...boxMesh(10, 10, 10), name: 'B', slot: 2 }]
const handle: MeshHandle = { id: 'h', hash: 'h', name: 'h', triangles: 12, bboxMm: [20, 20, 20], openEdges: 0, parts: parts.map((p) => ({ name: p.name, slot: p.slot, triangles: 12 })) }
const entry: PlateEntry = { id: 'a', name: 'a', handle, parts, colors: ['#ffffff', '#000000'], transform: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1] }

let root: Root
beforeEach(() => {
  // jsdom has no modal dialogs.
  HTMLDialogElement.prototype.showModal = function () {
    this.open = true
  }
  HTMLDialogElement.prototype.close = function () {
    this.open = false
  }
  set({
    plate: [entry],
    printerSlots: [],
    slotSetup: { 1: { type: 'PLA', brand: '', color: '#ffffff' }, 2: { type: 'PLA', brand: '', color: '#000000' } },
    flush: FLUSH_DEFAULTS,
    projectFlush: { slots: [{ color: '#ffffff', type: 'PLA' }, { color: '#000000', type: 'PLA' }], n: 2, matrix: [0, 311, 322, 0], multiplier: 1.4 },
    flushOpen: true,
  })
  const el = document.createElement('div')
  document.body.appendChild(el)
  root = createRoot(el)
  flushSync(() => root.render(createElement(FlushDialog)))
})
afterEach(() => {
  flushSync(() => root.unmount())
  document.body.innerHTML = ''
  set({ plate: [], slotSetup: {}, flush: FLUSH_DEFAULTS, projectFlush: null, flushOpen: false })
})

const cells = () => [...document.querySelectorAll<HTMLInputElement>('.flush-cell')].map((c) => Number(c.value))
const multiplier = () => Number(document.querySelector<HTMLInputElement>('#flush-mult')!.value)

describe('the Flush volumes dialog on an opened project', () => {
  it("shows the file's values, then the ones typed, as the slice takes them", () => {
    expect(cells()).toEqual([311, 322])
    expect(multiplier()).toBe(1.4)
    flushSync(() => {
      setFlushManual('1>2', 640)
      setFlush({ multiplier: 1, multiplierSet: true })
    })
    expect(cells()).toEqual([640, 322])
    // the default, set by hand, still wins over the file's
    expect(multiplier()).toBe(1)
    expect(slotConfig(get())).toMatchObject({ flush_volumes_matrix: [0, 640, 322, 0], flush_multiplier: 1 })
  })
})
