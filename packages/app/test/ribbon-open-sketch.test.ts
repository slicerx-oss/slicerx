// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The ribbon's Extrude and Revolve start from the last finished sketch, so they wait while a sketch is being drawn:
// opening the finished one would close the editor and drop what was drawn in it.
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { createElement } from 'react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import type { Host } from '@slicerx/contracts'
import type { SketchItem } from '@slicerx/cad-history'
import { provideDraw, provideFinish, takeSketchOpen } from '../src/cad/sketches'
import { HostContext } from '../src/host'
import { get, set } from '../src/state/store'
import { Ribbon } from '../src/workspaces/design/ribbon'

const finished: SketchItem = { kind: 'sketch', id: 'k1', name: 'Sketch 1', loops: [{ type: 'circle', center: [0, 0], diameterMm: 10 }] }
const open: (() => void)[] = []
/** An open sketch editor, as the ribbon sees one; a step of a body opened for editing has no Finish sketch. */
function sketching(finish: boolean): void {
  set({ objectTool: 'sketch' })
  open.push(provideDraw({ family: 'line', pick: vi.fn(), look: vi.fn(), mirror: null, mirroring: false, ready: true }))
  if (finish) open.push(provideFinish(vi.fn()))
}

beforeEach(() => set({ timeline: { bodies: [], items: [finished], marker: 1 }, objectTool: null }))
afterEach(() => {
  cleanup()
  for (const close of open.splice(0)) close()
  takeSketchOpen()
  set({ timeline: { bodies: [], items: [], marker: 0 }, objectTool: null })
})
const show = () => render(createElement(HostContext.Provider, { value: {} as Host }, createElement(Ribbon)))

it.each([
  ['extrude', true],
  ['revolve', true],
  ['extrude', false],
] as const)('%s leaves an open drawing alone (with Finish sketch: %s)', (id, finish) => {
  sketching(finish)
  show()
  fireEvent.click(screen.getByTestId('ribbon-tab-sketch'))
  const button = screen.getByTestId(`ribbon-${id}`)
  fireEvent.click(button)
  expect(get().objectTool).toBe('sketch')
  expect(takeSketchOpen()).toBeNull()
  expect(button.getAttribute('aria-disabled')).toBe('true')
  expect(button.getAttribute('data-tip-body')).toBe('Finish a sketch first, then extrude or revolve it.')
})

it('Extrude opens the last finished sketch when nobody is sketching', () => {
  show()
  fireEvent.click(screen.getByTestId('ribbon-extrude'))
  expect(get().objectTool).toBe('sketch')
  expect(takeSketchOpen()).toEqual({ id: 'k1', mode: 'extrude' })
})
