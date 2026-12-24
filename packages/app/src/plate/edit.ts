// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Plate edits on the app store. Each one replaces `plate` once, so undo sees one step, and marks a
// finished slice stale. The math lives in ./transform.
import type { MeshHandle, MeshPart, PlateCheck } from '@slicerx/contracts'
import type { History } from '@slicerx/cad-history'
import { get, markStale, selectedIds, set, toast, type PaintData, type PlateEntry } from '../state/store'
import { paintOfPiece, partChoices, sharedSettings, volumesInto, volumesOfPiece } from './carry'
import { bake, invert, mergeParts, primitive, splitPieces, splitToObjects, type PrimitiveShape } from './mesh-ops'
import { arrange, ARRANGE_DEFAULTS, fillCount, placeOnPlate, type ArrangeOptions, type ArrangeResult } from './arrange'
import { placedLifted } from './lift'
import { NEST_STEP_DEFAULT, nestArrange, nestFill, type NestRun } from './nest'
import { arrangeByObject, type Place } from './by-object-arrange'
import { arrangesInEngine, engineArrange } from './engine-arrange'
import { byObjectConfig } from './sequence-check'
import { checkNow, checkRows, offerCheck } from './engine-check'
import { wordsOf } from '@slicerx/ui/heimdall-words'
import { closeStep, inStep, quietly } from './history'
import { objectOverrides, partOverridesOf } from './object-settings'
import { clonedName } from './parts'
import { moveToNewPlates, switchPlate, type NewPlateLayout } from './plates'
import { selectedEntry } from './select'
import { bounds, centerOnBed, compose, dropToBed, identity, layOnFace, mirror, modelOrigin, multiply, scaleToSize, setScale, withTrs, type Box, type Mat4, type Trs, type Vec3 } from './transform'
import { brandAccent, objectPalette } from '../edition'
import { startColor } from '../filament/slots'
import { cadShown, modelMode } from '../state/model-mode'

// selection lives in ./select (light, loads with the shell); these names stay importable from here
export { clearSelection, selectAll, selectedEntry, selectObject, type SelectMode } from './select'

function updateObject(id: string | null, fn: (p: PlateEntry) => Mat4): boolean {
  if (!id) return false
  const { plate } = get()
  const target = plate.find((p) => p.id === id)
  if (!target) return false
  if (target.locked) {
    toast(`${target.name} is locked. Unlock it to move it.`, 'info')
    return false
  }
  const transform = fn(target)
  if (transform.every((v, i) => v === target.transform[i])) return false
  set({ plate: plate.map((p) => (p.id === id ? { ...p, transform } : p)) })
  markStale()
  return true
}

const selected = () => get().selection

/** Position, rotation or scale from the numeric fields. Position is exact; rotation and scale keep the object on the bed. */
export function setTrs(patch: Partial<Trs>, id: string | null = selected()): boolean {
  return updateObject(id, (p) => {
    if (patch.scale && !patch.position && !patch.rotation) return setScale(p.parts, p.transform, patch.scale)
    const next = withTrs(p.transform, patch)
    return patch.rotation && !patch.position ? dropToBed(p.parts, next) : next
  })
}

export function scaleSelectedToSize(axis: 0 | 1 | 2, sizeMm: number, uniform: boolean, id: string | null = selected()): boolean {
  return updateObject(id, (p) => scaleToSize(p.parts, p.transform, axis, sizeMm, uniform))
}

export function dropSelectedToBed(id: string | null = selected()): boolean {
  const target = id ? get().plate.find((p) => p.id === id) : undefined
  const b = target && !target.locked ? bounds(target.parts, target.transform) : null
  // already resting on it: say so, rather than doing nothing without a word (Model calls the bed the ground)
  if (b && Math.abs(b.min[2]) < 0.001) {
    toast(`${target!.name} is already on the ${modelMode() === 'slice' ? 'bed' : 'ground'}.`, 'info')
    return false
  }
  return updateObject(id, (p) => dropToBed(p.parts, p.transform))
}

export function centerSelected(id: string | null = selected()): boolean {
  return updateObject(id, (p) => centerOnBed(p.parts, p.transform, get().bed))
}

export function mirrorSelected(axis: 0 | 1 | 2, id: string | null = selected()): boolean {
  return updateObject(id, (p) => mirror(p.parts, p.transform, axis))
}

/** Lay on face from the viewport's face pick: the picked face goes down on the bed. */
export function layOnPickedFace(pick: { objectId: string; normal: Vec3; centerBed: Vec3 }): boolean {
  const ok = updateObject(pick.objectId, (p) => layOnFace(p.parts, p.transform, pick.normal, pick.centerBed))
  if (ok) set({ selection: pick.objectId })
  return ok
}

