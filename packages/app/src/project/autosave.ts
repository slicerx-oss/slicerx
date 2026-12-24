// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Autosave and recent projects. A few seconds after the plates change, the project is written as .sx3mf to
// this device's storage. It stays there until the project is saved, the plates are emptied or the person answers
// Don't save, so work is offered back after a crash, a forced quit or a closed tab. Saved and opened projects are kept as recent projects. While a
// locked project is open the autosave is sealed with that file's key (project/locked-session.ts), and no copy
// of it is kept in the clear. Opening another job over unsaved work keeps that work as a recent project first,
// instead of asking to save or discard it.
import type { FileRef, Host } from '@slicerx/contracts'
import { DEFAULT_MODEL, demoModel } from '../lib/demo-models'
import { allPlates } from '../plate/plates'
import { lockedSession, setLockedAside } from './locked-session'
import { confirmDiscard, isDirty, keptRow, markClean, setKeptRow } from './unsaved'
import { appStore, get, openNote, set, type AppState } from '../state/store'

export const AUTOSAVE_DELAY_MS = 4000
/** The longest slices back to back hold back a due autosave. */
export const AUTOSAVE_MAX_WAIT_MS = 60_000
export const MAX_RECENT = 6
/** Bigger projects are not copied into storage. */
export const MAX_SNAPSHOT_BYTES = 64 * 1024 * 1024
export const AUTOSAVE_ID = 'autosave'
/** Stamped on every autosave written from 0.2.5 on. One without it was written by an earlier version. */
export const SNAPSHOT_VERSION = 2

export interface Snapshot {
  id: string
  name: string
  savedAt: number
  objects: number
  data: Uint8Array
  /** A locked project's autosave: .sxlock bytes, opened with the account like the file itself. */
  locked?: boolean
  /** SNAPSHOT_VERSION when it was written; absent from autosaves of 0.2.4 and earlier. */
  v?: number
  /** Work an open kept (keepProject): the project's file at the time, where Save wrote without asking. */
  file?: FileRef
  /** Work an open kept: it had unsaved changes. Opening it brings them back unsaved. */
  dirty?: boolean
}

export interface SnapshotStore {
  list(): Promise<Snapshot[]>
  put(s: Snapshot): Promise<void>
  remove(id: string): Promise<void>
  /** Removes the row only when it still matches, in one step, so a row written meanwhile by another tab is left alone. */
  removeIf(id: string, match: (s: Snapshot) => boolean): Promise<void>
}

const DB = 'slicerx-projects'
const TABLE = 'snapshots'

function open(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open(DB, 1)
    req.onupgradeneeded = () => req.result.createObjectStore(TABLE, { keyPath: 'id' })
    req.onsuccess = () => resolve(req.result)
    req.onerror = () => reject(req.error ?? new Error('Could not open project storage'))
  })
}

function run<T>(mode: IDBTransactionMode, fn: (s: IDBObjectStore) => IDBRequest<T>): Promise<T> {
  return open().then(
    (db) =>
      new Promise<T>((resolve, reject) => {
        const tx = db.transaction(TABLE, mode)
        const req = fn(tx.objectStore(TABLE))
        tx.oncomplete = () => {
          db.close()
          resolve(req.result)
        }
        tx.onerror = () => reject(tx.error ?? new Error('Project storage failed'))
        // Storage that fills up as the write commits only aborts it: no error event comes first.
        tx.onabort = tx.onerror
      }),
  )
}

export function indexedDbSnapshots(): SnapshotStore {
  return {
    list: () => run('readonly', (s) => s.getAll() as IDBRequest<Snapshot[]>),
    put: (x) => run('readwrite', (s) => s.put(x)).then(() => undefined),
    remove: (id) => run('readwrite', (s) => s.delete(id)).then(() => undefined),
    removeIf: (id, match) =>
      open().then(
        (db) =>
          new Promise<void>((resolve, reject) => {
            const tx = db.transaction(TABLE, 'readwrite')
            const store = tx.objectStore(TABLE)
            const req = store.get(id) as IDBRequest<Snapshot | undefined>
            req.onsuccess = () => {
              if (req.result && match(req.result)) store.delete(id)
            }
            tx.oncomplete = () => {
              db.close()
              resolve()
            }
            tx.onerror = () => reject(tx.error ?? new Error('Project storage failed'))
            tx.onabort = tx.onerror
          }),
      ),
  }
}

