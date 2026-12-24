// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Filament slots. A slot is what the plate calls "filament 1, 2, 3": a material, a brand and a color.
// Where a slot's values come from, first match wins: what the person set, what the connected printer
// reports for its AMS or MMU, the color and type the model file carries, a default (PLA).
import { COLOR_SLOT_MAX, materialFamily, type FilamentSlot, type PlateObject } from '@slicerx/contracts'
import type { FlushSettings } from './flush-defaults'
import { allPlates } from '../plate/plates'
import { appStore, get, set, type AppState, type PlateEntry, type PlateMeta } from '../state/store'
import { quietly } from '../plate/history'
import { leftOnMix as leftOnMixRule } from '@slicerx/settings/mixed'
import { brandAccent } from '../edition'
import { defaultSlotColors, isHex, normalizeColor } from '@slicerx/settings/slot-colors'
import { paintStates } from '../export/listing-colors'

// How a slot color reads, shared with the MCP server's project slices.
export { normalizeColor }

export const MAX_SLOTS = COLOR_SLOT_MAX

export interface SlotSetup {
  /** Material type: PLA, PETG, TPU. */
  type: string
  brand: string
  /** The product within the brand, such as "Bambu PLA Basic", when picked from our presets. */
  family?: string
  /** Preset file the family lives in (see @slicerx/settings listFilamentFamilies). */
  vendor?: string
  color: string
}

export type SlotSource = 'user' | 'printer' | 'model' | 'default'

export interface ResolvedSlot extends SlotSetup {
  /** 1-based, as the engine numbers filaments. */
  index: number
  /** The printer's name for it ("A1") or the number. */
  label: string
  source: SlotSource
  remainingPct?: number
  /** Exact grams left, when the printer reports them. */
  remainingG?: number
  /** Parts on any plate use it. */
  used: boolean
}

// the seventh slot takes the edition's accent
const defaultColors = () => defaultSlotColors(brandAccent())

const TYPES = ['PLA', 'PETG', 'PET', 'ABS', 'ASA', 'PC', 'PA', 'TPU', 'PVA', 'HIPS', 'PP', 'PPS', 'PEEK', 'BVOH', 'EVA']

/** "PLA Basic" gives "PLA" and any nylon ("PAHT-CF", "PA6-GF") "PA"; anything unrecognized gives "PLA", the safe default. */
export function materialType(material: string | undefined): string {
  if (!material) return 'PLA'
  const words = material.toUpperCase().split(/[^A-Z0-9]+/).map(materialFamily)
  return words.find((w) => TYPES.includes(w)) ?? 'PLA'
}

/**
 * The filaments a plate's tool changes print in (a project's, from the layer slider), as the engine numbers them; those
 * kept but not sent (`skip`) print nothing.
 */
export function toolChangeSlots(s: Partial<Pick<AppState, 'layerMarks'>>, plateId: string): number[] {
  return (s.layerMarks?.[plateId] ?? []).flatMap((m) => (m.kind === 'tool_change' && !m.skip && m.slot ? [m.slot] : []))
}

/** The lowest number a mix takes (Infinity with none): filaments are added only below it. */
export function lowestMix(s: Partial<Pick<AppState, 'mixes'>>): number {
  return Math.min(Infinity, ...(s.mixes ?? []).map((m) => m.id))
}

/** The mix a number names, if any (a mix is no slot of its own: its two loaded filaments are). */
const mixAt = (s: Partial<Pick<AppState, 'mixes'>>, slot: number) => s.mixes?.find((m) => m.id === slot)

/** Whether `slot` may be a number left on a deleted mix (`leftOnMix` in @slicerx/settings/mixed). */
const leftOnMix = (s: Partial<Pick<AppState, 'mixes'>>, slot: number): boolean => leftOnMixRule(s.mixes ?? [], slot)

/**
 * The loaded filaments filament number `slot` prints with, as the engine prints it: a mix's two; a number left on a
 * deleted mix past the `loaded` filaments prints as `own` (filament 1 for a part, the part's own filaments for paint); else
 * itself.
 */
export function printedFilaments(s: Partial<Pick<AppState, 'mixes'>>, slot: number, loaded: number, own: readonly number[]): number[] {
  const mix = mixAt(s, slot)
  if (mix) return [...mix.components]
  return leftOnMix(s, slot) && slot > loaded ? [...own] : [slot]
}

/**
 * How many slots are loaded: the printer's, the highest a part, its color paint or a tool change uses, and the highest
 * set by hand. A filament the opened file only lists is not one of them, so a slot noted on a color change past these
 * says it is not loaded. A part or paint on a mix counts the mix's two filaments, and a number left on a deleted mix
 * counts the filament it prints with.
 */
