// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The open project as mimir's skills see it (PilotProject): the plates and their objects, the
// resolved settings and the slice request, all read from the store at call time. Each change is
// one store update inside one undo step per tool call, and marks the slice stale like the panels do.
import type { Bed, Host, MeshPart, PilotMachine, Plate, PrintConfig, SettingValue, SliceWarning, SlicerHost } from '@slicerx/contracts'
import { leftOffWords, type PilotProject, type ProjectObject, type ProjectPlate, type ProjectVolume, type VolumeSpec } from '@slicerx/pilot'
import { withoutKeys } from '../../adapters/config'
import { resolveSlots } from '../../filament/slots'
import { arrange, landOnBed, placedOnBed } from '../../plate/arrange'
import { getArrangeOptions, sourceOf } from '../../plate/edit'
import { inStep } from '../../plate/history'
import { placedLifted } from '../../plate/lift'
import { allPlates, newPlateSettings, projectBase } from '../../plate/plates'
import { bounds, centerOnBed, decompose, dropToBed, identity, modelOrigin, sizeOf, withTrs, type Mat4, type Vec3 } from '../../plate/transform'
import { GCODE_TEXT_KEYS, trustOptions } from '../../state/actions'
import { plateObjects, plateSliceConfig } from '../../state/slice-plate'
import { get, markStale, set, toast, type AppState, type PlateEntry, type PlateMeta } from '../../state/store'

const round = (v: number): number => Math.round(v * 100) / 100

function sizeMm(e: PlateEntry): [number, number, number] {
  const b = bounds(e.parts, e.transform)
  return b ? (sizeOf(b).map(round) as [number, number, number]) : [0, 0, 0]
}

function rotationOf(e: PlateEntry): [number, number, number] | undefined {
  const r = decompose(e.transform).rotation
  return r.some((d) => Math.abs(d) > 1e-6) ? (r.map(round) as [number, number, number]) : undefined
}

/** Rotates about the object's center in X and Y and sets it back down on the bed. */
function rotated(e: PlateEntry, rotate: Vec3): Mat4 {
  const before = bounds(e.parts, e.transform)
  const turned = dropToBed(e.parts, withTrs(e.transform, { rotation: rotate }))
  const after = bounds(e.parts, turned)
  if (!before || !after) return turned
  const out = [...turned]
  out[12] = (out[12] ?? 0) + (before.min[0] + before.max[0] - after.min[0] - after.max[0]) / 2
  out[13] = (out[13] ?? 0) + (before.min[1] + before.max[1] - after.min[1] - after.max[1]) / 2
  return out
}

function toObject(e: PlateEntry): ProjectObject {
  const triangles = e.parts.reduce((n, p) => n + p.indices.length / 3, 0)
  const bedMm = decompose(e.transform).position.map((v) => Math.round(v * 100) / 100) as Vec3
  const o = modelOrigin(get().bed)
  const gridMm = bedMm.map((v, i) => Math.round((v - (o[i] ?? 0)) * 100) / 100) as Vec3
  return { id: e.id, name: e.name, bboxMm: sizeMm(e), triangles, positionMm: { gridMm, bedMm }, mesh: async (): Promise<MeshPart[]> => e.parts }
}

/** Where an object lives: the plate and its entries. */
function find(objectId: string): { meta: PlateMeta; index: number; entry: PlateEntry } | null {
  const plates = allPlates(get())
  for (let i = 0; i < plates.length; i++) {
    const entry = plates[i]!.objects.find((o) => o.id === objectId)
    if (entry) return { meta: plates[i]!, index: i + 1, entry }
  }
  return null
}

/** `e` with its paint only on the parts whose triangles `parts` keeps: paint is stored per triangle. */
function withPaintFor<E extends Pick<PlateEntry, 'paint' | 'parts'>>(e: E, parts: readonly MeshPart[]): E {
  if (!e.paint) return e
  const same = (i: number): boolean => {
    const was = e.parts[i]?.indices
    const now = parts[i]?.indices
    return was !== undefined && now !== undefined && was.length === now.length && was.every((v, k) => v === now[k])
  }
  const { paint, ...rest } = e
  const kept = Object.entries(paint).filter(([part]) => same(Number(part)))
  return { ...rest, ...(kept.length ? { paint: Object.fromEntries(kept) } : {}) } as E
}

