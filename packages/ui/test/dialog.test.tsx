// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A click on the backdrop closes a dialog. A drag that starts in the dialog and ends on the backdrop does not: it
// selects text, and the browser sends its click to the dialog element, the nearest one that holds both ends.
import { act, createElement } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, beforeAll, beforeEach, describe, expect, it } from 'vitest'
import { Dialog } from '../src/components/dialog'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

let root: Root
let host: HTMLDivElement
let closes = 0

beforeAll(() => {
  // jsdom has no modal dialogs
  HTMLDialogElement.prototype.showModal = function () {
    this.setAttribute('open', '')
  }
})
beforeEach(() => {
  closes = 0
  host = document.createElement('div')
  document.body.append(host)
  root = createRoot(host)
  act(() => root.render(createElement(Dialog, { open: true, onClose: () => void closes++, title: 'Custom G-code', children: createElement('textarea') })))
})
afterEach(() => {
  act(() => root.unmount())
  host.remove()
})

const send = (el: Element, type: string) => act(() => void el.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true })))

describe('a click on the backdrop', () => {
  it('closes the dialog only when the press began there', () => {
    const dialog = host.querySelector('dialog')!
    const text = host.querySelector('textarea')!
    send(text, 'pointerdown')
    send(dialog, 'pointerup')
    send(dialog, 'click')
    expect(closes).toBe(0)

    send(dialog, 'pointerdown')
    send(dialog, 'pointerup')
    send(dialog, 'click')
    expect(closes).toBe(1)
  })
})
