// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Opens an STL, OBJ, AMF, STEP or IGES through the geometry engine's automatic import: every mesh is
// repaired, the unit is detected (inch or meter files are scaled to millimeters, with a toast that
// undoes it) and a file with several loose bodies becomes several objects. Meshes arrive unscaled; the
// scale is the object's transform, so undoing it is one edit. A STEP or IGES file is meshed first in a
// worker of its own (import-step.ts) and arrives in millimeters, since both formats declare their unit.
import type { Bed, Host, MeshHandle, MeshPart } from '@slicerx/contracts'
import { isBinaryStl, sameMesh, scanStl } from '../export/stl-scan'
import { isBigSlice, sliceTimingsOf } from './slice-estimate'
import { inStep } from '../plate/history'
import { endIdleGeomWorker, fromGeom, toGeom, usesWorker, type GeomMesh } from '../geom/client'
import type { AutoImport, Unit } from '../geom/cad'
import type { StepConverter } from './import-step'
import { bounds, centerOnBed, compose, dropToBed, identity, setScale, translate, type Mat4, type Vec3 } from '../plate/transform'
import { repairChanged, rememberRepair, showRepairReport, type RepairEntry } from '../plate/repair-report'
import { appStore, get, markStale, openNote, set, toast, type AppState, type PlateEntry } from './store'
import { fitSettledFor, onFitSettled } from '../plate/fit-state'
import { brandAccent, objectPalette } from '../edition'
import { autoSpool, fileSlotFor, lastSpool, loadedSpools, moveToSpool, profileMaterial, spoolPicks, withAutoSpools, type PickWhy } from '../filament/pick'
import { bodyColorNote, planBodyColors } from '../filament/body-colors'
import { activeMeta } from '../plate/plates'
import type { OpenScope } from '../project/unsaved'
import { markOpenStage } from '../lib/open-mark'
import { bodyCount, multiBodyChoice, regroup, severalShells, willAsk } from './multi-body'
import { partRebuilt } from '../plate/rebuilt'

export type AutoFormat = 'stl' | 'obj' | 'amf' | 'step' | 'iges'
type MeshFormat = Exclude<AutoFormat, 'step' | 'iges'>

/** File names the automatic import opens. */
export const AUTO_FILE = /\.(stl|obj|amf|step|stp|igs|iges)$/i

export function autoFormatOf(name: string): AutoFormat | null {
  const m = AUTO_FILE.exec(name)
  if (!m) return null
  const ext = m[1]!.toLowerCase()
  return ext === 'stp' ? 'step' : ext === 'igs' ? 'iges' : (ext as AutoFormat)
}

/** STEP and IGES: CAD files the STEP reader meshes before the engine's import. */
const isCad = (f: AutoFormat): f is 'step' | 'iges' => f === 'step' || f === 'iges'

export function toBase64(data: ArrayBuffer | Uint8Array): string {
  const bytes = data instanceof Uint8Array ? data : new Uint8Array(data)
  let out = ''
  for (let i = 0; i < bytes.length; i += 0x8000) out += String.fromCharCode(...bytes.subarray(i, i + 0x8000))
  return btoa(out)
}

let seq = 0
const uid = () => `obj_${Date.now().toString(36)}a${(++seq).toString(36)}`

/**
 * A file for the engine's import: as base64, as its bytes, which the geometry worker encodes off the page, or for a
 * binary STL, the mesh the page read from it (welded as the engine welds, export/stl-scan.ts).
 */
export type AutoFile = ({ base64: string } | { bytes: Uint8Array } | { stlMesh: { positions: Float32Array; indices: Uint32Array } }) & { name: string; format: MeshFormat; declaredUnit?: Unit }

export type AutoRunner = (file: AutoFile) => Promise<AutoImport>

