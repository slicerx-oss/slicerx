// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// An opened project's own flush volumes and prime tower spot. A project's values come from the file, so the slice keeps
// the matrix and multiplier it was saved with while its filament slots are as the file has them, under the values the
// person sets by hand from then on, and the tower stays
// where the file put it until the person moves it. Plain models and new plates keep the values worked out from the slots.
import type { SettingValue } from '@slicerx/contracts'
import { resolveConfig } from '../adapters/config'
import { flushValues } from '@slicerx/settings/flush'
import { FLUSH_DEFAULTS } from '@slicerx/settings/flush-defaults'
import { areaOrigin } from '../plate/bed-origin'
import { quietly } from '../plate/history'
import { get, set } from '../state/store'
import { flushPlanFor, plateTowerIndexes, projectFlushFrom, projectTowerFrom, type ProjectFlush } from '@slicerx/settings/slot-settings'

// The project's flush matrix and tower spots as the file has them, shared with the MCP server's project slices.
export { keptFlush, plateTowerIndexes, projectFlushFrom, projectTowerFrom, type ProjectFlush } from '@slicerx/settings/slot-settings'

/**
 * Whether a file's flush volumes are the ones worked out for its own filaments and printer, with the printer's own
 * multiplier: nothing in them was set by hand. The measured tables must have loaded (loadFlushData).
 */
function automaticFlush(f: ProjectFlush, settings: Record<string, unknown>): boolean {
  const s = get()
  const { nozzles } = flushPlanFor(settings as Record<string, SettingValue>, f.n, FLUSH_DEFAULTS, s.printerNozzleVolume)
  const matrix = nozzles.flatMap((z) => flushValues(f.slots.map((x) => x.color), FLUSH_DEFAULTS, z.mins, z.dataset))
  const { multiplier } = flushPlanFor(resolveConfig(s.easy, s.overrides) as Record<string, SettingValue>, f.n, FLUSH_DEFAULTS, s.printerNozzleVolume)
  return matrix.length === f.matrix.length && matrix.every((v, i) => v === f.matrix[i]) && [f.multiplier].flat().every((m) => Number(m) === multiplier)
}

/**
 * Keeps an opened project's flush volumes and tower spots: each of `plates` (the app's plate ids, in the file's order,
 * with the file's plate numbers) stands its tower at its own entry of the file's spot, and the shown plate's goes in
 * the tower state. Our own file (`own`) opens on the printer chosen now, so what was automatic in it, the flush volumes
 * or the tower's spot, stays automatic. Returns the line for the open's note, or '' when the file has neither.
 */
export function keepProjectFlushAndTower(settings: Record<string, unknown>, plates: readonly { id: string; plateNo?: number }[] = [{ id: get().activePlate }], own = false): string {
  const saved = projectFlushFrom(settings)
  const flush = saved && own && automaticFlush(saved, settings) ? null : saved
  const autoTower = own && /^(1|true)$/.test(String(settings['prime_tower_auto_position']))
  const origin = areaOrigin(resolveConfig(get().easy, get().overrides)['printable_area'])
  const indexes = plateTowerIndexes(plates.map((p) => p.plateNo))
  const towers: Record<string, { x: number; y: number } | null> = {}
  for (const [i, p] of plates.entries()) towers[p.id] = autoTower || indexes[i] === null ? null : projectTowerFrom(settings, origin, indexes[i])
  const kept = Object.values(towers).some(Boolean)
  const shown = towers[get().activePlate]
  // Values set by hand before the open were for another project's filaments.
  if (saved) quietly(() => set({ flush: FLUSH_DEFAULTS }))
  set({ projectFlush: flush, towerFromProject: kept, projectTowers: kept ? towers : {}, ...(kept ? { tower: shown ? { auto: false, ...shown } : { auto: true, x: 0, y: 0 } } : {}) })
  const note = [flush ? 'flush volumes' : '', kept ? 'prime tower position' : ''].filter(Boolean)
  return note.length ? `Kept the project's ${note.join(' and ')}.` : ''
}