export function memorySnapshots(): SnapshotStore {
  const rows = new Map<string, Snapshot>()
  return {
    list: async () => [...rows.values()],
    put: async (x) => void rows.set(x.id, x),
    remove: async (id) => void rows.delete(id),
    removeIf: async (id, match) => {
      const row = rows.get(id)
      if (row && match(row)) rows.delete(id)
    },
  }
}

let current: SnapshotStore | null = null
export function setSnapshotStore(s: SnapshotStore | null): void {
  current = s
}
export function snapshotStore(): SnapshotStore {
  return (current ??= typeof indexedDB === 'undefined' ? memorySnapshots() : indexedDbSnapshots())
}

const objectCount = (): number => allPlates(get()).reduce((n, p) => n + p.objects.length, 0)

/** The project file name for an object's name, as Save makes it. */
function fileNameFor(name: string): string {
  return `${name.replace(/\.[a-z0-9]+$/i, '').replace(/[^A-Za-z0-9 _-]+/g, '').trim().replace(/\s+/g, '_') || 'project'}.sx3mf`
}

/** Names the project after its first object, as Save does. */
function projectName(): string {
  return fileNameFor(allPlates(get()).flatMap((p) => p.objects)[0]?.name ?? 'project')
}

/**
 * An autosave of the starting example plate left by 0.2.3 or earlier, which autosaved it untouched at every start:
 * unstamped, one object, named after the example. It is no one's work, so it is dropped, not offered back.
 */
export function leftoverExample(s: Snapshot): boolean {
  const example = demoModel(DEFAULT_MODEL)?.name
  return s.v === undefined && !s.locked && s.objects === 1 && example !== undefined && s.name === fileNameFor(example)
}

/** What an autosave reads: every project input except slicing state. */
const INPUTS = ['plate', 'plates', 'activePlate', 'overrides', 'easy', 'objectSettings', 'slotSetup', 'mixes', 'flush', 'tower', 'layerMarks', 'bed'] as const satisfies readonly (keyof AppState)[]

/**
 * Whether the plates have held anything in this page's session. Until they have, empty plates are the start (the
 * example or a restore still on its way), not plates someone emptied.
 */
let filled = false
/** When the autosave this page session last wrote was stamped, or null when it has written none since the last clear. */
let written: number | null = null
/** Goes up when the person drops their unsaved work, so a write already under way does not land after it. */
let dropped = 0

/** A new page session as far as the autosave goes: the plates have held nothing yet. */
export function resetAutosaveSession(): void {
  filled = false
  written = null
}

/** Writes the project now, or clears the autosave when the plates were emptied. */
export async function autosaveNow(): Promise<boolean> {
  const n = objectCount()
  if (n === 0) {
    // The last session's autosave stays until the plates of this one have held something: a start slower than the
    // autosave delay (a busy machine) would otherwise throw away the work the restore offer is asking about.
    if (!filled) return false
    setLockedAside()
    await snapshotStore().remove(AUTOSAVE_ID)
    return false
  }
  filled = true
  // A project with no change since it was opened or saved is in its file already (an opened one in the recent projects
  // too), so there is nothing to offer back after a crash; writing it again cost a big project seconds of the page's
  // time and over a gigabyte of memory right after it opened.
  if (!isDirty()) return false
  const since = dropped
  // Read now: another project may take over, and with it the key, while the copy is being made.
  const own = lockedSession()
  // The project was saved or its changes dropped while the copy was being made: there is nothing to offer back.
  const stale = () => since !== dropped || !isDirty()
  const { sx3mfBytes } = await import('../export/actions')
  const plain = await sx3mfBytes(allPlates(get()), {}, { offPage: true })
  if (plain.byteLength > MAX_SNAPSHOT_BYTES) return false
  const key = own ?? lockedSession()
  if (key) {
    const { resealSxlock } = await import('@slicerx/embed/sxlock')
    const data = await resealSxlock(plain, key)
    if (stale()) return false
    written = Date.now()
    await snapshotStore().put({ id: AUTOSAVE_ID, name: projectName().replace(/\.sx3mf$/, '.sxlock'), savedAt: written, objects: n, data, locked: true, v: SNAPSHOT_VERSION })
    return true
  }
  if (stale()) return false
  written = Date.now()
  await snapshotStore().put({ id: AUTOSAVE_ID, name: projectName(), savedAt: written, objects: n, data: plain, v: SNAPSHOT_VERSION })
  return true
}

