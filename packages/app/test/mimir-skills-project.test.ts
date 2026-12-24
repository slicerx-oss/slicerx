// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// mimir's skills on the app's own project, where plates hold several objects, each with its placement and settings: a
// print schedule reads one copy's time and changes nothing.
import type { MeshHandle, SliceRequest } from '@slicerx/contracts'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { evalKb } from '../../pilot/evals/harness'
import { createSchedule } from '../../pilot/skills/schedule/index'
import { createShared } from '../../pilot/src/shared'
import type { PilotTool, ToolContext, ToolHost } from '../../pilot/src/tool'
import { NO_MARGINS, setMarginSource } from '../src/plate/arrange'
import { history } from '../src/plate/history'
import { boxMesh } from '../src/plate/mesh-ops'
import { compose, dropToBed, type Vec3 } from '../src/plate/transform'
import { appStore, get, type PlateEntry } from '../src/state/store'
import { appProject } from '../src/workspaces/mimir/project'

vi.mock('../src/state/profile-sync', async (load) => ({ ...(await load<typeof import('../src/state/profile-sync')>()), profileReady: async () => {} }))

const handle = (id: string): MeshHandle => ({ id, hash: id, name: id, triangles: 12, bboxMm: [1, 1, 1], openEdges: 0, parts: [] })

/** A box standing at x, y, turned and scaled as given. */
function entry(id: string, size: Vec3, at: [number, number], more: Partial<PlateEntry> = {}, place: { rotation?: Vec3; scale?: Vec3 } = {}): PlateEntry {
  const parts = [boxMesh(...size)]
  const transform = dropToBed(parts, compose({ position: [at[0], at[1], 0], rotation: place.rotation ?? [0, 0, 0], scale: place.scale ?? [1, 1, 1] }))
  return { id, name: id, handle: handle(id), parts, colors: ['#bd93f9'], transform, ...more }
}

/** Counts an hour and 10 g for every object it is given, and keeps the requests. */
function slicer() {
  const requests: SliceRequest[] = []
  return {
    requests,
    loadParts: async (name: string) => handle(name),
    slice: async (req: SliceRequest) => {
      requests.push(req)
      const n = req.plate.objects.length
      return { id: 's', layerCount: 10, layerTimeS: new Float32Array(), stats: { timeS: 3600 * n, filamentG: [10 * n] } }
    },
    release: () => undefined,
  }
}

const printers = { list: async () => [], status: async () => null, callTool: async () => Promise.reject(new Error('none')) }

async function run(tool: unknown, input: Record<string, unknown>, host: Record<string, unknown>) {
  const t = tool as PilotTool<Record<string, unknown>>
  const ctx: ToolContext = { host: { printers, ...host } as unknown as ToolHost, sessionId: 's', callId: 'c', signal: new AbortController().signal, context: {}, today: '2026-09-30', kb: evalKb(), project: appProject(host as never)(), progress: () => undefined }
  return t.run(t.input.parse(input), ctx)
}

beforeEach(() => {
  setMarginSource(() => NO_MARGINS)
  appStore.setState({ plate: [], plates: [{ id: 'plate-1', name: 'Plate 1', objects: [], settings: {} }], activePlate: 'plate-1', selection: null, selectedIds: [], historyEdit: null, objectSettings: {}, timeline: { bodies: [], items: [], marker: 0 }, bed: { ...get().bed, widthMm: 256, depthMm: 256, heightMm: 256 }, printerSlots: [], toast: null })
  history().clear()
})

describe('a print schedule', () => {
  /** A on plate 1, four of B on plate 2, which has a name and settings of its own. */
  function twoPlates(a: Vec3) {
    const copies = [1, 2, 3].map((k) => entry(`b${k}`, [40, 40, 10], [40 + 50 * k, 60], { instanceOf: 'b' }))
    appStore.setState({
      plate: [entry('a', a, [128, 128])],
      plates: [{ id: 'plate-1', name: 'Plate 1', objects: [], settings: {} }, { id: 'plate-2', name: 'Clips', objects: [entry('b', [40, 40, 10], [40, 60]), ...copies], settings: { printSequence: 'by object' } as never }],
      objectSettings: { b: { wall_loops: 6 } },
    })
  }

  it.each([['with no room beside the other object', [230, 230, 10]], ['with room beside it', [40, 40, 10]]] as const)('leaves the plates as they are and times one copy, %s', async (_name, a) => {
    twoPlates([...a])
    const { plate, plates, objectSettings } = get()
    const s = slicer()
    const out = await run(createSchedule(createShared()), { jobs: [{ objectId: 'b', copies: 20, material: 'PLA' }] }, { slicer: s })
    expect({ plate: get().plate, plates: get().plates, objectSettings: get().objectSettings }).toEqual({ plate, plates, objectSettings })
    expect(s.requests.map((r) => r.plate.objects.map((o) => o.id))).toEqual([['b']])
    // with its own settings
    expect(s.requests[0]!.plate.objects[0]!.settings).toEqual({ wall_loops: 6 })
    expect(JSON.stringify(out.output)).not.toMatch(/failed/)
  })
})
