// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import { FEATURE, SXPV_EXTRA_BYTES, SXPV_EXTRA_FLAG, SXPV_SEGMENT_BYTES, type PreviewBuffers } from '@slicerx/contracts'
import type { InterleavedBufferAttribute, Mesh, Points } from 'three'
import { describe, expect, it } from 'vitest'
import { extrasFromBuffers, gcodeLineOf, Toolpaths } from '../src/toolpaths'
import { buildPreview, type Seg } from './sxpv-fixture'

function fake(withExtras: boolean): PreviewBuffers {
  const S = 3
  const raw = new ArrayBuffer(S * SXPV_SEGMENT_BYTES + S * SXPV_EXTRA_BYTES)
  const f = new Float32Array(raw, 0, S * 8)
  const xs = [[1, 2, 0.2], [3, 4, 0.2], [5, 6, 0.4]]
  xs.forEach((p, i) => {
    f[i * 8] = p[0] as number
    f[i * 8 + 1] = p[1] as number
    f[i * 8 + 4] = p[2] as number
  })
  const dv = new DataView(raw, S * SXPV_SEGMENT_BYTES)
  const rec = (i: number, fan: number, flags: number, temp: number, line: number): void => {
    dv.setUint8(i * 8, fan)
    dv.setUint8(i * 8 + 1, flags)
    dv.setUint16(i * 8 + 2, temp, true)
    dv.setUint32(i * 8 + 4, line, true)
  }
  rec(0, 255, SXPV_EXTRA_FLAG.seam | SXPV_EXTRA_FLAG.pathStart, 215, 10)
  rec(1, 128, SXPV_EXTRA_FLAG.retract, 215, 11)
  rec(2, 0, SXPV_EXTRA_FLAG.lift, 220, 12)
  return { raw, segmentCount: S, segmentsOffset: 0, extrasOffset: withExtras ? S * SXPV_SEGMENT_BYTES : -1 } as unknown as PreviewBuffers
}

describe('extras from an SXPV buffer', () => {
  it('reads fan percent, nozzle temperature and marker positions', () => {
    const e = extrasFromBuffers(fake(true))
    expect(Array.from(e?.fanPct ?? [])).toEqual([100, 50, 0])
    expect(Array.from(e?.nozzleC ?? [])).toEqual([215, 215, 220])
    expect(Array.from(e?.seams ?? []).map((v) => +v.toFixed(2))).toEqual([1, 2, 0.2])
    expect(Array.from(e?.retractions ?? []).map((v) => +v.toFixed(2))).toEqual([3, 4, 0.2])
    expect(Array.from(e?.lifts ?? []).map((v) => +v.toFixed(2))).toEqual([5, 6, 0.4])
  })

  it('has none when the buffer carries no extras', () => {
    expect(extrasFromBuffers(fake(false))).toBeNull()
    expect(gcodeLineOf(fake(false), 0)).toBe(0)
  })

  it('gives the G-code line of a segment and 0 outside the buffer', () => {
    const b = fake(true)
    expect(gcodeLineOf(b, 0)).toBe(10)
    expect(gcodeLineOf(b, 2)).toBe(12)
    expect(gcodeLineOf(b, 3)).toBe(0)
    expect(gcodeLineOf(b, -1)).toBe(0)
  })
})