/**
 * The person chose to drop their unsaved changes (Don't save): the copy this session autosaved of them goes too, so
 * the next start does not offer it back. A copy another session left (its restore offer closed, not answered) stays,
 * and so do the recent projects. Resolves once the copy is gone from storage, so a quit can wait for it.
 */
export async function dropUnsavedCopy(): Promise<void> {
  dropped++
  const mine = written
  written = null
  if (mine === null) return
  await snapshotStore()
    .removeIf(AUTOSAVE_ID, (s) => s.savedAt === mine)
    .catch(() => undefined)
}

/**
 * Watches the store and autosaves a few seconds after the last change. Returns the stop function. The write waits
 * while a model opens or a slice runs: writing a big project holds the page for seconds, which in a slice kept both
 * progress bars still and the request from reaching the engine. A write a slice held back goes as soon as a slice
 * finishes, and slices back to back hold it back for at most `maxWaitMs`.
 */
export function startAutosave(delayMs = AUTOSAVE_DELAY_MS, maxWaitMs = AUTOSAVE_MAX_WAIT_MS): () => void {
  let timer: ReturnType<typeof setTimeout> | null = null
  /** When a slice first held back the write that is due, or null. */
  let heldSince: number | null = null
  const later = (ms: number): void => {
    if (timer) clearTimeout(timer)
    timer = setTimeout(fire, ms)
  }
  const fire = (): void => {
    timer = null
    const s = appStore.getState()
    if (s.plateLoading) return later(delayMs)
    if (s.slice.status === 'running') {
      heldSince ??= Date.now()
      const left = maxWaitMs - (Date.now() - heldSince)
      if (left > 0) return later(Math.min(delayMs, left))
    }
    heldSince = null
    void autosaveNow().catch(() => undefined)
  }
  const unsubscribe = appStore.subscribe((s, prev) => {
    if (!filled && allPlates(s).some((p) => p.objects.length > 0)) filled = true
    if (INPUTS.some((k) => s[k] !== prev[k])) return later(delayMs)
    // A slice that finished (not one an edit canceled, which another follows) lets a held-back write go now.
    const finished = s.slice.status === 'error' || (s.slice.status === 'done' && !s.slice.stale)
    if (heldSince !== null && prev.slice.status === 'running' && finished) later(0)
  })
  return () => {
    if (timer) clearTimeout(timer)
    unsubscribe()
  }
}

/**
 * Whether offering an autosave back would lose nothing on the plate: it is empty, or it holds only the example the
 * session started with, untouched. The example can land before the autosave is read (a slow disk, a busy machine),
 * and the offer must not hang on which comes first.
 */
export function nothingToLose(s: Pick<AppState, 'plate' | 'plates' | 'activePlate'> = get()): boolean {
  const objects = allPlates(s).flatMap((p) => p.objects)
  if (objects.length === 0) return true
  const example = demoModel(DEFAULT_MODEL)?.name
  return objects.length === 1 && example !== undefined && objects[0]?.name === example && !isDirty()
}

/**
 * Puts the offer to restore unsaved work up, once. While the command bar is open the offer waits until the bar closes,
 * however it closes: the offer is a modal dialog, which would keep the open bar inert, and the bar that takes over from
 * its stand-in right after a reload could then never take the focus. The offer goes up only while nothing on the plate
 * would be lost (`when`, the rule at the start), so a command that opened other work in the meantime leaves it unasked.
 * Returns a stop, for a start that has gone before the bar closed.
 */
export function offerRecovery(when: () => boolean = nothingToLose): () => void {
  const raise = (): void => {
    if (when()) set({ projectsDialog: 'recover' })
  }
  if (!get().commandOpen) {
    raise()
    return () => {}
  }
  const off = appStore.subscribe((s) => {
    if (s.commandOpen) return
    off()
    raise()
  })
  return off
}

