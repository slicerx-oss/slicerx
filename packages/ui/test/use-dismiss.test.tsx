// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// What shuts an open menu or popover, and what that press or key must not do besides.
import { act, createElement, useState } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { Menu, MenuAnchor, MenuItem } from '../src/components/menu'
import { Popover } from '../src/components/popover'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

let root: Root
let host: HTMLDivElement

beforeEach(() => {
  host = document.createElement('div')
  document.body.append(host)
  root = createRoot(host)
})
afterEach(() => {
  act(() => root.unmount())
  host.remove()
})

function Toggle({ kind }: { kind: 'menu' | 'popover' }) {
  const [open, setOpen] = useState(false)
  const box = { open, onClose: () => setOpen(false), label: 'More' }
  return createElement(
    MenuAnchor,
    null,
    createElement('button', { id: 'more', 'aria-haspopup': kind === 'menu' ? 'menu' : 'dialog', 'aria-expanded': open, onClick: () => setOpen((o) => !o) }, createElement('span', { id: 'face' }, 'More')),
    kind === 'menu' ? createElement(Menu, box, createElement(MenuItem, null, 'One')) : createElement(Popover, box, createElement('button', null, 'One')),
  )
}
const box = () => document.querySelector('[role=menu], [role=dialog]')
/** A press and its click, with React rendering in between as it does in a browser. */
const press = (el: Element) => {
  act(() => void el.dispatchEvent(new MouseEvent('pointerdown', { bubbles: true })))
  act(() => void el.dispatchEvent(new MouseEvent('click', { bubbles: true })))
}

describe('Escape in an open menu', () => {
  it('shuts the menu and keeps the browser from closing the dialog around it', () => {
    act(() => root.render(createElement(Toggle, { kind: 'menu' })))
    press(host.querySelector('#more')!)
    const esc = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true })
    act(() => void box()!.querySelector('button')!.dispatchEvent(esc))
    expect(box()).toBeNull()
    expect(esc.defaultPrevented).toBe(true)
  })

  for (const kind of ['menu', 'popover'] as const) {
    it(`keeps the dialog around the ${kind}`, () => {
      act(() => root.render(createElement('dialog', { open: true }, createElement(Toggle, { kind }))))
      press(host.querySelector('#more')!)
      const esc = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true })
      act(() => void box()!.querySelector('button')!.dispatchEvent(esc))
      expect(box()).toBeNull()
      expect(esc.defaultPrevented).toBe(true)
    })

    it(`lets a dialog that opened over the ${kind} close`, () => {
      const over = createElement('dialog', { open: true }, createElement('button', { id: 'done' }, 'Done'))
      // on the page, and in a dialog of its own
      for (const around of ['div', 'dialog'] as const) {
        const at = around === 'dialog' ? { open: true } : null
        act(() => root.render(createElement('div', null, createElement(around, at, createElement(Toggle, { kind })))))
        press(host.querySelector('#more')!)
        act(() => root.render(createElement('div', null, createElement(around, at, createElement(Toggle, { kind })), over)))
        expect(box()).not.toBeNull()
        const esc = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true })
        act(() => void host.querySelector('#done')!.dispatchEvent(esc))
        expect(box()).toBeNull()
        expect(esc.defaultPrevented).toBe(false)
      }
    })
  }
})

describe('the button that opened it', () => {
  for (const kind of ['menu', 'popover'] as const)
    it(`shuts the ${kind} on the second click`, () => {
      act(() => root.render(createElement(Toggle, { kind })))
      const face = host.querySelector('#face')!
      press(face)
      expect(box()).not.toBeNull()
      press(face)
      expect(box()).toBeNull()
      // a press anywhere else still shuts it
      press(face)
      press(document.body)
      expect(box()).toBeNull()
    })
})
