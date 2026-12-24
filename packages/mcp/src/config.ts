// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Settings for one slice: schema defaults, then the printer's default filament when nothing
// names a filament, then the project file's own settings, then each profile in order, then the
// user's preset files, then a filament per slot, then overrides, then the plate type the call names. Another slicer's
// project on a named printer starts from the settings the app opens it with on that printer instead (project-open.ts).
// Shared by the file tools and cloud slicing.
import type { SettingValue, ScriptReview } from '@slicerx/contracts'
import { BED_TYPE_ENGINE, BED_TYPE_TEMP_KEY, GCODE_TEXT_KEYS, printerConfig, printerForProfile, printerName, printerProfile, reviewProjectGcode, scriptDeclarations, scriptKeyValues, type BedType, type GcodeChange, type GcodeKept } from '@slicerx/settings'
import type { DataStore } from './data'
import type { PresetLayer } from './presets'
import type { OpenedProject } from './project-open'
import { ToolInputError } from './models'
import { SLICERX_DEFAULT_PROCESS, type ProfileCatalog } from './profiles'
import { defaultConfig, toSchemaValue, validateConfig } from './settings'

export interface ResolvedConfig {
  config: Record<string, SettingValue>
  /** Only the keys the profiles and overrides set. */
  explicit: Record<string, SettingValue>
  applied: string[]
  /**
   * The custom G-code is the text SlicerX ships: no G-code setting came from a profile SlicerX does not ship, a
   * project file, a preset file or an override. Only then does the engine use its normal G-code checks instead of
   * the strict ones (the app's rule).
   */
  trustedGcode: boolean
  /** The project's G-code settings used as they are, because they are the printer's stock text or the profile's. */
  gcodeKept: GcodeKept[]
  /** No printer profile, printer preset file or project named a printer: the engine slices for its generic machine. */
  noPrinter: boolean
  /** The project's G-code settings left for the printer profile's (project.gcode "profile"). */
  gcodeReplaced: string[]
  /**
   * The line widths of an opened project's settings, which the engine gets as the app sends them (a percent stays a
   * percent), so the G-code is the app's to the byte.
   */
  widthsAsGiven: string[]
}

/** What to do with a project's G-code that is not the printer's stock text. */
export type ProjectGcode = 'review' | 'profile'

export const isGcodeKey = (k: string): boolean => k.endsWith('_gcode')

/** Profile sources whose G-code is text SlicerX ships: its printer profiles and the makers' presets. */
export const SHIPPED_GCODE_SOURCES: ReadonlySet<string> = new Set(['slicerx', 'stock'])

/** One filament slot's preset: its filament values go into that slot only. */
export interface SlotLayer {
  slot: number
  /** For `applied`, such as `stock-filament:BBL/Bambu PETG HF @BBL A1` or `filament-file:My PETG`. */
  name: string
  values: Record<string, SettingValue>
  /** The spool's color, #RRGGBB, for the .gcode.3mf and the printer's screen. */
  color?: string | undefined
  /** The values bring custom G-code that SlicerX does not ship, which gets the strict checks. */
  customGcode: boolean
}

export interface ExtraLayers {
  /** Internal engine results bound to the exact imported text, never tool arguments. */
  scriptReviews?: { key: string; slot?: number; text: string; review: ScriptReview }[]
  /**
   * A project file's own settings, applied first. `model` is the printer model the project was saved for (`bambu-a1`),
   * which its G-code is compared with when no printer profile names one. `bedType` is the sliced plate's own plate type
   * in the file (`curr_bed_type`), which goes over the project's.
   */
  project?: { name: string; config: Record<string, SettingValue>; unmodeled?: Record<string, SettingValue> | undefined; model?: string | undefined; gcode?: ProjectGcode | undefined; opened?: OpenedProject | undefined; bedType?: string | undefined } | undefined
  /** The user's preset files, applied after the profiles. */
  presets?: PresetLayer[] | undefined
  /** A filament per slot, applied after the preset files and before the overrides. */
  slots?: SlotLayer[] | undefined
  /**
   * The plate type the call names (slicerx_slice_file's plate_type). It goes over every layer's `curr_bed_type`, a
   * project plate's own included, as a plate type set on a plate in the app does.
   */
  bedType?: BedType | undefined
}

