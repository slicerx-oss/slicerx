// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Turns a fixture of recorded engine replies that was written whole, or packed in the older geom-replies/2 form, into
// the packed form the recorder writes now (geom-replies-pack.ts): the same replies, each long number array stored once
// as raw binary. It checks the new file unpacks to the same text byte for byte (and, for a /2 file, to the hash that
// file stored) before it writes, and leaves a fixture that is packed in the new form already as it is.
//   packages/mcp: ./node_modules/.bin/tsx test/pack-geom-replies.ts test/fixtures/<name>.json.gz
import { readFileSync, writeFileSync } from 'node:fs'
import { gunzipSync } from 'node:zlib'
import { PACKED_FORMAT, PACKED_FORMAT_2, packedFile, readFixture, sha256, unpackReplies, wholeText, type PackedHead, type PackedReplies2 } from './geom-replies-pack'

for (const file of process.argv.slice(2)) {
  const before = readFileSync(file)
  const content = readFixture(before)
  const format = (content.json as { format?: unknown }).format
  if (format === PACKED_FORMAT) {
    console.log(`${file}: packed already`)
    continue
  }
  const recorded = unpackReplies(content)
  const text = wholeText(recorded)
  // a /2 fixture carries the hash of the text it was packed from; a whole one is that text, one line as the recorder wrote it
  const want = format === PACKED_FORMAT_2 ? (content.json as PackedReplies2).source : sha256(gunzipSync(before))
  if (sha256(text) !== want) throw new Error(`${file}: its replies do not give back the text it was recorded as`)
  const gz = packedFile(recorded)
  const back = readFixture(gz)
  if (wholeText(unpackReplies(back)) !== text || (back.json as PackedHead).source !== want) {
    throw new Error(`${file}: the packed form does not unpack to the same replies`)
  }
  writeFileSync(file, gz)
  console.log(`${file}: ${format ?? 'whole'} to ${PACKED_FORMAT}, ${before.length} to ${gz.length} bytes gzipped, ${(back.json as PackedHead).arrays.length} arrays`)
}