let seq = 0
const uid = (base: string): string => `${base}~${Date.now().toString(36)}m${(++seq).toString(36)}`

/** Squares copies to the bed, as new copies from the object list are. */
const placeOptions = () => ({ ...getArrangeOptions(), rotate: false })

/** An object's family across plates: the object itself, its copies, and the objects mimir made from it on other plates. */
const familyOf = (o: Pick<PlateEntry, 'id' | 'instanceOf'>): string => sourceOf(o as PlateEntry).replace(/~p\d+$/, '')

/** The plates with the shown one's objects filled in, ready to change and write back in one store update. */
function draft(): PlateMeta[] {
  return allPlates(get()).map((p) => ({ ...p, objects: [...p.objects] }))
}

/** Writes plates back in one store update: one undo step. The shown plate stays shown when it still exists. */
function commit(plates: PlateMeta[], extra: Partial<AppState> = {}): void {
  const s = get()
  const active = plates.find((p) => p.id === s.activePlate) ?? plates[0]!
  set({ plate: active.objects, plates: plates.map((p) => (p.id === active.id ? { ...p, objects: [] } : p)), activePlate: active.id, ...extra })
  markStale()
}

/**
 * Sets how many of a family stand on a plate, newest copies going first and new ones placed in free space. Says how
 * many of its parts are still off the bed and how many copies found no room and were not added. An object made here
 * takes its own settings along in `settings`. `ids` are the ones taken on every plate.
 */
function setCount(plate: PlateMeta, family: string, count: number, from: PlateEntry | undefined, index: number, bed: Bed, settings: AppState['objectSettings'], ids: Set<string>): { off: number; notAdded: number } {
  const off = landFamily(plate, family, bed)
  const mine = plate.objects.filter((o) => familyOf(o) === family)
  if (count === mine.length) return { off, notAdded: 0 }
  if (count < mine.length) {
    // Instances go before the object they copy.
    const drop = new Set([...mine.filter((o) => o.instanceOf), ...mine.filter((o) => !o.instanceOf)].slice(0, mine.length - count).map((o) => o.id))
    plate.objects = plate.objects.filter((o) => !drop.has(o.id))
    // a part left off the bed that this drops no longer counts
    return { off: plate.objects.filter((o) => familyOf(o) === family && !o.locked && !placedOnBed(o, bed)).length, notAdded: 0 }
  }
  const root = mine.find((o) => !o.instanceOf)
  let base = root ?? mine[0] ?? from
  if (!base) return { off, notAdded: 0 }
  const fresh: PlateEntry[] = []
  if (!root) {
    // The first one on another plate is an object of its own there.
    const { instanceOf: _was, ...own } = base
    const kept = settings[sourceOf(base)]
    // One that moved plates kept its id, so the number of this plate may be taken.
    let n = index
    while (ids.has(`${family}~p${n}`)) n++
    base = { ...own, id: `${family}~p${n}`, transform: [...base.transform] }
    ids.add(base.id)
    if (kept) settings[base.id] = { ...kept }
    else delete settings[base.id]
    fresh.push(base)
  }
  const rootId = base.id
  while (mine.length + fresh.length < count) fresh.push({ ...base, id: uid(rootId), instanceOf: rootId, transform: [...base.transform] })
  const r = arrange(fresh, plate.objects, bed, placeOptions())
  // a new copy is placed, so a design under the bed lifts onto it (plate/lift.ts)
  const placed = fresh.filter((c) => r.transforms[c.id]).map((c) => placedLifted(c, r.transforms[c.id]!))
  plate.objects = [...plate.objects, ...placed]
  return { off, notAdded: fresh.length - placed.length }
}

/**
 * Moves the family's objects that hang off the bed or sit in an excluded area onto it: they are not placed yet (a part
 * built by the bed's corner). Each goes to the middle of the bed or the first free spot, a design under the bed lifted
 * onto it (plate/lift.ts); locked ones stay. Returns how many found no spot and are still off the bed.
 */