/**
 * Final transforms from a gizmo drag or an arrange: one undo step for all of them. With `order` (ids), the objects also
 * print in that order; the ones it leaves out keep their places after it.
 */
export function commitTransforms(transforms: Record<string, number[]>, order?: readonly string[]): void {
  const { plate } = get()
  let changed = false
  let refused = false
  const moved = plate.map((p) => {
    const t = transforms[p.id]
    if (!t || t.every((v, i) => v === p.transform[i])) return p
    // A locked object stays where it is, even when a drag or an arrange moved it in the viewport.
    if (p.locked) {
      refused = true
      return p
    }
    changed = true
    return { ...p, transform: t }
  })
  const rank = new Map((order ?? []).map((id, i) => [id, i]))
  const at = (p: PlateEntry) => rank.get(p.id) ?? rank.size + moved.indexOf(p)
  const next = order ? [...moved].sort((x, y) => at(x) - at(y)) : moved
  if (next.some((p, i) => p.id !== moved[i]!.id)) changed = true
  if (refused) toast('A locked object was not moved.', 'info')
  if (!changed) {
    // Put the viewport back where the store says the objects are.
    if (refused) quietly(() => set({ plate: [...plate] }))
    return
  }
  set({ plate: next })
  markStale()
}

// ---------------------------------------------------------------------------
// Arrange, instances

let arrangeOptions: ArrangeOptions = { ...ARRANGE_DEFAULTS, rotate: true, stepDeg: NEST_STEP_DEFAULT }

/** The quick box placement for new copies and primitives keeps them square to the bed. */
const placeOptions = (): ArrangeOptions => ({ ...arrangeOptions, rotate: false })

let arrangeRun = 0

/** Progress in the status line while a long arrange runs; a newer arrange makes an older one stop. */
function runHooks(): Required<NestRun> & { token: number } {
  const token = ++arrangeRun
  return {
    token,
    stop: () => token !== arrangeRun,
    progress: (done, total) => {
      if (token === arrangeRun) set({ arranging: { done, total } })
    },
  }
}

function endRun(token: number): void {
  if (token === arrangeRun && get().arranging) set({ arranging: null })
}

export function getArrangeOptions(): ArrangeOptions {
  return arrangeOptions
}

export function setArrangeOptions(o: Partial<ArrangeOptions>): void {
  arrangeOptions = { ...arrangeOptions, ...o }
}

/**
 * Arrange every object, or only the selected ones around the rest. Where the host has the engine's arrange (the
 * desktop), the engine lays the plate out (engine-arrange.ts), the same call and layout as sx and the MCP server;
 * elsewhere the geometry worker nests the true outlines (nest.ts), or the bounds when it cannot run. The objects it
 * finds no room for move to new plates (moveToNewPlates), laid out there the same way, turns included, and set in the
 * middle of the bed when it has room, in the same undo step. A design it places with its body under the bed is lifted
 * onto it (liftArranged). Returns how many did not fit on the shown plate.
 */