export function loadedSlotCount(s: Pick<AppState, 'printerSlots' | 'plates' | 'plate' | 'activePlate' | 'slotSetup'> & Partial<Pick<AppState, 'layerMarks' | 'mixes'>>): number {
  let n = s.printerSlots.length
  for (const p of allPlates(s)) for (const o of p.objects) n = Math.max(n, ...objectSlots(undefined, o, s, 0))
  for (const m of s.mixes ?? []) n = Math.max(n, ...m.components)
  for (const p of s.plates) for (const t of toolChangeSlots(s, p.id)) n = Math.max(n, t)
  for (const k of Object.keys(s.slotSetup)) n = Math.max(n, Number(k))
  return Math.min(MAX_SLOTS, Math.max(1, n))
}

/** How many slots the project has: those loaded, and every filament the opened file lists. */
export function slotCount(s: Pick<AppState, 'printerSlots' | 'plates' | 'plate' | 'activePlate' | 'slotSetup'> & Partial<Pick<AppState, 'layerMarks' | 'fileSlotColors' | 'mixes'>>): number {
  return Math.min(MAX_SLOTS, Math.max(loadedSlotCount(s), s.fileSlotColors?.length ?? 0))
}

/**
 * The slot every part and its color paint on every plate ends up in, after the plate's own color swaps, and the slots
 * its tool changes print in: a mix as its two filaments, and a number left on a deleted mix as the filament it prints
 * with.
 */
export function usedSlots(s: Pick<AppState, 'plates' | 'plate' | 'activePlate'> & Partial<Pick<AppState, 'layerMarks' | 'mixes' | 'printerSlots' | 'slotSetup'>>): Set<number> {
  const out = new Set<number>()
  const loaded = s.mixes?.length ? slotCount({ printerSlots: [], slotSetup: {}, ...s }) : MAX_SLOTS
  for (const p of allPlates(s)) {
    for (const o of p.objects) if (o.printable !== false) for (const slot of objectSlots(p, o, s, loaded)) out.add(slot)
    // A tool change goes to the engine as its own filament number, without the plate's swaps.
    if (p.objects.some((o) => o.printable !== false)) for (const t of toolChangeSlots(s, p.id)) out.add(t)
  }
  return out
}

/**
 * The engine filaments an object prints with: each part's filament after the object's own picks, and its color paint,
 * after the plate's swaps; a mix as its two filaments, and a number left on a deleted mix past the `loaded` filaments as
 * the filament it prints with (filament 1 for a part, the part's own for its paint). The mixes are the project's unless
 * `s` gives them.
 */
export function objectSlots(meta: Pick<PlateMeta, 'settings'> | undefined, entry: Pick<PlateEntry, 'slotOverrides' | 'handle' | 'paint'>, s: Partial<Pick<AppState, 'mixes'>> = get(), loaded?: number): number[] {
  const top = loaded ?? (s.mixes?.length ? slotCount(get()) : MAX_SLOTS)
  const own = entry.handle.parts.map((part) => printedFilaments(s, mapSlot(meta, effectiveSlot(entry, part)), top, [1]))
  const painted = Object.entries(entry.paint ?? {}).flatMap(([k, p]) => {
    const mine = own[Number(k)] ?? [1]
    return Object.values(p?.color ?? {}).flatMap(paintStates).flatMap((slot) => printedFilaments(s, mapSlot(meta, slot), top, mine))
  })
  return [...new Set([...own.flat(), ...painted])].sort((a, b) => a - b)
}

/** The slot a part prints in on its object: the person's choice for that part, else the file's. */
export function effectiveSlot(o: Pick<PlateEntry, 'slotOverrides'>, part: { name: string; slot: number }): number {
  return o.slotOverrides?.[part.name] ?? part.slot
}

export function mapSlot(plate: Pick<PlateMeta, 'settings'> | undefined, slot: number): number {
  return plate?.settings.slotMap?.[slot] ?? slot
}

type SlotInputs = Pick<AppState, 'printerSlots' | 'plates' | 'plate' | 'activePlate' | 'slotSetup'> & Partial<Pick<AppState, 'slotMatch' | 'fileSlotColors' | 'fileSlotTypes' | 'layerMarks' | 'mixes'>>

/**
 * The model's color for each slot: the project file's filament colors, then for slots the file does not name, the color
 * of the first part the file put in that slot (an entry's colors are per part, so part i's color goes to part i's slot).
 */
export function modelSlotColors(s: Pick<SlotInputs, 'plates' | 'plate' | 'activePlate' | 'fileSlotColors'>): (string | undefined)[] {
  const out: (string | undefined)[] = [...(s.fileSlotColors ?? [])]
  for (const p of allPlates(s)) for (const o of p.objects) {
    // a design made here has no file colors: its colors follow its slots, so they never name a slot's color
    if (madeDesign(o)) continue
    const parts = o.parts.length ? o.parts : o.handle.parts
    parts.forEach((part, i) => (out[part.slot - 1] ??= o.colors[i]))
  }
  return out
}