async function engine({ declaredUnit, ...file }: AutoFile): Promise<AutoImport> {
  const { importAuto } = await import('../geom/cad')
  // A provider other than the app's worker (a test's) takes base64 and plain arrays only.
  const sent =
    usesWorker() ? file
    : 'bytes' in file ? { name: file.name, format: file.format, base64: toBase64(file.bytes) }
    : 'stlMesh' in file ? { name: file.name, format: file.format, stlMesh: { positions: Array.from(file.stlMesh.positions), indices: Array.from(file.stlMesh.indices) } }
    : file
  // The check for faces that cross each other runs after the model shows (checkCrossings): it is most of the import's time.
  return importAuto(sent, { ...(declaredUnit ? { declaredUnit } : {}), rebuildMaxTriangles: 0 })
}

/** The check for faces that cross each other on one part, as the engine runs it (a test passes its own). */
export type CrossingRunner = (part: MeshPart, perShell: boolean, signal?: AbortSignal) => Promise<{ crossing: boolean; mesh?: GeomMesh }>

export async function crossingEngine(part: MeshPart, perShell: boolean, signal?: AbortSignal): Promise<{ crossing: boolean; mesh?: GeomMesh }> {
  const { selfIntersections } = await import('../geom/cad')
  // The app's worker takes the typed arrays as they are; another provider takes plain arrays.
  try {
    return await selfIntersections(usesWorker() ? { positions: part.positions, indices: part.indices instanceof Uint32Array ? part.indices : Uint32Array.from(part.indices) } : toGeom(part), { perShell }, signal)
  } finally {
    // The check grows the worker's WebAssembly memory by about the mesh's size several times over; ending the worker
    // lets it go now. A canceled check also stops computing this way.
    endIdleGeomWorker()
  }
}

/**
 * When the crossing check may run: after the slice and the fit check, so it never adds its copies of a big mesh to
 * theirs. `wait` resolves once the plate is quiet; `onBusy` calls back when a slice or an open starts, which cancels a
 * check under way (it runs again once the plate is quiet).
 */
export interface Quiet {
  wait(): Promise<void>
  onBusy(cb: () => void): () => void
}

/** The longest the check waits for a quiet plate (ms): a fit check or a slice that never reports does not hold it for good. */
export const QUIET_MAX_MS = 60_000

/** Whether nothing the crossing check would compete with is under way or about to start. */
export function plateQuiet(s: AppState): boolean {
  if (s.plateLoading || s.slice.status === 'running') return false
  // Auto slice is about to slice a plate whose slice is not current (unless it holds a big one for Slice).
  const printable = s.plate.some((p) => p.printable !== false && p.parts.length > 0)
  if (s.autoSlice && !s.sliceHeld && printable && (s.slice.status === 'idle' || (s.slice.status === 'done' && s.slice.stale))) return false
  return fitSettledFor(s.plate)
}

/** Never while a file opens or a slice runs, even once the wait has run out. */
const notBusy = (s: AppState): boolean => !s.plateLoading && s.slice.status !== 'running'

export const plateQuietness: Quiet = {
  wait: () =>
    new Promise<void>((resolve) => {
      if (plateQuiet(get())) return resolve()
      let overdue = false
      const done = (): void => {
        offStore()
        offFit()
        clearTimeout(late)
        resolve()
      }
      const check = (): void => {
        const s = get()
        if (overdue ? notBusy(s) : plateQuiet(s)) done()
      }
      const offStore = appStore.subscribe(check)
      const offFit = onFitSettled(check)
      // A fit check or an auto slice that never reports does not hold the check for good; an open or a slice under
      // way still does.
      const late = setTimeout(() => {
        overdue = true
        check()
      }, QUIET_MAX_MS)
    }),
  onBusy: (cb) =>
    appStore.subscribe((s, prev) => {
      if ((s.slice.status === 'running' && prev.slice.status !== 'running') || (s.plateLoading && !prev.plateLoading)) cb()
    }),
}

async function stepConverter(): Promise<StepConverter> {
  return (await import('./import-step')).convertStep
}

