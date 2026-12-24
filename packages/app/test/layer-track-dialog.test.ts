// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The custom G-code dialog sits inside the layer track in the page, but a right click or a long press in it is not one
// on the track: the browser's text menu, with Paste, opens instead of the marks menu behind the dialog.
import { act, cleanup, createEvent, fireEvent, render, screen } from '@testing-library/react'
import { createElement } from 'react'
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { LONG_PRESS_MS } from '@slicerx/ui/context-menu'
import { set } from '../src/state/store'
import { LayerTrack } from '../src/workspaces/preview/layer-track'

const jumps: number[] = []

beforeAll(() => {
  // jsdom has no modal dialogs
  HTMLDialogElement.prototype.showModal = function () {
    this.setAttribute('open', '')
  }
  HTMLDialogElement.prototype.close = function () {
    this.removeAttribute('open')
  }
})
beforeEach(() => {
  jumps.length = 0
  set({ layerMarks: {}, activePlate: 'plate-1' })
  render(createElement(LayerTrack, { id: 'pv-layer', n: 3, top: 3, layerZ: [0.2, 0.4, 0.6], onChange: () => undefined, onJump: (l: number) => void jumps.push(l) }))
  fireEvent.click(screen.getByRole('button', { name: 'Add layer action' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Add custom G-code' }))
})
afterEach(() => {
  vi.useRealTimers()
  cleanup()
})

describe('the custom G-code box', () => {
  it('leaves a right click to the browser', () => {
    const box = document.getElementById('mark-gcode')!
    const right = createEvent.contextMenu(box)
    fireEvent(box, right)
    expect(right.defaultPrevented).toBe(false)
    expect(document.querySelector('[role=menu]')).toBeNull()
    expect(jumps).toEqual([])
  })

  it('opens no marks menu on a long press', () => {
    vi.useFakeTimers()
    const box = document.getElementById('mark-gcode')!
    const down = new Event('pointerdown', { bubbles: true })
    Object.assign(down, { pointerType: 'touch', clientX: 5, clientY: 5 })
    fireEvent(box, down)
    act(() => void vi.advanceTimersByTime(LONG_PRESS_MS + 20))
    expect(document.querySelector('[role=menu]')).toBeNull()
    expect(jumps).toEqual([])
  })
})
