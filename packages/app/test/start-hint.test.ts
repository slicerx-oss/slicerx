// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The Chamfer start hint: it lasts while the fillet tool is open, so a panel that mounts again still starts as
// Chamfer, and it is gone once the tool closes.
import { act, cleanup, render, screen } from '@testing-library/react'
import { createElement } from 'react'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import type { Host } from '@slicerx/contracts'
import { FilletTool } from '../src/cad/fillet-tool'
import { filletKindHint, startFillet } from '../src/cad/start-hint'
import { HostContext } from '../src/host'
import { set } from '../src/state/store'
import { openTool } from '../src/workspaces/design/open-tool'

beforeEach(() => set({ objectTool: null }))
afterEach(cleanup)

describe('start hint', () => {
  it('answers more than once while the tool is open, and ends when the tool closes', () => {
    startFillet('chamfer')
    set({ objectTool: 'fillet' })
    expect(filletKindHint()).toBe('chamfer')
    expect(filletKindHint()).toBe('chamfer')
    set({ objectTool: null })
    expect(filletKindHint()).toBeNull()
  })

  it('ends when another tool takes the place of the fillet tool', () => {
    startFillet('chamfer')
    set({ objectTool: 'fillet' })
    set({ objectTool: 'measure' })
    expect(filletKindHint()).toBeNull()
  })

  it('a new request replaces the old one', () => {
    startFillet('chamfer')
    startFillet('fillet')
    set({ objectTool: 'fillet' })
    expect(filletKindHint()).toBe('fillet')
  })
})

describe('the open fillet tool', () => {
  it('switches to the shape asked for', () => {
    Element.prototype.scrollIntoView ??= () => undefined
    openTool('fillet')
    render(createElement(HostContext.Provider, { value: {} as Host }, createElement(FilletTool)))
    expect(screen.queryByText('Radius')).not.toBeNull()
    // as the ribbon's, the shelf's and the ring's Chamfer do
    const ask = (kind: 'fillet' | 'chamfer') => act(() => (startFillet(kind), openTool('fillet')))
    ask('chamfer')
    expect(screen.queryByText('Radius')).toBeNull()
    expect(screen.queryByText('Distance')).not.toBeNull()
    ask('fillet')
    expect(screen.queryByText('Radius')).not.toBeNull()
  })
})
