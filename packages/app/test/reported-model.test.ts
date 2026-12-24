// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Adding a printer by hand under the wrong model: the test passes, says which model the printer reports, and Use takes
// that model. It is still the same printer, so the access code that just worked stays typed and goes out again.
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { createElement } from 'react'
import { afterEach, describe, expect, it } from 'vitest'
import type { Host } from '@slicerx/contracts'
import { HostContext } from '../src/host'
import { PrinterStep, usePrinterController, type PrinterController } from '../src/first-run/printer-step'
import { TEST_STEPS, type AppSetupHost } from '../src/first-run/setup-registry'

// jsdom has no scrollIntoView, which picking a brand or a model calls
Element.prototype.scrollIntoView ??= () => undefined

type Tested = Parameters<AppSetupHost['testConnection']>[0]

function mount() {
  const tested: Tested[] = []
  const setup = {
    keychain: true,
    scanRange: 'your local network',
    testConnection: async (input: Tested) => {
      tested.push(input)
      return { ok: true, steps: TEST_STEPS.map(({ id }) => ({ id, ok: true })), state: 'idle', reportedModel: 'X1 Carbon' }
    },
  } as unknown as AppSetupHost
  let ctl: PrinterController | null = null
  const Setup = () => {
    ctl = usePrinterController(setup)
    return createElement(PrinterStep, { ctl, onBack: null, onSkip: () => undefined, onSaved: () => undefined, onNoPrinter: () => undefined, helpVisible: false, phone: false })
  }
  render(createElement(HostContext.Provider, { value: { kind: 'desktop', capabilities: {} } as unknown as Host }, createElement(Setup)))
  return { tested, ctl: () => ctl! }
}

const field = (id: string) => document.getElementById(id) as HTMLInputElement
const press = (name: RegExp | string) => fireEvent.click(screen.getByRole('button', { name }))

describe('the model a printer reports, taken with Use', () => {
  afterEach(() => cleanup())

  async function connected() {
    const m = mount()
    fireEvent.click(screen.getByTestId('setup-printer-by-hand'))
    fireEvent.click(screen.getByTestId('setup-brand-bambu-lab'))
    fireEvent.click(screen.getByTestId('setup-model-bambu-p1s'))
    fireEvent.change(field('fr-f-host'), { target: { value: '192.168.1.52' } })
    fireEvent.change(field('fr-f-serial'), { target: { value: '00M00A123456789' } })
    fireEvent.change(field('fr-f-accessCode'), { target: { value: '12345678' } })
    await act(async () => m.ctl().runTest())
    expect(m.tested.map((t) => t.credential)).toEqual(['12345678'])
    return m
  }

  it('keeps the access code in its field, and tests with it again', async () => {
    const m = await connected()
    await waitFor(() => press('Use'))
    expect(m.ctl().form.modelId).toBe('bambu-x1-carbon')
    expect(m.ctl().form.secretLengths.accessCode).toBe(8)
    await act(async () => m.ctl().runTest())
    expect(m.tested[1]?.credential).toBe('12345678')
    expect(field('fr-f-accessCode').value).toBe('12345678')
  })

  it('forgets the code when another model is picked by hand', async () => {
    const m = await connected()
    fireEvent.click(screen.getByTestId('setup-model-bambu-a1'))
    expect(m.ctl().form.secretLengths.accessCode ?? 0).toBe(0)
    expect(field('fr-f-accessCode').value).toBe('')
  })
})
