// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A settings plan with goals, asked for again once the project holds what the first one changed.
import { describe, expect, it } from 'vitest'
import type { PrintConfig, SettingValue } from '@slicerx/contracts'
import { createCombinedPlanner } from '../src/kb/combined-planner'
import kbIndex from '../src/kb/generated/kb.json' with { type: 'json' }
import { createKnowledgeBase, type KbIndex } from '../src/kb/kb'

const planner = createCombinedPlanner(createKnowledgeBase(kbIndex as unknown as KbIndex))
const setup = { printer: 'prusa_mk4s', material: 'pla', nozzle: 0.4 }
const FLOW_AND_HEAT = ['filament_flow_ratio', 'nozzle_temperature']

/** The changes a plan makes to flow and temperature, for a project with these overrides. */
function plan(goals: string[], overrides: Record<string, SettingValue>, from = setup, to = setup): Record<string, SettingValue> {
  const res = planner.plan(from, to, overrides, { base: overrides as unknown as PrintConfig, goals: goals.map((id) => ({ id })) })
  return Object.fromEntries(res.changes.filter((c) => FLOW_AND_HEAT.includes(c.key)).map((c) => [c.key, c.after]))
}

describe('a goal planned again', () => {
  it('leaves flow and temperature alone once the project holds what the goal asked for', () => {
    const first = plan(['watertight'], {})
    expect(Object.keys(first).sort()).toEqual(FLOW_AND_HEAT)
    expect(plan(['watertight'], first)).toEqual({})
    // with a goal added, the project ends up where both goals from the start would have put it
    expect({ ...first, ...plan(['watertight', 'strength'], first) }).toEqual(plan(['watertight', 'strength'], {}))
    // the slicer's configuration holds one value per filament
    const lists = Object.fromEntries(Object.entries(first).map(([k, v]) => [k, [v]])) as Record<string, SettingValue>
    expect(plan(['watertight'], lists)).toEqual({})
  })

  it("does not go back to the new filament's plain values when the switch is planned again", () => {
    const petg = { ...setup, material: 'petg' }
    const first = plan(['watertight'], {}, setup, petg)
    expect(Object.keys(first).sort()).toEqual(FLOW_AND_HEAT)
    expect(plan(['watertight'], first, setup, petg)).toEqual({})
  })

  it("still raises the person's own flow ratio", () => {
    expect(plan(['watertight'], { filament_flow_ratio: 0.9 })['filament_flow_ratio']).toBeCloseTo(0.945, 6)
  })
})
