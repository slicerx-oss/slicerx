// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The browser's slicer names the G-code file from the plate's name and number and the project's name, and checks
// collisions with the printer the request names. It used to drop all four, so every plate exported under one name.
import { describe, expect, it } from 'vitest'
import type { SliceOptions } from '@slicerx/contracts'
import { createWasmSlicer } from '../../core/web/src/pool'

const info = { layerCount: 4, layerZ: [0.2], layerTimeS: [1], stats: { filament_mm: [1], filament_g: [1], cost: 0, tool_changes: 0, time_s: 1 }, stageMicros: {}, warnings: [] }

/** A worker that answers the pool's messages and keeps the options of every request it gets. */
class FakeWorker {
  onmessage: ((ev: { data: unknown }) => void) | null = null
  readonly got: { type: string; options: SliceOptions }[] = []
  postMessage(m: { type: string; call: number; request?: string }): void {
    if (m.request) this.got.push({ type: m.type, options: (JSON.parse(m.request) as { options: SliceOptions }).options })
    const send = (data: unknown) => setTimeout(() => this.onmessage?.({ data }), 1)
    if (m.type === 'init') send({ type: 'ready' })
    else if (m.type === 'slice') send({ type: 'sliced', call: m.call, info, gcode: new ArrayBuffer(0), sxpv: new ArrayBuffer(0), ms: 1 })
    else if (m.type === 'finalize') send({ type: 'finalized', call: m.call, data: new ArrayBuffer(0), format: 'gcode' })
  }
  terminate(): void {}
}

describe('the options the browser slicer passes to the engine', () => {
  it('has the plate, project and printer names in every shard and in the joining step', async () => {
    const worker = new FakeWorker()
    const wasm = new WebAssembly.Module(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]))
    const slicer = await createWasmSlicer({ wasm, workers: 1, warmUp: false, createWorker: () => worker as unknown as Worker })
    const names = { plateName: 'Left side', plateNumber: 3, modelName: 'Robot', printerId: 'bambu-h2d' }
    await slicer.slice({ plate: { objects: [] }, config: {}, options: { shards: 2, ...names } } as never)
    expect(worker.got.map((g) => g.type)).toEqual(['slice', 'slice', 'finalize'])
    for (const g of worker.got) expect(g.options).toMatchObject(names)
  })
})
