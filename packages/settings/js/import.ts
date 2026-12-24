// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Orca and Bambu Studio profile JSON to a typed PrintConfig, with `inherits` resolved.
import type { PrintConfig, ProfileImport, SettingSection } from '@slicerx/contracts/settings'
import { SETTINGS, settingDef } from './schema'
import { coerce, NIL, toOrca } from './value'
import legacyJson from '../legacy.json'

interface LegacyRules {
  meta: string[]
  rename: Record<string, string>
  /** More of our keys an older key sets (Bambu Studio's `wall_filament` is both walls). */
  rename_also: Record<string, string[]>
  value_map: { key: string; from: string; to: string }[]
  drop_if_percent: string[]
  obsolete: string[]
  foreign: string[]
}

const LEGACY = legacyJson as unknown as LegacyRules

/** Keys that describe the profile file itself and are not settings. */
export const PROFILE_META_KEYS: ReadonlySet<string> = new Set(LEGACY.meta)
const OBSOLETE = new Set([...LEGACY.obsolete, ...LEGACY.foreign])
const DROP_IF_PERCENT = new Set(LEGACY.drop_if_percent)

/** Keys Orca dropped over time, keys only Bambu Studio and other forks define, and keys Orca drops when they hold a percent. */
export const LEGACY_GROUPS: Readonly<{ obsolete: ReadonlySet<string>; foreign: ReadonlySet<string>; dropIfPercent: ReadonlySet<string> }> = {
  obsolete: new Set(LEGACY.obsolete),
  foreign: new Set(LEGACY.foreign),
  dropIfPercent: DROP_IF_PERCENT,
}

/** Orca's legacy key names, from its `handle_legacy`, that older profiles still use. */
export const LEGACY_KEYS: Readonly<Record<string, string>> = LEGACY.rename

function mapLegacyValue(key: string, raw: unknown): unknown {
  const rules = LEGACY.value_map.filter((r) => r.key === key)
  if (rules.length === 0) return raw
  const one = (v: unknown): unknown => (typeof v === 'string' ? (rules.find((r) => r.from === v)?.to ?? v) : v)
  return Array.isArray(raw) ? raw.map(one) : one(raw)
}

function hasPercent(raw: unknown): boolean {
  return Array.isArray(raw) ? raw.some((x) => typeof x === 'string' && x.includes('%')) : typeof raw === 'string' && raw.includes('%')
}

export class ProfileError extends Error {
  constructor(message: string) {
    super(message)
    this.name = 'ProfileError'
  }
}

const MAX_DEPTH = 32

function sectionOf(type: unknown): SettingSection | undefined {
  if (type === 'process' || type === 'print') return 'process'
  if (type === 'filament') return 'filament'
  if (type === 'machine' || type === 'printer') return 'printer'
  return undefined
}

function asObject(v: unknown): Record<string, unknown> | undefined {
  return v !== null && typeof v === 'object' && !Array.isArray(v) ? (v as Record<string, unknown>) : undefined
}

/**
 * Bambu Studio 2.8 replaced the `reduce_infill_retraction` switch with `reduce_infill_retraction_mode`. Its tooltip:
 * "Enabled" always skips retraction for travels within the infill area, "Disabled" always retracts, and "Auto" skips it
 * for filaments with low metal stickiness (PLA) but not medium or high (PETG), where `filament_metal_stickiness` "None"
 * (untested) counts as low. The engine has one switch for the print, so Auto turns it on when every filament of the
 * file is low (or when it names no filament). Undefined when the file has no mode, or one of another name, which then imports as before.
 */
export function infillRetractionFromMode(merged: Record<string, unknown>): boolean | undefined {
  const one = (v: unknown): unknown => (Array.isArray(v) && v.length === 1 ? v[0] : v)
  const mode = one(merged['reduce_infill_retraction_mode'])
  if (typeof mode !== 'string') return undefined
  switch (mode.trim().toLowerCase()) {
    case 'enabled':
      return true
    case 'disabled':
      return false
    case 'auto': {
      const raw = merged['filament_metal_stickiness']
      const list = Array.isArray(raw) ? raw : raw === undefined ? [] : [raw]
      return list.every((x) => typeof x === 'string' && ['none', 'low', 'nil'].includes(x.trim().toLowerCase()))
    }
    default:
      return undefined
  }
}