/**
 * The engine's answer with each part's color set from a STEP or IGES file's body colors (an object per object of the
 * file, a part per body, in order), or null when the answer is not shaped like the file (a part the repair dropped), in
 * which case the colors are left out and the file opens as one without colors.
 */
export function withStepColors(result: AutoImport, colors: readonly (readonly (string | null)[])[]): AutoImport | null {
  if (result.objects.length !== colors.length || result.objects.some((o, i) => o.parts.length !== colors[i]!.length)) return null
  return { ...result, objects: result.objects.map((o, i) => ({ ...o, parts: o.parts.map((p, j) => ({ ...p, color: colors[i]![j] ?? null })) })) }
}

/** Turns the engine's answer into plate entries, placed on the bed at the detected size. */
/**
 * The plate entries for an import. The objects keep their places relative to each other, as the file has them (one
 * model the engine split into loose bodies stays the model as designed): one placement for all of them, `base` when
 * the model already shows on the plate (its quick draw, maybe moved since), else centered on the bed and on it.
 */
export function entriesFromImport(result: AutoImport, bed: Bed, base?: Mat4): { parts: MeshPart[]; name: string; colors: string[]; transform: number[]; perShell: boolean }[] {
  const scale = result.unit.autoApply ? result.unit.scale : 1
  const palette = result.slotColors.length ? result.slotColors : objectPalette()
  const objects = result.objects
    .filter((o) => o.parts.some((p) => p.mesh.indices.length > 0))
    .map((o) => ({ o, parts: o.parts.map((p) => fromGeom(p.mesh, p.name || o.name, p.slot)) }))
  const all = objects.flatMap((x) => x.parts)
  const m = base ?? dropToBed(all, centerOnBed(all, compose({ position: [0, 0, 0], rotation: [0, 0, 0], scale: [scale, scale, scale] }), bed))
  return objects.map(({ o, parts }) => ({
    perShell: o.perShell ?? false,
    parts,
    name: o.name || result.name,
    colors: parts.map((p) => o.parts.find((q) => (q.name || o.name) === p.name)?.color ?? palette[(p.slot - 1) % palette.length] ?? brandAccent()),
    transform: [...m],
  }))
}

/** Up to this size a binary STL is read on the page; a bigger one in the project worker, so the page keeps answering. */
const QUICK_ON_PAGE = 8 * 1024 * 1024

/**
 * Puts a binary STL on the plate from its own triangles, welded as the engine welds them first, before the engine's
 * import. Null when the file is not a binary STL or cannot be shown this way; the engine's import then shows it.
 */
async function showQuick(host: Host, name: string, data: ArrayBuffer, edit: (fn: () => void) => void, onRead: (mesh: { positions: Float32Array; indices: Uint32Array }) => void): Promise<{ id: string; part: MeshPart; handle: MeshHandle } | null> {
  const bytes = new Uint8Array(data)
  if (!isBinaryStl(bytes)) return null
  const onPage = bytes.length <= QUICK_ON_PAGE || typeof Worker === 'undefined'
  try {
    const mesh = onPage ? scanStl(bytes) : await (await import('../export/project-worker-client')).scanStlInWorker(bytes)
    if (!mesh || mesh.indices.length === 0) return null
    onRead(mesh)
    markOpenStage('parse', { parsedIn: onPage ? 'page' : 'worker' })
    // A file of several bodies that will ask how to load them waits for the answer: nothing goes on the plate first.
    if (willAsk() && severalShells(mesh.indices, mesh.positions.length / 3)) return null
    const part: MeshPart = { name, slot: 1, positions: mesh.positions, indices: mesh.indices }
    const handle = await host.slicer.loadParts(name, [part])
    markOpenStage('engine')
    const transform = dropToBed([part], centerOnBed([part], compose({ position: [0, 0, 0], rotation: [0, 0, 0], scale: [1, 1, 1] }), get().bed))
    const id = uid()
    const color = objectPalette()[0] ?? brandAccent()
    // A small slice may start on it now; if the engine's import changes it, that slice goes stale with the change. A big
    // one waits for the open to end and the fit check (slice-estimate.ts), so the copies of a big model are not all
    // alive at once.
    edit(() =>
      set((s) => {
        // a plain STL starts on the auto-picked spool (the one used last on this printer), not always filament 1
        const plate = [...s.plate, ...withAutoSpools([{ id, name, handle, parts: [part], colors: [color], transform }], {}, s)]
        return { plate, selection: id, selectedIds: [id], sliceDuringOpen: !isBigSlice(plate, sliceTimingsOf(s.activePlate)) }
      }),
    )
    markOpenStage('objects')
    return { id, part, handle }
  } catch {
    return null
  }
}

