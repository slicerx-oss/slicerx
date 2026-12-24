// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// mimir's skills on the app's own project, where plates hold several objects, each with its placement and settings: a
// print schedule reads one copy's time and changes nothing, a cut goes by the object as it stands, the tolerance test
// gets a plate of its own, and a resume plan counts the layers of the object as it was printed.
import type { MeshHandle, MeshPart, SliceRequest } from '@slicerx/contracts'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { evalKb } from '../../pilot/evals/harness'
import { createCalibrate } from '../../pilot/skills/calibrate/index'
import { createCut } from '../../pilot/skills/cut/index'
import { createResumeFromLayer } from '../../pilot/skills/resume_from_layer/index'
import { createSchedule } from '../../pilot/skills/schedule/index'
import { createShared } from '../../pilot/src/shared'
import type { PilotTool, ToolContext, ToolHost } from '../../pilot/src/tool'
import { NO_MARGINS, setMarginSource } from '../src/plate/arrange'
import { history } from '../src/plate/history'
import { boxMesh } from '../src/plate/mesh-ops'
import { bounds, compose, dropToBed, sizeOf, type Vec3 } from '../src/plate/transform'
import { appStore, get, type PlateEntry } from '../src/state/store'
import { appProject } from '../src/workspaces/mimir/project'
import { liveEngine, wasmGeom } from './geom-engine'

vi.mock('../src/state/profile-sync', async (load) => ({ ...(await load<typeof import('../src/state/profile-sync')>()), profileReady: async () => {} }))

const engine = liveEngine ? await wasmGeom() : null
const geom = { run: (op: string, input: unknown) => engine!.call(op, input) }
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

const sizes = (e: PlateEntry): number[] => sizeOf(bounds(e.parts, e.transform)!).map((v) => Math.round(v * 10) / 10)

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

describe('the tolerance test', () => {
  const mesh = (p: MeshPart) => ({ positions: Array.from(p.positions), indices: Array.from(p.indices) })
  const two = { run: async () => ({ objects: [{ name: 'tolerance-plate', mesh: mesh(boxMesh(60, 30, 5)) }, { name: 'tolerance-peg-1', mesh: mesh(boxMesh(10, 10, 20)) }] }) }

  it('goes on a plate of its own, once, and leaves the open plate as it was', async () => {
    const mine = entry('mine', [40, 40, 10], [60, 60])
    appStore.setState({ plate: [mine] })
    const out = await run(createCalibrate(), { material: 'petg', tests: ['tolerance'] }, { geom: two, slicer: slicer() })
    expect(out.ok).not.toBe(false)
    expect(appProject({} as never)().plates().map((p) => p.items.map((i) => [i.objectId, i.copies]))).toEqual([
      [['mine', 1]],
      [['calib-tolerance-plate', 1], ['calib-tolerance-peg-1', 1]],
    ])
    expect(get().plate[0]!.transform).toEqual(mine.transform)
  })
})

describe('an object moved to another plate', () => {
  it('keeps its id, so its own settings still go with it', () => {
    appStore.setState({ plate: [entry('a', [40, 40, 10], [60, 60]), entry('b', [40, 40, 10], [150, 60])], objectSettings: { b: { wall_loops: 6 } } })
    appProject({} as never)().setPlates([{ index: 2, items: [{ objectId: 'b', copies: 2 }] }])
    expect(appProject({} as never)().plates().map((p) => p.items.map((i) => [i.objectId, i.copies]))).toEqual([[['a', 1]], [['b', 2]]])
  })

  it('does not share that id with a copy that goes on its old plate later', () => {
    const at = (...plates: number[]) => appProject({} as never)().setPlates(plates.map((index) => ({ index, items: [{ objectId: 'b', copies: 1 }] })))
    appStore.setState({ plate: [entry('b', [40, 40, 10], [150, 60])], plates: [{ id: 'plate-1', name: 'Plate 1', objects: [], settings: {} }, { id: 'plate-2', name: 'Plate 2', objects: [entry('c', [40, 40, 10], [60, 60])], settings: {} }] })
    at(1, 2)
    at(1, 3)
    at(1, 2, 3)
    const ids = appProject({} as never)().plates().flatMap((p) => p.items.map((i) => i.objectId))
    expect(ids).toHaveLength(4)
    expect(new Set(ids).size).toBe(4)
  })
})

describe.skipIf(!engine)('a cut of an object as it stands', () => {
  const pieces = () => get().plate.map(sizes)

  it('cuts a post turned upright at the height asked for', async () => {
    appStore.setState({ plate: [entry('post', [200, 40, 40], [128, 128], {}, { rotation: [0, 90, 0] })] })
    const out = await run(createCut(), { mode: 'split', printerModel: 'A1 mini', planeZ: 120, connector: 'none' }, { geom, slicer: slicer() })
    expect(out.summary).toMatch(/^2 /)
    expect(pieces()).toEqual([[40, 40, 120], [40, 40, 80]])
  })

  it('cuts a scaled object at the height it has on the plate', async () => {
    appStore.setState({ plate: [entry('post', [20, 20, 100], [128, 128], {}, { scale: [2, 2, 2] })] })
    await run(createCut(), { mode: 'split', printerModel: 'A1 mini', planeZ: 150, connector: 'none' }, { geom, slicer: slicer() })
    expect(pieces()).toEqual([[40, 40, 150], [40, 40, 50]])
  })

  it('splits an object scaled over the bed size into parts that fit', async () => {
    appStore.setState({ plate: [entry('post', [20, 20, 100], [128, 128], {}, { scale: [2, 2, 2] })] })
    const out = await run(createCut(), { mode: 'split', printerModel: 'A1 mini', connector: 'none' }, { geom, slicer: slicer() })
    expect(out.ok).not.toBe(false)
    expect(get().plate).toHaveLength(2)
    expect(pieces().reduce((h, s) => h + s[2]!, 0)).toBeCloseTo(200, 1)
  })
})

describe.skipIf(!engine)('a resume plan', () => {
  it('counts the layers of the object as it stood', async () => {
    appStore.setState({ plate: [entry('post', [100, 20, 20], [128, 128], {}, { rotation: [0, 90, 0], scale: [2, 2, 2] })] })
    const s = slicer()
    const out = await run(createResumeFromLayer(), { measuredHeightMm: 120, layerHeightMm: 0.2, firstLayerHeightMm: 0.2 }, { geom, slicer: s })
    expect(out.output).toMatchObject({ layerCount: 1000, resumeLayerNumber: 601, remainingHeightMm: 80 })
  })
})
