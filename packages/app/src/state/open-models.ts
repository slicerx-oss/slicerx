// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Opening models: files, bytes and the built-in examples onto the plate. Loaded with the first open, not with the
// app; state/actions.ts keeps the names everyone calls.
import type { FileRef, Host } from '@slicerx/contracts'
import type { DecodedModel } from '@slicerx/embed/mesh'
import type { SxlockFileKey } from '@slicerx/embed/sxlock'
import { brandAccent } from '../edition'
import { withAutoSpools } from '../filament/pick'
import { DEFAULT_MODEL, demoModel } from '../lib/demo-models'
import { markOpenEnded, markOpenStage, markOpenStarted } from '../lib/open-mark'
import type { Unlocked } from '../export/locked'
import { setLockedSession } from '../project/locked-session'
import { clearProject } from '../project/new'
import { keepBeforeOpen, MAX_SNAPSHOT_BYTES, sayKept } from '../project/autosave'
import { beginOpen, markClean, markDirty, OpenSuperseded, setKeptRow, type OpenScope } from '../project/unsaved'
import { isGcodeName, openGcodeRef } from '../workspaces/preview/gcode-file'
import { identity, uid } from './actions'
import { get, jobOpened, markStale, openNote, set, toast, type ModelSource, type PlateEntry } from './store'

/** Places the object at the bed center; models are stored centered on X and Y. */
function centered(bedW: number, bedD: number): number[] {
  const t = identity()
  t[12] = bedW / 2
  t[13] = bedD / 2
  return t
}

// Designs opened this session (a file, a Vault design, an example picked by hand), and whether the example plate
// was put out at the start.
let opened = 0
let seeded = false

async function addDecoded(host: Host, model: DecodedModel, opts: { replace: boolean; thumb?: string; keep?: () => boolean; scope?: OpenScope | undefined; autoSpool?: boolean }): Promise<PlateEntry | null> {
  const handle = await host.slicer.loadParts(model.name, model.parts)
  if (opts.keep && !opts.keep()) return null
  const { bed } = get()
  const made: PlateEntry = {
    id: uid('obj'),
    name: model.name,
    handle,
    parts: model.parts,
    colors: model.colors,
    transform: centered(bed.widthMm, bed.depthMm),
    ...(opts.thumb ? { thumb: opts.thumb } : {}),
  }
  // a plain STL has no filament of its own: it starts on the auto-picked spool
  const entry = opts.autoSpool ? withAutoSpools([made], {})[0]! : made
  const add = () => set((s) => ({ plate: opts.replace ? [entry] : [...s.plate, entry], selection: entry.id }))
  if (opts.scope) opts.scope.run(add)
  else add()
  markStale()
  return entry
}

/** Puts one of the built-in example models on the plate. */
export async function loadDemoModel(host: Host, slug: string, opts: { replace?: boolean; keep?: () => boolean } = {}): Promise<void> {
  const demo = demoModel(slug)
  if (!demo) {
    toast(`No example model called ${slug}`, 'error')
    return
  }
  // Picked by hand, it is an opened design; the start of session example passes `keep`.
  if (!opts.keep) opened++
  const seeding = Boolean(opts.keep)
  set({ plateLoading: true, ...(seeding ? { exampleSeeding: true } : {}) })
  try {
    const { parts, colors } = await demo.build()
    const model: DecodedModel = { name: demo.name, bboxMm: [0, 0, 0], triangles: parts.reduce((n, p) => n + p.indices.length / 3, 0), parts, colors, offset: [0, 0, 0] }
    const added = await addDecoded(host, model, { replace: opts.replace ?? true, ...(opts.keep ? { keep: opts.keep } : {}) })
    if (added && (opts.replace ?? true)) {
      set({ slice: { status: 'idle' }, preview: null, projectFile: null })
      markClean()
    }
  } catch (e) {
    toast(e instanceof Error ? e.message : 'Could not load the model', 'error')
  } finally {
    set({ plateLoading: false, sliceDuringOpen: false })
  }
  if (!seeding) return
  // The example's printer profile follows its plate a moment later; the example waits for Slice once that is in, so
  // the profile arriving is not taken for an edit that slices it.
  await (await import('./profile-sync')).profileReady().catch(() => undefined)
  set({ exampleSeeding: false })
}

