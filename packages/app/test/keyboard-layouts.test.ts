// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Shortcuts follow the letter printed on the key, also where a layout puts it elsewhere: on a German keyboard Z and Y
// trade places, so Ctrl+Z reports key "z" with code "KeyY". The physical key counts only when no Latin letter or digit
// was typed.
import { afterEach, describe, expect, it } from 'vitest'
import { chordOf, matchShortcut } from '../src/controls/actions'
import { history } from '../src/plate/history'
import { bindPlateKeys } from '../src/plate/keys'
import { get, set, type PlateEntry } from '../src/state/store'

const key = (k: string, code: string, o: KeyboardEventInit = {}) => new KeyboardEvent('keydown', { key: k, code, bubbles: true, cancelable: true, ...o })
const ctrl = { ctrlKey: true }

describe('shortcuts on other keyboard layouts', () => {
  let off: () => void = () => undefined
  afterEach(() => off())

  it('Ctrl+Z on a German keyboard undoes, and Ctrl+Y redoes', () => {
    set({ workspace: 'prepare', objectTool: null, setup: null, plate: [], plateLoading: false })
    history().clear()
    off = bindPlateKeys(() => ({ id: 'slicerx' }) as unknown as ReturnType<Parameters<typeof bindPlateKeys>[0]>)
    const part = { id: 'a', name: 'a', handle: { id: 'a', name: 'a', parts: [] }, parts: [], colors: [], transform: [] } as unknown as PlateEntry
    set({ plate: [part] })
    window.dispatchEvent(key('z', 'KeyY', ctrl))
    expect(get().plate).toEqual([])
    window.dispatchEvent(key('y', 'KeyZ', ctrl))
    expect(get().plate).toEqual([part])
  })

  it('a typed letter matches its own shortcut, not the one of the key it sits on', () => {
    expect(matchShortcut(key('z', 'KeyY', ctrl), 'Mod+Y')).toBe(false)
    expect(matchShortcut(key('z', 'KeyY', ctrl), 'Mod+Z')).toBe(true)
    // A French keyboard has A where a US one has Q.
    expect(matchShortcut(key('a', 'KeyQ', ctrl), 'Mod+Q')).toBe(false)
  })

  it('the physical key still counts when the key typed no Latin letter or digit', () => {
    expect(matchShortcut(key('я', 'KeyZ', ctrl), 'Mod+Z')).toBe(true)
    expect(matchShortcut(key('Ω', 'KeyZ', { altKey: true }), 'Alt+Z')).toBe(true)
    expect(matchShortcut(key('&', 'Digit1', ctrl), 'Mod+1')).toBe(true)
  })

  it('a shortcut recorded in the settings is the one the same press runs', () => {
    const e = key('z', 'KeyY', ctrl)
    expect(chordOf(e, false)).toBe('Mod+Z')
    expect(matchShortcut(e, chordOf(e, false)!)).toBe(true)
  })
})
