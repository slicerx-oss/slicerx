// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// History edits on the plate: replay an object's changed history and land the result in one store
// update (one undo step), with kept dimensions following; open a step for editing (the view rolls
// back to the result before it, quietly, outside undo and saves) and save or cancel that edit; look at
// the part as it was after any step the same way; move a step earlier or later.
// Replays run in the geometry worker; a newer edit of the same object cancels the one running.
import type { MeshHandle, MeshPart } from '@slicerx/contracts'
import { evaluateDimensions, type Dimension, type FaceFrame, type MovedFace } from '../../geom/cad'
import { geom, usesWorker } from '../../geom/client'
import { quietly, type UndoStep } from '../../plate/history'
import { fullPlate, get, markStale, set, type AppState, type CadTool, type PlateEntry } from '../../state/store'
import { commitMade, partColors } from '../commit'
import { objectsFor } from '../dimensions'
import { currentValues } from '../value-table'
import { bindFor } from '../values'
import { BED_FRAME, direction, followField, followFor, followsOf, invert, madeName, mainNumber, multiply, newSlot, point, recordedOnSketch, replayHistory, unstopped, withFound, withPlaced, withSharedDrawings, type History, type Placed, type HistoryMesh, type Mat4, type ReplayRequest, type ReplayResult, type SketchItem, type Step, type StepParams, type StepStatus } from '@slicerx/cad-history'
import { sessionFonts, takeBind } from './record'
import { exactSolids, noteFallBack, noteQuietLofts } from './exact-flag'
import { brandAccent, editionHasCad } from '../../edition'
import { opensDesign } from '../../workspaces/design/shelf-tools'
import { historyPart } from '@slicerx/cad-history/mesh-part'
import { paintOf } from './paint'
import { toolError } from '../op-preview'
import { stepNumber } from './step-number'
import { followBodies } from '../project-sketch'
import { overridesAfterSlotSteps, withSlotOverrides } from './slot-steps'
import { renamedParts, renamedScope, withRenamedParts } from '../../plate/part-renames'

type Loader = { loadParts(name: string, parts: MeshPart[]): Promise<MeshHandle> }

const abortError = () => Object.assign(new Error('Canceled'), { name: 'AbortError' })

/** Replays in the worker, or with the installed engine when the host gives its own (tests). */
export async function runReplay(req: ReplayRequest, signal?: AbortSignal): Promise<ReplayResult & { before?: HistoryMesh[] }> {
  if (req.history.exact && !exactSolids()) throw new Error('This design requires the developer exact-solids option. The mesh path was not used.')
  const full: ReplayRequest = { ...req, fonts: { ...sessionFonts(), ...req.fonts }, ...(exactSolids() ? { exact: true } : {}) }
  const r: ReplayResult & { before?: HistoryMesh[] } = usesWorker()
    ? await geom().call('history.replay', full, signal)
    : await replayHistory((op, r) => geom().call(op, r, signal), full, {
        yieldStep: async () => {
          if (signal?.aborted) throw abortError()
        },
      })
  if (req.history.exact) {
    const broken = r.status.find(s => s.state === 'broken' || s.state === 'skipped')
    if (broken || r.exactFellBack?.length) throw new Error(`Exact replay stopped: ${unstopped(broken?.message ?? 'a step requires the mesh path')}. The design is unchanged.`)
  }
  if (r.exactFellBack?.length) noteFallBack(r.exactFellBack.length)
  if (r.exactLoftsQuiet?.length) noteQuietLofts(r.exactLoftsQuiet)
  return r
}

export const toPart = historyPart

/** The steps with each one's broken message from a replay, kept so the list shows it after a reload. */
export function withStatus(steps: readonly Step[], status: readonly StepStatus[], found: ReplayResult['found'] = {}): Step[] {
  return steps.map((s, i) => {
    const st = status[i]
    const { broken: _b, note: _n, ...rest } = s
    // The keys a step found its faces by are kept with it, so a step from a version 1 file has them from now on.
    const kept = { ...rest, params: withFound(rest.params, found[s.id]) }
    if (st?.state === 'broken') return { ...kept, broken: st.message ?? 'This step failed.' }
    return st?.note ? { ...kept, note: st.note } : kept
  })
}

