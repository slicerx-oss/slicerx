// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// What the object list changes on an object: its name, whether it prints, and the filament of each part.
// Orca's object list (GUI_ObjectList.cpp) has the same three: rename, the printable toggle (key V) and the
// extruder column per object and part. Each is one store update, so one undo step.
import { get, markStale, selectedIds, set, type AppState, type PlateEntry } from '../state/store'
import { profileLayerToken } from '../adapters/config'
import { effectiveSlot, MAX_SLOTS } from '../filament/slots'
import { avoidAreas, marginsOf, printPastBed, type PrintMargins } from './arrange'
import { bounds, fitsBed, reachFrom, type Box } from './transform'

import { ROLE_LABEL } from './volumes'

export const MAX_NAME = 100

/** What a search matched on one object: its own name, some of its parts, some of its modifiers and volumes. */
export interface ObjectMatch {
  id: string
  /** The object's name matched, so all of it shows. */
  self: boolean
  /** Indices into the object's parts that matched. */
  parts: number[]
  /** Ids of the matching volumes (modifiers, blockers, enforcers). */
  volumes: string[]
}

const norm = (s: string) => s.toLocaleLowerCase('en-US')

/**
 * Filters the list by name and looks inside: a part or a volume that matches keeps its object in the list and
 * shows only that part. Every word of the query must appear, in any order. An empty query matches everything.
 */
export function searchObjects(plate: readonly PlateEntry[], query: string): ObjectMatch[] {
  const words = norm(query).split(/\s+/).filter(Boolean)
  if (words.length === 0) return plate.map((e) => ({ id: e.id, self: true, parts: e.handle.parts.map((_, i) => i), volumes: (e.volumes ?? []).map((v) => v.id) }))
  const hit = (text: string) => {
    const t = norm(text)
    return words.every((w) => t.includes(w))
  }
  const out: ObjectMatch[] = []
  for (const e of plate) {
    const self = hit(e.name)
    const parts = e.handle.parts.flatMap((p, i) => (self || hit(p.name) ? [i] : []))
    const volumes = (e.volumes ?? []).filter((v) => self || hit(v.name) || hit(ROLE_LABEL[v.role])).map((v) => v.id)
    if (self || parts.length || volumes.length) out.push({ id: e.id, self, parts, volumes })
  }
  return out
}

/** Asks the row of an object to start its rename, as F2 on the row does (the object-rename command). */
const renames = new EventTarget()

export function requestRename(id: string): void {
  renames.dispatchEvent(new CustomEvent('rename', { detail: id }))
}

/** Calls `start` when a rename of object `id` is asked for; returns the unsubscribe. */
export function onRenameRequest(id: string, start: () => void): () => void {
  const listen = (e: Event) => {
    if ((e as CustomEvent<string>).detail === id) start()
  }
  renames.addEventListener('rename', listen)
  return () => renames.removeEventListener('rename', listen)
}

export function renameObject(id: string, name: string): boolean {
  const n = name.replace(/[\u0000-\u001f]/g, '').trim().slice(0, MAX_NAME)
  const e = get().plate.find((p) => p.id === id)
  if (!e || !n || n === e.name) return false
  set({ plate: get().plate.map((p) => (p.id === id ? { ...p, name: n } : p)) })
  return true
}

/** Flips printable for the given objects (the selection by default): all off if any is on, else all on. Returns the new state. */
export function togglePrintable(ids: readonly string[] = selectedIds()): boolean | null {
  const list = get().plate.filter((p) => ids.includes(p.id))
  if (list.length === 0) return null
  const next = list.some((p) => p.printable !== false) ? false : true
  set({
    plate: get().plate.map((p) => {
      if (!ids.includes(p.id)) return p
      const { printable: _old, ...rest } = p
      return (next ? rest : { ...rest, printable: false }) as PlateEntry
    }),
  })
  markStale()
  return next
}

/** Sends one part of an object to another filament slot. Choosing the file's own slot drops the override. */
export function setPartSlot(objectId: string, partName: string, slot: number): void {
  const e = get().plate.find((p) => p.id === objectId)
  // A mix takes a number past the loaded filaments.
  const mix = get().mixes.some((m) => m.id === slot)
  if (!e || !Number.isInteger(slot) || slot < 1 || (slot > MAX_SLOTS && !mix)) return
  const base = e.handle.parts.find((p) => p.name === partName)?.slot
  const next = { ...(e.slotOverrides ?? {}) }
  if (base === slot) delete next[partName]
  else next[partName] = slot
  const { slotOverrides: _old, ...rest } = e
  set({ plate: get().plate.map((p) => (p.id === objectId ? ({ ...rest, ...(Object.keys(next).length ? { slotOverrides: next } : {}) } as PlateEntry) : p)) })
  markStale()
}

