// @vitest-environment jsdom
// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A whole viewport on a stand-in WebGL: which pointer a drag or a paint stroke follows, and that what the view draws
// and picks follows the plate, the preview's origin and the sketch section.
import { Matrix4, Vector3, type Box3, type Material, type Object3D } from 'three'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { FEATURE } from '@slicerx/contracts'
import { buildPreview } from './sxpv-fixture'

/** Stands in for any WebGL object: every property is another stand-in, every call returns one, and it reads as 0. */
function standIn(): unknown {
  const fn = function () {} as unknown as object
  const kept = new Map<PropertyKey, unknown>()
  const p: object = new Proxy(fn, {
    get(_t, k) {
      if (k === Symbol.toPrimitive) return () => 0
      if (k === 'then') return undefined
      if (!kept.has(k)) kept.set(k, standIn())
      return kept.get(k)
    },
    set(_t, k, v) {
      kept.set(k, v)
      return true
    },
    apply: () => p,
    construct: () => p,
  })
  return p
}

vi.mock('three', async (orig) => {
  const three = await orig<typeof import('three')>()
  return {
    ...three,
    WebGLRenderer: function WebGLRenderer() {
      return standIn()
    },
    PMREMGenerator: class {
      fromScene() {
        return { texture: new three.Texture() }
      }
      compileEquirectangularShader() {}
      dispose() {}
    },
    CubeCamera: class extends three.Object3D {
      update() {}
    },
  }
})

const { createViewport } = await import('../src/viewport')

const SIZE = { width: 800, height: 600 }
beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  vi.stubGlobal('requestAnimationFrame', () => 0)
  vi.stubGlobal('cancelAnimationFrame', () => {})
  vi.stubGlobal('matchMedia', () => ({ matches: false }))
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null)
  // 800 by 600 at the page corner, so screen points and picks line up
  vi.spyOn(HTMLCanvasElement.prototype, 'getBoundingClientRect').mockReturnValue({ left: 0, top: 0, ...SIZE, right: 800, bottom: 600, x: 0, y: 0, toJSON: () => ({}) } as DOMRect)
  Object.defineProperty(HTMLCanvasElement.prototype, 'clientWidth', { configurable: true, value: SIZE.width })
  Object.defineProperty(HTMLCanvasElement.prototype, 'clientHeight', { configurable: true, value: SIZE.height })
  Object.defineProperty(HTMLCanvasElement.prototype, 'setPointerCapture', { configurable: true, value: () => {} })
  Object.defineProperty(HTMLCanvasElement.prototype, 'releasePointerCapture', { configurable: true, value: () => {} })
})
afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  for (const k of ['clientWidth', 'clientHeight', 'setPointerCapture', 'releasePointerCapture']) delete (HTMLCanvasElement.prototype as unknown as Record<string, unknown>)[k]
})

const BED = { widthMm: 300, depthMm: 300, heightMm: 300 }
type Pt = [number, number]
type Part = { mesh: { material: Material }; wide?: { material: Material } }
type Inner = {
  canvas: HTMLCanvasElement
  camera: { position: Vector3 }
  objects: Map<string, { group: { matrix: Matrix4 }; parts: Part[] }>
  stage: { scene: Object3D; bedMatrix(): Matrix4 }
  toolpaths: { uniforms: { uCamObj: { value: Vector3 } } }
  framingBox(): Box3
  renderFrame(aoMix: number, moving: boolean): void
  arrowLayout(entries: unknown[]): { origin: [number, number, number]; length: number }
}

/** A 20 mm cube with its corner at (x, y) on the bed. */
function cube(id: string, x: number, y = 140) {
  const positions = new Float32Array([0, 0, 0, 20, 0, 0, 20, 20, 0, 0, 20, 0, 0, 0, 20, 20, 0, 20, 20, 20, 20, 0, 20, 20])
  const indices = new Uint32Array([0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7, 0, 1, 5, 0, 5, 4, 1, 2, 6, 1, 6, 5, 2, 3, 7, 2, 7, 6, 3, 0, 4, 3, 4, 7])
  return { id, name: id, transform: new Matrix4().makeTranslation(x, y, 0).toArray(), parts: [{ name: id, color: '#ff8800', positions, indices }] }
}