/**
 * Which push steps changed distance, as moves for dimension.evaluate in the object's world now. A push
 * new to the history (placed before a fillet on its face) moves from where the face was.
 */
function pushMoves(before: History | undefined, after: History, moved: Record<string, MovedFace>, t: number[]): MovedFace[] {
  const out: MovedFace[] = []
  for (const s of after.steps) {
    const was = before?.steps.find((x) => x.id === s.id)
    const m = moved[s.id]
    const from = !before ? null : !was ? 0 : was.params.op === 'face.push' ? was.params.distanceMm : null
    if (s.params.op !== 'face.push' || from === null || !m || from === s.params.distanceMm || s.suppressed) continue
    // From the step's frame into the object's frame now.
    const map = multiply(t, invert(s.transform))
    const n = m.frame.normal
    const at = point(map, [m.frame.origin[0] + n[0] * from, m.frame.origin[1] + n[1] * from, m.frame.origin[2] + n[2] * from])
    const unit = (v: [number, number, number]): [number, number, number] => {
      const l = Math.hypot(...v) || 1
      return [v[0] / l, v[1] / l, v[2] / l]
    }
    out.push({ frame: { origin: at, normal: unit(direction(map, n)), u: unit(direction(map, m.frame.u)), v: unit(direction(map, m.frame.v)) }, outline: m.outline, distanceMm: s.params.distanceMm - from })
  }
  return out
}

const running = new Map<string, AbortController>()

/** Whether a replay of this object is running now (a person's edit, or another step). */
export const replaying = (objectId: string): boolean => running.has(objectId)

/**
 * Replays `next` on the object and lands it in one store update: parts, the history with broken
 * marks, kept dimensions found again. Throws the broken step's sentence when nothing is left to
 * show (a body whose only step fails), or when the step `need` (a new step) does not go through.
 * A newer call for the same object cancels this one.
 * `land`, when given, is asked where the object goes with its new parts, as it is at the commit; a transform it returns
 * is written with the result, with the history's landing moves it gives (History.placed), in the same store update, so
 * the edit and the move are one undo step. Without one, the history keeps the landing moves the object has at the
 * commit, not the ones `next` started with.
 * `step`, when given, is the undo step the result lands in (plate/history.ts newStep).
 */
