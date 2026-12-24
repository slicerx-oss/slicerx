// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The layer time in the playback bar: whole seconds, with a full minute carried into the minutes.
import { cleanup, render } from '@testing-library/react'
import { createElement } from 'react'
import { afterEach, describe, expect, it } from 'vitest'
import { SXPV_HEADER_BYTES, SXPV_MAGIC, SXPV_SEGMENT_BYTES, SXPV_VERSION, readPreview } from '@slicerx/contracts'
import { set } from '../src/state/store'
import { LayerDock } from '../src/workspaces/preview/preview-hud'

/** One layer of one move that takes `seconds`. */
function preview(seconds: number) {
  const raw = new ArrayBuffer(SXPV_HEADER_BYTES + 2 * 4 + 8 + SXPV_SEGMENT_BYTES)
  const dv = new DataView(raw)
  dv.setUint32(0, SXPV_MAGIC, true)
  dv.setUint16(4, SXPV_VERSION, true)
  dv.setUint32(8, 1, true)
  dv.setUint32(12, 1, true)
  dv.setUint32(20, 1, true)
  dv.setFloat32(24, 0.2, true)
  const o = SXPV_HEADER_BYTES
  dv.setUint32(o + 4, 1, true)
  dv.setFloat32(o + 8, 0.2, true)
  dv.setFloat32(o + 12, seconds, true)
  dv.setFloat32(o + 16 + 8, 10, true)
  dv.setFloat32(o + 16 + 16, 0.2, true)
  dv.setUint16(o + 16 + 26, 1000, true)
  return readPreview(raw)
}

afterEach(() => {
  cleanup()
  set({ preview: null })
})

describe('the layer time in the playback bar', () => {
  it.each([
    [12.4, '12 s'],
    [59.6, '1m 0s'],
    [95, '1m 35s'],
    [119.6, '2m 0s'],
  ])('%d s reads %s', (seconds, text) => {
    set({ preview: preview(seconds), layerHi: 1, moveCut: 1, toolChange: null, workspace: 'preview' })
    const { container } = render(createElement(LayerDock))
    expect(container.querySelector('.dock-lt b')?.textContent).toBe(text)
  })
})
