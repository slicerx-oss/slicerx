// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Undo and redo for every plate edit. Rather than wrap each action, the history watches the plate
// in the app store and keeps the state before each change: adds, removes, moves, rotations,
// scaling, arranging, plates and object settings all come back the same way. Snapshots share
// meshes by reference, so a step costs a few arrays, not geometry.
import { lockedSession, resumeLockedSession } from '../project/locked-session'
import { appStore, fullPlate, get, isCadTool, markStale, type AppState } from '../state/store'

/** What one step restores. */
export type Snapshot = Pick<AppState, 'plate' | 'selection'> & Partial<Pick<AppState, 'selectedIds' | 'plates' | 'activePlate' | 'objectSettings' | 'slotSetup' | 'mixes' | 'flush' | 'timeline' | 'rollback'>>

const KEYS = ['plate', 'selection', 'selectedIds', 'plates', 'activePlate', 'objectSettings', 'slotSetup', 'mixes', 'flush', 'timeline', 'rollback'] as const

export interface History {
  /** Counts and an opaque revision for comparing a read with a later command. */
  state(): { undo: number; redo: number; revision: string }
  undo(): boolean
  redo(): boolean
  canUndo(): boolean
  canRedo(): boolean
  /** Forget everything, for a new project. */
  clear(): void
  /** The states undo and redo can bring back, oldest first. */
  snapshots(): readonly Snapshot[]
  /** Called with the counts after every change, for the toolbar. */
  subscribe(cb: (s: { undo: number; redo: number }) => void): () => void
  dispose(): void
}

function snap(s: AppState): Snapshot {
  const out: Record<string, unknown> = {}
  for (const k of KEYS) if (k in s) out[k] = s[k as keyof AppState]
  // an object rolled back to look at a step or change it is kept whole: restoring closes the step
  out['plate'] = fullPlate(s)
  return out as Snapshot
}

/** Only the plate, its settings and moving the timeline marker count as edits; selection alone does not. */
function edited(s: AppState, prev: AppState): boolean {
  return s.plate !== prev.plate || s.plates !== prev.plates || s.objectSettings !== prev.objectSettings || s.slotSetup !== prev.slotSetup || s.mixes !== prev.mixes || s.flush !== prev.flush || s.rollback !== prev.rollback || s.timeline !== prev.timeline
}

let quiet = 0

/** Runs a state change that is navigation, not an edit (switching plates), without an undo step. */
export function quietly<T>(fn: () => T): T {
  quiet++
  try {
    return fn()
  } finally {
    quiet--
  }
}

/** What closes a history step open for editing or looked at: the object goes back to how it is, and the tool the step opened closes with it. */
const stepClosed = (s: AppState): Partial<AppState> => ({ plate: fullPlate(s), historyEdit: null, ...(isCadTool(s.objectTool) ? { objectTool: null } : {}) })

/**
 * Closes a history step open for editing or looked at, outside undo, before its object leaves the shown plate: a step
 * left open would slice the object with whatever plate is shown, and put it there when it closes. With `ids`, only
 * when the step's object is one of them and on the plate.
 */
export function closeStep(ids?: ReadonlySet<string>): void {
  const open = get().historyEdit
  if (!open || (ids && (open.hidden || !ids.has(open.objectId)))) return
  quietly(() => appStore.setState(stepClosed))
}

let step: object | null = null
let lastStep: object | null = null

/**
 * Runs edits as part of the undo step `token` names: the first edit under a token makes the step and later ones
 * join it, as long as nothing else was edited in between. One assistant action is one undo step this way.
 */
export function inStep<T>(token: object, fn: () => T): T {
  const was = step
  step = token
  try {
    return fn()
  } finally {
    step = was
  }
}

/** An undo step handed to the writes that belong to it. */
export interface UndoStep {
  /** Runs `fn`'s edits as part of this step. Throw before editing, not after, when a write cannot land. */
  write<T>(fn: () => T): T
}