function view(...objects: ReturnType<typeof cube>[]) {
  const vp = createViewport(document.createElement('canvas'), { quality: 'low', reveal: false, adaptive: false })
  vi.runAllTimers()
  const inner = vp as unknown as Inner
  vp.setPlate({ bed: BED, objects })
  vp.view('iso', { animate: false })
  /** One pointer event: pointer 1 is the first finger, any other a later one. */
  const send = (type: 'down' | 'move' | 'up' | 'cancel', id: number, [x, y]: Pt, pointerType = 'touch', shiftKey = false) => {
    const e = new MouseEvent(`pointer${type}`, { clientX: x, clientY: y, button: type === 'move' ? -1 : 0, buttons: type === 'down' || type === 'move' ? 1 : 0, shiftKey, bubbles: true, cancelable: true })
    Object.assign(e, { pointerId: id, pointerType, isPrimary: id === 1 })
    inner.canvas.dispatchEvent(e)
  }
  return { vp, inner, send }
}

describe('a second finger while painting', () => {
  it('neither paints nor ends the stroke of the first', () => {
    const { vp, send } = view(cube('a', 80), cube('between', 140), cube('b', 200))
    vp.setTool('paint')
    const strokes: { objectId: string; edits: readonly { triangle: number; after: string | null }[] }[] = []
    vp.on('paintstroke', (s) => strokes.push(s))
    const top = (x: number, y = 150) => vp.screenOf!([x, y, 20])!
    send('down', 1, top(88))
    send('move', 1, top(90))
    // a palm or a second finger lands on another object, and both move
    send('down', 2, top(210))
    send('move', 2, top(212))
    send('move', 1, top(92))
    send('up', 2, top(212))
    expect(strokes).toEqual([])
    // the first finger still paints
    const before = vp.getPaintData!('a', 0, 'color')
    send('move', 1, top(97))
    expect(vp.getPaintData!('a', 0, 'color')).not.toEqual(before)
    send('up', 1, top(97))
    for (const id of ['between', 'b']) expect(vp.getPaintData!(id, 0, 'color'), id).toEqual({})
    expect(strokes.map((s) => s.objectId)).toEqual(['a'])
    expect(Object.fromEntries(strokes[0]!.edits.map((e) => [e.triangle, e.after]))).toEqual(vp.getPaintData!('a', 0, 'color'))
    vp.dispose()
  })
})

describe('toolpaths of a printer whose bed does not start at 0,0', () => {
  // machine (0, 0) is the middle of a 300 mm bed
  const machine = () => {
    const v = view()
    v.vp.setPreview(buildPreview([[{ a: [0, 0], b: [10, 0], feature: FEATURE.outerWall }], [{ a: [10, 0], b: [0, 0], feature: FEATURE.outerWall }]]))
    v.vp.setPreviewOrigin!(-150, -150)
    v.vp.setMode('preview')
    return v
  }

  it('picks the path under the click, and says where on the bed', () => {
    const { vp, send } = machine()
    const picks: ({ segment: number; layer: number; point: number[] } | null)[] = []
    vp.on('pathpick', (e) => picks.push(e))
    const at = vp.screenOf!([155, 150, 0.4])!
    send('down', 1, at, 'mouse')
    send('up', 1, at, 'mouse')
    expect(picks).toHaveLength(1)
    expect(picks[0]).toMatchObject({ segment: 1, layer: 1 })
    expect(picks[0]!.point[0]).toBeCloseTo(155, 0)
    expect(picks[0]!.point[1]).toBeCloseTo(150, 0)
    vp.dispose()
  })

  it('frames the paths where they are drawn', () => {
    const { vp, inner } = machine()
    const c = inner.framingBox().getCenter(new Vector3()).applyMatrix4(inner.stage.bedMatrix().invert())
    expect(c.x).toBeCloseTo(155)
    expect(c.y).toBeCloseTo(150)
    vp.dispose()
  })

  it('lights the beads from the camera in their own coordinates', () => {
    const { vp, inner } = machine()
    inner.renderFrame(0, false)
    const cam = inner.camera.position.clone().applyMatrix4(inner.stage.bedMatrix().invert())
    const seen = inner.toolpaths.uniforms.uCamObj.value
    expect(seen.x).toBeCloseTo(cam.x - 150)
    expect(seen.y).toBeCloseTo(cam.y - 150)
    expect(seen.z).toBeCloseTo(cam.z)
    vp.dispose()
  })
})