/**
 * Bambu Studio sets one wall on top surfaces with `top_one_wall_type` and does not read `only_one_wall_top`: "all top"
 * and "topmost" give one wall, "not apply" keeps every wall. The engine has the one switch, so both one-wall values turn
 * it on ("topmost" prints like "all top" on a part with one top level; parts with more were not compared). Undefined
 * when the file has no type, or one of another name, which then imports as before.
 */
export function oneWallTopFromType(merged: Record<string, unknown>): boolean | undefined {
  const raw = merged['top_one_wall_type']
  const kind = Array.isArray(raw) && raw.length === 1 ? raw[0] : raw
  if (typeof kind !== 'string') return undefined
  switch (kind.trim().toLowerCase()) {
    case 'all top':
    case 'topmost':
      return true
    case 'not apply':
      return false
    default:
      return undefined
  }
}

export interface FlatImport {
  config: PrintConfig
  unknownKeys: string[]
  ignoredKeys: string[]
  nilKeys: string[]
  invalidKeys: string[]
}

/**
 * A key that is our own setting on a Bambu Lab printer and an older name for another setting elsewhere (legacy.json):
 * `initial_layer_flow_ratio` is the first layer's flow ratio in a Bambu Lab project, which the engine reads under that
 * name, and the bottom surface flow ratio in other files.
 */
const OWN_ON_BAMBU = new Set(['initial_layer_flow_ratio'])

/** True when the settings are for a Bambu Lab printer, as the engine tells: its flavor or its model name. */
function forBambu(merged: Readonly<Record<string, unknown>>): boolean {
  const text = (k: string): string => {
    const v = merged[k]
    const one = Array.isArray(v) ? v[0] : v
    return typeof one === 'string' ? one : ''
  }
  return text('gcode_flavor') === 'bambu' || text('printer_model').startsWith('Bambu Lab')
}

/**
 * True when `v` reads as a number the way the engine reads one: a finite number, or text that is one once spaces and a
 * trailing percent sign are dropped; a list by its first entry.
 */