/**
 * Sets each colored part of `made` (a STEP or IGES file's objects, colors on the parts) to the slot planned for its color.
 * Returns which parts it set, per object, the note's sentence and whether the plan added filaments.
 */
function planStepColors(made: { parts: MeshPart[] }[], result: AutoImport): { parts: Set<string>[]; note: string | null; added: boolean } | null {
  const s = get()
  // the objects entriesFromImport kept, in its order, with each part's own color (an entry shows a palette color for a
  // part without one, so the colors come from the engine's answer)
  const kept = result.objects.filter((o) => o.parts.some((p) => p.mesh.indices.length > 0))
  if (kept.length !== made.length || kept.some((o, i) => o.parts.length !== made[i]!.parts.length)) return null
  const colors = kept.flatMap((o) => o.parts.map((p) => p.color))
  const plan = planBodyColors(colors, s)
  const meta = activeMeta(s)
  let k = 0
  const parts = made.map((m) =>
    new Set(
      m.parts.flatMap((p) => {
        const pick = plan.picks[k++]
        if (!pick) return []
        p.slot = fileSlotFor(meta, pick.slot)
        return [p.name]
      }),
    ),
  )
  return { parts, note: bodyColorNote(plan, s), added: plan.add.length > 0 }
}

/** "Use one filament": the objects back on the one spool a model without colors would start on. */
function oneFilament(ids: string[]): { label: string; run: () => void } {
  return {
    label: 'Use one filament',
    run: () => {
      const s = get()
      const slot = autoSpool(loadedSpools(s), { material: profileMaterial(s), last: lastSpool(s.printerId) })?.slot ?? 1
      moveToSpool({ kind: 'objects', ids: ids.filter((id) => s.plate.some((e) => e.id === id)) }, slot)
    },
  }
}

/**
 * Adds a file to the plate through the engine. `run` is the engine call and `step` the STEP and IGES reader (a
 * test passes its own). Returns the ids of the new objects. Nothing is added when any step fails.
 */