/** The example plate. */
export function loadDefaultPlate(host: Host): Promise<void> {
  return loadDemoModel(host, DEFAULT_MODEL, { replace: true })
}

/**
 * The example a fresh session starts with: once, never after a design was opened, and dropped if a design opens while
 * it loads. A plate the person emptied stays empty.
 */
export function seedExamplePlate(host: Host): Promise<void> {
  if (seeded || opened > 0) return Promise.resolve()
  seeded = true
  return loadDemoModel(host, DEFAULT_MODEL, { replace: true, keep: () => opened === 0 })
}

/**
 * A new project for an opened design. Unsaved work is kept as a recent project first, with no question; only when that
 * fails does it ask (Save, Discard, Cancel). False when canceled.
 */
async function startFresh(host: Host): Promise<boolean> {
  opened++
  // Onto an empty plate (a file the system hands over at launch) the hold starts now, before the studio first draws,
  // so the default printer and an empty plate never show ahead of the project.
  const empty = get().plate.length === 0 && get().plates.every((p) => p.objects.length === 0)
  if (empty) set({ revealHold: true })
  if (!(await keepBeforeOpen(host, 'open another design'))) {
    if (empty) set({ revealHold: false })
    return false
  }
  // loading and held first, so the 3D view keeps the old scene through the clear until the new project is all there
  set({ plateLoading: true, revealHold: true })
  clearProject()
  return true
}

/** Returns true when it already told the person what it did (a toast of its own). */
async function addBytes(host: Host, name: string, data: ArrayBuffer, scope?: OpenScope, again = false): Promise<boolean> {
  if (/\.(stl|obj|amf|step|stp|igs|iges)$/i.test(name)) {
    // Every mesh goes through the engine: repaired, unit detected, loose bodies split. STEP and IGES
    // files are meshed first in a worker of their own.
    const { addAutoImport } = await import('./import-auto')
    try {
      await addAutoImport(host, name, data, undefined, undefined, scope)
    } catch (e) {
      // Without the engine (a host that has none) an STL still opens, unrepaired.
      if (!/\.stl$/i.test(name)) throw e
      const { decodeStl } = await import('@slicerx/embed/mesh')
      try {
        await addDecoded(host, decodeStl(data, name), { replace: false, scope, autoSpool: true })
      } catch {
        throw e
      }
      return false
    }
    return true
  } else if (/\.json$/i.test(name)) {
    const { decodeQuantized } = await import('@slicerx/embed/mesh')
    const json: unknown = JSON.parse(new TextDecoder().decode(data))
    await addDecoded(host, decodeQuantized(json), { replace: false, scope })
  } else {
    // A project with objects, parts and volumes opens as such.
    // The project reader loads with the first project, not with the app.
    const opened = await (await import('./open-project')).addProject(host, data, name, scope, again)
    if (opened) return opened === 'told'
    // 3MF geometry for the viewport arrives with the core's mesh export; slice it meanwhile.
    const handle = await host.slicer.loadModel(data, name)
    // A Vault design stays one when the engine opens it.
    const source = await (await import('../export/import3mf')).vaultSourceOf(new Uint8Array(data))
    const { bed } = get()
    const add = () =>
      set((s) => ({
        plate: [...s.plate, { id: uid('obj'), name: handle.name, handle, parts: [], colors: handle.parts.map((p) => p.color ?? brandAccent()), transform: centered(bed.widthMm, bed.depthMm), ...(source ? { source } : {}) }],
      }))
    if (scope) scope.run(add)
    else add()
    markStale()
  }
  return false
}