export async function arrangePlate(scope: 'all' | 'selection' = 'all', opts: ArrangeOptions = arrangeOptions): Promise<number> {
  const { plate, bed } = get()
  const ids = new Set((scope === 'selection' ? selectedIds() : plate.map((p) => p.id)).filter((id) => !plate.find((p) => p.id === id)?.locked))
  if (ids.size === 0) return 0
  const moving = plate.filter((p) => ids.has(p.id))
  const fixed = plate.filter((p) => !ids.has(p.id))
  const hooks = runHooks()
  // Busy from the first moment, before the first layout is tried (total 0 until the nester knows).
  set({ arranging: { done: 0, total: 0 } })
  const place: Place = async (mv, fx, o) => {
    try {
      return await nestArrange(mv, fx, bed, o, hooks)
    } catch {
      // On a new plate the boxes go to the middle of the bed when it has room, as the nest's layout does.
      return { ...(o.center ? placeOnPlate(mv, fx, bed, o) : arrange(mv, fx, bed, o)), boxes: true }
    }
  }
  // By object, tall objects print last, each in a gantry lane of its own when there are more of them.
  const cfg = byObjectConfig(get())
  const objectSettings = get().objectSettings
  // The engine keeps the by-object clearance and lanes itself; the geometry worker's nest needs arrangeByObject for them.
  const engine = arrangesInEngine()
  // The engine's first layout shows at once, before its plate check: the moved objects take it quietly (no undo step),
  // and go back just before the arrange lands its layout as one step, in the same moment.
  const original = new Map(moving.map((p) => [p.id, p.transform]))
  const previewed = new Map<string, Mat4>()
  const preview = (first: ArrangeResult) => {
    if (hooks.stop()) return
    quietly(() =>
      set({
        plate: get().plate.map((p) => {
          const t = first.transforms[p.id]
          if (!t || p.transform !== (previewed.get(p.id) ?? original.get(p.id))) return p
          previewed.set(p.id, t)
          return { ...p, transform: t }
        }),
      }),
    )
  }
  const unpreview = () => {
    if (previewed.size === 0) return
    quietly(() => set({ plate: get().plate.map((p) => (previewed.get(p.id) === p.transform && original.has(p.id) ? { ...p, transform: original.get(p.id)! } : p)) }))
    previewed.clear()
  }
  const layOut = (plateNow: readonly PlateEntry[], mv: readonly PlateEntry[], fx: readonly PlateEntry[], o: ArrangeOptions = opts) =>
    engine ? engineArrange(get(), plateNow, fx, o, preview) : cfg ? arrangeByObject(plateNow, mv, fx, bed, o, cfg, place, hooks.stop, objectSettings) : place(mv, fx, o)
  let r: ArrangeResult & { order?: string[]; plates?: NewPlateLayout[] }
  let overflow: Overflow = { layouts: [], left: [] }
  try {
    try {
      r = await layOut(plate, moving, fixed)
    } catch (e) {
      // The engine refused the plate: nothing moves, and the page says so in plain words (the engine's own words, which
      // name setting keys, go to the console).
      if (!engine) throw e
      console.warn('arrange:', e)
      if (!hooks.stop()) toast('Arrange could not lay out this plate, so nothing moved.', 'warn')
      return 0
    }
    // The objects with no room go to new plates, so none is left on or beside a placed one, laid out there as here.
    const large = new Set(r.tooLarge.map((t) => t.id))
    const rest = moving.filter((p) => r.leftOver.includes(p.id) && !large.has(p.id))
    // The engine laid them out on new plates in the same call; the geometry worker lays out each plate in turn, its
    // layout in the middle of the bed, on the boxes too, as Move to plate sets a group there.
    if (rest.length > 0 && r.plates) {
      const onPlates = new Set(r.plates.flatMap((l) => Object.keys(l.transforms)))
      overflow = { layouts: r.plates, left: rest.filter((p) => !onPlates.has(p.id)).map((p) => p.id) }
    } else if (rest.length > 0 && !hooks.stop()) overflow = await newPlateLayouts(rest, (mv) => layOut(mv, mv, [], { ...opts, center: true }), hooks.stop)
  } finally {
    endRun(hooks.token)
    unpreview()
  }
  if (hooks.stop()) return r.leftOver.length
  // Objects moved by hand while the arrange ran keep the new place.
  const now = new Map(get().plate.map((p) => [p.id, p.transform]))
  const was = new Map(moving.map((p) => [p.id, p.transform]))
  const still = (id: string) => now.get(id) === was.get(id)
  const transforms = Object.fromEntries(Object.entries(r.transforms).filter(([id]) => still(id)))
  const layouts = overflow.layouts.map((l) => ({ ...l, transforms: Object.fromEntries(Object.entries(l.transforms).filter(([id]) => still(id))) }))
  // One undo step with the arrange, the lifts in it.
  let movedPlates: ReturnType<typeof moveToNewPlates> = []
  inStep({}, () => {
    const shown = liftArranged(get().plate, transforms)
    const away = layouts.map((l) => ({ order: l.order, ...liftArranged(get().plate, l.transforms) }))
    const lifted = new Map([shown, ...away].flatMap((l) => [...l.history]))
    if (lifted.size) set({ plate: get().plate.map((p) => (lifted.has(p.id) ? { ...p, history: lifted.get(p.id)! } : p)) })
    commitTransforms(shown.transforms, r.order)
    if (away.length > 0) movedPlates = moveToNewPlates(away.map((l) => ({ transforms: l.transforms, ...(l.order ? { order: l.order } : {}) })))
  })
  // The engine checked the layout it landed: when every object took it, that answer stands for the plate now.
  const checked = 'report' in r ? (r as { report: { check?: PlateCheck } }).report.check : undefined
  if (checked && layouts.length === 0 && Object.keys(transforms).length === Object.keys(r.transforms).length) await offerCheck(checked)
  const tooLarge = tooLargeNotice(r, plate)
  const rest = overflow.left.filter(still)
  // One notice for everything that did not fit, so no part of it hides another. The moved objects are out of sight on
  // other plates, so then it stays until dismissed, and Show opens the first.
  const first = movedPlates[0]
  const notice = [tooLarge, first ? movedToPlatesNotice(movedPlates) : null, rest.length ? stayedNotice(rest, plate) : null].filter((t): t is string => t !== null).join(' ')
  if (notice) toast(notice, tooLarge || rest.length ? 'warn' : 'info', first ? { label: 'Show', run: () => switchPlate(first.id) } : undefined, first ? { persist: true } : undefined)
  // By object, where the host has heimdall's plate check, the layout is checked at once. Arrange stops there: a strike
  // the slice is sure to refuse is said, and the warning keeps the pair with its fixes.
  if (cfg && !tooLarge && !first && rest.length === 0) await sayStillClashing()
  return r.leftOver.length
}

