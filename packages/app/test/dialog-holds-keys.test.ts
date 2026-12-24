// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A modal dialog holds the plate behind it: Delete, undo and the other shortcuts pressed in Recent projects (or any
// other dialog) must not change a plate the person cannot reach.
import { createElement } from 'react'
import { flushSync } from 'react-dom'
import { createRoot } from 'react-dom/client'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { useGlobalKeys } from '../src/app'
import * as registry from '../src/commands/registry'
import { bindPlateKeys } from '../src/plate/keys'
import { get, set, type PlateEntry } from '../src/state/store'

const part = { id: 'a', name: 'a', handle: { id: 'a', name: 'a', parts: [] }, parts: [], colors: [], transform: [] } as unknown as PlateEntry

/** The app's own window shortcuts and nothing else of it. */
function Keys(): null {
  useGlobalKeys(['prepare'])
  return null
}

const press = (key: string, code: string, o: KeyboardEventInit = {}) => {
  const e = new KeyboardEvent('keydown', { key, code, bubbles: true, cancelable: true, ...o })
  ;(document.activeElement ?? document.body).dispatchEvent(e)
  return e
}

/** An open modal, as the browser marks it (jsdom has no showModal). */
function openDialog(): void {
  const d = document.body.appendChild(document.createElement('dialog'))
  d.setAttribute('open', '')
}

beforeEach(() => set({ setup: null, agreementOpen: false, commandOpen: false, workspace: 'prepare', objectTool: null, projectsDialog: null }))
afterEach(() => {
  vi.restoreAllMocks()
  set({ projectsDialog: null, plate: [], selection: null })
  document.body.innerHTML = ''
})

describe('keys pressed in a dialog', () => {
  it('Delete in Recent projects, or in any open dialog, leaves the selected object on the plate', () => {
    const run = vi.spyOn(registry, 'runCommand').mockResolvedValue({ ok: true } as never)
    const root = createRoot(document.body.appendChild(document.createElement('div')))
    flushSync(() => root.render(createElement(Keys)))
    set({ plate: [part], selection: 'a', setup: null, agreementOpen: false })
    const removes = () => run.mock.calls.filter(([id]) => id === 'plate-remove').length
    press('Delete', 'Delete')
    expect(removes()).toBe(1)
    set({ projectsDialog: 'recent' })
    press('Delete', 'Delete')
    expect(removes()).toBe(1)
    set({ projectsDialog: null })
    openDialog()
    press('Backspace', 'Backspace')
    expect(removes()).toBe(1)
    flushSync(() => root.unmount())
  })

  it('select all and paste do not reach the plate either', () => {
    const run = vi.spyOn(registry, 'runCommand').mockResolvedValue({ ok: true } as never)
    const off = bindPlateKeys(() => ({ id: 'slicerx' }) as unknown as ReturnType<Parameters<typeof bindPlateKeys>[0]>)
    set({ plate: [part], selection: null, selectedIds: [], projectsDialog: 'recent' })
    press('a', 'KeyA', { ctrlKey: true })
    document.body.dispatchEvent(new Event('paste', { bubbles: true, cancelable: true }))
    set({ projectsDialog: null })
    openDialog()
    press('a', 'KeyA', { ctrlKey: true })
    off()
    expect(get().selection).toBeNull()
    expect(run).not.toHaveBeenCalled()
  })
})