export async function addAutoImport(host: Host, name: string, data: ArrayBuffer, run: AutoRunner = engine, step?: StepConverter, scope?: OpenScope, cross: CrossingRunner = crossingEngine): Promise<string[]> {
  const format = autoFormatOf(name)
  if (!format) throw new Error(`${name} is not an STL, OBJ, AMF, STEP or IGES file`)
  // One undo step for the object shown at once and the engine's import that may replace it.
  const token = {}
  const edit = (fn: () => void) => inStep(token, () => (scope ? scope.run(fn) : fn()))
  // The engine's import runs in the geometry worker. A binary STL is read on the page first and goes on the plate from
  // its own triangles; the import, which takes far longer, starts on that read mesh as soon as it is there, so the
  // engine neither decodes nor reads the file again. Any other file goes to the import as it is, at once.
  let started = null as Promise<AutoImport> | null
  const start = (file: AutoFile) => {
    started = run(file)
    started.catch(() => undefined)
  }
  if (!isCad(format) && !(format === 'stl' && isBinaryStl(new Uint8Array(data)))) start({ bytes: new Uint8Array(data), name, format })
  const quick = format === 'stl' ? await showQuick(host, name, data, edit, (stlMesh) => start({ stlMesh, name, format })) : null
  // A binary STL the page could not read (a corner that is not a number) goes to the import as a file after all.
  if (!isCad(format) && !started) start({ bytes: new Uint8Array(data), name, format })
  let stepNotes: string[] = []
  let stepColors: (string | null)[][] | undefined
  let result: AutoImport
  try {
    if (isCad(format)) {
      const convert = step ?? (await stepConverter())
      let mesh
      try {
        mesh = await convert({ name, data })
      } catch (e) {
        throw new Error(`${name} ${e instanceof Error ? e.message : 'could not be read.'}`)
      }
      stepNotes = mesh.notes
      stepColors = mesh.colors
      result = await run({ base64: mesh.base64, name, format: 'obj', declaredUnit: 'millimeter' })
    } else result = await started!
  } catch (e) {
    // Without the engine's import (a host with no engine, or a failure) the model stays as it was read.
    if (!quick) throw e
    markStale()
    openNote(`Added ${name}`)
    return [quick.id]
  }
  // A STEP or IGES file's body colors ride on the parts, as an OBJ's vertex colors do; their filaments are planned below.
  const stepColored = stepColors ? withStepColors(result, stepColors) : null
  if (stepColored) result = stepColored
  const { bed } = get()
  // The model already on the plate from its quick draw keeps its place (and any move made while it loaded): the engine's
  // objects are in the file's own coordinates, as it was, unless the engine changed the unit.
  const shown = quick && !result.unit.autoApply ? get().plate.find((p) => p.id === quick.id)?.transform : undefined
  const grouped = entriesFromImport(result, bed, shown)
  // A file of several separate bodies the engine split: one object with a part per body, or an object per body, as the
  // person answers or the setting says. A file of one body, or of objects of its own (an AMF, a STEP), never asks.
  const choice = grouped.length > 0 && grouped.every((m) => m.perShell) ? await multiBodyChoice(result.name || name, bodyCount(grouped)) : null
  const made = choice ? regroup(grouped, choice, result.name || name) : grouped
  if (!quick) markOpenStage('parse', { parsedIn: 'worker' })
  const here = quick ? get().plate.find((p) => p.id === quick.id) : undefined
  // The engine changed nothing (no repair, one body, millimeters): the object on the plate is already its result.
  const same = here && made.length === 1 && made[0]!.parts.length === 1 && !result.unit.autoApply && sameMesh(made[0]!.parts[0]!, quick!.part)
  let entries: PlateEntry[]
  let colorNote: string | null = null
  let colorAction: { label: string; run: () => void } | null = null
  if (same) entries = [here]
  else {
    if (made.length === 0) {
      if (quick) edit(() => set((s) => ({ plate: s.plate.filter((p) => p.id !== quick.id) })))
      throw new Error(`${name} has no geometry`)
    }
    entries = []
    // A STEP or IGES file's colored bodies go on the filaments planned for their colors before they load (body-colors.ts).
    const planned = stepColored && !choice ? planStepColors(made, result) : null
    // pieces split from one model share a key, so the fit check keeps quiet about them touching
    const split = made.length > 1 ? uid() : undefined
    for (const m of made) {
      const handle = await host.slicer.loadParts(m.name, m.parts)
      entries.push({ id: uid(), name: m.name, handle, parts: m.parts, colors: m.colors, transform: m.transform, ...(split ? { splitOf: split } : {}) })
    }
    // Parts start on the auto-picked spool: nearest to the file's color when it has colors, else (a plain model, all on
    // filament 1) the one used last. A file that spreads its parts over filaments without colors keeps its own.
    if (planned) {
      // the bodies without a color start on the auto-picked spool, as a plain model does
      const own = new Map(entries.map((e, i) => [e, planned.parts[i]!] as const))
      spoolPicks.setState((p) => ({ why: { ...p.why, ...Object.fromEntries(entries.filter((e) => own.get(e)!.size).map((e) => [e.id, 'color' as PickWhy])) } }))
      entries = withAutoSpools(entries, { own: (e, part) => own.get(e)?.has(part) ?? false })
    } else {
      const colored = result.slotColors.length > 0 || result.objects.some((o) => o.parts.some((p) => p.color))
      const plain = entries.every((e) => e.handle.parts.every((p) => p.slot === 1))
      if (colored || plain) entries = withAutoSpools(entries, colored ? { color: (e, i) => e.colors[i] } : {})
    }
    colorNote = planned?.note ?? null
    colorAction = planned?.added ? oneFilament(entries.map((e) => e.id)) : null
    if (!quick) markOpenStage('engine')
    // The engine's result takes the place of the object shown before it.
    edit(() => set((s) => ({ plate: [...s.plate.filter((p) => p.id !== quick?.id), ...entries], selection: entries[0]!.id, selectedIds: entries.map((e) => e.id) })))
    if (quick) host.slicer.release?.(quick.handle.id)
    if (!quick) markOpenStage('objects')
  }
  markOpenStage('repair')
  // Objects split from one model keep their places, so nothing on the plate moves after it first shows. The object
  // shown first that stayed as it was keeps a slice of it, started while the open ran.
  if (!same || entries.length > 1) markStale()
  const ids = entries.map((e) => e.id)
  // A chosen grouping says what it made in place of the engine's own split note.
  const summary = choice ? [...result.summary.filter((n) => !/^Split into \d+ objects\.$/.test(n)), choice === 'parts' ? `Loaded as one object with ${bodyCount(made)} parts.` : `Split into ${made.length} objects.`] : result.summary
  // what the file's colors became leads, so the two lines the note shows keep it
  const notes = [...(colorNote ? [colorNote] : []), ...stepNotes, ...summary]
  for (const w of result.warnings) if (!notes.includes(w)) notes.push(w)
  const u = result.unit
  // The repair details open from the toast when there is no unit undo to offer in its place.
  const fixes: RepairEntry[] = result.objects.map((o) => ({ label: o.name || result.name, report: o.repair }))
  const repaired = fixes.some((e) => repairChanged(e.report)) ? { label: 'Repair details', run: () => showRepairReport({ title: `Repair report for ${name}`, entries: fixes }) } : null
  if (repaired) rememberRepair({ title: `Repair report for ${name}`, entries: fixes })
  // The note has one action: taking back added filaments comes first, the repair details stay in the repair report.
  const action = colorAction ?? repaired
  if (u.autoApply) {
    const size = u.sizeAfter.map((v) => `${Math.round(v * 10) / 10}`).join(' x ')
    notes.unshift(`${name} looked like ${u.unit === 'inch' ? 'inches' : u.unit === 'meter' ? 'meters' : u.unit}, so it was scaled to ${size} mm.`)
    openNote(notes.join(' '), { label: 'Use as millimeters', run: () => useAsMillimeters(ids, u.scale) })
  } else if (notes.length && result.warnings.length) toast(`${name}: ${notes.join(' ')}`, 'warn', action ?? undefined)
  // what the file's colors became is the point of the note when it says it, so it takes two lines before Details
  else if (notes.length) openNote(`${name}: ${notes.join(' ')}`, action ?? undefined, colorNote ? { wrap: true } : {})
  else openNote(`Added ${name}`)
  if (run === engine) void checkCrossings(host, name, entries.map((e, i) => ({ id: e.id, perShell: same ? (made[0]?.perShell ?? true) : (made[i]?.perShell ?? false) })), cross, edit)
  return ids
}