function engineNumber(v: unknown): boolean {
  const one = Array.isArray(v) ? v[0] : v
  if (typeof one === 'number') return Number.isFinite(one)
  if (typeof one !== 'string') return false
  return /^[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$/.test(one.trim().replace(/%+$/, '').trim())
}

/**
 * Read one flat object of Orca JSON values (a merged profile, or a project's settings file). `printer` holds the settings
 * that name the printer, for values that come without it: a process preset, or an object's own settings in a project.
 */
export function importFlat(merged: Record<string, unknown>, printer: Readonly<Record<string, unknown>> = merged): FlatImport {
  const config: PrintConfig = {} as PrintConfig
  const unknownKeys: string[] = []
  const ignoredKeys: string[] = []
  const nilKeys: string[] = []
  const invalidKeys: string[] = []
  const fromMode = infillRetractionFromMode(merged)
  const oneWallTop = oneWallTopFromType(merged)
  const bambu = forBambu(printer)
  // On other printers the older name wins over our own in the same file, as the engine reads that file: its
  // `initial_layer_flow_ratio` is the bottom surface ratio in place of `bottom_solid_infill_flow_ratio`, when it holds a number.
  const shadowed = new Set(bambu ? [] : [...OWN_ON_BAMBU].filter((k) => engineNumber(merged[k])).map((k) => LEGACY.rename[k]))
  for (const [rawKey, rawValue] of Object.entries(merged)) {
    if (PROFILE_META_KEYS.has(rawKey)) continue
    if (shadowed.has(rawKey)) continue
    // The mode replaces the old switch when the file has both (see infillRetractionFromMode).
    if (fromMode !== undefined && (rawKey === 'reduce_infill_retraction_mode' || rawKey === 'reduce_infill_retraction')) continue
    // The type replaces the switch when the file has both (see oneWallTopFromType).
    if (oneWallTop !== undefined && (rawKey === 'top_one_wall_type' || rawKey === 'only_one_wall_top')) continue
    // Bambu Studio's rib wall switch reads as our wall type (legacy.json); the file's own wall type wins.
    if (rawKey === 'prime_tower_rib_wall' && 'wipe_tower_wall_type' in merged) continue
    if (OBSOLETE.has(rawKey) && !settingDef(rawKey)) {
      ignoredKeys.push(rawKey)
      continue
    }
    if (DROP_IF_PERCENT.has(rawKey) && hasPercent(rawValue)) {
      ignoredKeys.push(rawKey)
      continue
    }
    const older = OWN_ON_BAMBU.has(rawKey) ? !bambu : !settingDef(rawKey)
    const renamed = older && LEGACY.rename[rawKey] !== undefined
    const key = renamed ? LEGACY.rename[rawKey]! : rawKey
    const def = settingDef(key)
    if (!def) {
      unknownKeys.push(rawKey)
      continue
    }
    // Our own name in the same file wins over an older one.
    if (renamed && key in merged && !shadowed.has(key)) continue
    const raw = mapLegacyValue(rawKey, rawValue)
    for (const k of [key, ...(renamed ? (LEGACY.rename_also[rawKey] ?? []) : [])]) {
      if (k !== key && k in merged) continue
      const d = settingDef(k)
      if (!d) continue
      const c = coerce(d, raw)
      if (c.ok === true) config[k] = c.value
      else if (c.ok === 'nil') nilKeys.push(k)
      else invalidKeys.push(k)
    }
  }
  if (fromMode !== undefined) config['reduce_infill_retraction'] = fromMode
  if (oneWallTop !== undefined) config['only_one_wall_top'] = oneWallTop
  return { config, unknownKeys: unknownKeys.sort(), ignoredKeys: ignoredKeys.sort(), nilKeys: nilKeys.sort(), invalidKeys: invalidKeys.sort() }
}

/**
 * Merge a profile and its parents, child first in `layers`. A child's value replaces the parent's, except a `nil`
 * entry, which keeps the parent's value for that extruder, as Orca and Bambu Studio merge user presets.
 */
export function mergeLayers(layers: readonly Record<string, unknown>[]): Record<string, unknown> {
  const merged: Record<string, unknown> = {}
  for (const layer of layers.slice().reverse()) {
    for (const [k, v] of Object.entries(layer)) {
      const prev = merged[k]
      if (v === NIL && prev !== undefined) continue
      if (Array.isArray(v) && Array.isArray(prev) && v.includes(NIL)) merged[k] = v.map((x, i) => (x === NIL && i < prev.length ? prev[i] : x))
      else merged[k] = v
    }
  }
  return merged
}

/**
 * Import a profile. `resolve(name)` returns the parent profile JSON by name (or undefined).
 * Values are merged root first, so a child key replaces the parent's. Throws ProfileError on a
 * cycle, a missing parent, or an input that is not a profile object.
 */
export function importOrcaProfile(json: unknown, resolve: (name: string) => unknown): ProfileImport {
  const root = asObject(json)
  if (!root) throw new ProfileError('profile is not a JSON object')
  const chain: string[] = []
  const layers: Record<string, unknown>[] = []
  const seen = new Set<string>()
  let cur: Record<string, unknown> | undefined = root
  while (cur) {
    const name = typeof cur['name'] === 'string' ? cur['name'] : ''
    if (name) {
      if (seen.has(name)) throw new ProfileError(`inherits cycle at "${name}"`)
      seen.add(name)
    }
    chain.push(name)
    layers.push(cur)
    if (chain.length > MAX_DEPTH) throw new ProfileError('inherits chain is too deep')
    const parentName = cur['inherits']
    if (typeof parentName !== 'string' || parentName === '') break
    const parent = asObject(resolve(parentName))
    if (!parent) throw new ProfileError(`parent profile "${parentName}" not found (needed by "${name}")`)
    cur = parent
  }
  const flat = importFlat(mergeLayers(layers))
  const section = sectionOf(root['type']) ?? sectionOf(layers[layers.length - 1]?.['type']) ?? 'process'
  return {
    name: chain[0] ?? '',
    section,
    chain,
    config: flat.config,
    unknownKeys: flat.unknownKeys,
    ignoredKeys: flat.ignoredKeys,
    nilKeys: flat.nilKeys,
    invalidKeys: flat.invalidKeys,
  }
}

/** Back to Orca's string-typed JSON, for saving a profile Orca and Bambu Studio can open. */
/** Keys of ours that OrcaSlicer and Bambu Studio do not read, left out of what is written for them. */
const NOT_ORCA_KEYS: ReadonlySet<string> = new Set(['filament_travel_slope', 'filament_abrasive', 'nozzle_high_flow'])
/** Values of ours that they do not read, by key, and what is written for them instead: a ramp lift as a slope lift. */
const ORCA_VALUES: Readonly<Record<string, Readonly<Record<string, string>>>> = {
  z_hop_types: { 'Ramp Lift': 'Slope Lift' },
  filament_z_hop_types: { 'Ramp Lift': 'Slope Lift' },
}

/**
 * Orca-format settings (as `toOrca` writes them) as OrcaSlicer and Bambu Studio read them, for a profile or a
 * .gcode.3mf made for them: SlicerX's own keys left out and its own values written as theirs. A SlicerX project keeps
 * its settings as they are. The same as `orca_readable` in the Rust crate.
 */
export function orcaReadable(settings: Readonly<Record<string, unknown>>): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  for (const [k, v] of Object.entries(settings)) {
    if (NOT_ORCA_KEYS.has(k)) continue
    const values = ORCA_VALUES[k]
    const one = (x: unknown): unknown => (values && typeof x === 'string' ? x.split(',').map((p) => values[p.trim()] ?? p).join(',') : x)
    out[k] = Array.isArray(v) ? v.map(one) : one(v)
  }
  return out
}

