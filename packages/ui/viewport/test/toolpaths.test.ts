// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import { describe, expect, it } from 'vitest'
import { FEATURE } from '@slicerx/contracts'
import { Vector3, type InstancedBufferGeometry, type InterleavedBufferAttribute, type Mesh } from 'three'
import { Toolpaths } from '../src/toolpaths'
import { buildPreview, type Seg } from './sxpv-fixture'

const seg = (x: number): Seg => ({ a: [x, 0], b: [x + 1, 0], feature: FEATURE.outerWall })
const preview = buildPreview([[seg(0), seg(1), seg(2)], [seg(3), seg(4)], [seg(5), seg(6), seg(7), seg(8)]])

function drawn(t: Toolpaths): { visible: boolean; count: number; offset: number } {
  const mesh = t.root.children.find((c) => (c as Mesh).isMesh && c.name !== 'nozzle') as Mesh
  const geo = mesh.geometry as InstancedBufferGeometry
  const a = geo.getAttribute('aSegA') as InterleavedBufferAttribute
  return { visible: mesh.visible, count: geo.instanceCount, offset: a.offset / 8 }
}

describe('Toolpaths ranges', () => {
  it('shows every layer after set()', () => {
    const t = new Toolpaths()
    t.set(preview)
    expect(t.visibleRange()).toEqual([0, 9])
    expect(drawn(t)).toEqual({ visible: true, count: 9, offset: 0 })
  })

  it('draws one contiguous instance range for a layer range and a move cut', () => {
    const t = new Toolpaths()
    t.set(preview)
    t.setRange(1, 2, 2)
    expect(t.visibleRange()).toEqual([3, 7])
    expect(drawn(t)).toEqual({ visible: true, count: 4, offset: 3 })
  })

  it('knows when the layer slider or the move cut shows less than the whole print', () => {
    const t = new Toolpaths()
    expect(t.narrowed()).toBe(false)
    t.set(preview)
    expect(t.narrowed()).toBe(false)
    t.setRange(0, 1, null)
    expect(t.narrowed()).toBe(true)
    t.setRange(1, 2, null)
    expect(t.narrowed()).toBe(true)
    t.setRange(0, 2, 3)
    expect(t.narrowed()).toBe(true)
    t.setRange(0, 2, null)
    expect(t.narrowed()).toBe(false)
  })

  it('clamps out-of-range layers and hides an empty range', () => {
    const t = new Toolpaths()
    t.set(preview)
    t.setRange(-5, 99, null)
    expect([t.lo, t.hi]).toEqual([0, 2])
    t.setRange(2, 2, 0)
    expect(t.visibleRange()).toEqual([5, 5])
    expect(drawn(t).visible).toBe(false)
  })

  it('reports speed and flow ranges from the segments', () => {
    const t = new Toolpaths()
    t.set(buildPreview([[{ ...seg(0), speed: 40, flow: 3 }, { ...seg(1), speed: 180, flow: 9 }]]))
    const r = t.ranges()
    expect(r.speed[0]).toBeCloseTo(40)
    expect(r.speed[1]).toBeCloseTo(180)
    expect(r.flow).toEqual([3, 9])
  })
})

describe('Toolpaths pick', () => {
  const at = (x: number, y: number, z: number, feature: number = FEATURE.outerWall): Seg => ({ a: [x, y], b: [x + 10, y], feature })

  it('returns the drawn path a ray hits first, with its layer and feature', async () => {
    const { Vector3 } = await import('three')
    const layers = [[at(0, 0, 0), at(0, 5, 0, FEATURE.sparseInfill)], [at(0, 0, 0)]]
    const b = buildPreview(layers)
    const t = new Toolpaths()
    t.set(b)
    const z1 = b.layerZ[1] ?? 0
    // Straight down onto the first wall: the top layer is hit first.
    const down = new Vector3(0, 0, -1)
    const top = t.pick(new Vector3(5, 0, 50), down, 0)
    expect(top).toMatchObject({ layer: 1, feature: FEATURE.outerWall })
    expect(top!.point[2]).toBeCloseTo(z1, 3)
    expect(t.pick(new Vector3(5, 5, 50), down, 0)).toMatchObject({ layer: 0, feature: FEATURE.sparseInfill, segment: 1 })
    // Nothing between the paths; hidden layers and hidden features cannot be hit.
    expect(t.pick(new Vector3(5, 2.5, 50), down, 0)).toBeNull()
    t.setRange(0, 0, null)
    expect(t.pick(new Vector3(5, 0, 50), down, 0)).toMatchObject({ layer: 0 })
    t.setFeatureMask(0x7fff & ~(1 << FEATURE.sparseInfill))
    expect(t.pick(new Vector3(5, 5, 50), down, 0)).toBeNull()
  })
})