function landFamily(plate: PlateMeta, family: string, bed: Bed): number {
  let off = 0
  for (const o of plate.objects) {
    if (familyOf(o) !== family || o.locked || placedOnBed(o, bed)) continue
    const to = landOnBed(o, plate.objects.filter((x) => x.id !== o.id), bed, placeOptions())
    if (to) plate.objects = plate.objects.map((x) => (x.id === o.id ? placedLifted(x, to) : x))
    else off++
  }
  return off
}

function newPlate(plates: readonly PlateMeta[], settings: PlateMeta['settings']): PlateMeta {
  let n = plates.length + 1
  while (plates.some((p) => p.name === `Plate ${n}`)) n++
  return { id: `plate-${Date.now().toString(36)}m${(++seq).toString(36)}`, name: `Plate ${n}`, objects: [], settings: newPlateSettings(settings) }
}

/**
 * The open project for mimir. Each tool call gets its own view, and every change a call makes is one undo step, so one
 * Ctrl+Z takes back one assistant action.
 */
export function appProject(host: Pick<Host, 'slicer'>): () => PilotProject {
  // Printers mimir assigned plates to, by plate id. The app itself sends the shown plate to the chosen printer.
  const printers = new Map<string, string>()
  const metaAt = (plateIndex: number): PlateMeta | undefined => allPlates(get())[plateIndex - 1]
  return () => {
    const token = {}
    const edit = <T>(fn: () => T): T => inStep(token, fn)
    return {
      get name() {
        return projectBase()
      },
      machine(): PilotMachine | undefined {
        const s = get()
        if (!s.printerModel) return undefined
        const slot = resolveSlots(s)[0]
        return { printer: `${s.printerModel.vendor} ${s.printerModel.model}`.trim(), material: slot?.family || slot?.type || 'PLA', nozzle: s.profile?.nozzle ?? 0.4 }
      },
      objects() {
        return allPlates(get()).flatMap((p) => p.objects.filter((o) => !o.instanceOf).map(toObject))
      },
      plates(): ProjectPlate[] {
        const s = get()
        return allPlates(s).map((p, i) => {
          const items: ProjectPlate['items'] = []
          for (const o of p.objects) {
            if (o.instanceOf) continue
            const rotate = rotationOf(o)
            items.push({ objectId: o.id, copies: p.objects.filter((x) => sourceOf(x) === o.id).length, ...(rotate ? { rotate } : {}) })
          }
          const printerId = printers.get(p.id) ?? (p.id === s.activePlate ? (s.printerId ?? undefined) : undefined)
          return { index: i + 1, ...(printerId ? { printerId } : {}), items }
        })
      },
      /**
       * Lays out the objects `next` names: their copies on each plate, new plates as needed, and none on plates `next`
       * leaves out. Plates this empties go. Objects `next` does not name stay where they are.
       */
      setPlates(next: ProjectPlate[]): { leftOff: number; notAdded: number } {
        const s = get()
        const plates = draft()
        const before = new Set(plates.filter((p) => p.objects.length).map((p) => p.id))
        const all = plates.flatMap((p) => p.objects)
        const families = new Set(next.flatMap((p) => p.items.map((i) => familyOf(all.find((o) => o.id === i.objectId) ?? { id: i.objectId }))))
        const settings = plates.find((p) => p.id === s.activePlate)?.settings ?? {}
        while (plates.length < Math.max(0, ...next.map((p) => p.index))) plates.push(newPlate(plates, settings))
        const objectSettings = { ...s.objectSettings }
        const known = new Set(all.map((o) => o.id))
        const ids = new Set(known)
        let left = 0
        let notAdded = 0
        plates.forEach((plate, i) => {
          const target = next.find((p) => p.index === i + 1)
          if (target?.printerId) printers.set(plate.id, target.printerId)
          for (const family of families) {
            const count = target?.items.filter((it) => familyOf(all.find((o) => o.id === it.objectId) ?? { id: it.objectId }) === family).reduce((n, it) => n + Math.max(0, it.copies), 0) ?? 0
            const r = setCount(plate, family, count, all.find((o) => familyOf(o) === family && !o.instanceOf), i + 1, s.bed, objectSettings, ids)
            left += r.off
            notAdded += r.notAdded
          }
        })
        // An object that moved to another plate as a whole keeps its id, and with it its own settings.
        for (const was of all.filter((o) => !o.instanceOf && families.has(familyOf(o)))) {
          const now = plates.flatMap((p) => p.objects)
          if (now.some((o) => o.id === was.id)) continue
          const moved = now.find((o) => !o.instanceOf && !known.has(o.id) && familyOf(o) === familyOf(was))
          if (!moved) continue
          delete objectSettings[moved.id]
          for (const p of plates) p.objects = p.objects.map((o) => (o.id === moved.id ? { ...o, id: was.id } : o.instanceOf === moved.id ? { ...o, instanceOf: was.id } : o))
        }
        const kept = plates.filter((p) => p.objects.length || !before.has(p.id))
        for (const p of plates) if (!kept.includes(p)) printers.delete(p.id)
        const said = leftOffWords({ leftOff: left, notAdded })
        if (said) toast(said, 'warn')
        edit(() => commit(kept.length ? kept : plates.slice(0, 1), { objectSettings }))
        return { leftOff: left, notAdded }
      },
      overrides() {
        return { ...get().overrides }
      },
      setOverrides(changes: Record<string, SettingValue>): void {
        // Supports for the whole plate are the Supports control, so it shows what mimir set.
        const { enable_support: supports, ...rest } = changes
        edit(() => {
          if (typeof supports === 'boolean') set((s) => ({ easy: { ...s.easy, supports: supports ? 'auto' : 'off' }, overrides: withoutKeys(s.overrides, ['enable_support']), easyTouched: [...new Set([...s.easyTouched, 'supports'])] }))
          if (Object.keys(rest).length) set((s) => ({ overrides: { ...s.overrides, ...rest }, goal: 'custom' as const }))
          markStale()
        })
      },
      config(plateIndex: number): PrintConfig {
        return plateSliceConfig(get(), metaAt(plateIndex))
      },
      // the same read as the app link's settings.get (MCP app.settings), narrowed to the keys
      async printSettings(keys: readonly string[]) {
        const { output } = (await import('../../app-link/project-settings')).readProjectSettings({ keys: [...keys] })
        return { plate: output.plate, overrides: output.overrides, effective: output.effective, shadowed: output.shadowed }
      },
      async ready(): Promise<void> {
        await (await import('../../state/profile-sync')).profileReady()
      },
      async plate(plateIndex: number): Promise<Plate> {
        // The printer, filament and process layer must match the printer and the plate's slots before the plate and its
        // configuration are read (a printer just picked, or a part moved to another slot, rebuilds it), as the app's
        // own slice waits for it (slice-plate.ts).
        await (await import('../../state/profile-sync')).profileReady()
        const meta = metaAt(plateIndex)
        if (!meta) throw new Error(`No plate ${plateIndex}`)
        const s = get()
        return { bed: s.bed, objects: await plateObjects(host.slicer, s, meta, meta.objects) }
      },
      /** A part off the bed is placed as a landing would place it, on this copy only. */
      async oneCopy(objectId: string): Promise<{ plate: Plate; config: PrintConfig }> {
        await (await import('../../state/profile-sync')).profileReady()
        const at = find(objectId)
        if (!at) throw new Error(`No object ${objectId}`)
        const s = get()
        const to = placedOnBed(at.entry, s.bed) ? at.entry.transform : landOnBed(at.entry, [], s.bed, placeOptions())
        if (!to) throw new Error(leftOffWords({ leftOff: 1 }))
        const entry = to === at.entry.transform ? at.entry : placedLifted(at.entry, to)
        return { plate: { bed: s.bed, objects: await plateObjects(host.slicer, s, at.meta, [entry]) }, config: plateSliceConfig(s, at.meta) }
      },
      setRotation(objectId: string, rotate: [number, number, number]): void {
        if (!find(objectId)) throw new Error(`No object ${objectId}`)
        const plates = draft()
        for (const p of plates) p.objects = p.objects.map((o) => (sourceOf(o) === objectId && !o.locked ? { ...o, transform: rotated(o, rotate) } : o))
        edit(() => commit(plates))
      },
      /** Adds a volume to an object and its copies, placed in the object's own coordinates. One undo step. */
      async addVolume(objectId: string, v: VolumeSpec): Promise<{ id: string }> {
        if (!find(objectId)) throw new Error(`No object ${objectId}`)
        // Loaded when first used, so the volume code stays out of the startup chunk.
        const { shapedPart, volumeAt } = await import('../../plate/volume-shapes')
        const part = shapedPart(v.shape)
        const handle = await host.slicer.loadParts(v.name, [part])
        const id = `vol_${Date.now().toString(36)}m${(++seq).toString(36)}`
        const volume = volumeAt(id, v.name, v.role, handle, part, v.centerMm, v.settings)
        const plates = draft()
        for (const p of plates) p.objects = p.objects.map((o) => (sourceOf(o) === objectId ? { ...o, volumes: [...(o.volumes ?? []), volume] } : o))
        edit(() => commit(plates))
        return { id }
      },
      volumes(objectId: string): ProjectVolume[] {
        return (find(objectId)?.entry.volumes ?? []).map((v) => ({ id: v.id, name: v.name, role: v.role, ...(v.settings ? { settings: { ...v.settings } } : {}) }))
      },
      /** The object's own settings, shared by its copies, as the object's settings panel shows them. One undo step. */
      setObjectSettings(objectId: string, changes: Record<string, SettingValue>): void {
        if (!find(objectId)) throw new Error(`No object ${objectId}`)
        edit(() => {
          set((s) => ({ objectSettings: { ...s.objectSettings, [objectId]: { ...(s.objectSettings[objectId] ?? {}), ...changes } } }))
          markStale()
        })
      },
      objectSettings(objectId: string): Record<string, SettingValue> {
        return { ...(get().objectSettings[objectId] ?? {}) }
      },
      /** A made object goes in free space on the shown plate, or on a new plate when it has no room. */
      async addObject(obj: ProjectObject, parts: MeshPart[]): Promise<void> {
        const handle = await host.slicer.loadParts(obj.name, parts)
        const s = get()
        const id = find(obj.id) ? uid(obj.id) : obj.id
        const entry: PlateEntry = { id, name: obj.name, handle, parts, colors: parts.map((p) => (resolveSlots(s)[p.slot - 1] ?? resolveSlots(s)[0]!).color), transform: dropToBed(parts, centerOnBed(parts, identity(), s.bed)) }
        const plates = draft()
        const shown = plates.find((p) => p.id === s.activePlate)!
        const t = arrange([entry], shown.objects, s.bed, placeOptions()).transforms[id]
        let extra: Partial<AppState> = { selection: id, selectedIds: [id] }
        if (t) shown.objects = [...shown.objects, { ...entry, transform: t }]
        else {
          const p = newPlate(plates, shown.settings)
          p.objects = [entry]
          plates.push(p)
          extra = { ...extra, activePlate: p.id }
        }
        edit(() => {
          if (extra.activePlate) set({ activePlate: extra.activePlate })
          commit(plates, extra)
        })
      },
      /**
       * Swaps objects for others. A replacement with the id of an object it replaces takes its place and copies (a
       * repaired or hollowed mesh); new ones (cut parts) go where the first replaced object was, in free space around it,
       * with its settings.
       */
      async replaceObjects(ids: string[], replacements: ProjectObject[]): Promise<void> {
        const first = ids.map(find).find(Boolean)
        if (!first) throw new Error(`No object ${ids[0] ?? ''}`)
        const loaded = await Promise.all(
          replacements.map(async (r) => {
            const parts = r.mesh ? await r.mesh() : []
            if (!parts.length) throw new Error(`No geometry for ${r.name}, so the plate was not changed`)
            return { r, parts, handle: await host.slicer.loadParts(r.name, parts) }
          }),
        )
        const s = get()
        const gone = new Set(ids)
        const plates = draft()
        const home = plates.find((p) => p.id === first.meta.id)!
        const settings = { ...s.objectSettings }
        const fresh: PlateEntry[] = []
        for (const { r, parts, handle } of loaded) {
          if (gone.has(r.id)) {
            // In place: the object and its copies keep where they stand.
            gone.delete(r.id)
            for (const p of plates) p.objects = p.objects.map((o) => (sourceOf(o) === r.id ? { ...withPaintFor(o, parts), name: r.name, handle, parts, transform: dropToBed(parts, o.transform) } : o))
            continue
          }
          const { instanceOf: _was, history: _h, ...base } = withPaintFor(first.entry, parts)
          fresh.push({ ...base, id: find(r.id) ? uid(r.id) : r.id, name: r.name, handle, parts, transform: dropToBed(parts, first.entry.transform) })
          if (s.objectSettings[first.entry.id]) settings[fresh.at(-1)!.id] = { ...s.objectSettings[first.entry.id]! }
        }
        for (const p of plates) p.objects = p.objects.filter((o) => !gone.has(sourceOf(o)))
        for (const id of gone) delete settings[id]
        if (fresh.length) {
          const r = arrange(fresh, home.objects, s.bed, placeOptions())
          home.objects = [...home.objects, ...fresh.map((f) => (r.transforms[f.id] ? { ...f, transform: r.transforms[f.id]! } : f))]
        }
        edit(() => commit(plates, { objectSettings: settings, selection: null, selectedIds: [] }))
      },
      async warnings(plateIndex: number): Promise<SliceWarning[] | null> {
        const s = get()
        if (metaAt(plateIndex)?.id !== s.activePlate || s.slice.status !== 'done' || s.slice.stale) return null
        return [...s.slice.result.warnings]
      },
    }
  }
}