/**
 * After the model shows: each part checked for faces that cross each other, as the import used to before showing it. A
 * part small enough is rebuilt without the crossings and takes the place of the one on the plate, in the open's undo
 * step when nothing else was edited meanwhile; a bigger one gets a note. A part that changed meanwhile is left alone.
 */
export async function checkCrossings(host: Host, name: string, objects: { id: string; perShell: boolean }[], cross: CrossingRunner, edit: (fn: () => void) => void = (fn) => fn(), quiet: Quiet = plateQuietness): Promise<{ fixed: number; left: number }> {
  let fixed = 0
  let left = 0
  for (const o of objects) {
    // One part at a time, each once the plate is quiet (after the slice and the fit check). A slice or an open that
    // starts meanwhile cancels it, and it runs again when the plate is quiet once more.
    const start = get().plate.find((p) => p.id === o.id)
    if (!start) continue
    for (let i = 0; i < start.parts.length; i++) {
      let r: { crossing: boolean; mesh?: GeomMesh } | null = null
      let part = start.parts[i]!
      for (;;) {
        await quiet.wait()
        const now = get().plate.find((p) => p.id === o.id)
        if (!now || !now.parts[i]) break
        part = now.parts[i]!
        const ac = new AbortController()
        const off = quiet.onBusy(() => ac.abort())
        try {
          r = await cross(part, o.perShell, ac.signal)
        } catch {
          r = null
        } finally {
          off()
        }
        if (!ac.signal.aborted) break
        r = null
      }
      if (!r) continue
      if (!r.crossing) continue
      if (!r.mesh) {
        left++
        continue
      }
      const now = get().plate.find((p) => p.id === o.id)
      if (now?.parts[i] !== part) continue
      const parts = now.parts.map((p, k) => (k === i ? fromGeom(r.mesh!, part.name, part.slot) : p))
      const handle = await host.slicer.loadParts(now.name, parts)
      const still = get().plate.find((p) => p.id === o.id)
      if (still?.parts !== now.parts) {
        host.slicer.release?.(handle.id)
        continue
      }
      edit(() => set((s) => ({ plate: s.plate.map((p) => (p.id === o.id ? { ...p, parts, handle } : p)) })))
      host.slicer.release?.(now.handle.id)
      fixed++
      // its paint is kept by triangle number, which the rebuild changed
      partRebuilt({ objectId: o.id, part: i, edit })
    }
  }
  if (fixed) {
    markStale()
    openNote(`${name}: Repaired: fixed self-intersections in ${fixed} ${fixed === 1 ? 'part' : 'parts'}.`)
  }
  if (left) toast(`${name}: ${left} ${left === 1 ? 'part still crosses itself' : 'parts still cross themselves'} (too large to rebuild during import).`, 'warn')
  return { fixed, left }
}