/** The autosave left from an earlier session, when there is work in it. An old one of the example plate is dropped. */
export async function findRecovery(): Promise<Snapshot | null> {
  const rows = await snapshotStore().list().catch(() => [] as Snapshot[])
  const found = rows.find((r) => r.id === AUTOSAVE_ID && r.objects > 0) ?? null
  if (found && leftoverExample(found)) {
    await discardRecovery()
    return null
  }
  return found
}

/** The row of a saved or opened project: one for each name. Unsaved work an open kept has a row of its own (keepProject). */
const recentId = (name: string): string => `recent:${name.toLowerCase()}`

/** Recent projects, newest first. */
export async function listRecent(): Promise<Snapshot[]> {
  const rows = await snapshotStore().list().catch(() => [] as Snapshot[])
  return rows.filter((r) => r.id !== AUTOSAVE_ID).sort((a, b) => b.savedAt - a.savedAt)
}

/** Remembers a saved or opened project, replacing an earlier one of the same name, and keeps the newest few. */
export async function recordRecent(name: string, data: ArrayBuffer | Uint8Array, objects = objectCount()): Promise<void> {
  // A locked project's content is never stored in the clear.
  if (lockedSession()) return
  const bytes = data instanceof Uint8Array ? data : new Uint8Array(data)
  if (bytes.byteLength > MAX_SNAPSHOT_BYTES) return
  try {
    const store = snapshotStore()
    await store.put({ id: recentId(name), name, savedAt: Date.now(), objects, data: bytes })
    for (const old of (await listRecent()).slice(MAX_RECENT)) await store.remove(old.id)
  } catch {
    // Storage can be full or blocked; recent projects are a convenience.
  }
}

/** A project was saved: the autosave is no longer the only copy, unless the project changed while it was written (`whole` false). */
export async function projectSaved(name: string, data: Uint8Array, whole = true): Promise<void> {
  // Read now: a new project may start while the storage answers, and the key goes with the old one.
  const locked = lockedSession() !== null
  if (whole) {
    // Work an open kept and Reopen brought back is in its file now, so its row goes.
    const row = keptRow()
    setKeptRow(null)
    await snapshotStore().remove(AUTOSAVE_ID).catch(() => undefined)
    if (row) await snapshotStore().remove(row).catch(() => undefined)
  }
  if (!locked) await recordRecent(name, data)
}

export async function discardRecovery(): Promise<void> {
  await snapshotStore().remove(AUTOSAVE_ID).catch(() => undefined)
}

/**
 * The row unsaved work goes back to when it is kept again, or null for a new one. Not the autosave, which a keep clears,
 * and not the row of the work on the plates: this open keeps that work there.
 */
function ownRow(snap: Snapshot): string | null {
  return snap.dirty && snap.id !== AUTOSAVE_ID && snap.id !== recentId(snap.name) && snap.id !== keptRow() ? snap.id : null
}

/** The files of projects kept in this run, by shell id and path. The shell's ids start over in every run. */
const keptFiles = new Set<string>()
const fileKey = (f: FileRef): string => `${f.id} ${f.path ?? ''}`

/** Opens a stored project onto the plates. Unsaved work on them is kept first, as for any open (keepBeforeOpen). */
export async function openSnapshot(host: Host, snap: Snapshot): Promise<void> {
  const buf = snap.data.buffer.slice(snap.data.byteOffset, snap.data.byteOffset + snap.data.byteLength) as ArrayBuffer
  // A locked autosave opens with the account first; refused (signed out, offline), it stays for later.
  const opened = snap.locked ? await (await import('../export/locked')).unlockBytes(host, snap.name, buf, false) : { name: snap.name, data: buf, key: null }
  if (!opened) return
  const { openModelBytes } = await import('../state/actions')
  // Work an open kept comes back as it was: the same project file for Save, and unsaved when it was. Kept in an earlier
  // run, its file's id may name another file by now, so it comes back without the file and Save asks where.
  const file = snap.file && keptFiles.has(fileKey(snap.file)) ? snap.file : null
  await openModelBytes(host, opened.name, opened.data, undefined, { fresh: true, restore: { file, dirty: snap.dirty === true, row: ownRow(snap), key: opened.key } })
  set({ projectsDialog: null })
}