/** The filaments on the rail, or the first `count` slots (a save also lists the filaments an opened file has past the rail). */
export function resolveSlots(s: SlotInputs, count?: number): ResolvedSlot[] {
  const n = count ?? slotCount(s)
  const used = usedSlots(s)
  const modelColors = modelSlotColors(s)
  return Array.from({ length: n }, (_, i) => {
    const index = i + 1
    const fallback = defaultColors()[i % 8]!
    const mine = s.slotSetup[index]
    const printer: FilamentSlot | undefined = s.printerSlots[i]
    const base = { index, used: used.has(index), ...(printer?.remainingPct !== undefined ? { remainingPct: printer.remainingPct } : {}), ...(printer?.remainingG !== undefined ? { remainingG: printer.remainingG } : {}) }
    if (mine) return { ...base, ...mine, label: printer?.id ?? String(index), source: 'user' as const }
    if (printer && (printer.material || printer.color)) {
      const match = s.slotMatch?.[index]
      return { ...base, type: materialType(printer.material), brand: match?.brand ?? '', ...(match?.family ? { family: match.family } : {}), ...(match?.vendor ? { vendor: match.vendor } : {}), color: normalizeColor(printer.color, fallback), label: printer.id, source: 'printer' as const }
    }
    const model = modelColors[i]
    // the filament type the project file names for the slot, else PLA
    const type = s.fileSlotTypes?.[i] || 'PLA'
    if (isHex(model)) return { ...base, type, brand: '', color: normalizeColor(model, fallback), label: printer?.id ?? String(index), source: 'model' as const }
    return { ...base, type, brand: '', color: fallback, label: printer?.id ?? String(index), source: 'default' as const }
  })
}

/** How a slot's filament shines in Preview, from its name: silk, matte, glossy (PETG and PCTG), else satin. */
export function slotFinish(r: Pick<ResolvedSlot, 'type' | 'brand'> & { family?: string }): 'matte' | 'satin' | 'glossy' | 'silk' {
  const name = `${r.type} ${r.family ?? ''} ${r.brand}`
  if (/silk/i.test(name)) return 'silk'
  if (/matte?\b/i.test(name)) return 'matte'
  return /\bP(ET|CT)G\b/i.test(name) ? 'glossy' : 'satin'
}

export function resolved(): ResolvedSlot[] {
  return resolveSlots(get())
}

/** Sets a slot by hand. Changing a slot changes the slice, so a finished one goes stale (the store watchers do the rest). */
export function setSlot(index: number, patch: Partial<SlotSetup>): void {
  if (index < 1 || index > MAX_SLOTS) return
  // A filament never takes a mix's number: the mixes count down from 32, the filaments up to the lowest of them.
  if (index >= lowestMix(get())) return
  // A slot past the current count starts from the defaults, which is how "Add filament" makes one.
  const cur = resolved().find((r) => r.index === index) ?? { type: 'PLA', brand: '', color: defaultColors()[(index - 1) % 8]! }
  const next: SlotSetup = { type: cur.type, brand: cur.brand, color: cur.color, ...('family' in cur && cur.family ? { family: cur.family } : {}), ...('vendor' in cur && cur.vendor ? { vendor: cur.vendor } : {}), ...patch }
  set((s) => ({ slotSetup: { ...s.slotSetup, [index]: next } }))
}

/** Drops the hand-set values of a slot, or of all slots, so the printer's report shows through again. */
export function resetSlots(index?: number): void {
  if (index === undefined) return void set({ slotSetup: {} })
  set((s) => {
    const { [index]: _gone, ...rest } = s.slotSetup
    return { slotSetup: rest }
  })
}

export function setFlush(patch: Partial<FlushSettings>): void {
  set((s) => ({ flush: { ...s.flush, ...patch } }))
}

/** Sets one flush value by hand, or clears it (undefined) so auto flush takes over. */
export function setFlushManual(key: string, value: number | undefined): void {
  set((s) => {
    const { [key]: _old, ...rest } = s.flush.manual
    return { flush: { ...s.flush, manual: value === undefined ? rest : { ...rest, [key]: value } } }
  })
}

/** Swaps what two slots print on one plate, the way Bambu Studio swaps colors: parts that used slot a use b and the other way round. */
export function swapPlateSlots(plateId: string, a: number, b: number): void {
  if (a === b) return
  set((s) => ({
    plates: s.plates.map((p) => {
      if (p.id !== plateId) return p
      const map: Record<number, number> = { ...p.settings.slotMap }
      const count = slotCount(s)
      for (let slot = 1; slot <= count; slot++) {
        const now = map[slot] ?? slot
        const to = now === a ? b : now === b ? a : now
        if (to === slot) delete map[slot]
        else map[slot] = to
      }
      const { slotMap: _old, ...rest } = p.settings
      return { ...p, settings: Object.keys(map).length ? { ...rest, slotMap: map } : rest }
    }),
  }))
}