export async function applyHistory(host: Loader, objectId: string, next: History, need?: string, guard?: () => void, committed?: (status: StepStatus[], meshParts?: number[]) => void, land?: (latest: PlateEntry, parts: PlateEntry['parts']) => (Pick<PlateEntry, 'landedAt'> & { transform: Mat4; placed: Placed | undefined }) | undefined, step?: UndoStep): Promise<{ status: StepStatus[]; moved: Record<string, MovedFace> }> {
  guard?.()
  running.get(objectId)?.abort()
  const ac = new AbortController()
  running.set(objectId, ac)
  try {
    const open = get().historyEdit
    const current = open?.objectId === objectId ? open.original : get().plate.find((p) => p.id === objectId)
    if (!current) throw new Error('That object is gone.')
    // an edit of a body's first step takes the body off the plate while it is open (beginEdit)
    const hidden = open?.objectId === objectId && !get().plate.some((p) => p.id === objectId)
    if (current.history?.exact && !next.exact) throw new Error('This edit would remove the required exact history. The design is unchanged.')
    // a step's new drawing is its sketch's, so the object's other steps on that sketch take it too
    if (current.history) next = withSharedDrawings(get().timeline, objectId, current.history, next)
    const r = await runReplay({ history: next }, ac.signal)
    if (ac.signal.aborted) throw abortError()
    if (r.parts.length === 0) throw new Error(r.status.find((s) => s.state === 'broken')?.message ?? 'Nothing is left of this object.')
    const k = need === undefined ? -1 : next.steps.findIndex((s) => s.id === need)
    if (k >= 0 && r.status[k]?.state !== 'done') throw new Error(r.status[k]?.message ?? 'That did not go through.')
    const parts = r.parts.map(toPart)
    const handle = await host.loadParts(current.name, parts)
    if (ac.signal.aborted) throw abortError()
    const history: History = { ...next, steps: withStatus(next.steps, r.status, r.found) }
    // the paint the history's paint steps leave; paint brushed on outside the history goes, as with any step
    const paint = paintOf(r.parts)
    const { instanceOf: _was, paint: _paint, ...rest } = current
    const entry: PlateEntry = { ...rest, handle, parts, colors: partColors(current, parts, history, brandAccent()), history }
    const dimensions = (await followDimensions(entry, pushMoves(current.history, history, r.moved, current.transform))).dimensions ?? entry.dimensions
    if (ac.signal.aborted) throw abortError()
    // A step open for editing closes: the rollback goes away outside undo, the result is the edit.
    guard?.()
    const still = get().historyEdit
    // a body the edit hid comes back for the commit, the edit open when this started or one opened while it ran; one
    // deleted while this ran stays gone (the edit open when it started had it on the plate)
    if (still?.objectId === objectId) quietly(() => set((s) => ({ plate: hidden || (still !== open && still.hidden) ? fullPlate(s) : s.plate.map((e) => (e.id === objectId ? still.original : e)), historyEdit: null })))
    // The geometry, history and dimensions are this job's; placement, colors and the rest are as they are now, since
    // the person may have moved or recolored the object while it ran. A deleted object takes nothing.
    // checked before the write, so a step's first change never lands without it: the object is there, and did not
    // take an exact history meanwhile that this result would drop (commitMade refuses that)
    const now = get().plate.find((e) => e.id === objectId)
    if (!now) throw abortError()
    if (now.history?.exact && !next.exact) throw new Error('This operation does not preserve the required exact history. The design is unchanged.')
    const write = () => commitMade(objectId, (latest) => {
      const moved = land?.(latest, parts)
      // the landing moves are the object's as it is now (a landing elsewhere may have moved it while this ran), plus
      // this commit's own
      const placed = moved ? moved.placed : latest.history?.placed
      // a part renamed (a parts.name step, or one undone) takes its filament choice and settings to its new name
      const keyed = withRenamedParts(latest, renamedParts(latest.parts.map((p) => p.name), parts.map((p) => p.name)))
      // a step that sets a part's filament clears the plate's own for it, and undoing one puts that back (slot-steps.ts)
      const own = overridesAfterSlotSteps(keyed, latest.history, history, parts.map((p) => p.name)) ?? (keyed !== latest ? (keyed.slotOverrides ?? {}) : null)
      return { handle, parts, history: withPlaced(history, placed), colors: partColors(withSlotOverrides(keyed, own), parts, history, brandAccent()), ...(own ? { slotOverrides: own } : {}), ...(keyed !== latest && keyed.partSettings ? { partSettings: keyed.partSettings } : {}), ...(paint ? { paint } : {}), ...(dimensions ? { dimensions } : {}), ...(moved ? { transform: moved.transform, ...(moved.landedAt ? { landedAt: moved.landedAt } : {}) } : {}) }
    }, { exactReplay: next.exact === true })
    const before = now.parts.map((p) => p.name)
    if (!(step ? step.write(write) : write())) throw abortError()
    // the part picked for settings follows its rename
    const scope = renamedScope(get().scopePart, objectId, renamedParts(before, parts.map((p) => p.name)))
    if (scope !== get().scopePart) set({ scopePart: scope })
    committed?.(r.status, r.meshParts)
    markStale()
    // sketches that project from this body find it again, and the bodies drawn on them follow
    await followBodies(host, [objectId])
    return { status: r.status, moved: r.moved }
  } finally {
    if (running.get(objectId) === ac) running.delete(objectId)
  }
}