/** A kept project's state that a fresh open puts back once it is done (Reopen): its file and its unsaved changes. */
export interface OpenRestore {
  file: FileRef | null
  dirty: boolean
  /** The recent projects row the work came from, when it is a row of its own (keptRow). */
  row?: string | null
  /** A locked project's key, which goes on sealing its copies. */
  key?: SxlockFileKey | null
}

/**
 * Opens model bytes that came from somewhere other than a file dialog (a download, a feature). `fresh` (a Vault design,
 * a recent project) starts a new project; otherwise they go onto the plate as it is. `restore`, with `fresh`, ends the
 * open as the kept project was instead of as a new, clean, untitled one.
 */
export async function openModelBytes(host: Host, name: string, data: ArrayBuffer, source?: ModelSource, opts: { fresh?: boolean; restore?: OpenRestore } = {}): Promise<void> {
  if (opts.fresh && !(await startFresh(host))) return
  if (opts.restore?.key) setLockedSession(opts.restore.key)
  // A new project ends clean, unless the person edited it while it opened.
  const scope = opts.fresh ? beginOpen() : undefined
  markOpenStarted(name)
  markOpenStage('read')
  set({ plateLoading: true })
  try {
    const before = new Set(get().plate.map((p) => p.id))
    const told = await addBytes(host, name, data, scope, Boolean(opts.restore))
    // A model from the library keeps its model and creator ids for the sx3mf it is saved in.
    if (source && (source.modelId || source.creatorId)) {
      const tag = () => set((s) => ({ plate: s.plate.map((p) => (before.has(p.id) ? p : { ...p, source })) }))
      if (scope) scope.run(tag)
      else tag()
    }
    scope?.run(() => undefined)
    scope?.finish()
    if (scope && opts.restore && !scope.superseded) {
      set({ projectFile: opts.restore.file })
      setKeptRow(opts.restore.row ?? null)
      if (opts.restore.dirty) markDirty()
    }
    // A kept project brought back (Reopen, Recent projects) was opened before, so it says so rather than Added.
    if (!told) openNote(opts.restore ? `Opened ${name} again` : `Added ${name}`)
  } catch (e) {
    scope?.finish(false)
    // A newer open took over: it says what it opened.
    if (e instanceof OpenSuperseded) return
    toast(e instanceof Error ? e.message : `Could not open ${name}`, 'error')
  } finally {
    if (!scope?.superseded) {
      set({ plateLoading: false, sliceDuringOpen: false, revealHold: false })
      markOpenEnded()
      // The work this open kept, said last so the open's own note does not hide it.
      sayKept()
    }
  }
}

/** `fresh`: the files start a new project (Open); otherwise they go onto the plate as it is (Add model, a drop). */
/**
 * The copy of an opened file kept as a recent project, taken before the open: a worker may take the original. Only a
 * project recents can store gets one (recordRecent keeps nothing over MAX_SNAPSHOT_BYTES), so a bigger one is not
 * copied, and a locked project, open here unlocked, is never kept in the clear.
 */
export function recentCopy(name: string, data: ArrayBuffer, unlocked: boolean): ArrayBuffer | null {
  if (unlocked || !/\.(sx3mf|3mf)$/i.test(name) || data.byteLength > MAX_SNAPSHOT_BYTES) return null
  return data.slice(0)
}

