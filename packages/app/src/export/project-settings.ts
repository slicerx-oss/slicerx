// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The print and filament settings a 3MF project carries, turned into changes on top of the current
// settings. A project file is untrusted (docs/safety.md): only plain numbers, switches and choices are
// taken, and the few text settings with a grammar the app checks (the infill angle templates and the
// extra solid infill layers). Free text, G-code, scripts (`post_process`), network and credential keys,
// and the printer's own settings (its bed and limits) are left for the person's own printer to decide.
import type { PrintConfig, SettingValue } from '@slicerx/contracts'
import { importFlat, settingDef, takesProjectValue } from '@slicerx/settings'
import type { PlateEntry } from '../state/store'

// What a file may set is one rule, shared with the engine and the MCP server (prusa-map.json `projectTakes`, read by
// `takesProjectValue`): plain numbers, percents, switches and choices of the print and filament settings, one or one
// per extruder or filament (overhang speeds are mm/s or %), or a text setting with a grammar (infill angle templates,
// extra solid layers).

// Bambu Studio's per-variant values down to the ones that apply (shared with the MCP server's project reading).
export { selectVariants } from '@slicerx/settings'

// The project's settings as changes on the current settings, shared with the MCP server's project slices.
export { projectSettingChanges, type ProjectSettings } from '@slicerx/settings'

/**
 * A modifier's settings from a file: the same plain values only (no text, scripts, credentials or printer keys).
 * `project` is the file's project settings, which say the printer they are for.
 */
export function modifierSettings(raw: Record<string, string>, project: Readonly<Record<string, unknown>> = raw): Record<string, SettingValue> {
  const out: Record<string, SettingValue> = {}
  const config = importFlat(raw, project).config as Record<string, SettingValue>
  for (const [key, value] of Object.entries(config)) {
    if (settingDef(key)?.section === 'process' && takesProjectValue(key, value)) out[key] = value
  }
  return out
}

const REGION_KEYS = ['outer_wall_filament_id', 'inner_wall_filament_id', 'sparse_infill_filament_id', 'internal_solid_filament_id'] as const
const SURFACE_KEYS = ['top_surface_filament_id', 'bottom_surface_filament_id'] as const

/**
 * A modifier's settings with the filament its file prints the region in: every feature inside it takes `slot` unless the
 * modifier sets that feature's own, as Bambu Studio and Orca read it. The surfaces follow the solid infill (0).
 */
export function onFilament(own: Record<string, SettingValue>, slot: number): Record<string, SettingValue> {
  const out = { ...own }
  for (const k of REGION_KEYS) if (!Number(out[k] ?? 0)) out[k] = slot
  for (const k of SURFACE_KEYS) out[k] ??= 0
  return out
}

/** The key and reason when the engine refuses a setting ("config key raft_first_layer_expansion: -1 is outside 0 to 100"). */
export function refusedSetting(message: string): { key: string; reason: string } | null {
  const m = /config key ([a-z0-9_]+): (.+)/.exec(message)
  return m ? { key: m[1]!, reason: m[2]!.trim() } : null
}

const omit = <V>(o: Record<string, V>, key: string): Record<string, V> => Object.fromEntries(Object.entries(o).filter(([k]) => k !== key))

/** A plate entry without `key` in its part and modifier settings (the same entry when it has none). */
export function entryWithout<T extends Pick<PlateEntry, 'partSettings' | 'volumes'>>(e: T, key: string): T {
  const parts = e.partSettings !== undefined && Object.values(e.partSettings).some((p) => key in p)
  const vols = e.volumes?.some((v) => v.settings !== undefined && key in v.settings) === true
  if (!parts && !vols) return e
  return {
    ...e,
    ...(parts ? { partSettings: Object.fromEntries(Object.entries(e.partSettings!).map(([n, p]) => [n, omit(p, key)])) } : {}),
    ...(vols ? { volumes: e.volumes!.map((v) => (v.settings && key in v.settings ? { ...v, settings: omit(v.settings, key) } : v)) } : {}),
  }
}