async function followDimensions(e: PlateEntry, moves: MovedFace[]): Promise<Pick<PlateEntry, 'dimensions'>> {
  const dims = (e.dimensions ?? []).filter((d) => d.a.object === e.id && (!d.b || d.b.object === e.id))
  if (!dims.length) return {}
  try {
    const plate = get().plate.map((p) => (p.id === e.id ? e : p))
    const ev = await evaluateDimensions(dims, objectsFor(plate, dims), moves.map((m) => ({ ...m, object: e.id })))
    const next = new Map(ev.map((r, i) => [dims[i]!.id, { ...dims[i]!, a: r.a, ...(r.b ? { b: r.b } : {}), ...(r.status === 'ok' && r.value !== undefined ? { value: r.value } : {}) } as Dimension]))
    return { dimensions: (e.dimensions ?? []).map((d) => next.get(d.id) ?? d) }
  } catch {
    return {}
  }
}

/** The tool panel that edits a step, or null when the list edits it in place. */
export function toolFor(p: StepParams): CadTool | null {
  if (p.op === 'face.push') return 'push'
  if (p.op === 'sketch.revolve') return 'sketch'
  if (p.op === 'shape.extrude') return p.shape.type === 'sketch' ? 'sketch' : p.shape.type === 'text' ? 'facetext' : p.shape.type === 'svg' ? 'facesvg' : 'shape'
  if (p.op === 'edge.fillet' || p.op === 'edge.chamfer') return 'fillet'
  if (p.op === 'hole.apply') return 'holefit'
  if (p.op === 'thread.apply') return 'thread'
  if (p.op === 'shell') return 'shell'
  if (p.op === 'sketch.loft') return 'loft'
  if (p.op === 'sketch.sweep') return 'sweep'
  return null
}

/** Editing a modeling step opens Design, as choosing its tool does (workspaces/design/open-tool.ts). */
function designFor(p: StepParams): Partial<AppState> {
  const tool = toolFor(p)
  return tool && opensDesign(tool) && editionHasCad() ? { workspace: 'prepare', modelMode: 'design' } : {}
}

/** Goes up when a step is asked for and when an edit is canceled, so a step still opening knows it is not wanted. */
let opening = 0

/**
 * The object as it is now that the replay for opening one of its steps is done, since the person may have moved or
 * recolored it meanwhile. Null when the step should not open: a newer one was asked for (only one can be put back), the
 * object is gone, or its steps changed.
 */
function stillOpening(mine: number, was: PlateEntry): PlateEntry | null {
  const now = get().plate.find((p) => p.id === was.id)
  return mine === opening && now?.history?.steps === was.history?.steps ? (now ?? null) : null
}

/**
 * Rolls the object back to the result before step `index` and opens the step's tool to edit it. Does nothing when
 * another step is opened, or the edit canceled, before the replay is done.
 */
export async function beginEdit(host: Loader, objectId: string, index: number): Promise<void> {
  cancelEdit()
  const mine = opening
  const e = get().plate.find((p) => p.id === objectId)
  const step = e?.history?.steps[index]
  if (!e?.history || !step) throw new Error('That step is gone.')
  const r = await runReplay({ history: e.history, before: index })
  if (!r.before || r.before.length === 0) {
    // A body made by this step has nothing before it: edit on the bed with the object hidden.
    const now = stillOpening(mine, e)
    if (!now) return
    quietly(() => set((s) => ({ historyEdit: { objectId, index, original: now, hidden: true }, plate: s.plate.filter((p) => p.id !== objectId), objectTool: toolFor(step.params), ...designFor(step.params) })))
    return
  }
  const parts = r.before.map(toPart)
  const handle = await host.loadParts(e.name, parts)
  const now = stillOpening(mine, e)
  if (!now) return
  const { paint: _p, ...rest } = now
  quietly(() => set((s) => ({ historyEdit: { objectId, index, original: now }, plate: s.plate.map((p) => (p.id === objectId ? { ...rest, parts, handle } : p)), objectTool: toolFor(step.params), ...designFor(step.params) })))
}

/**
 * Shows the object as it was right after step `index`, the same quiet way an edit rolls it back, with no
 * tool open. Back to the latest (or any edit) puts it back. The last step is the part as it is now.
 */