describe('Toolpaths pick on a long print', () => {
  let seed = 5
  const rnd = () => (seed = (seed * 48271) % 2147483647) / 2147483647

  /** Every drawn segment tested in turn: what pick answers, without its blocks. */
  function everyOne(t: Toolpaths, mask: number, o: Vector3, d: Vector3, pxAngle: number): number | null {
    const b = t.buffers!
    const f = new Float32Array(b.raw, b.segmentsOffset, b.segmentCount * 8)
    const bytes = new Uint8Array(b.raw, b.segmentsOffset, b.segmentCount * 32)
    const u16 = new Uint16Array(b.raw, b.segmentsOffset, b.segmentCount * 16)
    const [from, to] = t.visibleRange()
    let best: number | null = null
    let bestT = Infinity
    for (let i = from; i < to; i++) {
      if (!((mask >> bytes[i * 32 + 24]!) & 1)) continue
      const [ax, ay, bx, by, z] = [f[i * 8]!, f[i * 8 + 1]!, f[i * 8 + 2]!, f[i * 8 + 3]!, f[i * 8 + 4]!]
      const [ex, ey, wx, wy, wz] = [bx - ax, by - ay, o.x - ax, o.y - ay, o.z - z]
      const de = d.x * ex + d.y * ey
      const dw = d.x * wx + d.y * wy + d.z * wz
      const den = ex * ex + ey * ey - de * de
      const s = Math.min(1, Math.max(0, den > 1e-9 ? (ex * wx + ey * wy - de * dw) / den : 0))
      const at = de * s - dw
      if (at <= 0 || at >= bestT) continue
      const r = u16[i * 16 + 10]! / 2000 + 2.5 * at * pxAngle
      if ((o.x + d.x * at - ax - ex * s) ** 2 + (o.y + d.y * at - ay - ey * s) ** 2 + (o.z + d.z * at - z) ** 2 > r * r) continue
      best = i
      bestT = at
    }
    return best
  }

  /** Layers of wandering walls and long infill lines, beads of several widths and features among them. */
  function print(x0: number) {
    const features = [FEATURE.outerWall, FEATURE.innerWall, FEATURE.sparseInfill, FEATURE.skirt]
    return buildPreview(
      Array.from({ length: 12 }, (_, k) => {
        let at: [number, number] = [x0, 0]
        return Array.from({ length: 700 + k * 13 }, (_, i): Seg => {
          const long = i % 40 > 30
          const to: [number, number] = long ? [x0 + rnd() * 80, rnd() * 80] : [at[0] + rnd() * 2 - 0.9, at[1] + rnd() * 2 - 0.9]
          const seg: Seg = { a: at, b: to, feature: features[Math.floor(i / 100) % 4]!, widthUm: 300 + Math.floor(rnd() * 500) }
          at = to
          return seg
        })
      }),
    )
  }

  it('hits the segment that testing every one hits, in any range and with features hidden', () => {
    const t = new Toolpaths()
    let hits = 0
    let misses = 0
    // a second preview on the plate is picked by its own segments
    for (const x0 of [0, 60]) {
      t.set(print(x0))
      for (let i = 0; i < 600; i++) {
        const lo = Math.floor(rnd() * 12)
        t.setRange(lo, lo + Math.floor(rnd() * (12 - lo)), rnd() < 0.5 ? null : Math.floor(rnd() * 700))
        const mask = rnd() < 0.5 ? 0x7fff : 0x7fff & ~(1 << FEATURE.outerWall)
        t.setFeatureMask(mask)
        const inside = i % 5 === 0
        const o = inside ? new Vector3(x0 + rnd() * 80, rnd() * 80, rnd() * 3) : new Vector3(x0 + rnd() * 300 - 110, rnd() * 300 - 110, 5 + rnd() * 200)
        const d = new Vector3(x0 + rnd() * 100 - 10, rnd() * 100 - 10, rnd() * 2.4).sub(o).normalize()
        const pxAngle = [0, 0.0005, 0.005][i % 3]!
        const want = everyOne(t, mask, o, d, pxAngle)
        expect(t.pick(o, d, pxAngle)?.segment ?? null).toBe(want)
        if (want === null) misses++
        else hits++
      }
    }
    expect(hits).toBeGreaterThan(200)
    expect(misses).toBeGreaterThan(100)
  })
})