/**
 * Takes the unit scale back off the given objects (the undo for a detected unit). `scale` is the one the import put on:
 * the distances between the objects shrink with them, so the bodies of one file keep their places relative to each other.
 */
export function useAsMillimeters(ids: string[], scale = 1): void {
  const { bed } = get()
  const mark = new Set(ids)
  const back = new Map<string, Mat4>()
  for (const p of get().plate) {
    if (!mark.has(p.id)) continue
    const m = setScale(p.parts, p.transform, [1, 1, 1])
    const b = bounds(p.parts, m)
    // setScale keeps the object's center in X and Y and its bottom, so those move to where they are at file size
    const d: Vec3 = b ? ([(b.min[0] + b.max[0]) / 2, (b.min[1] + b.max[1]) / 2, b.min[2]].map((v) => v / scale - v) as Vec3) : [0, 0, 0]
    back.set(p.id, translate(m, d))
  }
  // one move for all of them: centered on the bed together, the lowest on it
  const boxes = get().plate.flatMap((p) => (back.has(p.id) ? (bounds(p.parts, back.get(p.id)!) ?? []) : []))
  const corners = [{ positions: new Float32Array(boxes.flatMap((b) => [...b.min, ...b.max])) }]
  const by = dropToBed(corners, centerOnBed(corners, identity(), bed)).slice(12, 15) as Vec3
  set((s) => ({ plate: s.plate.map((p) => (back.has(p.id) ? { ...p, transform: translate(back.get(p.id)!, by) } : p)) }))
  markStale()
}
