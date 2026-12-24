// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The look on the document follows the theme: a new theme or font sets its own spacing, and the density goes back on top.
import { clearPreset, createTheme, subban, ThemeProvider } from '@slicerx/ui'
import { cleanup, render } from '@testing-library/react'
import { createElement } from 'react'
import { afterEach, describe, expect, it } from 'vitest'
import { EditionContext, NEUTRAL } from '../src/edition'
import { useApplyLook } from '../src/first-run/look'
import { DEFAULT_APPEARANCE } from '../src/state/prefs'
import { set } from '../src/state/store'

afterEach(() => {
  cleanup()
  clearPreset()
  set({ appearance: DEFAULT_APPEARANCE })
})

function Shell() {
  useApplyLook()
  return null
}
const app = (theme: typeof subban) => createElement(EditionContext.Provider, { value: NEUTRAL }, createElement(ThemeProvider, { theme }, createElement(Shell)))

describe('the look after a theme change', () => {
  it('keeps the compact gutter when only the font changes', () => {
    set({ appearance: { ...DEFAULT_APPEARANCE, density: 'compact' } })
    const gutter = () => document.documentElement.style.getPropertyValue('--gutter')
    const { rerender } = render(app(subban))
    expect(gutter()).toBe('12px')
    rerender(app(createTheme({ fonts: { ...subban.fonts, body: 'system-ui' } })))
    expect(gutter()).toBe('12px')
  })
})
