// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The packed form of a fixture of recorded engine replies (geom-engine.ts records them, pack-geom-replies.ts converts a
// fixture written whole or in the older packed form). It has no test runner in it, so the converter script can load it
// on its own.
import { createHash } from 'node:crypto'
import { gunzipSync, gzipSync } from 'node:zlib'

/** One recorded engine call, as geom-engine.ts records it. */
export interface Recorded {
  op: string
  /** A hash of the request without its key salt; requests carry whole meshes, so the file keeps only this. */
  request: string
  reply?: unknown
  error?: string
}

/**
 * The packed fixture form the recorder writes: a line of JSON (the replies, with each long run of numbers replaced by
 * its place in a table), then the table's numbers as raw little-endian binary, each array in the narrowest kind that
 * keeps every value. The whole file is gzipped.
 */
export const PACKED_FORMAT = 'geom-replies/3'
/** The older packed form, read still: one JSON document holding each array as base64 of i32, u32, f32 or f64. */
export const PACKED_FORMAT_2 = 'geom-replies/2'
/** Number arrays shorter than this stay inline: a vertex, a bounds corner, a short list costs less as it is. */
const PACK_MIN = 32

const VIEW = { u8: Uint8Array, i8: Int8Array, u16: Uint16Array, i16: Int16Array, u32: Uint32Array, i32: Int32Array, f32: Float32Array, f64: Float64Array } as const
type ArrayKind = keyof typeof VIEW

/** The JSON line of a geom-replies/3 file. */
export interface PackedHead {
  format: typeof PACKED_FORMAT
  /** sha256 of the whole form's text (`wholeText`), so a test can check the packed file gives it back byte for byte. */
  source: string
  /** How many bytes of binary follow the line: every array's values, one after another, in table order. */
  bytes: number
  /** The table: each array's kind and length. A reply names an array as `{ "$array": <its place in the table> }`. */
  arrays: { t: ArrayKind; n: number }[]
  replies: Record<string, Recorded[]>
}
/** A packed fixture before it is written: the JSON line and the binary after it. */
export interface PackedReplies {
  head: PackedHead
  blob: Buffer
}
/** The geom-replies/2 document: each array as base64, keyed by a hash of it. */
export interface PackedReplies2 {
  format: typeof PACKED_FORMAT_2
  source: string
  arrays: Record<string, { t: 'i32' | 'u32' | 'f32' | 'f64'; b: string }>
  replies: Record<string, Recorded[]>
}

/** The text a fixture held whole, before packing: the recording as JSON on one line. */
export const wholeText = (recorded: Record<string, Recorded[]>): string => `${JSON.stringify(recorded)}\n`
export const sha256 = (text: string | Buffer): string => createHash('sha256').update(text).digest('hex')

const f32 = new Float32Array(1)
/** Integer kinds narrowest first, each with the range it holds. */
const INTS: [ArrayKind, number, number][] = [
  ['u8', 0, 0xff],
  ['i8', -0x80, 0x7f],
  ['u16', 0, 0xffff],
  ['i16', -0x8000, 0x7fff],
  ['u32', 0, 0xffffffff],
  ['i32', -0x80000000, 0x7fffffff],
]
/** The narrowest binary kind that gives back every value exactly. */
function kindOf(a: readonly number[]): ArrayKind {
  // -0 is kept by f64 only: an integer array would give back 0, and so would f32 once written as JSON
  let int = true
  let lo = Infinity
  let hi = -Infinity
  for (const v of a) {
    if (!Number.isInteger(v) || Object.is(v, -0)) int = false
    if (v < lo) lo = v
    if (v > hi) hi = v
  }
  if (int) for (const [t, min, max] of INTS) if (lo >= min && hi <= max) return t
  if (a.every((v) => ((f32[0] = v), f32[0] === v && !Object.is(v, -0)))) return 'f32'
  return 'f64'
}

/**
 * `recorded` with every long array of plain numbers (a mesh's positions, indices and face ids) moved into one table, each
 * distinct array once: a reply's tool mesh and a saved file's parts repeat the step meshes. Indices that fit take two
 * bytes each and face ids one. Unpacked, every value comes back exactly as recorded.
 */
export function packReplies(recorded: Record<string, Recorded[]>): PackedReplies {
  const arrays: PackedHead['arrays'] = []
  const parts: Buffer[] = []
  const seen = new Map<string, number>()
  let bytes = 0
  const walk = (v: unknown): unknown => {
    if (Array.isArray(v)) {
      if (v.length >= PACK_MIN && v.every((x) => typeof x === 'number' && Number.isFinite(x))) {
        const nums = v as number[]
        const t = kindOf(nums)
        const raw = Buffer.from(new VIEW[t](nums).buffer)
        const key = `${t}:${sha256(raw)}`
        let at = seen.get(key)
        if (at === undefined) {
          at = arrays.length
          seen.set(key, at)
          arrays.push({ t, n: nums.length })
          parts.push(raw)
          bytes += raw.length
        }
        return { $array: at }
      }
      return v.map(walk)
    }
    if (!v || typeof v !== 'object') return v
    return Object.fromEntries(Object.entries(v).map(([k, c]) => [k, walk(c)]))
  }
  const replies = walk(recorded) as Record<string, Recorded[]>
  return { head: { format: PACKED_FORMAT, source: sha256(wholeText(recorded)), bytes, arrays, replies }, blob: Buffer.concat(parts, bytes) }
}