/** The note shown once an open that kept the work it replaced is done. */
export const KEPT_NOTE = 'Your previous plate is saved.'

/** Work an open kept, waiting for that open to finish so its note comes last. */
let kept: { host: Host; snap: Snapshot; since: number } | null = null

/**
 * Writes the project as it is, unsaved changes and all, to the recent projects (sealed, for a locked project). Returns
 * what it wrote, or null when it is too big to keep; throws when storage refuses it.
 */
export async function keepProject(): Promise<Snapshot | null> {
  const n = objectCount()
  const row = keptRow()
  const own = lockedSession()
  const { sx3mfBytes } = await import('../export/actions')
  const plain = await sx3mfBytes(allPlates(get()), {}, { offPage: true })
  if (plain.byteLength > MAX_SNAPSHOT_BYTES) return null
  const ref = get().projectFile
  const name = ref && /\.sx3mf$/i.test(ref.name) ? ref.name : projectName()
  // Reopen puts these back: the file Save writes to, and whether the work had unsaved changes. Only the plain fields of
  // the file are stored, so a host's extras never stop the write.
  const was: Pick<Snapshot, 'file' | 'dirty'> = { dirty: isDirty(), ...(ref ? { file: { id: ref.id, name: ref.name, size: ref.size, ...(ref.path ? { path: ref.path } : {}) } } : {}) }
  const key = own ?? lockedSession()
  const snap: Snapshot = key
    ? { id: '', name: name.replace(/\.sx3mf$/i, '.sxlock'), savedAt: Date.now(), objects: n, data: await (await import('@slicerx/embed/sxlock')).resealSxlock(plain, key), locked: true, v: SNAPSHOT_VERSION, ...was }
    : { id: '', name, savedAt: Date.now(), objects: n, data: plain, v: SNAPSHOT_VERSION, ...was }
  // Unsaved work is in no file, so it never shares a row with a project of the same name, which would replace it.
  snap.id = was.dirty ? (row ?? `${recentId(snap.name)}:${snap.savedAt}`) : recentId(snap.name)
  const store = snapshotStore()
  await store.put(snap)
  if (snap.file) keptFiles.add(fileKey(snap.file))
  // It is a recent project now, so the autosave of the same work is not offered back as well.
  await store.remove(AUTOSAVE_ID).catch(() => undefined)
  for (const old of (await listRecent()).slice(MAX_RECENT)) await store.remove(old.id).catch(() => undefined)
  return snap
}

/**
 * Before an open replaces the project: unsaved work is kept as a recent project, with no question, and the open says
 * so when it is done (sayKept). Only when keeping it fails (storage full or blocked, a project too big) does it ask to
 * save or discard, so work is never lost without a word. Resolves false when the person canceled that question.
 */
export async function keepBeforeOpen(host: Host, what: string): Promise<boolean> {
  if (!isDirty()) return true
  try {
    const snap = await keepProject()
    if (snap) {
      kept = { host, snap, since: get().openNote?.id ?? 0 }
      markClean()
      return true
    }
  } catch {
    // Asked below.
  }
  return confirmDiscard(what)
}

const sentence = (t: string): string => (/[.!?]$/.test(t) ? t : `${t}.`)

/**
 * The note for work an open kept, once the open is done: one sentence with Reopen, in the open's note under the printer
 * card. A note the open showed itself stays in front of it; one with an action of its own keeps that action and points
 * to the recent projects instead. A warning or error the open raised stays its own toast.
 */
export function sayKept(): void {
  const k = kept
  if (!k) return
  kept = null
  const n = get().openNote
  const theirs = n && n.id > k.since && !/^Added /.test(n.text) ? n : null
  if (theirs?.action) {
    openNote(`${sentence(theirs.text)} ${KEPT_NOTE.replace(/\.$/, '')} in Recent projects.`, theirs.action)
    return
  }
  openNote(theirs ? `${sentence(theirs.text)} ${KEPT_NOTE}` : KEPT_NOTE, { label: 'Reopen', run: () => void openSnapshot(k.host, k.snap) })
}