export async function viewStep(host: Loader, objectId: string, index: number): Promise<void> {
  cancelEdit()
  const mine = opening
  const e = get().plate.find((p) => p.id === objectId)
  const h = e?.history
  if (!e || !h || !h.steps[index]) throw new Error('That step is gone.')
  if (index >= h.steps.length - 1) return
  const r = await runReplay({ history: h, before: index + 1 })
  if (!r.before || r.before.length === 0) throw new Error('Nothing of this object is left after that step.')
  const parts = r.before.map(toPart)
  const handle = await host.loadParts(e.name, parts)
  const now = stillOpening(mine, e)
  if (!now) return
  const { paint: _p, ...rest } = now
  quietly(() => set((s) => ({ historyEdit: { objectId, index, original: now, view: true }, plate: s.plate.map((p) => (p.id === objectId ? { ...rest, parts, handle } : p)) })))
}

/**
 * The steps with one moved from `from` to `to`, everything else in order. A step that followed the end
 * face of a step it now comes before keeps its place as it is now (as when that step is deleted).
 */
export function movedSteps(steps: readonly Step[], from: number, to: number): Step[] {
  const out = [...steps]
  const [s] = out.splice(from, 1)
  if (!s) return [...steps]
  out.splice(Math.max(0, Math.min(to, out.length)), 0, s)
  return out.map((x, i) => {
    const keep = followsOf(x).filter((f) => out.findIndex((y) => y.id === f.step) < i)
    if (keep.length === followsOf(x).length) return x
    const { follow: _f, ...r } = x
    return { ...r, ...followField(keep) }
  })
}

/** Moves a step earlier or later and runs the history again; a step that no longer works there says why. */
export function moveStep(host: Loader, objectId: string, from: number, to: number): Promise<{ status: StepStatus[] }> {
  const h = need(objectId)
  return applyHistory(host, objectId, { ...h, steps: movedSteps(h.steps, from, to) })
}

/** Puts the object back as it is and closes the edit. A step still opening does not open. */
export function cancelEdit(): void {
  opening++
  const open = get().historyEdit
  if (!open) return
  quietly(() =>
    set((s) => {
      const has = s.plate.some((e) => e.id === open.objectId)
      return { plate: has ? s.plate.map((e) => (e.id === open.objectId ? open.original : e)) : [...s.plate, open.original], historyEdit: null }
    }),
  )
}

/** The step open for editing, with its object as it is, or null. */
export function editing(): { entry: PlateEntry; step: Step; index: number } | null {
  const open = get().historyEdit
  const step = open?.original.history?.steps[open.index]
  return open && step ? { entry: open.original, step, index: open.index } : null
}

/**
 * Saves the open step with new params, given in the object's world now, and replays the steps after
 * it. The step keeps its place and id; it is no longer suppressed.
 */
export async function saveEdit(host: Loader, given: StepParams, extra: Pick<Step, 'uses'> = {}): Promise<{ status: StepStatus[] }> {
  const ed = editing()
  if (!ed) throw new Error('No step is open for editing.')
  const h = ed.entry.history!
  // no tool shows the filament a new body's step names, so the step keeps its own
  const slot = newSlot(ed.step.params)
  const params = slot !== undefined && given.op === ed.step.params.op && !('slot' in given) ? ({ ...given, slot } as StepParams) : given
  const before = h.steps.slice(0, ed.index)
  const { broken: _b, suppressed: _s, follow: _f, bind: old, ...was } = ed.step
  // a loft or sweep saved from its panel names the sketches it now copies from, which may differ from before
  const { uses: _u, ...rest } = was
  const keep = 'uses' in extra ? { ...rest, ...(extra.uses?.length ? { uses: [...extra.uses] } : {}) } : was
  // What the tool's field said this time, or the old binding when it still gives the step's number.
  const typed = takeBind(params)
  const n = mainNumber(params)
  const kept = !typed.bind && old && n && bindFor(old, n.value, currentValues()) ? { bind: old } : {}
  // a step drawn on a finished sketch keeps the transform it was recorded at, its values moved back to it, so the plane
  // it gives the sketch is still the one the sketch is stored on (cad-history recordedOn); the rest are recorded anew
  const k = keep.sketch !== undefined ? get().timeline.items.find((i): i is SketchItem => i.kind === 'sketch' && i.id === keep.sketch) : undefined
  const at = k ? recordedOnSketch(k, multiply(ed.entry.transform, invert(ed.step.transform)), ed.entry.transform, params) : { params, transform: [...ed.entry.transform] }
  const step: Step = { ...keep, params: at.params, transform: at.transform, ...typed, ...kept }
  const follow = followFor(before, step)
  const steps = h.steps.map((s, i) => (i === ed.index ? (follow ? { ...step, follow } : step) : s))
  // A body that was hidden while its step was open comes back for the replay, and the edit no longer hides it: a body
  // deleted while the replay runs stays gone.
  if (!get().plate.some((e) => e.id === ed.entry.id))
    quietly(() =>
      set((s) => {
        if (!s.historyEdit) return { plate: [...s.plate, ed.entry] }
        const { hidden: _h, ...shown } = s.historyEdit
        return { plate: [...s.plate, ed.entry], historyEdit: shown }
      }),
    )
  return applyHistory(host, ed.entry.id, { ...h, steps })
}

