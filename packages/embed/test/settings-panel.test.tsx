// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The settings panel's change events: what a host slices with is what the panel shows.
import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { SettingsPanel, type SettingsChange } from '../src/index'

let host: HTMLDivElement
let root: Root
let changes: SettingsChange[]

beforeEach(async () => {
  ;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true
  changes = []
  host = document.body.appendChild(document.createElement('div'))
  root = createRoot(host)
  await act(async () => root.render(<SettingsPanel mode="advanced" onChange={(c) => changes.push(c)} />))
})
afterEach(async () => {
  await act(async () => root.unmount())
  host.remove()
})

function field(label: string): HTMLInputElement {
  const l = [...host.querySelectorAll('label')].find((x) => x.textContent === label)
  if (!l) throw new Error(`no field ${label}`)
  return document.getElementById(l.htmlFor) as HTMLInputElement
}

/** Focuses a field, types over it when `text` is given, and leaves it. */
async function edit(label: string, text?: string): Promise<void> {
  await act(async () => {
    field(label).focus()
    if (text !== undefined) field(label).value = text
    field(label).blur()
  })
}

async function slide(label: string, value: number): Promise<void> {
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(field(label), String(value))
    field(label).dispatchEvent(new Event('input', { bubbles: true }))
  })
}

const tab = (name: string) => act(async () => [...host.querySelectorAll('button')].find((b) => b.textContent === name)!.click())

describe('the number fields in Advanced', () => {
  it('change nothing when left as they were, so Detail still sets the layer height', async () => {
    await edit('Layer height')
    expect(changes).toEqual([])
    await tab('Easy')
    await slide('Detail', 0)
    const coarse = changes.at(-1)!.config['layer_height']
    await slide('Detail', 100)
    expect(changes.at(-1)!.config['layer_height']).toBeLessThan(coarse as number)
  })

  it('take the old value back when emptied', async () => {
    const before = field('Infill density').value
    await edit('Infill density', '')
    expect(changes).toEqual([])
    expect(field('Infill density').value).toBe(before)
  })

  it('still report a typed value, held to the range', async () => {
    await edit('Infill density', '35')
    expect(changes.at(-1)!.overrides).toEqual({ sparse_infill_density: 35 })
    await edit('Infill density', '400')
    expect(changes.at(-1)!.config['sparse_infill_density']).toBe(100)
  })
})