/** Keys of a filament preset that describe the preset, not a slot. */
const NOT_PER_SLOT = /^(compatible_|inherits$)/

/**
 * Per-slot values a printer's G-code reads that are not settings (`SCRIPT_KEYS` of @slicerx/settings), with what a
 * slot no layer sets gets: no preset id, and 0, the settings' last fallback for the fin extrusion safe temperature.
 */
const SCRIPT_KEY_FILL: Record<string, unknown> = { filament_ids: '', fins_extrude_safe_temp: 0 }

/** `list` with `value` at 1-based `slot`; slots in between keep the last value the list had, or `fill` when it was empty. */
export function setSlot(list: readonly unknown[], slot: number, value: unknown, fill: unknown = value): unknown[] {
  const out = [...list]
  while (out.length < slot) out.push(out.length ? out[out.length - 1] : fill)
  out[slot - 1] = value
  return out
}

/**
 * The printer model the slice is for: the last printer layer's, in the order the layers merge (project, profiles, then preset
 * files). Undefined when no layer names a printer, or the last one is not one of the printer models.
 */
export function slicePrinter(profiles: ProfileCatalog, names: string[], presets: PresetLayer[], project?: ExtraLayers['project']): { printerId: string; nozzle?: number } | undefined {
  const diameter = project?.config['nozzle_diameter']
  const nozzle = Number(Array.isArray(diameter) ? diameter[0] : diameter)
  let printer: { printerId: string; nozzle?: number } | undefined = project?.model ? { printerId: project.model, ...(Number.isFinite(nozzle) && nozzle > 0 ? { nozzle } : {}) } : undefined
  for (const name of names) {
    if (profiles.find(name)?.section !== 'printer') continue
    const id = profiles.printerModel(name)
    printer = id ? { printerId: id } : undefined
  }
  for (const layer of presets) if (layer.section === 'printer') {
    printer = printerForProfile(layer.inherits ?? layer.name)
    const diameter = layer.values['nozzle_diameter']
    const nozzle = Number(Array.isArray(diameter) ? diameter[0] : diameter)
    if (printer && Number.isFinite(nozzle) && nozzle > 0) printer.nozzle = nozzle
  }
  return printer
}

/** The support gaps the engine reads as one layer height when a request leaves them out (sx-core `PrintConfig::from_value`). */
const LAYER_FOLLOWING_GAPS = ['support_top_z_distance', 'support_bottom_z_distance'] as const