/**
 * `transforms` from an arrange of `plate`, with each design (an object with a history) they leave under the bed lifted
 * onto it, as every placement lifts one (lift.ts): raised only, and a locked one never. The lift
 * joins the design's landing moves (History.placed), in `history`, so a saved project and the design's next edit read
 * it in the frame it was built in. Any other object keeps the height arrange gives it.
 */
export function liftArranged(plate: readonly PlateEntry[], transforms: Readonly<Record<string, Mat4>>): { transforms: Record<string, Mat4>; history: Map<string, History> } {
  const out = { ...transforms }
  const history = new Map<string, History>()
  for (const e of plate) {
    const t = transforms[e.id]
    if (!t || !e.history || e.locked) continue
    const up = placedLifted(e, t)
    if (up.transform[14] === t[14]) continue
    out[e.id] = up.transform
    history.set(e.id, up.history!)
  }
  return { transforms: out, history }
}

/** After an arrange: a toast naming a pair the plate check is sure still clashes, if any. */
async function sayStillClashing(): Promise<void> {
  const check = await checkNow()
  const pair = check ? checkRows(check).sure[0] : undefined
  if (!pair) return
  const { name } = wordsOf(get())
  toast(`Arranged, but ${name(pair.a)} and ${name(pair.b)} still clash by object. The warning shows the fixes.`, 'warn')
}

interface Overflow {
  /** One layout for each new plate, in order. */
  layouts: NewPlateLayout[]
  /** The objects no empty bed holds. */
  left: string[]
}

/**
 * Lays out `rest` on as many empty beds as it takes with `layOut`, the arrange of the shown plate (the nest with its
 * turns, by object when the plate prints that way), each bed holding as many as fit there. Stops at objects no empty
 * bed holds, or when `stop` says so.
 */
async function newPlateLayouts(rest: readonly PlateEntry[], layOut: (moving: readonly PlateEntry[]) => Promise<ArrangeResult & { order?: string[] }>, stop: () => boolean): Promise<Overflow> {
  const layouts: NewPlateLayout[] = []
  let left = [...rest]
  while (left.length > 0 && !stop()) {
    const r = await layOut(left)
    const fit = left.filter((p) => r.transforms[p.id])
    if (fit.length === 0) break
    const ids = new Set(fit.map((p) => p.id))
    layouts.push({ transforms: Object.fromEntries(fit.map((p) => [p.id, r.transforms[p.id]!])), ...(r.order ? { order: r.order.filter((id) => ids.has(id)) } : {}) })
    left = left.filter((p) => !ids.has(p.id))
  }
  return { layouts, left: left.map((p) => p.id) }
}

/** One sentence for objects arrange moved to new plates: how many, and which plates. */
export function movedToPlatesNotice(plates: readonly { name: string; count: number }[]): string {
  const n = plates.reduce((sum, p) => sum + p.count, 0)
  const names = plates.map((p) => p.name)
  const where = names.length > 1 ? `${names.slice(0, -1).join(', ')} and ${names.at(-1)}` : (names[0] ?? '')
  return n === 1 ? `1 object did not fit, so it moved to ${where}.` : `${n} objects did not fit, so they moved to ${where}.`
}

/** Objects by name for a notice: all of up to three, else the first two and how many more. */
export function namesOf(ids: readonly string[], plate: readonly { id: string; name: string }[]): string {
  const names = ids.map((id) => plate.find((p) => p.id === id)?.name || 'An object')
  if (names.length <= 3) return names.length > 1 ? `${names.slice(0, -1).join(', ')} and ${names.at(-1)}` : (names[0] ?? '')
  return `${names.slice(0, 2).join(', ')} and ${names.length - 2} more`
}