export async function addFileRefs(host: Host, refs: FileRef[], opts: { fresh?: boolean } = {}): Promise<void> {
  // An OBJ's MTL and images come with it: they are read for its texture (plate/texture-open.ts), not opened as models.
  const textureFiles = refs.filter((r) => /\.(mtl|png|jpe?g)$/i.test(r.name))
  if (textureFiles.length) {
    refs = refs.filter((r) => !textureFiles.includes(r))
    if (refs.length === 0) return (await import('../plate/texture-open')).onlyTextureFiles(textureFiles)
  }
  const textures: { src: import('../plate/texture-paint').TextureSource; ids: string[] }[] = []
  let opened = false
  // A G-code file opens in Preview to view, not on the plate.
  const gcode = refs.filter((r) => isGcodeName(r.name))
  if (gcode.length) {
    await openGcodeRef(host, gcode[gcode.length - 1] as FileRef)
    refs = refs.filter((r) => !isGcodeName(r.name))
  }
  if (refs.length === 0) return
  // A locked project is unlocked first, so a refusal (offline, another account) changes nothing on the plate.
  const unlocked = refs.some((r) => /\.sxlock$/i.test(r.name)) ? await (await import('../export/locked')).unlockRefs(host, refs) : new Map<FileRef, Unlocked>()
  if (!unlocked) return
  const project = refs.some((r) => /\.(sx3mf|3mf|sxlock)$/i.test(r.name))
  if (opts.fresh && !(await startFresh(host))) return
  // Before anything of a locked project is on the plate, so no copy of it is ever written in the clear.
  for (const open of unlocked.values()) setLockedSession(open.key)
  const wasEmpty = get().plate.length === 0 && get().plates.every((p) => p.objects.length === 0)
  // A new project, or a project onto an empty plate, ends clean, unless the person edited it while it opened.
  const scope = opts.fresh || (project && wasEmpty) ? beginOpen() : undefined
  markOpenStarted(refs.length === 1 ? (refs[0]?.name ?? '') : `${refs.length} files`)
  // An open that starts a project shows it once, when it is all there (AppState.revealHold).
  set({ plateLoading: true, ...(scope ? { revealHold: true } : {}) })
  try {
    let told = false
    for (const ref of refs) {
      const open = unlocked.get(ref)
      const name = open?.name ?? ref.name
      const data = open?.data ?? (await host.files.read(ref))
      markOpenStage('read')
      const keep = recentCopy(name, data, !!open)
      // A textured OBJ or 3MF keeps its texture, to paint the objects it adds once the open is done.
      const tex = /\.(obj|3mf)$/i.test(name) ? await import('../plate/texture-open') : null
      const src = tex ? await tex.textureBefore(host, name, data, textureFiles, open ? undefined : ref) : null
      const before = tex && src ? tex.plateIds() : null
      told = (await addBytes(host, name, src?.kind === 'obj' && tex ? tex.withoutMtllib(data) : data, scope)) || told
      if (tex && src && before) textures.push({ src, ids: tex.addedSince(before) })
      if (keep) void import('../project/autosave').then((m) => m.recordRecent(name, keep))
    }
    scope?.run(() => undefined)
    if (project && wasEmpty) {
      // Save writes back to an opened .sx3mf; another slicer's 3MF is saved as a new file.
      const only = refs.length === 1 ? refs[0] : undefined
      set({ projectFile: only?.path && /\.sx3mf$/i.test(only.name) ? only : null })
    }
    scope?.finish()
    // A new job: Slice's right pane starts shut again, so the view is clear.
    if (scope && !scope.superseded) jobOpened()
    if (!told || refs.length > 1) openNote(refs.length === 1 ? `Added ${refs[0]?.name ?? 'model'}` : `Added ${refs.length} models`)
    opened = !scope?.superseded
  } catch (e) {
    scope?.finish(false)
    // A newer open took over: it says what it opened.
    if (e instanceof OpenSuperseded) return
    toast(e instanceof Error ? e.message : 'Could not open the file')
  } finally {
    if (!scope?.superseded) {
      set({ plateLoading: false, sliceDuringOpen: false, revealHold: false })
      markOpenEnded()
      // The work this open kept, said last so the open's own note does not hide it.
      sayKept()
    }
  }
  // After the open, so the paint is an undo step of its own.
  if (opened && textures.length) await (await import('../plate/texture-open')).paintOpened(textures)
}