/** Part name to slot, only where the plate's swaps change it. Goes into the engine's `slotOverrides`. */
export function slotOverridesFor(plate: PlateMeta | undefined, obj: { slotOverrides?: Record<string, number>; handle: { parts: { name: string; slot: number }[] } }): PlateObject['slotOverrides'] {
  const map = plate?.settings.slotMap
  const out: Record<string, number> = {}
  for (const part of obj.handle.parts) {
    const own = effectiveSlot(obj as Pick<PlateEntry, 'slotOverrides'>, part)
    const to = map?.[own] ?? own
    if (to !== part.slot) out[part.name] = to
  }
  return Object.keys(out).length ? out : undefined
}

/**
 * The color a new object made here (a shape, a test print) starts with for a slot: what the slot reads from the
 * project's files and the defaults, so filament 1 starts off-white when nothing is set, never the edition's accent. A
 * color the person or the printer set shows over it on its own and stays theirs to change, so it is not copied in.
 */
export function startColor(slot: number, s: SlotInputs = get()): string {
  const n = Math.max(1, slot)
  return resolveSlots({ ...s, slotSetup: {}, printerSlots: [] }, Math.max(n, slotCount({ ...s, slotSetup: {}, printerSlots: [] })))[n - 1]?.color ?? defaultColors()[(n - 1) % 8]!
}

/** An object designed in the app, its history starting from nothing: it has no file colors of its own. */
export function madeDesign(o: Pick<PlateEntry, 'history'>): boolean {
  return o.history !== undefined && Array.isArray(o.history.base) && o.history.base.length === 0
}

/** A made design's part colors: each part's filament color as the filament list shows it, after the plate's swaps. */
export function designColors(o: Pick<PlateEntry, 'parts' | 'handle' | 'colors' | 'slotOverrides'>, plate: Pick<PlateMeta, 'settings'> | undefined, slots: readonly ResolvedSlot[]): string[] {
  const parts = o.parts.length ? o.parts : o.handle.parts
  const meta = plate?.settings ? plate : undefined
  return parts.map((part, i) => slots[mapSlot(meta, effectiveSlot(o, part)) - 1]?.color ?? o.colors[i] ?? o.colors[o.colors.length - 1] ?? brandAccent())
}

const same = (a: readonly string[], b: readonly string[]): boolean => a.length === b.length && a.every((c, i) => c === b[i])

/**
 * The plate with every made design's colors following its slots, or null when they already do. A filament's color set,
 * a filament added, a part moved to another filament or a swap on the plate all reach the design's own colors, so
 * what is saved and what every view draws is the filament's color, not the color the design was first built with.
 */
export function followedDesignColors(s: AppState): Pick<AppState, 'plate' | 'plates'> | null {
  if (!s.plate.some(madeDesign) && !s.plates.some((p) => p.id !== s.activePlate && p.objects.some(madeDesign))) return null
  const slots = resolveSlots(s)
  let changed = false
  const follow = (objects: PlateEntry[], meta: PlateMeta | undefined): PlateEntry[] => {
    let mine = false
    const out = objects.map((o) => {
      if (!madeDesign(o)) return o
      const colors = designColors(o, meta, slots)
      if (same(colors, o.colors)) return o
      mine = true
      return { ...o, colors }
    })
    if (!mine) return objects
    changed = true
    return out
  }
  const plate = follow(s.plate, s.plates.find((p) => p.id === s.activePlate))
  const plates = s.plates.map((p) => {
    if (p.id === s.activePlate) return p
    const objects = follow(p.objects, p)
    return objects === p.objects ? p : { ...p, objects }
  })
  return changed ? { plate, plates } : null
}

// Made designs keep following their slots. It writes no undo step of its own: undo brings back the slots, and the
// colors follow them again.
appStore.subscribe((s, prev) => {
  if (s.plate === prev.plate && s.plates === prev.plates && s.slotSetup === prev.slotSetup && s.printerSlots === prev.printerSlots && s.slotMatch === prev.slotMatch && s.fileSlotColors === prev.fileSlotColors && s.activePlate === prev.activePlate && s.layerMarks === prev.layerMarks) return
  let next: ReturnType<typeof followedDesignColors> = null
  try {
    next = followedDesignColors(s)
  } catch (e) {
    // a state this cannot read (an object still loading, half written) leaves the colors as they are until the next change
    console.warn('Design colors did not follow the filaments:', e)
  }
  if (next) quietly(() => set(next))
})