/** Plain words for objects that cannot sit on the bed alone, by name, or null when there are none. */
export function tooLargeNotice(r: Pick<ArrangeResult, 'tooLarge'>, plate: readonly { id: string; name: string }[]): string | null {
  if (r.tooLarge.length === 0) return null
  const one = r.tooLarge.length === 1
  const who = `${namesOf(r.tooLarge.map((t) => t.id), plate)} ${one ? 'is' : 'are'}`
  if (r.tooLarge.every((t) => t.withoutMargin)) {
    return `${who} too large for this bed once the brim and skirt around ${one ? 'it are' : 'them are'} counted, so ${one ? 'it' : 'they'} stayed where ${one ? 'it was' : 'they were'}. Make ${one ? 'it' : 'them'} smaller, turn the brim and skirt off, or choose a bigger printer.`
  }
  return `${who} larger than this bed and stayed where ${one ? 'it was' : 'they were'}. Make ${one ? 'it' : 'them'} smaller or choose a bigger printer.`
}

/** Plain words for objects no new plate found room for either, by name. */
export function stayedNotice(ids: readonly string[], plate: readonly { id: string; name: string }[]): string {
  const one = ids.length === 1
  return `${namesOf(ids, plate)} ${one ? 'does' : 'do'} not fit on the bed and stayed where ${one ? 'it was' : 'they were'}.`
}

/** The object an instance copies, or the object itself. */
export function sourceOf(p: PlateEntry): string {
  return p.instanceOf ?? p.id
}

export function instanceCount(id: string): number {
  const { plate } = get()
  const src = plate.find((p) => p.id === id)
  if (!src) return 0
  const root = sourceOf(src)
  return plate.filter((p) => sourceOf(p) === root).length
}

let instSeq = 0

/** An instance of `src`: where a design host landed `src`, and what that landing moved, stay with `src`, as a paste's do. */
function copyOf(src: PlateEntry, root: string): PlateEntry {
  const { landedAt: _l, roomMoves: _r, ...rest } = src
  return { ...rest, id: `${root}~${Date.now().toString(36)}${(++instSeq).toString(36)}`, instanceOf: root, transform: [...src.transform] }
}

/**
 * Sets how many copies of an object are on the plate (the object itself counts as one). New copies
 * are arranged into free space, a design's lifted onto the bed when it would sit under it (lift.ts); removing takes the
 * newest copies first.
 */
export function setInstanceCount(id: string, count: number): boolean {
  const { plate, bed } = get()
  const src = plate.find((p) => p.id === id)
  if (!src || count < 1 || count > 200) return false
  const root = sourceOf(src)
  const group = plate.filter((p) => sourceOf(p) === root)
  if (count === group.length) return false
  if (count < group.length) {
    const drop = new Set(group.filter((p) => p.instanceOf).slice(-(group.length - count)).map((p) => p.id))
    set({ plate: plate.filter((p) => !drop.has(p.id)), selection: id, selectedIds: [id] })
    markStale()
    return true
  }
  const base = plate.find((p) => p.id === root) ?? src
  const copies = Array.from({ length: count - group.length }, () => copyOf(base, root))
  const r = arrange(copies, plate, bed, placeOptions())
  // a new copy is placed, so a design under the bed lifts onto it (locked or not); the object it copies stays put
  const placed = copies.filter((c) => r.transforms[c.id]).map((c) => placedLifted(c, r.transforms[c.id]!))
  if (placed.length < copies.length) toast(`Room for ${placed.length} more on this bed.`, 'warn')
  if (placed.length === 0) return false
  set({ plate: [...plate, ...placed] })
  markStale()
  return true
}

/** Puts copies of `src` on the plate at the given places, after the copies it has, a design's lifted onto the bed (lift.ts). */
function addCopies(src: PlateEntry, transforms: readonly Mat4[]): number {
  const { plate } = get()
  const root = sourceOf(src)
  const base = plate.find((p) => p.id === root) ?? src
  const room = Math.max(0, 200 - plate.filter((p) => sourceOf(p) === root).length)
  const placed = transforms.slice(0, room).map((t) => placedLifted(copyOf(base, root), t))
  if (placed.length === 0) return 0
  set({ plate: [...plate, ...placed] })
  markStale()
  return placed.length
}

/**
 * Fills the free space on the bed with copies of the selected object, nested on their true outlines
 * at any turn (or as boxes when the geometry engine cannot run). Returns how many were added.
 */
