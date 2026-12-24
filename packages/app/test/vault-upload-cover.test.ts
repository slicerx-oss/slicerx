// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The upload form's two sources each keep their own drawn cover: looking at a file and going back to the project must
// not send the project with the file's drawing.
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { createElement } from 'react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import type { Host, MeshHandle } from '@slicerx/contracts'
import { createStore } from '@slicerx/store'
import { HostContext } from '../src/host'
import { openUpload, resetSheets } from '../src/features/store/sheets'
import { UploadHost } from '../src/features/store/upload'
import { boxMesh } from '../src/plate/mesh-ops'
import { compose } from '../src/plate/transform'
import { set } from '../src/state/store'

const handle: MeshHandle = { id: 'a', hash: 'a', name: 'a', triangles: 12, bboxMm: [20, 20, 20], openEdges: 0, parts: [] }

/** A binary STL of a flat box, a different shape from the project's cube. */
function stl(): Uint8Array<ArrayBuffer> {
  const m = boxMesh(80, 20, 4)
  const n = m.indices.length / 3
  const out = new Uint8Array(84 + n * 50)
  const view = new DataView(out.buffer)
  view.setUint32(80, n, true)
  for (let t = 0; t < n; t++) for (let v = 0; v < 3; v++) for (let c = 0; c < 3; c++) view.setFloat32(84 + t * 50 + 12 + v * 12 + c * 4, m.positions[m.indices[t * 3 + v]! * 3 + c]!, true)
  return out
}

beforeEach(() => {
  // jsdom has no canvas: a picture here is a short text that names the pixels drawn.
  let drawn = 0
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockImplementation((() => ({ putImageData: (d: { data: Uint8ClampedArray }) => void (drawn = d.data.reduce((h, x) => (h * 31 + x) % 1_000_003, 7)) })) as never)
  vi.spyOn(HTMLCanvasElement.prototype, 'toBlob').mockImplementation((done: BlobCallback) => done(new Blob([`pixels ${drawn}`], { type: 'image/webp' })))
  vi.stubGlobal('ImageData', class { constructor(readonly data: Uint8ClampedArray, readonly width: number, readonly height: number) {} })
  let made = 0
  vi.stubGlobal('URL', class extends URL { static override createObjectURL = () => `blob:cover-${++made}`; static override revokeObjectURL = () => undefined })
  set({
    plates: [{ id: 'p1', name: 'Plate 1', objects: [], settings: { sequence: 'by-layer' } }],
    activePlate: 'p1',
    plate: [{ id: 'obj_a', name: 'Bracket', handle, parts: [boxMesh(20, 20, 20)], colors: ['#bd93f9'], transform: compose({ position: [128, 128, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }) }],
    slice: { status: 'idle' },
    objectSettings: {},
    overrides: {},
    layerMarks: {},
    namedValues: [],
  })
})
afterEach(() => {
  cleanup()
  resetSheets()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

/** Uploads the open project, after `before`, and answers with the cover its listing got. */
async function uploadProject(before: () => Promise<void>): Promise<string | undefined> {
  const store = createStore({ offline: true, signedInAs: 'marrow' })
  const host = { kind: 'web', capabilities: { secureStorage: false }, store } as unknown as Host
  render(createElement(QueryClientProvider, { client: new QueryClient({ defaultOptions: { queries: { retry: false } } }) }, createElement(HostContext.Provider, { value: host }, createElement(UploadHost))))
  act(() => openUpload('form'))
  await waitFor(() => expect(screen.getByTestId('upload-project-file').textContent).toMatch(/^Every plate as/))
  await before()
  await waitFor(() => expect(screen.getByTestId('upload-project-file').textContent).toMatch(/^Every plate as/))
  await act(async () => void (await new Promise((r) => setTimeout(r, 20))))
  await act(async () => void fireEvent.submit(screen.getByTestId('upload-form')))
  let cover: string | undefined
  await waitFor(async () => {
    const mine = (await store.myListings()).find((l) => l.title === 'Bracket')
    expect(mine?.coverUrl).toBeTruthy()
    cover = mine!.coverUrl
  })
  cleanup()
  resetSheets()
  return cover
}

it('sends the project with its own cover after a file was looked at', async () => {
  const own = await uploadProject(async () => undefined)
  const after = await uploadProject(async () => {
    fireEvent.click(screen.getByTestId('upload-source-file'))
    const bytes = stl()
    const file = new File([bytes], 'flat.stl')
    Object.defineProperty(file, 'arrayBuffer', { value: async () => bytes.buffer })
    await act(async () => void fireEvent.change(screen.getByTestId('upload-file'), { target: { files: [file] } }))
    await screen.findByText('flat.stl')
    await act(async () => void (await new Promise((r) => setTimeout(r, 20))))
    fireEvent.click(screen.getByTestId('upload-source-project'))
  })
  expect(after).toBe(own)
})
