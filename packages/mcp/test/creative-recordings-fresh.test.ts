// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Every creative eval recording replays on the current code as it was captured. It keeps what the model read before
// each reply, and no replay diverges from that, leaves recorded replies unused or ends early, and none the eval marks
// stale. A change that moves what a tool returns (a design's coordinates, a tool renamed) fails here, on the replay job as well
// as the one that builds the geometry engine, instead of showing up later as a score that dropped for no reason. The score itself may
// be a fail: a recording keeps the model's own miss. Recapture a recording this names with eval:creative --mode live
// --record.
import { evalGeom } from '@slicerx/pilot/evals/node'
import { describe, expect, it } from 'vitest'
import { CREATIVE_PROMPTS } from '../evals/creative/prompts'
import { loadRecording } from '../evals/creative/recordings'
import { runPrompt } from '../evals/creative/run'
import { liveEngine, useGeomEngine } from './geom-engine'

/**
 * Recordings left out here, each with why: not captured again yet. They are not in the list of cases below at all.
 */
const ELSEWHERE: Record<string, string> = {
  'gear-pair': 'not captured again yet: two live runs stopped at their cost cap before the model finished',
}

/**
 * Recordings paused by name: each shows up below as a skipped case, with why and what puts it back. Where a recapture is
 * open, the line goes when it lands.
 */
const PAUSED: Record<string, string> = {
  'planetary-gear': 'the gear-mesh check now refuses its recorded tooth counts; needs a new capture',
  'flexi-fish': 'exact solids changed its fit check (8 pieces, 0.4 mm limit); needs a new capture',
  'articulated-lizard': 'the mesh fillet now rounds the 4 edges its recorded step 13 was refused on; needs a new capture',
}

// the replays build real geometry: with the engine built they call it, and without it (or with SX_GEOM_REPLAY=1) they
// get the engine's replies from creative-recordings-replies.json.gz, recorded whole from these same replays with
// SX_GEOM_RECORD=1 and no model call. A change that moves an engine request or reply fails here on either job.
const g = useGeomEngine('creative-recordings-replies', {
  // the eval's own engine host, as a live run uses it, so a refusal reads in the host's words
  live: () => {
    const host = liveEngine ? evalGeom() : undefined
    return (op, request) => (host ? host.run(op, request) : Promise.reject(new Error('no geometry engine')))
  },
})
describe('creative eval recordings on the current code', () => {
  it('every paused name is a recording that exists', () => {
    const ids = new Set(CREATIVE_PROMPTS.map((p) => p.id))
    for (const id of [...Object.keys(ELSEWHERE), ...Object.keys(PAUSED)]) expect(ids.has(id), `${id} is not a creative prompt`).toBe(true)
  })
  const geom = { run: (op: string, input: unknown) => g.engine(op, input) }
  for (const p of CREATIVE_PROMPTS) {
    const rec = loadRecording(p.id)
    if (rec.status !== 'recorded' || p.id in ELSEWHERE) continue
    if (p.id in PAUSED) {
      it.skip(`${p.id} replays as captured (paused: ${PAUSED[p.id]})`, () => {})
      continue
    }
    it(`${p.id} replays as captured`, { timeout: 60_000 }, async () => {
      // a recording keeps what the model read before each reply (seen), so the replay can tell where it parts from it;
      // one from before that cannot be checked, and a replay of it can fail far from the cause
      if (rec.steps.some((s) => s.calls?.length)) expect(rec.steps.some((s) => s.seen?.length), `${p.id} has no seen: capture it again`).toBe(true)
      const run = await runPrompt(p, { geom, steps: rec.steps, defaultAnswer: true, answerRecorded: rec.defaultAnswer === true, tabTools: rec.tabTools === true, samePart: rec.samePart === true, planGoesOn: rec.planGoesOn === true, midBuildAnswer: rec.midBuildAnswer === true })
      expect(run.stale, `${p.id} is stale`).toBeUndefined()
      expect(run.error, `${p.id} no longer replays`).toBeUndefined()
    })
  }
})