const unsetEntry = (x: unknown): boolean => x === null || x === undefined || (typeof x === 'string' ? x.trim() === '' || x.trim() === NIL || Number(x.trim()) === 0 : x === 0)
const listOf = (v: unknown): unknown[] => (Array.isArray(v) ? v : typeof v === 'string' && v.includes(',') ? v.split(',') : [v])

/**
 * Settings as `toOrca` writes them, without the values other slicers refuse when they open a project:
 * a filament ironing speed on automatic (an empty list, or 0) reads as 0 mm/s there, below the 1 mm/s they take, and a
 * post-processing list of empty scripts is refused outright. A key with nothing set is left out, which a project open
 * reads as the value in use; a filament ironing speed set for some filaments only gives the others the process
 * ironing speed, which is what automatic means. Everything else is kept as it is.
 */
export function withoutRefusedValues(settings: Readonly<Record<string, unknown>>): Record<string, unknown> {
  const out: Record<string, unknown> = { ...settings }
  if ('post_process' in out && listOf(out['post_process']).every((x) => typeof x !== 'string' || x.trim() === '')) delete out['post_process']
  if ('filament_ironing_speed' in out) {
    const list = listOf(out['filament_ironing_speed'])
    if (list.every(unsetEntry)) delete out['filament_ironing_speed']
    else if (list.some(unsetEntry)) {
      const process = Number(listOf(out['ironing_speed'])[0])
      const fill = String(Number.isFinite(process) && process >= 1 ? process : 20)
      out['filament_ironing_speed'] = list.map((x) => (unsetEntry(x) ? fill : String(x)))
    }
  }
  return out
}

export function exportOrcaProfile(config: PrintConfig, meta: { name: string; section: SettingSection; inherits?: string }): Record<string, unknown> {
  const out: Record<string, unknown> = {
    type: meta.section === 'printer' ? 'machine' : meta.section,
    name: meta.name,
    from: 'User',
    instantiation: 'true',
  }
  if (meta.inherits) out['inherits'] = meta.inherits
  const inSection = new Set(SETTINGS.filter((d) => d.section === meta.section).map((d) => d.key))
  for (const key of Object.keys(config).sort()) {
    if (!inSection.has(key)) continue
    const def = settingDef(key)
    const v = config[key]
    if (def && v !== undefined) out[key] = toOrca(def, v)
  }
  return orcaReadable(out)
}

/** Layer configs left to right: process, filament and printer parts into one config. Later parts win. */
export function mergeConfigs(...parts: PrintConfig[]): PrintConfig {
  const out = {} as PrintConfig
  for (const p of parts) for (const [k, v] of Object.entries(p)) out[k] = v
  return out
}