/** The file the recorder writes for `recorded`: the packed form, gzipped. */
export function packedFile(recorded: Record<string, Recorded[]>): Buffer {
  const { head, blob } = packReplies(recorded)
  return gzipSync(Buffer.concat([Buffer.from(`${JSON.stringify(head)}\n`), blob]), { level: 9 })
}

/** What a fixture file holds: its JSON (whole replies, geom-replies/2, or the /3 line) and, for /3, the binary after it. */
export interface FixtureContent {
  json: unknown
  blob?: Buffer
}
const HEAD3 = Buffer.from(`{"format":"${PACKED_FORMAT}"`)
/** Reads a fixture file's bytes (gzipped, in any of the forms the recorder has written). */
export function readFixture(gz: Buffer): FixtureContent {
  const raw = gunzipSync(gz)
  if (!raw.subarray(0, HEAD3.length).equals(HEAD3)) return { json: JSON.parse(raw.toString('utf8')) }
  const end = raw.indexOf(0x0a)
  if (end < 0) throw new Error(`a ${PACKED_FORMAT} fixture has no end to its JSON line: the file is cut short`)
  return { json: JSON.parse(raw.subarray(0, end).toString('utf8')), blob: raw.subarray(end + 1) }
}

/** The replies in a fixture, as `readFixture` gives it: packed in either form, or recorded whole as before. */
export function unpackReplies(content: FixtureContent): Record<string, Recorded[]> {
  const f = content.json as { format?: unknown }
  if (f?.format === PACKED_FORMAT) return unpack3(f as PackedHead, content.blob)
  if (f?.format === PACKED_FORMAT_2) return unpack2(f as PackedReplies2)
  return content.json as Record<string, Recorded[]>
}

/** The replies of a fixture file's bytes. */
export const readReplies = (gz: Buffer): Record<string, Recorded[]> => unpackReplies(readFixture(gz))

/** The values of `bytes` read as `t`, from a copy, so they sit on a boundary their kind can be read at. */
const numbers = (t: ArrayKind, bytes: Uint8Array): number[] => Array.from(new VIEW[t](new Uint8Array(bytes).buffer))

/** `v` with every `{ $array: ref }` replaced by `get(ref)`. */
function resolve(v: unknown, get: (ref: unknown) => number[]): unknown {
  if (Array.isArray(v)) return v.map((c) => resolve(c, get))
  if (!v || typeof v !== 'object') return v
  if ('$array' in v && Object.keys(v).length === 1) return get((v as { $array: unknown }).$array)
  return Object.fromEntries(Object.entries(v).map(([k, c]) => [k, resolve(c, get)]))
}

function unpack3(head: PackedHead, blob: Buffer | undefined): Record<string, Recorded[]> {
  const bad = (why: string): Error => new Error(`a ${PACKED_FORMAT} fixture is corrupt: ${why}`)
  if (!blob) throw bad('it has no binary after its JSON line')
  if (!Array.isArray(head.arrays) || !Number.isInteger(head.bytes)) throw bad('its JSON line has no array table')
  if (blob.length !== head.bytes) throw bad(`its JSON line says ${head.bytes} bytes of arrays follow and ${blob.length} do`)
  const offsets: number[] = []
  let at = 0
  for (const [i, { t, n }] of head.arrays.entries()) {
    if (!Object.hasOwn(VIEW, t)) throw bad(`array ${i} has an unknown kind ${JSON.stringify(t)}`)
    if (!Number.isInteger(n) || n < 0) throw bad(`array ${i} has a length of ${JSON.stringify(n)}`)
    offsets.push(at)
    at += n * VIEW[t].BYTES_PER_ELEMENT
  }
  if (at !== blob.length) throw bad(`its array table needs ${at} bytes and ${blob.length} follow`)
  return resolve(head.replies ?? {}, (ref) => {
    if (typeof ref !== 'number' || !Number.isInteger(ref) || ref < 0 || ref >= head.arrays.length) throw bad(`a reply names array ${JSON.stringify(ref)} and the table holds ${head.arrays.length}`)
    const { t, n } = head.arrays[ref]!
    return numbers(t, blob.subarray(offsets[ref]!, offsets[ref]! + n * VIEW[t].BYTES_PER_ELEMENT))
  }) as Record<string, Recorded[]>
}

function unpack2(f: PackedReplies2): Record<string, Recorded[]> {
  const arrays = f.arrays ?? {}
  return resolve(f.replies ?? {}, (ref) => {
    const a = typeof ref === 'string' ? arrays[ref] : undefined
    if (!a) throw new Error(`a packed fixture names array ${String(ref)} and does not hold it`)
    return numbers(a.t, Buffer.from(a.b, 'base64'))
  }) as Record<string, Recorded[]>
}
