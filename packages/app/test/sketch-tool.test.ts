// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The open sketch tool with a stand-in for the 3D view: the view's clicks and drags go in as events, and the drawing
// is read back from the sketch mode and the timeline.
import type { SketchConstraint, SketchItem, SketchLoop } from '@slicerx/cad-history'
import { act, cleanup, fireEvent, render, waitFor } from '@testing-library/react'
import { createElement } from 'react'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { CadPanel } from '../src/cad/cad-panel'
import { sketchMode } from '../src/cad/sketch-mode'
import { openSketch, requestFinish, sketchById } from '../src/cad/sketches'
import { DEFAULT_UNITS, type LengthUnit } from '../src/cad/units'
import { setGeomProvider } from '../src/geom/client'
import { HostContext } from '../src/host'
import { probeHandler, setCameraBus, type CadView } from '../src/plate/tools'
import { get, set } from '../src/state/store'
import { boxEngine, HOST } from './tool-edit'

type SketchEvent = Parameters<Parameters<CadView['on']>[1]>[0]
let send: (e: SketchEvent) => void = () => undefined

/** A 3D view that draws nothing: a millimeter is ten pixels. */
const view = new Proxy({} as CadView, {
  get: (_t, name) => {
    if (name === 'canvas') return undefined
    if (name === 'screenOf') return (p: [number, number, number]) => [p[0] * 10, p[1] * 10]
    if (name === 'on') return (kind: string, cb: (e: SketchEvent) => void) => {
      if (kind === 'sketch') send = cb
      return () => undefined
    }
    return () => undefined
  },
})

/** One event of the view on the sketch plane, at `at`. */
const event = (kind: 'click' | 'drag' | 'release', at: [number, number], more: object = {}): void =>
  act(() => send({ kind, at, mmPerPx: 0.1, screen: [at[0] * 10, at[1] * 10], shift: false, alt: false, ...more } as SketchEvent))
const wait = (ms: number) => act(() => new Promise<void>((r) => setTimeout(r, ms)))
const key = (k: string, more: object = {}) => act(() => void fireEvent.keyDown(document.body, { key: k, ...more }))
const show = () => render(createElement(HostContext.Provider, { value: HOST }, createElement(CadPanel, { tool: 'sketch' })))

beforeEach(() => {
  setGeomProvider(boxEngine)
  setCameraBus({ cad: view })
  set({ plate: [], historyEdit: null, objectTool: 'sketch', timeline: { bodies: [], items: [], marker: 0 }, units: DEFAULT_UNITS, namedValues: [] })
})
afterEach(() => {
  cleanup()
  setCameraBus(null)
  setGeomProvider(null)
  set({ objectTool: null, timeline: { bodies: [], items: [], marker: 0 }, units: DEFAULT_UNITS, namedValues: [] })
})

describe('a drag of a point', () => {
  const corners = () => ((sketchMode()?.loops ?? []) as SketchLoop[]).map((l) => ('segments' in l ? [l.start, ...l.segments.map((s) => ('to' in s ? s.to : null))] : null))
  const rect = [[[50, 50], [80, 50], [80, 70], [50, 70], [50, 50]]]

  it('is an undo step of its own in a sketch with constraints', async () => {
    show()
    await waitFor(() => expect(probeHandler()).not.toBeNull())
    act(() => probeHandler()!({ objectId: null, partIndex: null, triangle: null, point: null, bed: [100, 100] } as never))
    await key('r')
    event('click', [50, 50])
    event('click', [80, 70])
    await waitFor(() => expect(corners()).toEqual(rect))
    await wait(150)
    await key('Escape')
    // the first frames come faster than the solver answers, so the first solve is dropped
    event('drag', [48, 48], { handle: 0 })
    event('drag', [46, 46], { handle: 0 })
    await wait(50)
    event('drag', [45, 45], { handle: 0 })
    await wait(150)
    event('release', [45, 45], { handle: 0 })
    expect(corners()[0]![0]).toEqual([45, 45])
    await key('z', { ctrlKey: true })
    expect(corners()).toEqual(rect)
    await key('z', { ctrlKey: true })
    expect(corners()).toEqual([])
    await key('z', { ctrlKey: true, shiftKey: true })
    await key('z', { ctrlKey: true, shiftKey: true })
    expect(corners()[0]![0]).toEqual([45, 45])
  })
})