/**
 * The slicer mimir's skills call. A request whose G-code settings are the ones the shown plate would slice with (the
 * text shipped for the printer, with nothing overridden) gets the same trust and machine limits as the Slice button;
 * any other request gets the strict checks.
 */
export function pilotSlicer(host: Pick<Host, 'slicer'>): SlicerHost {
  const base = host.slicer
  const slice: SlicerHost['slice'] = (req, opts) => {
    const s = get()
    const trust = trustOptions(s)
    const mine: Record<string, unknown> = plateSliceConfig(s, allPlates(s).find((p) => p.id === s.activePlate))
    const asked: Record<string, unknown> = req.config
    const same = [...(s.profile?.gcodeKeys ?? []), ...GCODE_TEXT_KEYS].every((k) => JSON.stringify(asked[k]) === JSON.stringify(mine[k]))
    // Trust is the app's to give, never the caller's.
    const { trustedGcode: _asked, ...options } = req.options ?? {}
    const extra = same ? trust : trust.machineLimits ? { machineLimits: trust.machineLimits } : {}
    return base.slice({ ...req, options: { ...options, ...extra } }, opts)
  }
  // printer.queue sends a Bambu Lab printer the same .gcode.3mf the Print sheet does, so the start carries the slot map.
  const exportGcode3mf: NonNullable<SlicerHost['exportGcode3mf']> = async (sliceId, opts) => {
    const g = await base.exportGcode(sliceId, { kind: 'blob' })
    if (!g.blob) throw new Error('The slicer returned no G-code')
    const [{ printGcode3mf }, { withEnding }, { sha256Hex }] = await Promise.all([import('../../export/actions'), import('../../send/options'), import('../../calibration/gcode')])
    const bytes = await printGcode3mf(await g.blob.text(), opts?.plate)
    const data = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) as ArrayBuffer
    const blob = new Blob([data], { type: 'model/3mf' })
    return { fileName: withEnding(g.fileName, '.gcode.3mf'), bytes: data.byteLength, sha256: await sha256Hex(data), blob }
  }
  return new Proxy(base, {
    get(target, key) {
      if (key === 'slice') return slice
      if (key === 'exportGcode3mf') return exportGcode3mf
      const v: unknown = Reflect.get(target, key)
      return typeof v === 'function' ? v.bind(target) : v
    },
  })
}