export async function fillBed(id: string | null = get().selection): Promise<number> {
  const { plate, bed } = get()
  const src = plate.find((p) => p.id === id)
  if (!src) return 0
  const hooks = runHooks()
  let nested: Awaited<ReturnType<typeof nestFill>> | null = null
  try {
    nested = await nestFill(src, plate, bed, arrangeOptions, 100, hooks)
  } catch {
    nested = null
  } finally {
    endRun(hooks.token)
  }
  if (hooks.stop()) return 0
  if (nested) {
    const added = nested.transforms.length > 0 && get().plate.includes(src) ? addCopies(src, nested.transforms) : 0
    if (added === 0) {
      const tooLarge = tooLargeNotice(nested, [src])
      if (tooLarge) toast(tooLarge, 'warn')
      else toast('No free space left on the bed.', 'info')
    }
    return added
  }
  const n = fillCount(src, plate.filter((p) => p.id !== src.id), bed, arrangeOptions, 100)
  if (n === 0) {
    const alone = arrange([{ ...src, id: `${src.id}~alone` }], [], bed, arrangeOptions)
    const tooLarge = tooLargeNotice(alone, [{ id: `${src.id}~alone`, name: src.name }])
    if (tooLarge) toast(tooLarge, 'warn')
    else toast('No free space left on the bed.', 'info')
    return 0
  }
  setInstanceCount(src.id, instanceCount(src.id) + n)
  return n
}

// ---------------------------------------------------------------------------
// Split, merge, primitives. These make new meshes, so they load them through the slicer host.

type Loader = { loadParts(name: string, parts: MeshPart[]): Promise<MeshHandle> }

let objSeq = 0
const newObjectId = () => `obj_${Date.now().toString(36)}${(++objSeq).toString(36)}`

/** Per-part colors for parts made from the source's parts: `from[i]` is the source part piece i came from. */
function colorsFor(src: Pick<PlateEntry, 'colors' | 'parts'>, from: readonly number[]): string[] {
  return from.map((i) => src.colors[i] ?? src.colors[0] ?? objectPalette()[((src.parts[i]?.slot ?? 1) - 1) % 6]!)
}

/**
 * Split to parts: each connected piece becomes a part of the same object, with the filament, settings and paint of the
 * part it was. A copy becomes an object of its own, with its source's settings. Returns the new part count.
 */
export async function splitSelectedToParts(host: Loader): Promise<number> {
  const src = selectedEntry()
  if (!src) return 0
  const pieces = splitPieces(src.parts)
  const parts = pieces.map((x) => x.part)
  if (parts.length <= src.parts.length) {
    toast('This object is one piece; there is nothing to split.', 'info')
    return 0
  }
  const handle = await host.loadParts(src.name, parts)
  // Splitting ends a CAD history: the parts are the new start.
  const history = src.history ? (await import('../cad/history/record')).endHistory(src, parts, 'the object was split into parts.') : undefined
  const { history: _h, instanceOf: _was, slotOverrides: _s, partSettings: _p, paint: _t, ...plain } = src
  const cur = get().plate
  const kept = partChoices(cur, src, pieces.map((x) => [src.parts[x.from]!.name, x.part.name]))
  // copies of the object are not split and read its settings under the old part names
  const partSettings = cur.some((p) => p.instanceOf === src.id) && src.partSettings ? { ...src.partSettings, ...kept.partSettings } : kept.partSettings
  const paint: PaintData = {}
  pieces.forEach((x, i) => {
    const own = paintOfPiece(src.paint?.[x.from], x.triangles)
    if (own) paint[i] = own
  })
  const next: PlateEntry = { ...plain, handle, parts, colors: colorsFor(src, pieces.map((x) => x.from)), ...kept, ...(partSettings ? { partSettings } : {}), ...(Object.keys(paint).length ? { paint } : {}), ...(history ? { history } : {}) }
  set({ plate: cur.map((p) => (p.id === src.id ? next : p)), ...(src.instanceOf ? sharedSettings(get(), src, [src.id]) : {}) })
  markStale()
  return parts.length
}

/** Split to objects: each connected piece becomes its own object, left where it was, with what the object set for it. */
export async function splitSelectedToObjects(host: Loader): Promise<number> {
  closeStep(new Set(selectedIds()))
  const src = selectedEntry()
  if (!src) return 0
  if (src.history?.exact) throw new Error('Splitting into mesh objects would remove the required exact history. The design is unchanged.')
  const pieces = splitToObjects(src.parts, src.transform)
  if (pieces.length === 0) {
    toast('This object is one piece; there is nothing to split.', 'info')
    return 0
  }
  const entries: PlateEntry[] = await Promise.all(
    pieces.map(async (piece, i) => {
      const name = `${src.name} ${i + 1}`
      const handle = await host.loadParts(name, piece.parts)
      const paint = paintOfPiece(src.paint?.[piece.from], piece.triangles)
      const kept = { ...partChoices(get().plate, src, [[src.parts[piece.from]!.name, piece.parts[0]!.name]]), ...volumesOfPiece(src, piece.parts, piece.into), ...(paint ? { paint: { 0: paint } } : {}) }
      return { id: newObjectId(), name, handle, parts: piece.parts, colors: colorsFor(src, [piece.from]), transform: piece.transform, ...kept, ...(src.source ? { source: src.source } : {}) }
    }),
  )
  const cur = get().plate
  const at = cur.findIndex((p) => p.id === src.id)
  set({ plate: [...cur.slice(0, at), ...entries, ...cur.slice(at + 1)], ...sharedSettings(get(), src, entries.map((e) => e.id)), selection: entries[0]?.id ?? null, selectedIds: entries.map((e) => e.id) })
  markStale()
  return entries.length
}