describe('Toolpaths bead size', () => {
  // An overhang wall above a bridge flow of 1 comes as a taller bead (0.459 mm wide, 0.24 mm tall at 0.2 mm layers
  // and a flow of 1.2) beside a plain outer wall (0.45 mm, 0.2 mm).
  const beads = buildPreview([
    [
      { a: [0, 0], b: [10, 0], feature: FEATURE.outerWall, widthUm: 450, heightUm: 200 },
      { a: [10, 0], b: [10, 10], feature: FEATURE.overhangWall, widthUm: 459, heightUm: 240 },
    ],
  ])

  /** Each instance's bead as the vertex shader builds it from aSegB: width, height, and bottom and top z. */
  function bead(t: Toolpaths, i: number): { width: number; height: number; bottom: number; top: number } {
    const mesh = t.root.children.find((c) => (c as Mesh).isMesh && c.name !== 'nozzle') as Mesh
    const a = (mesh.geometry as InstancedBufferGeometry).getAttribute('aSegB') as InterleavedBufferAttribute
    const words = new Uint32Array(a.data.array.buffer, a.data.array.byteOffset, a.data.array.length)
    const o = i * a.data.stride + a.offset
    const top = new Float32Array(new Uint32Array([words[o] ?? 0]).buffer)[0] ?? 0
    const wh = words[o + 1] ?? 0
    const hw = (wh & 0xffff) * 0.0005
    const hh = (wh >>> 16) * 0.0005
    return { width: 2 * hw, height: 2 * hh, bottom: top - 2 * hh, top }
  }

  it('draws a segment at its own width and height, hanging below the layer top', () => {
    const t = new Toolpaths()
    t.set(beads)
    const wall = bead(t, 0)
    const overhang = bead(t, 1)
    expect(wall.width).toBeCloseTo(0.45, 6)
    expect(wall.height).toBeCloseTo(0.2, 6)
    expect(overhang.width).toBeCloseTo(0.459, 6)
    expect(overhang.height).toBeCloseTo(0.24, 6)
    expect(overhang.top).toBeCloseTo(wall.top, 6)
    expect(overhang.bottom).toBeCloseTo(wall.top - 0.24, 6)
  })

  it('spans the width and height color ranges to the taller bead', () => {
    const t = new Toolpaths()
    t.set(beads)
    const r = t.ranges()
    expect(r.width[0]).toBeCloseTo(0.45, 6)
    expect(r.width[1]).toBeCloseTo(0.459, 6)
    expect(r.height[0]).toBeCloseTo(0.2, 6)
    expect(r.height[1]).toBeCloseTo(0.24, 6)
  })
})

describe('Toolpaths tool colors and finishes', () => {
  // The app sends the slots' colors and finishes again whenever a printer reports its slots, about once a second. Each
  // change redraws the preview, which takes seconds on software graphics, so the same colors again must not count.
  it('reports a change only when the colors or finishes differ from the ones set', () => {
    const t = new Toolpaths()
    expect(t.setToolColors(['#e07a2e', '#3e6fc0'])).toBe(true)
    expect(t.setToolColors(['#e07a2e', '#3e6fc0'])).toBe(false)
    expect(t.setToolColors(['#e07a2e', '#ffffff'])).toBe(true)
    expect(t.setToolColors([])).toBe(true)
    expect(t.setToolColors([])).toBe(false)
    expect(t.setToolFinishes(['silk', 'matte'])).toBe(true)
    expect(t.setToolFinishes(['silk', 'matte'])).toBe(false)
    expect(t.setToolFinishes(['silk'])).toBe(true)
  })

  // A project holds 32 filaments: tools 17 to 32 draw in their own color and finish, not filament 16's.
  it('keeps a color and a finish for each of 32 tools', () => {
    const t = new Toolpaths()
    const colors = Array.from({ length: 32 }, (_, i) => (i === 31 ? '#ff0000' : '#0000ff'))
    t.setToolColors(colors)
    t.setToolFinishes(Array.from({ length: 32 }, (_, i) => (i === 31 ? 'silk' : 'matte')))
    const u = (t as unknown as { uniforms: Record<'uToolLut' | 'uFinishLut', { value: { image: { width: number; data: Float32Array } } }> }).uniforms
    const tool = u.uToolLut.value.image
    expect(tool.width).toBe(32)
    // red at tool 32, blue at tool 16
    expect(tool.data[31 * 4]!).toBeGreaterThan(tool.data[31 * 4 + 2]!)
    expect(tool.data[15 * 4 + 2]!).toBeGreaterThan(tool.data[15 * 4]!)
    const fin = u.uFinishLut.value.image
    expect(fin.width).toBe(32)
    expect([...fin.data.slice(31 * 4, 32 * 4)]).not.toEqual([...fin.data.slice(15 * 4, 16 * 4)])
  })
})
