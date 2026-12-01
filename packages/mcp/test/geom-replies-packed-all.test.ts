// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Every packed fixture of recorded engine replies in the repo gives back the text it was packed from. A packed file, in
// either packed form, stores the sha256 of that text (`source`); this reads each one, unpacks it and compares, so a
// byte changed in a packed file, or a pack that lost a value, fails here and not as an odd mesh in some replay.
import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { dirname, join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'
import { PACKED_FORMAT, PACKED_FORMAT_2, packReplies, readFixture, sha256, unpackReplies, wholeText, type FixtureContent, type Recorded } from './geom-replies-pack'

// SX_PACKED_FIXTURES_ROOT points the scan at another checkout, such as a scratch copy with a fixture changed on purpose
const root = process.env['SX_PACKED_FIXTURES_ROOT'] ?? join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..')

/** Fixtures known not to give their source text back. Each names the file and why; the test still checks that it fails. */
const KNOWN_BAD: Record<string, string> = {}

const PACKED: unknown[] = [PACKED_FORMAT, PACKED_FORMAT_2]
const format = (file: FixtureContent): unknown => (file.json as { format?: unknown }).format
const source = (file: FixtureContent): unknown => (file.json as { source?: unknown }).source

/** The packed fixtures: every tracked fixture gzip whose format is a packed one (the form the recorder writes, or the older one). */
export function packedFixtures(): { path: string; file: FixtureContent }[] {
  const tracked = execFileSync('git', ['ls-files', '-z', '--', '*.json.gz'], { cwd: root, encoding: 'utf8' }).split('\0').filter(Boolean)
  const found: { path: string; file: FixtureContent }[] = []
  for (const path of tracked) {
    const file = readFixture(readFileSync(join(root, path)))
    if (PACKED.includes(format(file))) found.push({ path, file })
  }
  return found
}

const fixtures = packedFixtures()
/** Whether a packed file gives back the text it was packed from; one too corrupt to unpack does not. */
const roundTrips = (file: FixtureContent): boolean => {
  try {
    return sha256(wholeText(unpackReplies(file))) === source(file)
  } catch {
    return false
  }
}

describe('every packed engine reply fixture', () => {
  it('finds the packed fixtures', () => {
    // a count floor, so a scan that finds none cannot pass; the fixtures only grow: 37 and the creative recordings' replies
    expect(fixtures.length).toBeGreaterThanOrEqual(38)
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
    // a scratch copy of one packed fixture's binary with its first byte flipped; the real file is not touched
    const real = fixtures.find((f) => format(f.file) === PACKED_FORMAT)!.file
    const blob = Buffer.from(real.blob!)
    blob[0] = blob[0]! ^ 0x01
    expect(roundTrips(real)).toBe(true)
    expect(roundTrips({ json: real.json, blob })).toBe(false)
  })

  it('detects a pack that lost a value', () => {
    const recorded: Record<string, Recorded[]> = { t: [{ op: 'a', request: 'r', reply: { v: Array.from({ length: 40 }, (_, i) => i / 3) } }] }
    const { head, blob } = packReplies(recorded)
    expect(roundTrips({ json: head, blob })).toBe(true)
    expect(roundTrips({ json: head, blob: Buffer.alloc(blob.length) })).toBe(false)
    expect(roundTrips({ json: head, blob: blob.subarray(1) })).toBe(false)
  })
})