/**
 * What a saved edit says, for the step's tool to toast. A step that comes back done changed and the steps after it ran.
 * One that comes back broken is saved as typed, as any change to the history is, and says it is still broken and why
 * in the tools' plain words (the step list shows the same reason), the why in the first sentence, which the toast
 * shows before its Details; one behind a broken step says which step stops it.
 * When the step comes back done but a later step that was fine before the edit (`before`, the history as it was) now
 * breaks, that step and why. The replay stops at the first broken step, so only one can be newly broken; the steps
 * after it that were fine before and now do not run are counted after the reason. `shown` gives the number a person
 * sees for a step (stepNumber); by default its place in the history.
 */
export function editedWords(index: number, status: readonly StepStatus[], before: readonly Step[] = [], shown: (i: number) => number = (i) => i + 1): { message: string; warn: boolean } {
  const n = shown(index)
  const st = status[index]
  if (st?.state === 'broken') return { message: `Step ${n} is still broken: ${reasonAfterColon(st.message)} The change is saved.`, warn: true }
  if (st?.state === 'skipped') {
    const first = status.findIndex((s) => s.state === 'broken')
    return { message: `Step ${n} does not run while ${first >= 0 ? `step ${shown(first)}` : 'a step'} before it is broken. The change is saved.`, warn: true }
  }
  // fine before the edit: on, not broken, and not behind a broken step
  const firstBroken = before.findIndex((s) => !s.suppressed && s.broken !== undefined)
  const wasFine = (i: number) => !!before[i] && !before[i]!.suppressed && before[i]!.broken === undefined && (firstBroken < 0 || i < firstBroken)
  const m = status.findIndex((s, i) => i > index && s.state === 'broken' && wasFine(i))
  if (m >= 0) {
    const stopped = status.flatMap((s, i) => (i > m && s.state === 'skipped' && wasFine(i) ? [shown(i)] : []))
    const rest = stopped.length === 1 ? ` Step ${stopped[0]} after it does not run.` : stopped.length > 1 ? ` ${stopped.length} steps after it do not run.` : ''
    return { message: `Step ${n} changed; step ${shown(m)} is now broken: ${reasonAfterColon(status[m]!.message)}${rest}`, warn: true }
  }
  return { message: `Changed step ${n} and ran the steps after it.`, warn: false }
}

/** A step's reason in the tools' plain words, to follow a colon: "The cut ..." reads "the cut ..."; a name such as "M8" keeps its capital. */
function reasonAfterColon(raw: string | undefined): string {
  const why = toolError(raw ?? 'This step failed.')
  return /^[A-Z](?![A-Z0-9])/.test(why) ? why.charAt(0).toLowerCase() + why.slice(1) : why
}

/** Saves the open step (saveEdit) and says how it went (editedWords), against the history as it was before. */
export async function saveStep(host: Loader, params: StepParams, extra: Pick<Step, 'uses'> = {}): Promise<{ message: string; warn: boolean }> {
  const ed = editing()
  const r = await saveEdit(host, params, extra)
  return editedWords(ed?.index ?? 0, r.status, ed?.entry.history?.steps ?? [], (i) => (ed ? stepNumber(ed.entry.id, i) : i + 1))
}