/** Profiles must be loaded with `profiles.prepare(names)` first, for stock filament presets, the makers' supports and each printer's default filament. */
export function resolveSliceConfig(store: DataStore, profiles: ProfileCatalog, names: string[], overrides: Record<string, unknown> | undefined, extra: ExtraLayers = {}): ResolvedConfig {
  const explicit: Record<string, SettingValue> = {}
  const applied: string[] = []
  const opened = extra.project?.opened
  const printer = opened ? { printerId: opened.printer, nozzle: opened.nozzle } : slicePrinter(profiles, names, extra.presets ?? [], extra.project)
  const diameter = overrides?.['nozzle_diameter']
  const nozzle = Number(Array.isArray(diameter) ? diameter[0] : diameter)
  if (printer && Number.isFinite(nozzle) && nozzle > 0) printer.nozzle = nozzle
  // A slice that names no process gets a fresh SlicerX plate's, as the app does
  const choosesProcess = extra.project || names.some((n) => profiles.get(n)?.section === 'process') || (extra.presets ?? []).some((l) => l.section === 'process')
  const fallback = choosesProcess ? undefined : profiles.get(SLICERX_DEFAULT_PROCESS, printer)
  // No printer named anywhere: the engine falls back to its generic machine, which the result says
  const noPrinter = !extra.project && !names.some((n) => profiles.get(n)?.section === 'printer') && !(extra.presets ?? []).some((l) => l.section === 'printer')
  if (fallback) {
    // Its supports are what the app gives this printer on a fresh plate: the maker's preset's where it has one
    Object.assign(explicit, fallback.config, profiles.defaultSupports(printer))
    applied.push(fallback.id)
  }
  // A slice that names no filament anywhere gets the one the app gives a fresh plate's slot on this printer: the
  // maker's default filament, else the generic PLA. It goes over the process and under the printer, as in the app. A
  // first slot that names only a color keeps it, and so does one left out of the slots.
  const choosesFilament = extra.project || extra.slots?.some((s) => s.slot === 1 && Object.keys(s.values).length > 0) || names.some((n) => profiles.get(n)?.section === 'filament') || (extra.presets ?? []).some((l) => l.section === 'filament')
  const filament = choosesFilament ? undefined : profiles.defaultFilament(printer)
  if (filament) {
    Object.assign(explicit, filament.config)
    applied.push(`default filament: ${filament.name}`)
  }
  if (opened) {
    // Another slicer's project on a printer, as the app opens it: every setting the app sends, the printer's layer
    // under the project's own (project-open.ts). On its own printer its G-code goes through the review below.
    Object.assign(explicit, opened.config)
    const own = Object.entries(extra.project!.config).filter(([k]) => k === 'print_sequence' || (opened.ownGcode && GCODE_TEXT_KEYS.includes(k)))
    Object.assign(explicit, Object.fromEntries(own))
    applied.push(`project:${extra.project!.name}`)
  } else if (extra.project) {
    Object.assign(explicit, extra.project.config)
    applied.push(`project:${extra.project.name}`)
  }
  // The plate's own plate type goes over the project's, as the app opens a project's plates.
  if (extra.project?.bedType) explicit['curr_bed_type'] = extra.project.bedType
  let untrustedProfile = false
  for (const name of names) {
    const p = profiles.get(name, printer)
    if (!p) throw new ToolInputError(`No profile "${name}". Use slicerx_list_profiles to find ids such as printer:bambu_x1c or filament:petg.`, 'unknown_profile')
    // The opened project's printer layer is the printer profile's settings as the app builds them.
    if (opened && p.id.startsWith('machine:')) {
      applied.push(p.id)
      continue
    }
    Object.assign(explicit, p.config)
    applied.push(p.id)
    if (!SHIPPED_GCODE_SOURCES.has(p.source) && !p.shippedGcode && Object.keys(p.config).some(isGcodeKey)) untrustedProfile = true
  }
  for (const layer of extra.presets ?? []) {
    Object.assign(explicit, layer.values)
    applied.push(`${layer.section}-file:${layer.name}`)
  }
  let untrustedSlot = false
  if (extra.slots?.length) {
    const defaults = defaultConfig(store)
    for (const layer of extra.slots) {
      for (const [k, v] of Object.entries(layer.values)) {
        if (NOT_PER_SLOT.test(k)) continue
        const fill = SCRIPT_KEY_FILL[k]
        const cur = explicit[k] ?? defaults[k] ?? (fill !== undefined ? [] : undefined)
        explicit[k] = (Array.isArray(v) && Array.isArray(cur) ? setSlot(cur, layer.slot, v[0], fill ?? v[0]) : v) as SettingValue
      }
      if (layer.customGcode) untrustedSlot = true
      if (layer.color) explicit['filament_colour'] = setSlot(Array.isArray(explicit['filament_colour']) ? explicit['filament_colour'] : [], layer.slot, layer.color, '#FFFFFF') as SettingValue
      applied.push(`slot ${layer.slot}: ${layer.name}`)
    }
  }
  const typed = Object.fromEntries(Object.entries(overrides ?? {}).map(([k, v]) => [k, toSchemaValue(store.setting(k), v)]))
  const errors = validateConfig(store, typed).filter((i) => i.severity === 'error' || i.code === 'unknown_key')
  if (errors.length > 0) throw new ToolInputError(`Invalid overrides:\n${errors.map((i) => `- ${i.message}`).join('\n')}`, 'invalid_settings')
  Object.assign(explicit, typed)
  if (extra.bedType) {
    explicit['curr_bed_type'] = BED_TYPE_ENGINE[extra.bedType]
    // The plate's temperatures go with it, a settings default too, as the app sends every setting: a filament that
    // sets none for this plate prints at the temperatures the app shows for it.
    const defaults = defaultConfig(store)
    const key = BED_TYPE_TEMP_KEY[extra.bedType]
    for (const k of [key, `${key}_initial_layer`]) if (explicit[k] === undefined && defaults[k] !== undefined) explicit[k] = defaults[k]!
  }
  // A project's slice gets the printer layer's support gaps when no layer sets them, as sx slice <project.3mf> and the
  // app's open do; the engine reads gaps a request leaves out as one layer height.
  if (extra.project) {
    const below = { ...defaultConfig(store), ...explicit }
    for (const k of LAYER_FOLLOWING_GAPS) if (explicit[k] === undefined && below[k] !== undefined) explicit[k] = below[k]
  }
  const { kept, replaced } = extra.project ? projectGcode(store, profiles, names, extra.project, explicit, extra.scriptReviews) : { kept: [], replaced: [] }
  // A key the schema does not model that a script left in the slice names goes with it, the project's value as the
  // file has it: the engine renders the script from its whole config, as sx slice <project.3mf> renders it from the file.
  if (extra.project?.unmodeled) Object.assign(explicit, scriptKeyValues({ ...defaultConfig(store), ...explicit }, extra.project.unmodeled))
  // A preset file's G-code inherited from a shipped profile is that profile's text; only its own G-code is untrusted.
  // The project's G-code that is left is stock text, which projectGcode checked.
  // An opened project brings no G-code but its printer text, which projectGcode checked.
  const untrusted = (extra.presets ?? []).some((l) => l.customGcode) || Object.keys(typed).some(isGcodeKey) || (!opened && Object.keys(extra.project?.config ?? {}).some((k) => isGcodeKey(k) && !GCODE_TEXT_KEYS.includes(k)))
  const widthsAsGiven = opened ? Object.keys(opened.config).filter((k) => k.endsWith('line_width') && explicit[k] === opened.config[k]) : []
  return { config: { ...defaultConfig(store), ...explicit }, explicit, applied, trustedGcode: !untrusted && !untrustedProfile && !untrustedSlot, gcodeKept: kept, gcodeReplaced: replaced, noPrinter, widthsAsGiven }
}

