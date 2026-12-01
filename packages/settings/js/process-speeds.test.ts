// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Locks the speeds, accelerations and jerk of the process tiers: per printer, the makers' own presets (Bambu
// Studio's for Bambu Lab, OrcaSlicer's for the rest), diffed privately against the current profiles.
import { readFileSync, writeFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'
import { PROCESS_SPEED_SOURCES, listPrinterProfiles, listProcessPresets, processConfig, processSpeedSource } from './profiles'

const file = fileURLToPath(new URL('../../profiles/process-speeds.json', import.meta.url))
const lockPath = fileURLToPath(new URL('../fixtures/process-speeds-lock.json', import.meta.url))
function fnv(text: string): string {
  let h = 0x811c9dc5
  for (const b of new TextEncoder().encode(text)) h = Math.imul(h ^ b, 0x01000193) >>> 0
  return h.toString(16).padStart(8, '0')
}
const num = (c: unknown, k: string): number[] => ((c as Record<string, unknown>)[k] as number[]).map(Number)

describe('process tier speeds', () => {
  it('follow the maker for each printer and tier', () => {
    const models = listPrinterProfiles().map((p) => p.id).filter((id) => processSpeedSource(id, 'standard'))
    expect(models).toHaveLength(68)
    expect(PROCESS_SPEED_SOURCES.bambuStudio).toMatch(/^[0-9a-f]{7,}$/)
    expect(processSpeedSource('bambu-p2s', 'fine')).toBe('Bambu Studio/BBL/0.12mm High Quality @BBL P2S')
    expect(processSpeedSource('bambu-p2s', 'strong')).toBe(processSpeedSource('bambu-p2s', 'standard'))
    // The P2S preset in Bambu Studio's source ships a travel speed of 1000 at every quality.
    for (const tier of ['draft', 'standard', 'fine', 'extra_fine']) expect(num(processConfig(tier, 0.4, 'bambu-p2s'), 'travel_speed')[0], tier).toBe(1000)
    expect(num(processConfig('standard', 0.4, 'prusa-mk4s'), 'outer_wall_speed')[0]).toBe(170)
    // The H3C's tiers come from Bambu Studio 2.9.1's presets; its outer wall runs 200 mm/s on the Standard hotend.
    expect(processSpeedSource('bambu-h3c', 'standard')).toBe('Bambu Studio/BBL/0.20mm Standard @BBL H3C')
    expect(processSpeedSource('bambu-h3c', 'draft')).toBe('Bambu Studio/BBL/0.24mm Standard @BBL H3C')
    expect(processSpeedSource('bambu-h3c', 'fine')).toBe('Bambu Studio/BBL/0.12mm High Quality @BBL H3C')
    expect(processSpeedSource('bambu-h3c', 'extra_fine')).toBe('Bambu Studio/BBL/0.08mm High Quality @BBL H3C')
    expect(num(processConfig('standard', 0.4, 'bambu-h3c'), 'outer_wall_speed')[0]).toBe(200)
    // The Centauri Carbon 2's tiers are its own CC2 presets, picked as the Centauri Carbon's are.
    for (const [tier, preset] of [['draft', '0.28mm Extra Draft'], ['standard', '0.20mm Standard'], ['fine', '0.12mm Fine'], ['extra_fine', '0.12mm Fine'], ['strong', '0.20mm Strength']]) {
      expect(processSpeedSource('elegoo-centauri-carbon-2', tier!), tier).toMatch(new RegExp(`/Elegoo/${preset!.replace('.', '\\.')} @Elegoo CC2 0\\.4 nozzle$`))
    }
    expect(num(processConfig('standard', 0.4, 'elegoo-centauri-carbon-2'), 'outer_wall_speed')[0]).toBe(160)
    // The P3C's tiers come from Bambu Studio 2.9.2's presets, picked as the H3C's are.
    const name = 'P3C'
    const id = `bambu-${name.toLowerCase()}`
    expect(processSpeedSource(id, 'standard')).toBe(`Bambu Studio/BBL/0.20mm Standard @BBL ${name}`)
    expect(processSpeedSource(id, 'draft')).toBe(`Bambu Studio/BBL/0.24mm Standard @BBL ${name}`)
    expect(processSpeedSource(id, 'fine')).toBe(`Bambu Studio/BBL/0.12mm High Quality @BBL ${name}`)
    expect(processSpeedSource(id, 'extra_fine')).toBe(`Bambu Studio/BBL/0.08mm High Quality @BBL ${name}`)
    expect(num(processConfig('standard', 0.4, id), 'outer_wall_speed')[0], id).toBe(200)
    // The MK3.5's 0.4 mm presets run 0.10 to 0.20 mm, so its draft is the 0.20 mm High Flow preset.
    expect(processSpeedSource('prusa-mk3.5', 'standard')).toMatch(/\/Prusa\/0\.20mm Standard @MK3\.5$/)
    expect(processSpeedSource('prusa-mk3.5', 'draft')).toMatch(/\/Prusa\/0\.20mm High Flow @MK3\.5$/)
    expect(processSpeedSource('prusa-mk3.5', 'fine')).toMatch(/\/Prusa\/0\.10mm Speed @MK3\.5$/)
  })
  it('puts the tuned quality values on the Fine tier of the P2S and H2 family only', () => {
    const p2s = processConfig('fine', 0.4, 'bambu-p2s') as unknown as Record<string, unknown>
    expect(num(p2s, 'outer_wall_speed')).toEqual([50, 60, 60])
    expect(num(p2s, 'overhang_2_4_speed')).toEqual([40, 40, 40])
    expect(p2s).toMatchObject({ support_interface_top_layers: 3, support_top_z_distance: 0.16, support_object_xy_distance: 0.4, support_threshold_angle: 25, skirt_loops: 1, top_shell_layers: 5, seam_position: 'aligned' })
    const std = processConfig('standard', 0.4, 'bambu-p2s') as unknown as Record<string, unknown>
    expect(num(std, 'outer_wall_speed')[0]).toBe(200)
    const x1c = processConfig('fine', 0.4, 'bambu-x1-carbon') as unknown as Record<string, unknown>
    expect(num(x1c, 'outer_wall_speed')).toEqual([60, 60])
  })
  it('falls back to the plain process, not a scaled one, for other nozzles and unknown printers', () => {
    for (const cfg of [processConfig('fine', 0.6, 'bambu-p2s'), processConfig('fine', 0.4), processConfig('fine', 0.4, 'generic-klipper')]) expect(num(cfg, 'outer_wall_speed')).toEqual([60])
    expect(listProcessPresets(0.4, 'bambu-p2s').map((p) => p.label)).toContain('0.12 mm Fine')
  })
  it('matches the lock file', () => {
    const now = fnv(readFileSync(file, 'utf8'))
    if (process.env['UPDATE_GOLDEN'] === '1') {
      writeFileSync(lockPath, JSON.stringify({ comment: 'FNV-1a of packages/profiles/process-speeds.json. Written by js/process-speeds.test.ts (UPDATE_GOLDEN=1) after the private parity check passes.', orcaCommit: PROCESS_SPEED_SOURCES.orcaSlicer, bambuStudioCommit: PROCESS_SPEED_SOURCES.bambuStudio, file: now }, null, 1) + '\n')
      return
    }
    const lock = JSON.parse(readFileSync(lockPath, 'utf8')) as { file: string; orcaCommit: string; bambuStudioCommit: string }
    expect(lock).toMatchObject({ file: now, orcaCommit: PROCESS_SPEED_SOURCES.orcaSlicer, bambuStudioCommit: PROCESS_SPEED_SOURCES.bambuStudio })
  })
})
