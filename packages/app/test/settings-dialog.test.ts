// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The Settings dialog's list of sections, also when Settings was opened on one of them.
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { createElement } from 'react'
import { afterEach, beforeAll, describe, expect, it } from 'vitest'
import type { Host } from '@slicerx/contracts'
import { HostContext } from '../src/host'
import { SettingsDialog } from '../src/shell/settings'
import { closeSettings, openSettings } from '../src/state/store'

beforeAll(() => {
  // jsdom has no modal dialogs.
  const proto = HTMLDialogElement.prototype as HTMLDialogElement & { showModal: () => void }
  proto.showModal = function (this: HTMLDialogElement) {
    this.setAttribute('open', '')
  }
  proto.close = function (this: HTMLDialogElement) {
    this.removeAttribute('open')
  }
})
afterEach(() => {
  cleanup()
  closeSettings()
})

const host = { kind: 'web', capabilities: { secureStorage: false } } as unknown as Host
const shown = () => document.querySelector('.settings-nav [aria-current="true"]')?.getAttribute('data-testid')

describe('the section list in Settings', () => {
  it('shows the section that is picked, also after Settings was opened on another one', () => {
    openSettings('slicing')
    render(createElement(HostContext.Provider, { value: host }, createElement(SettingsDialog)))
    expect(shown()).toBe('settings-nav-slicing')
    fireEvent.click(screen.getByTestId('settings-nav-look'))
    expect(shown()).toBe('settings-nav-look')
    // a section asked for from elsewhere still wins over the one picked before
    act(() => openSettings('slicing'))
    expect(shown()).toBe('settings-nav-slicing')
  })
})