/**
 * The refusal for a project whose G-code is not the printer's stock text. The message is one plain sentence and what
 * to do; the per-script counts, flagged lines and diffs are in the details, for a client to show behind a toggle.
 */
function projectGcodeReview(project: string, printer: { id: string | undefined; name: string | undefined }, changes: GcodeChange[], scriptReviews: ExtraLayers['scriptReviews'] = []): ToolInputError {
  const summary = projectGcodeSummary(project, printer.name)
  // Only the engine's reviews of the scripts in question: text the stock table kept is not, whatever the engine says.
  const reviewed = scriptReviews.filter((r) => changes.some((c) => c.key === r.key && c.slot === r.slot))
  return new ToolInputError(projectGcodeMessage(summary), 'project_gcode_review', {
    project,
    summary,
    ...(reviewed.length ? { script_reviews: reviewed.map(({ key, slot, review }) => ({ key, ...(slot === undefined ? {} : { slot }), ...review })) } : {}),
    ...(printer.id ? { printer: printer.id } : {}),
    approvable: changes.every((c) => c.approvable),
    changes: changes.map((c) => ({ key: c.key, ...(c.slot !== undefined ? { slot: c.slot } : {}), label: c.label, added: c.added, removed: c.removed, approvable: c.approvable, fingerprint: c.fingerprint, flags: c.flags, diff: c.unified })),
  })
}

/** The one line a client shows first: `edited.3mf's printer G-code doesn't match the Bambu Lab A1 profile's.` */
function projectGcodeSummary(project: string, printerName: string | undefined): string {
  return `${project}'s printer G-code doesn't match the ${printerName ? `${printerName} profile's` : "printer profile's"}.`
}

function projectGcodeMessage(summary: string): string {
  return `${summary} Show the person the differences in details, or call again with project_gcode "profile" to use the printer's G-code.`
}

/** The refusal for a project with its own G-code and no printer to compare it with. */
function printerNeeded(project: string): ToolInputError {
  const summary = `${project} has its own printer G-code, and no printer was named to check it against.`
  return new ToolInputError(`${summary} Name the printer profile the project is for, or call again with project_gcode "profile".`, 'printer_needed', { project, summary })
}

/**
 * Compares the G-code settings a project brings with what the printer profile would use. Stock text stays; anything
 * else is replaced with the profile's (`gcode: "profile"`) or refused with the diff (`"review"`, the default).
 */