/**
 * An undo step for an action whose edits land after an engine call (a solid, with the new sketch it names). Nothing
 * holds it open across the await: only writes given the step join it, each through `write`, so an edit made meanwhile
 * keeps its own step, and steps that overlap or finish in any order leave none open. Writes that come one after
 * another are one step; anything edited between them starts a new one. `first`, when given, runs inside the step
 * just before the first write, and never when nothing is written: a new sketch goes in with the solid that names it,
 * so a refusal leaves nothing to take back.
 */
export function newStep(first?: () => void): UndoStep {
  const token = {}
  let lead = first
  return {
    write: (fn) =>
      inStep(token, () => {
        const f = lead
        lead = undefined
        f?.()
        return fn()
      }),
  }
}

/**
 * Runs edits as part of the last undo step: what the app does after an edit because of it (a projection following
 * the body it came from) undoes with that edit.
 */
export function withLast<T>(fn: () => T): T {
  const token = lastStep ?? {}
  lastStep = token
  return inStep(token, fn)
}

export function createHistory(store = appStore, limit = 100): History {
  const epoch = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`
  let revision = 0
  const undo: Snapshot[] = []
  const redo: Snapshot[] = []
  /** The states taken while a locked project's key was in use: going back to one takes the key up again. */
  const locked = new WeakSet<Snapshot>()
  const taken = (s: AppState): Snapshot => {
    const state = snap(s)
    if (lockedSession()) locked.add(state)
    return state
  }
  const listeners = new Set<(s: { undo: number; redo: number }) => void>()
  let restoring = false
  const notify = () => {
    for (const cb of listeners) cb({ undo: undo.length, redo: redo.length })
  }
  const off = store.subscribe((s, prev) => {
    if (restoring || quiet > 0 || !edited(s, prev)) return
    // Loading a plate from scratch is not something to undo into an empty plate while it loads.
    if (prev.plateLoading && prev.plate.length === 0) return
    revision++
    if (step && step === lastStep) {
      redo.length = 0
      return
    }
    lastStep = step
    undo.push(taken(prev))
    if (undo.length > limit) undo.shift()
    redo.length = 0
    notify()
  })
  const restore = (from: Snapshot[], to: Snapshot[]): boolean => {
    const target = from.pop()
    if (!target) return false
    revision++
    lastStep = null
    restoring = true
    try {
      // A history step open for editing closes first: the object goes back to how it is, and the tool it opened
      // closes with it. That tool's panel is keyed to the step, so left open it would mount again with nothing to edit.
      if (store.getState().historyEdit) store.setState(stepClosed)
      const current = store.getState()
      to.push(taken(current))
      // A restored plate must not show the other plate's toolpaths while its own slice is absent.
      store.setState(target.activePlate !== undefined && target.activePlate !== current.activePlate
        ? { ...target, slice: { status: 'idle' }, preview: null }
        : target)
    } finally {
      restoring = false
    }
    const now = store.getState()
    if (locked.has(target) && (now.plate.length > 0 || now.plates.some((p) => p.objects.length > 0))) resumeLockedSession()
    markStale()
    notify()
    return true
  }
  return {
    state: () => ({ undo: undo.length, redo: redo.length, revision: `${epoch}:${revision}` }),
    undo: () => restore(undo, redo),
    redo: () => restore(redo, undo),
    canUndo: () => undo.length > 0,
    canRedo: () => redo.length > 0,
    clear() {
      revision++
      undo.length = 0
      redo.length = 0
      notify()
    },
    snapshots: () => [...undo, ...redo],
    subscribe(cb) {
      listeners.add(cb)
      return () => listeners.delete(cb)
    },
    dispose() {
      off()
      listeners.clear()
    },
  }
}

let shared: History | null = null

/** The app's one history, created on first use. */
export function history(): History {
  return (shared ??= createHistory())
}