describe('extras of a preview on the plate', () => {
  /** Three layers of forty segments with a fan, a temperature and flags that change along the way. */
  function preview(from = 0): PreviewBuffers {
    const b = buildPreview(Array.from({ length: 3 }, (_, k) => Array.from({ length: 40 }, (_, i): Seg => ({ a: [i, k], b: [i + 1, k], feature: FEATURE.outerWall, speed: 50 + i }))))
    const raw = new ArrayBuffer(b.raw.byteLength + b.segmentCount * SXPV_EXTRA_BYTES)
    new Uint8Array(raw).set(new Uint8Array(b.raw))
    const dv = new DataView(raw, b.raw.byteLength)
    for (let i = 0; i < b.segmentCount; i++) {
      dv.setUint8(i * SXPV_EXTRA_BYTES, (from + i * 7) % 256)
      dv.setUint8(i * SXPV_EXTRA_BYTES + 1, i % 9 === 0 ? SXPV_EXTRA_FLAG.seam : i % 11 === 0 ? SXPV_EXTRA_FLAG.retract : i % 13 === 0 ? SXPV_EXTRA_FLAG.lift : 0)
      dv.setUint16(i * SXPV_EXTRA_BYTES + 2, 200 + from + (i % 30), true)
    }
    return { ...b, raw, extrasOffset: b.raw.byteLength }
  }
  /** The preview with its extras read at once. */
  function atOnce(b: PreviewBuffers): Toolpaths {
    const t = new Toolpaths()
    t.set(b)
    t.setExtras(extrasFromBuffers(b))
    return t
  }
  const beads = (t: Toolpaths) => t.root.children.filter((c): c is Mesh => (c as Mesh).isMesh && !!(c as Mesh).geometry.getAttribute('aSegA'))
  const extra = (t: Toolpaths) => beads(t).map((m) => m.geometry.getAttribute('aExtra') as InterleavedBufferAttribute | undefined).map((a) => a && Array.from(a.data.array))
  const points = (t: Toolpaths) => (t.root.children.filter((c) => (c as Points).isPoints) as Points[]).map((p) => ({ at: Array.from(p.geometry.getAttribute('position').array), layer: Array.from(p.geometry.getAttribute('aLayer').array), visible: p.visible }))
  const same = (t: Toolpaths, b: PreviewBuffers) => {
    const ref = atOnce(b)
    ref.setMarkers({ seams: points(t).some((p) => p.visible) })
    expect(extra(t)[0]).toHaveLength(b.segmentCount * 2)
    expect(extra(t)).toEqual(extra(ref))
    expect(points(t)).toEqual(points(ref))
    expect(t.ranges()).toEqual(ref.ranges())
    expect(t.hasMarkers()).toEqual(ref.hasMarkers())
    expect(t.hasExtras()).toEqual(ref.hasExtras())
  }

  it('are read when something first shows them, the same as read at once', () => {
    const b = preview()
    const uses: Record<string, (t: Toolpaths) => void> = {
      fan: (t) => t.setColorMode('fan'),
      temperature: (t) => t.setColorMode('temperature'),
      markers: (t) => t.setMarkers({ seams: true }),
      ranges: (t) => void t.ranges(),
      'which markers': (t) => void t.hasMarkers(),
    }
    for (const use of Object.values(uses)) {
      const t = new Toolpaths()
      t.set(b)
      t.setColorMode('speed')
      t.setMarkers({ wipes: true })
      t.setGcodeMarkers({ wipes: new Float32Array([1, 0, 0.2]) })
      t.setGcodeMarkers({ wipes: null })
      expect(extra(t)).toEqual([undefined])
      expect(points(t)).toEqual([])
      expect(t.hasExtras()).toEqual({ fan: true, temperature: true })
      use(t)
      same(t, b)
    }
  })

  it('come at once with the next preview while they show, and are that preview\'s own', () => {
    const t = new Toolpaths()
    t.set(preview())
    t.setColorMode('fan')
    const next = preview(40)
    t.set(next)
    expect(extra(t)[0]).toHaveLength(next.segmentCount * 2)
    same(t, next)
    t.setColorMode('feature')
    t.set(preview(80))
    expect(extra(t)).toEqual([undefined])
    t.set(null)
    t.setColorMode('fan')
    expect(t.hasExtras()).toEqual({ fan: false, temperature: false })
  })

  it('stay as the host sets them, or cleared', () => {
    const t = new Toolpaths()
    t.set(preview())
    t.setExtras(null)
    t.setColorMode('temperature')
    expect(t.hasExtras()).toEqual({ fan: false, temperature: false })
    expect(extra(t)).toEqual([undefined])
    t.set(preview())
    t.setExtras({ seams: new Float32Array([1, 2, 0.2]) })
    expect(t.hasMarkers()).toMatchObject({ seams: true, retractions: false })
    expect(t.ranges().fan).toBeNull()
  })
})
