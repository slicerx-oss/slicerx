// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Recorded engine replies are kept packed: each long number array (a mesh's positions, indices and face ids) once, as
// raw binary in the narrowest kind that keeps it. Unpacked they are the replies as recorded, byte for byte, so a replay
// hands the code under test the same meshes it got from the engine; a fixture written whole, or packed in the older
// base64 form, still replays as it is.
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { gunzipSync, gzipSync } from 'node:zlib'
import { describe, expect, it } from 'vitest'
import {
  PACKED_FORMAT,
  PACKED_FORMAT_2,
  packReplies,
  packedFile,
  readFixture,
  readReplies,
  sha256,
  unpackReplies,
  wholeText,
  type PackedHead,
  type PackedReplies2,
  type Recorded,
} from './geom-replies-pack'

const fixture = (name: string): Buffer => readFileSync(join(__dirname, 'fixtures', name))
/** A /3 file's bytes with its JSON line and binary given apart, so a test can break one of them. */
const file3 = (head: unknown, blob: Buffer): Buffer => gzipSync(Buffer.concat([Buffer.from(`${JSON.stringify(head)}\n`), blob]))

describe('packed engine replies', () => {
  it('gives back the design sweep replies byte for byte as they were recorded whole', () => {
    const file = readFixture(fixture('design-sweep-replies.json.gz'))
    const head = file.json as PackedHead
    expect(head.format).toBe(PACKED_FORMAT)
    const replies = unpackReplies(file)
    // `source` is the sha256 of the whole fixture's text before it was packed (pack-geom-replies.ts checked it then)
    expect(sha256(wholeText(replies))).toBe(head.source)
    // and the meshes are numbers again where the code reads them
    const sweep = Object.values(replies).flat().find((r) => r.op === 'sketch.sweep' && r.reply !== undefined)!.reply as { mesh: { positions: number[]; indices: number[] } }
    expect(sweep.mesh.positions.length % 3).toBe(0)
    expect(sweep.mesh.indices.every((i) => Number.isInteger(i) && i >= 0 && i < sweep.mesh.positions.length / 3)).toBe(true)
  })

  it('stores each long array once, in the narrowest binary that keeps every value, and leaves short ones inline', () => {
    const floats = Array.from({ length: 40 }, (_, i) => Math.fround(i * 0.37 - 5))
    const recorded: Record<string, Recorded[]> = {
      t: [
        { op: 'a', request: 'r1', reply: { mesh: { positions: floats, indices: Array.from({ length: 36 }, (_, i) => i), faces: Array.from({ length: 36 }, (_, i) => i - 5) }, tool: { positions: floats }, bounds: { min: [0, 0, 0], max: [1, 2, 3] } } },
        { op: 'b', request: 'r2', reply: { big: Array.from({ length: 33 }, (_, i) => 3_000_000_000 + i), fine: Array.from({ length: 33 }, (_, i) => i / 3), zero: [-0, ...Array.from({ length: 32 }, () => 1.5)], words: Array.from({ length: 40 }, () => 'x') } },
        { op: 'c', request: 'r3', error: 'refused' },
      ],
    }
    const { head, blob } = packReplies(recorded)
    // positions once for mesh and tool; indices u8, faces i8, big u32, fine f64, the -0 one f64 (f32 would lose the sign)
    expect(head.arrays.map((a) => a.t)).toEqual(['f32', 'u8', 'i8', 'u32', 'f64', 'f64'])
    expect(blob.length).toBe(40 * 4 + 36 + 36 + 33 * 4 + 33 * 8 + 33 * 8)
    expect(head.bytes).toBe(blob.length)
    const reply = head.replies['t']![0]!.reply as { mesh: { positions: unknown }; tool: { positions: unknown }; bounds: unknown }
    expect(reply.mesh.positions).toEqual({ $array: 0 })
    expect(reply.tool.positions).toEqual({ $array: 0 })
    expect(reply.bounds).toEqual({ min: [0, 0, 0], max: [1, 2, 3] })
    const back = readReplies(packedFile(recorded))
    expect(back).toEqual(recorded)
    expect(Object.is((back['t']![1]!.reply as { zero: number[] }).zero[0], -0)).toBe(true)
    expect(wholeText(back)).toBe(wholeText(recorded))
    expect(head.source).toBe(sha256(wholeText(recorded)))
  })

  it('keeps the JSON line readable: the replies as text, then the binary', () => {
    const raw = gunzipSync(packedFile({ t: [{ op: 'a', request: 'r', reply: { indices: Array.from({ length: 32 }, (_, i) => i), name: 'lid' } }] }))
    const end = raw.indexOf(0x0a)
    expect(JSON.parse(raw.subarray(0, end).toString('utf8'))).toEqual({
      format: PACKED_FORMAT,
      source: sha256(wholeText({ t: [{ op: 'a', request: 'r', reply: { indices: Array.from({ length: 32 }, (_, i) => i), name: 'lid' } }] })),
      bytes: 32,
      arrays: [{ t: 'u8', n: 32 }],
      replies: { t: [{ op: 'a', request: 'r', reply: { indices: { $array: 0 }, name: 'lid' } }] },
    })
    expect([...raw.subarray(end + 1)]).toEqual(Array.from({ length: 32 }, (_, i) => i))
  })

  it('falls back to wider integers for indices past 65535 and face ids past 255', () => {
    // a mesh of 70000 vertices: its indices need u32; face ids up to 300 need u16 and up to 70000 u32
    const n = 70_000
    const positions = Array.from({ length: n * 3 }, (_, i) => Math.fround((i % 997) * 0.25))
    const indices = Array.from({ length: n }, (_, i) => (i * 7919) % n)
    const small = Array.from({ length: 900 }, (_, i) => i % 60_000)
    const faces = Array.from({ length: 900 }, (_, i) => i % 301)
    const manyFaces = Array.from({ length: 900 }, (_, i) => i * 77)
    const tri = Array.from({ length: 900 }, (_, i) => i % 255)
    const recorded: Record<string, Recorded[]> = {
      big: [{ op: 'mesh', request: 'r', reply: { mesh: { positions, indices, faces, small }, more: { faces: manyFaces, tri } } }],
    }
    const { head, blob } = packReplies(recorded)
    expect(head.arrays.map((a) => a.t)).toEqual(['f32', 'u32', 'u16', 'u16', 'u32', 'u8'])
    expect(blob.length).toBe(n * 3 * 4 + n * 4 + 900 * 2 + 900 * 2 + 900 * 4 + 900)
    const gz = packedFile(recorded)
    const back = readReplies(gz)
    expect(back).toEqual(recorded)
    expect(sha256(wholeText(back))).toBe((readFixture(gz).json as PackedHead).source)
    expect(Math.max(...indices)).toBeGreaterThan(65535)
    expect(Math.max(...faces)).toBeGreaterThan(255)
  })

  it('still reads a fixture packed in the older base64 form', () => {
    const recorded: Record<string, Recorded[]> = {
      t: [{ op: 'a', request: 'r', reply: { positions: Array.from({ length: 33 }, (_, i) => i / 4), indices: Array.from({ length: 33 }, (_, i) => i), note: 'x' } }],
    }
    const b64 = (a: ArrayBufferView): string => Buffer.from(a.buffer, a.byteOffset, a.byteLength).toString('base64')
    const old: PackedReplies2 = {
      format: PACKED_FORMAT_2,
      source: sha256(wholeText(recorded)),
      arrays: {
        p: { t: 'f32', b: b64(new Float32Array(Array.from({ length: 33 }, (_, i) => i / 4))) },
        i: { t: 'i32', b: b64(new Int32Array(Array.from({ length: 33 }, (_, i) => i))) },
      },
      replies: { t: [{ op: 'a', request: 'r', reply: { positions: { $array: 'p' }, indices: { $array: 'i' }, note: 'x' } }] },
    }
    const back = readReplies(gzipSync(`${JSON.stringify(old)}\n`))
    expect(back).toEqual(recorded)
    expect(sha256(wholeText(back))).toBe(old.source)
    expect(() => readReplies(gzipSync(JSON.stringify({ ...old, arrays: {} })))).toThrow(/names array p and does not hold it/)
  })

  it('reads a fixture recorded whole as it is', () => {
    const whole = { t: [{ op: 'a', request: 'r', reply: { positions: [1, 2, 3] } }] }
    expect(readReplies(gzipSync(`${JSON.stringify(whole)}\n`))).toEqual(whole)
  })

  it('refuses a corrupt packed fixture, saying what is wrong with it', () => {
    const recorded: Record<string, Recorded[]> = { t: [{ op: 'a', request: 'r', reply: { indices: Array.from({ length: 40 }, (_, i) => i * 1000) } }] }
    const { head, blob } = packReplies(recorded)
    expect(head.arrays).toEqual([{ t: 'u16', n: 40 }])
    expect(readReplies(file3(head, blob))).toEqual(recorded)
    // binary cut short, or more of it than the line says
    expect(() => readReplies(file3(head, blob.subarray(0, 79)))).toThrow(`a ${PACKED_FORMAT} fixture is corrupt: its JSON line says 80 bytes of arrays follow and 79 do`)
    expect(() => readReplies(file3(head, Buffer.concat([blob, Buffer.alloc(2)])))).toThrow(/says 80 bytes of arrays follow and 82 do/)
    // a table that does not add up to the binary, an unknown kind, a bad length
    expect(() => readReplies(file3({ ...head, arrays: [{ t: 'u32', n: 40 }] }, blob))).toThrow(/its array table needs 160 bytes and 80 follow/)
    expect(() => readReplies(file3({ ...head, arrays: [{ t: 'u64', n: 10 }] }, blob))).toThrow(/array 0 has an unknown kind "u64"/)
    expect(() => readReplies(file3({ ...head, arrays: [{ t: 'u16', n: -1 }] }, blob))).toThrow(/array 0 has a length of -1/)
    // a reply naming an array the table does not hold
    const stray = { ...head, replies: { t: [{ op: 'a', request: 'r', reply: { indices: { $array: 3 } } }] } }
    expect(() => readReplies(file3(stray, blob))).toThrow(/a reply names array 3 and the table holds 1/)
    // the JSON line with no binary and no line end after it
    expect(() => readReplies(gzipSync(JSON.stringify(head)))).toThrow(/has no end to its JSON line: the file is cut short/)
    // a gzip stream cut short fails in gunzip, before any of it is read
    const gz = packedFile(recorded)
    expect(() => readReplies(gz.subarray(0, gz.length - 4))).toThrow()
  })
})