/** Locks or unlocks the given objects (the selection by default): all locked if any is free, else all free. Returns the new state. */
export function toggleLock(ids: readonly string[] = selectedIds()): boolean | null {
  const list = get().plate.filter((p) => ids.includes(p.id))
  if (list.length === 0) return null
  const next = list.some((p) => !p.locked)
  set({
    plate: get().plate.map((p) => {
      if (!ids.includes(p.id)) return p
      const { locked: _old, ...rest } = p
      return (next ? { ...rest, locked: true } : rest) as PlateEntry
    }),
  })
  return next
}

/**
 * Moves an object to a place in the list, which is the order the objects are printed in by object and the order
 * they appear in. Orca's drag and drop does the same within a plate (ObjectList::OnDrop, "Object order changed").
 * One undo step. Returns false when nothing moved.
 */
export function moveObject(id: string, toIndex: number): boolean {
  const plate = get().plate
  const from = plate.findIndex((p) => p.id === id)
  if (from < 0) return false
  const to = Math.max(0, Math.min(plate.length - 1, toIndex))
  if (to === from) return false
  const next = [...plate]
  const [moved] = next.splice(from, 1)
  next.splice(to, 0, moved!)
  set({ plate: next })
  markStale()
  return true
}

/** What the list flags on an object, the way PrusaSlicer's object list does: off the bed, or a filament the printer does not have. */
export interface ObjectWarning {
  kind: 'off-bed' | 'filament'
  text: string
}

// An edit puts a new entry on the plate, so what is measured on an entry holds for as long as the entry does.
const boxes = new WeakMap<PlateEntry, Box | null>()
const reaches = new WeakMap<PlateEntry, { x: number; y: number; r: number }>()

/** An object's bounds where it stands. */
function boxOf(e: PlateEntry): Box | null {
  let b = boxes.get(e)
  if (b === undefined) boxes.set(e, (b = bounds(e.parts, e.transform)))
  return b
}

/** The farthest an object's outline gets from the middle of a round bed. */
function outlineOf(e: PlateEntry, bed: AppState['bed']): number {
  const x = bed.widthMm / 2
  const y = bed.depthMm / 2
  let kept = reaches.get(e)
  if (!kept || kept.x !== x || kept.y !== y) reaches.set(e, (kept = { x, y, r: reachFrom(e.parts, e.transform, x, y) }))
  return kept.r
}

/** True when the object itself does not fit on the bed where it stands (its brim or skirt aside). */
export function offTheBed(e: PlateEntry, s: Pick<AppState, 'bed'>): boolean {
  const b = boxOf(e)
  return !!b && !fitsBed(b, s.bed, 0.01, s.bed.round ? outlineOf(e, s.bed) : undefined)
}

export function objectWarnings(e: PlateEntry, s: Pick<AppState, 'bed' | 'printerSlots'> & Partial<Pick<AppState, 'mixes'>>, margins: PrintMargins = marginsOf(e)): ObjectWarning[] {
  const out: ObjectWarning[] = []
  const b = boxOf(e)
  const outline = b && s.bed.round ? outlineOf(e, s.bed) : undefined
  if (offTheBed(e, s)) out.push({ kind: 'off-bed', text: 'Off the bed' })
  else if (b && printPastBed(b, s.bed, margins, outline, true)) out.push({ kind: 'off-bed', text: 'Brim or skirt reaches past the bed edge' })
  const have = s.printerSlots.length
  if (have > 0) {
    // A part on a mix needs the mix's two filaments.
    const mixes = s.mixes ?? []
    const needs = (n: number): number[] => mixes.find((m) => m.id === n)?.components ?? [n]
    const missing = [...new Set(e.handle.parts.flatMap((p) => needs(effectiveSlot(e, p))).filter((n) => n > have))]
    if (missing.length) out.push({ kind: 'filament', text: `Filament ${missing.join(', ')} is not on the printer` })
  }
  return out
}

const sameWarnings = (a: readonly ObjectWarning[], b: readonly ObjectWarning[]): boolean => a.length === b.length && a.every((w, i) => w.kind === b[i]!.kind && w.text === b[i]!.text)

let kept: { from: readonly unknown[]; warnings: ReadonlyMap<string, ObjectWarning[]> } | null = null

/**
 * The warnings of every object on the plate, by id. Store subscribers ask on every store write, so the last answer is
 * kept until something it is read from is a new object: the plate, the bed and its excluded areas, the filaments, or
 * what the brim, skirt, support and prime tower margins come from. An object whose warnings stay the same keeps its array.
 */
export function plateWarnings(s: AppState): ReadonlyMap<string, ObjectWarning[]> {
  const from = [s.plate, s.bed, avoidAreas(), s.printerSlots, s.mixes, s.easy, s.overrides, profileLayerToken(), s.plates, s.activePlate, s.tower, s.slice]
  if (kept && from.every((v, i) => v === kept!.from[i])) return kept.warnings
  const before = kept?.warnings
  const warnings = new Map(
    s.plate.map((e) => {
      const now = objectWarnings(e, s)
      const old = before?.get(e.id)
      return [e.id, old && sameWarnings(old, now) ? old : now]
    }),
  )
  kept = { from, warnings }
  return warnings
}