/**
 * What the merged object keeps of the objects it is made from, `parts` being theirs in order: filaments, settings and
 * paint by part, and the volumes. The first object's own settings hold for the whole; what another object set
 * differently goes to its parts, but for the layer height, which a part cannot have of its own. Choices are kept by
 * part name, so a part whose name is taken by one with other choices gets the next free name.
 */
function mergedChoices(objs: readonly PlateEntry[], parts: MeshPart[]): Pick<PlateEntry, 'parts' | 'slotOverrides' | 'partSettings' | 'paint' | 'volumes'> {
  const s = get()
  const whole = objectOverrides(s, objs[0]!)
  const toFirst = invert(objs[0]!.transform)
  const names = parts.map((p) => p.name)
  const choices = new Map<string, string>()
  const slotOverrides: Record<string, number> = {}
  const partSettings: NonNullable<PlateEntry['partSettings']> = {}
  const paint: PaintData = {}
  let i = 0
  objs.forEach((o, k) => {
    const own = k === 0 ? {} : Object.fromEntries(Object.entries(objectOverrides(s, o)).filter(([key, v]) => key !== 'layer_height' && JSON.stringify(v) !== JSON.stringify(whole[key])))
    const byPart = partOverridesOf(s.plate, o)
    o.parts.forEach((part, j) => {
      const slot = o.slotOverrides?.[part.name]
      const settings = { ...own, ...byPart[part.name] }
      const choice = JSON.stringify([slot ?? null, settings])
      let name = part.name
      if (k > 0 && choices.has(name) && choices.get(name) !== choice) name = clonedName(name, names)
      names[i] = name
      choices.set(name, choice)
      if (slot !== undefined) slotOverrides[name] = slot
      if (Object.keys(settings).length) partSettings[name] = settings
      if (o.paint?.[j]) paint[i] = o.paint[j]!
      i++
    })
  })
  const volumes = objs.flatMap((o, k) => (k === 0 ? (o.volumes ?? []) : volumesInto(o, multiply(toFirst, o.transform))))
  return {
    parts: parts.map((p, n) => (p.name === names[n] ? p : { ...p, name: names[n]! })),
    ...(Object.keys(slotOverrides).length ? { slotOverrides } : {}),
    ...(Object.keys(partSettings).length ? { partSettings } : {}),
    ...(Object.keys(paint).length ? { paint } : {}),
    ...(volumes.length ? { volumes } : {}),
  }
}

/** Merge the selected objects into the first one, as parts, each with its filament, settings, paint and volumes. */
export async function mergeSelected(host: Loader): Promise<boolean> {
  const ids = selectedIds()
  closeStep(new Set(ids))
  const plate = get().plate
  const objs = ids.map((id) => plate.find((p) => p.id === id)).filter((p): p is PlateEntry => Boolean(p))
  const first = objs[0]
  if (!first || objs.length < 2) {
    toast('Select two or more objects to merge.', 'info')
    return false
  }
  if (objs.some((o) => o.history?.exact)) throw new Error('Merging these objects would remove the required exact history. The designs are unchanged.')
  const { parts, ...kept } = mergedChoices(objs, mergeParts(objs))
  const colors = objs.flatMap((o) => o.parts.map((_, i) => o.colors[i] ?? o.colors[0] ?? brandAccent()))
  const handle = await host.loadParts(first.name, parts)
  const drop = new Set(objs.slice(1).map((o) => o.id))
  // The merged object is its own thing now, not an instance of anything.
  const { instanceOf: _was, slotOverrides: _s, partSettings: _p, paint: _t, volumes: _v, ...rest } = first
  // In a CAD history the merge is a step that adds the other objects' meshes; their own histories are not kept.
  const history = first.history ? (await import('../cad/history/record')).withStep(first, -1, { op: 'parts.add', parts: parts.slice(first.parts.length), label: `Merge with ${objs.slice(1).map((o) => o.name).join(', ')}`.slice(0, 80) }) : undefined
  // Merging with a Vault design keeps the merged object a Vault design.
  const source = objs.find((o) => o.source?.modelId)?.source ?? first.source
  const merged: PlateEntry = { ...rest, handle, parts, colors, ...kept, ...(history ? { history } : {}), ...(source ? { source } : {}) }
  set({ plate: get().plate.filter((p) => !drop.has(p.id)).map((p) => (p.id === first.id ? merged : p)), ...(first.instanceOf ? sharedSettings(get(), first, [first.id]) : {}), selection: first.id, selectedIds: [first.id] })
  markStale()
  return true
}