export function setSuppressed(host: Loader, objectId: string, index: number, suppressed: boolean): Promise<{ status: StepStatus[] }> {
  const h = need(objectId)
  return applyHistory(host, objectId, { ...h, steps: h.steps.map((s, i) => (i === index ? { ...s, suppressed } : s)) })
}

export function deleteStep(host: Loader, objectId: string, index: number): Promise<{ status: StepStatus[] }> {
  const h = need(objectId)
  const gone = h.steps[index]
  // Steps that followed the deleted one's end face keep their place as it is now.
  const without = (s: Step): Step => {
    const keep = followsOf(s).filter((f) => f.step !== gone?.id)
    if (keep.length === followsOf(s).length) return s
    const { follow: _f, ...r } = s
    return { ...r, ...followField(keep) }
  }
  return applyHistory(host, objectId, { ...h, steps: h.steps.filter((_, i) => i !== index).map(without) })
}

/** The longest name a step can have, as for objects. */
export const MAX_STEP_NAME = 100

/** Names a step, or gives it back its own name when `label` is empty. Only the name changes, so nothing replays. */
export function renameStep(objectId: string, index: number, label: string): void {
  const open = get().historyEdit
  if (open?.objectId === objectId && open.index === index && !open.view) throw new Error("That step can't be renamed while it's being edited.")
  const name = label.trim().slice(0, MAX_STEP_NAME)
  const named = (e: PlateEntry): PlateEntry => {
    if (e.id !== objectId || !e.history?.steps[index]) return e
    const steps = e.history.steps.map((st, i) => {
      if (i !== index) return st
      const { label: _was, ...rest } = st
      return name && name !== madeName(st) ? { ...rest, label: name } : rest
    })
    return { ...e, history: { ...e.history, steps } }
  }
  // While the part is rolled back to look at a step, the full history is the one put back afterwards.
  set((s) => ({ plate: s.plate.map(named), ...(s.historyEdit?.objectId === objectId ? { historyEdit: { ...s.historyEdit, original: named(s.historyEdit.original) } } : {}) }))
}

/** The step's parameters changed in place; `bind` is the expression its main number now follows, if any. */
export function setParams(host: Loader, objectId: string, index: number, params: StepParams, bind?: string): Promise<{ status: StepStatus[] }> {
  const h = need(objectId)
  const with_ = (s: Step): Step => {
    const { bind: _old, ...rest } = s
    return { ...rest, params, ...(bind ? { bind } : {}) }
  }
  return applyHistory(host, objectId, { ...h, steps: h.steps.map((s, i) => (i === index ? with_(s) : s)) })
}

function need(objectId: string): History {
  const h = get().plate.find((p) => p.id === objectId)?.history
  if (!h) throw new Error('This object has no history.')
  return h
}

type V3 = [number, number, number]
const unit3 = (v: V3): V3 => {
  const l = Math.hypot(v[0], v[1], v[2]) || 1
  return [v[0] / l, v[1] / l, v[2] / l]
}

/** From a step's world (its transform then) into the object's world now. */
export function nowOf(step: Pick<Step, 'transform'>, transform: number[]): { point: (p: V3) => V3; dir: (d: V3) => V3; frame: (f: FaceFrame) => FaceFrame } {
  const m = multiply(transform, invert(step.transform))
  return {
    point: (p) => point(m, p),
    dir: (d) => unit3(direction(m, d)),
    frame: (f) => ({ origin: point(m, f.origin), normal: unit3(direction(m, f.normal)), u: unit3(direction(m, f.u)), v: unit3(direction(m, f.v)) }),
  }
}

/** A step's plane where its body stands now. A step without one was made on the bed, and its plane moves with the body too; undefined while it still lies on the bed as made. */
export function planeNow(frame: FaceFrame | undefined, step: Pick<Step, 'transform'>, transform: number[]): FaceFrame | undefined {
  if (!frame && step.transform.every((v, i) => v === transform[i])) return undefined
  return nowOf(step, transform).frame(frame ?? BED_FRAME)
}