function projectGcode(store: DataStore, profiles: ProfileCatalog, names: string[], project: NonNullable<ExtraLayers['project']>, explicit: Record<string, SettingValue>, scriptReviews: ExtraLayers['scriptReviews'] = []): { kept: GcodeKept[]; replaced: string[] } {
  // Only keys whose value is still the project's: a later profile, preset or override replaces the project's text.
  const own = Object.fromEntries(Object.entries(project.config).filter(([k, v]) => GCODE_TEXT_KEYS.includes(k) && explicit[k] === v))
  if (Object.keys(own).length === 0) return { kept: [], replaced: [] }
  // The printer the slice is for: a printer profile named in the call, else the one the project was saved for.
  const machine = names.map((n) => profiles.get(n)).find((p) => p?.id.startsWith('machine:'))
  const model = machine ? machine.id.slice('machine:'.length) : project.model
  // What the slice would use without the project's text: the profiles' G-code, else the model's shipped text.
  const layered: Record<string, unknown> = {}
  for (const n of names) Object.assign(layered, Object.fromEntries(Object.entries(profiles.get(n)?.config ?? {}).filter(([k]) => GCODE_TEXT_KEYS.includes(k))))
  const shipped = (model ? (printerConfig(model) ?? {}) : {}) as Record<string, unknown>
  const defaults = defaultConfig(store)
  const reference = Object.fromEntries(Object.keys(own).map((k) => [k, layered[k] ?? shipped[k] ?? defaults[k]]))
  const limits = model ? printerProfile(model)?.limits : undefined
  const review = reviewProjectGcode({ project: own, profile: reference, model, limits: { nozzleMaxC: limits?.hotendMaxTemp, bedMaxC: limits?.bedMaxTemp } })
  const verified = new Set(Object.entries(own).filter(([key, value]) => {
    if ((Array.isArray(value) ? value : [value]).some((text) => typeof text !== 'string')) return false
    const entries = (Array.isArray(value) ? value : [value]).map((text, slot) => ({ text, slot: Array.isArray(value) ? slot : undefined })).filter(({ text }) => typeof text === 'string' && text.trim())
    const flavors = Array.isArray(explicit.gcode_flavor) ? explicit.gcode_flavor : [explicit.gcode_flavor]
    return flavors.length > 0 && entries.length > 0 && entries.every(({ text, slot }) => scriptReviews.some((proof) => {
      const identity = proof.review.identity
      if (!identity || (model && identity.model !== model)) return false
      if (scriptDeclarations(explicit, identity).some((declared) => declared.model !== identity.model || declared.firmware !== identity.firmware)) return false
      return proof.key === key && proof.slot === slot && proof.text === text && flavors.every((flavor) => identity.firmware === flavor) && proof.review.source && proof.review.stockVersion && proof.review.fingerprint && ['exact', 'cosmetic'].includes(proof.review.decision)
    }))
  }).map(([key]) => key))
  for (const change of review.changes.filter((change) => verified.has(change.key))) {
    const proof = scriptReviews.find((p) => p.key === change.key && p.slot === change.slot && p.text === change.text)!
    review.kept.push({ key: change.key, ...(change.slot === undefined ? {} : { slot: change.slot }), label: change.label, match: 'stock', message: `matches ${proof.review.source} ${proof.review.stockVersion} stock for the selected printer` })
  }
  review.changes = review.changes.filter((change) => !verified.has(change.key))
  if (review.changes.length === 0) return { kept: review.kept, replaced: [] }
  if ((project.gcode ?? 'review') === 'review') {
    // Nothing to compare with but the engine's generic G-code, against which nearly every line reads as added.
    if (!machine && !Object.keys(own).some((k) => layered[k] !== undefined || shipped[k] !== undefined)) throw printerNeeded(project.name)
    // The printer it was compared with: the model when SlicerX knows it, else the printer profile named in the call.
    const named = names.map((n) => profiles.get(n)).filter((p) => p?.section === 'printer').pop()
    const known = model && printerProfile(model) ? model : undefined
    throw projectGcodeReview(project.name, { id: known ?? machine?.id ?? named?.id ?? model, name: known ? printerName(known) : (machine ?? named)?.name }, review.changes, scriptReviews)
  }
  const replaced = [...new Set(review.changes.map((c) => c.key))]
  for (const k of replaced) {
    const v = reference[k] as SettingValue | undefined
    if (v === undefined) delete explicit[k]
    else explicit[k] = v
  }
  return { kept: review.kept, replaced }
}