describe('a dimension that follows a named value', () => {
  const line: SketchLoop = { start: [0, 0], segments: [{ type: 'line', to: [27.4, 0] }] }
  const open = async (length: LengthUnit, dim: { value: number; expr?: string }, wall = '2') => {
    const constraints: SketchConstraint[] = [{ type: 'length', line: { e: 0, seg: 0 }, ...dim }]
    const k: SketchItem = { kind: 'sketch', id: 'k1', name: 'Sketch 1', loops: [line], constraints }
    set({ timeline: { bodies: [], items: [k], marker: 1 }, units: { ...DEFAULT_UNITS, length }, namedValues: [{ name: 'wall', expr: wall }] })
    openSketch({ id: 'k1', mode: 'edit' })
    await wait(10)
    show()
    await waitFor(() => expect(sketchMode()).not.toBeNull())
    await wait(150)
  }
  /** Finish sketch, and the dimension as the timeline keeps it. */
  const finished = async () => {
    await act(async () => requestFinish())
    await waitFor(() => expect(get().objectTool).toBeNull())
    return sketchById(get().timeline, 'k1')!.constraints![0]
  }
  /** Opens the dimension's value field with two clicks on it. */
  const field = async (): Promise<HTMLInputElement> => {
    event('click', [13, 5], { mark: { dim: 0 } })
    event('click', [13, 5], { mark: { dim: 0 } })
    return waitFor(() => (document.activeElement instanceof HTMLInputElement ? document.activeElement : Promise.reject(new Error('no value field yet'))))
  }

  it('keeps its size in whatever unit the sketch opens', async () => {
    await open('in', { value: 3, expr: 'wall + 1' })
    expect(await finished()).toMatchObject({ value: 3, expr: 'wall + 1' })
  })

  it('keeps the size a sketch from inches was saved with, and says the unit from then on', async () => {
    await open('mm', { value: 27.4, expr: 'wall + 1' })
    expect(await finished()).toMatchObject({ value: 27.4, expr: 'wall + 1in' })
  })

  it('follows the value when it changed', async () => {
    await open('in', { value: 27.4, expr: 'wall + 1in' }, '4')
    expect((await finished() as { value: number }).value).toBeCloseTo(29.4)
  })

  it('typed in inches is kept with its unit', async () => {
    await open('in', { value: 27.4 })
    const input = await field()
    fireEvent.change(input, { target: { value: 'wall + 1' } })
    fireEvent.keyDown(input, { key: 'Enter' })
    await wait(100)
    expect(await finished()).toMatchObject({ value: 27.4, expr: 'wall + 1in' })
  })

  it('opened and entered unchanged keeps its size', async () => {
    await open('in', { value: 3, expr: 'wall + 1' })
    const input = await field()
    expect(input.value).toBe('wall + 1')
    fireEvent.keyDown(input, { key: 'Enter' })
    await wait(100)
    expect(await finished()).toMatchObject({ value: 3, expr: 'wall + 1' })
  })

  it('typed in inches in the box on the shape is kept with its unit', async () => {
    await open('in', { value: 27.4 })
    event('click', [13, 0])
    await key('2')
    const input = await waitFor(() => document.querySelector<HTMLInputElement>('.shape-box-input') ?? Promise.reject(new Error('no box yet')))
    fireEvent.input(input, { target: { value: 'wall + 1' } })
    fireEvent.keyDown(input, { key: 'Enter' })
    await wait(100)
    expect(await finished()).toMatchObject({ value: 27.4, expr: 'wall + 1in' })
  })
})