/**
 * Where Model puts a new shape (its center in X and Y): beside the selection on +X, clear of every other object, or
 * at the grid origin when nothing is selected. Slice arranges new objects on the bed instead.
 */
export function modelPlace(size: Vec3, origin: Vec3, selected: Box | null, others: readonly Box[], gapMm = 5): [number, number] {
  if (!selected) return [origin[0], origin[1]]
  const hx = size[0] / 2
  const hy = size[1] / 2
  const y = (selected.min[1] + selected.max[1]) / 2
  let x = selected.max[0] + gapMm + hx
  // step past whatever is in the way, left to right; each step clears one object, so this ends
  for (let n = 0; n <= others.length; n++) {
    const hit = others.find((b) => x - hx < b.max[0] + gapMm && x + hx > b.min[0] - gapMm && y - hy < b.max[1] + gapMm && y + hy > b.min[1] - gapMm)
    if (!hit) break
    x = hit.max[0] + gapMm + hx
  }
  return [x, y]
}

/** Adds a primitive: as a new object in free space, or as a part of the selected object. */
export async function addPrimitive(host: Loader, shape: PrimitiveShape, as: 'object' | 'part', sizeMm = 20): Promise<string | null> {
  const mesh = primitive(shape, sizeMm)
  const { bed } = get()
  if (as === 'part') {
    const src = selectedEntry()
    if (!src) {
      toast('Select an object to add the part to.', 'info')
      return null
    }
    const slot = Math.max(...src.parts.map((p) => p.slot), 1)
    // The new part stands on the object's own bed level, next to its bounds.
    const b = bounds(src.parts, identity())
    const offset: Vec3 = b ? [b.max[0] + sizeMm / 2 + 2, 0, b.min[2]] : [0, 0, 0]
    const partMesh = { ...bake(mesh, compose({ position: offset, rotation: [0, 0, 0], scale: [1, 1, 1] })), name: `${mesh.name} ${src.parts.length + 1}`, slot }
    const parts = [...src.parts, partMesh]
    const handle = await host.loadParts(src.name, parts)
    const history = src.history ? (await import('../cad/history/record')).withStep(src, -1, { op: 'parts.add', parts: [partMesh], label: `Add ${mesh.name.toLowerCase()}` }) : undefined
    // with the landing moves the object has as it is written (placedNow)
    const { placedNow } = await import('../cad/commit')
    set({ plate: get().plate.map((p) => (p.id === src.id ? { ...p, handle, parts, colors: [...p.colors, p.colors[src.parts.findIndex((q) => q.slot === slot)] ?? startColor(slot)], ...(history ? { history: placedNow(history, p) } : {}) } : p)) })
    markStale()
    return src.id
  }
  const handle = await host.loadParts(mesh.name, [mesh])
  const entry: PlateEntry = { id: newObjectId(), name: mesh.name, handle, parts: [mesh], colors: [startColor(mesh.slot)], transform: compose({ position: [bed.widthMm / 2, bed.depthMm / 2, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }) }
  if (cadShown() && modelMode() !== 'slice') {
    const own = bounds([mesh], identity())
    const size: Vec3 = own ? [own.max[0] - own.min[0], own.max[1] - own.min[1], 0] : [sizeMm, sizeMm, 0]
    const sel = selectedEntry()
    const boxOf = (e: PlateEntry) => bounds(e.parts, e.transform)
    const others = get().plate.flatMap((e) => (e.id === sel?.id ? [] : [boxOf(e)])).filter((b): b is Box => b !== null)
    const [x, y] = modelPlace(size, modelOrigin(bed), sel ? boxOf(sel) : null, others)
    const placed = { ...entry, transform: compose({ position: [x, y, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }) }
    set({ plate: [...get().plate, placed], selection: placed.id, selectedIds: [placed.id] })
    markStale()
    return placed.id
  }
  const r = arrange([entry], get().plate, bed, placeOptions())
  const placed = r.transforms[entry.id] ? { ...entry, transform: r.transforms[entry.id]! } : entry
  const tooLarge = tooLargeNotice(r, [entry])
  if (tooLarge) toast(tooLarge, 'warn')
  set({ plate: [...get().plate, placed], selection: placed.id, selectedIds: [placed.id] })
  markStale()
  return placed.id
}
