// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Every packed fixture of recorded engine replies in the repo gives back the text it was packed from. A packed file
// stores the sha256 of that text (`source`); this reads each one, unpacks it and compares, so a byte changed in a
// packed file, or a pack that lost a value, fails here and not as an odd mesh in some replay.
import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { dirname, join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'
import { gunzipSync } from 'node:zlib'
import { describe, expect, it } from 'vitest'
import { PACKED_FORMAT, packReplies, sha256, unpackReplies, wholeText, type PackedReplies, type Recorded } from './geom-replies-pack'

// SX_PACKED_FIXTURES_ROOT points the scan at another checkout, such as a scratch copy with a fixture changed on purpose
const root = process.env['SX_PACKED_FIXTURES_ROOT'] ?? join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..')

/** Fixtures known not to give their source text back. Each names the file and why; the test still checks that it fails. */
const KNOWN_BAD: Record<string, string> = {
  'packages/mcp/test/fixtures/feature-pattern-surface-replies.json.gz': 'its replies were edited after packing and the stored source was not updated; it matched its source before that edit',
}

/** The packed fixtures: every tracked gzip of JSON whose format is the packed one. */
export function packedFixtures(): { path: string; file: PackedReplies }[] {
  const tracked = execFileSync('git', ['ls-files', '-z', '--', '*.json.gz'], { cwd: root, encoding: 'utf8' }).split('\0').filter(Boolean)
  const found: { path: string; file: PackedReplies }[] = []
  for (const path of tracked) {
    const parsed = JSON.parse(gunzipSync(readFileSync(join(root, path))).toString('utf8')) as { format?: unknown }
    if (parsed.format === PACKED_FORMAT) found.push({ path, file: parsed as PackedReplies })
  }
  return found
}

const fixtures = packedFixtures()
const roundTrips = (file: PackedReplies): boolean => sha256(wholeText(unpackReplies(file))) === file.source

describe('every packed engine reply fixture', () => {
  it('finds the packed fixtures', () => {
    // a count floor, so a scan that finds none cannot pass; the fixtures only grow
    expect(fixtures.length).toBeGreaterThanOrEqual(37)
    expect(fixtures.every((f) => f.path.includes('/fixtures/'))).toBe(true)
  })

  for (const { path, file } of fixtures) {
    const name = relative(root, join(root, path))
    const bad = KNOWN_BAD[name]
    it(bad ? `${name} is known not to unpack to its source (${bad})` : `${name} unpacks to its source hash`, () => {
      expect(roundTrips(file)).toBe(bad === undefined)
    })
  }

  it('detects a changed byte in a packed fixture', () => {
    // a scratch copy of one packed fixture with one array's first byte flipped; the real file is not touched
    const real = fixtures[0]!.file
    const copy = JSON.parse(JSON.stringify(real)) as PackedReplies
    const key = Object.keys(copy.arrays)[0]!
    const raw = Buffer.from(copy.arrays[key]!.b, 'base64')
    raw[0] = raw[0]! ^ 0x01
    copy.arrays[key]!.b = raw.toString('base64')
    expect(roundTrips(real)).toBe(true)
    expect(roundTrips(copy)).toBe(false)
  })

  it('detects a pack that lost a value', () => {
    const recorded: Record<string, Recorded[]> = { t: [{ op: 'a', request: 'r', reply: { v: Array.from({ length: 40 }, (_, i) => i / 3) } }] }
    const packed = packReplies(recorded)
    expect(roundTrips(packed)).toBe(true)
    const key = Object.keys(packed.arrays)[0]!
    packed.arrays[key] = { t: 'f32', b: Buffer.from(new Float32Array(40).buffer).toString('base64') }
    expect(roundTrips(packed)).toBe(false)
  })
})
